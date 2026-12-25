//! Reaching the hub: its address, and opening an authenticated WebSocket to it over TCP, with TLS
//! unless the hub is on this machine, and through a forward proxy where the environment names one
//! ([`crate::forward_proxy`]).

use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use rustls_pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::Instant;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::tungstenite::handshake::client::generate_key;

use crate::agent_label::{self, AgentLabel};
use crate::forward_proxy::{self, ForwardProxy};
use crate::metadata;
use crate::protocol::websocket_config;
use crate::refusal::{Code, Refusal};
use crate::service_headers::{self, HeaderFile};

/// How long the hub's name may take to resolve. The system resolver can keep a name that does not
/// exist waiting for half a minute, and the link reports nothing until the attempt ends.
const LOOKUP_LIMIT: Duration = Duration::from_secs(10);

/// The addresses a lookup found, or why there are none: the resolver's own error, or that it did
/// not answer within `limit`.
async fn resolve_within<I>(
    limit: Duration,
    lookup: impl Future<Output = io::Result<I>>,
) -> io::Result<Vec<SocketAddr>>
where
    I: Iterator<Item = SocketAddr>,
{
    match tokio::time::timeout(limit, lookup).await {
        Ok(found) => Ok(found?.collect()),
        Err(_) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!(
                "the name did not resolve within {} seconds",
                limit.as_secs()
            ),
        )),
    }
}

/// Where the hub is: `https://name[:port]`, or `http://` with a loopback host for a hub on the same
/// machine (development and tests). Nothing after the authority is allowed but a lone `/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubAddress {
    secure: bool,
    /// The name or address to connect to, without brackets.
    host: String,
    port: u16,
    /// `host[:port]` as `Host` carries it.
    authority: String,
}

/// Why a hub address is not usable.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AddressError {
    #[error("The hub address must start with https:// (or http:// for a hub on this Mac).")]
    Scheme,
    #[error("The hub address has no valid host name.")]
    Host,
    #[error("The hub address has a port that is not a number from 1 to 65535.")]
    Port,
    #[error("The hub address must be just the hub's origin, like https://fleet.example.com.")]
    Path,
    #[error(
        "A hub at an http:// address must be on this Mac (localhost, 127.0.0.1 or [::1]); use https:// for any other hub."
    )]
    Insecure,
}

impl HubAddress {
    /// Reads `https://fleet.example.com`, `https://fleet.example.com:8443/` or
    /// `http://127.0.0.1:48640`.
    pub fn parse(text: &str) -> Result<Self, AddressError> {
        let text = text.trim();
        let (secure, rest) = if let Some(rest) = strip_prefix_ignoring_case(text, "https://") {
            (true, rest)
        } else if let Some(rest) = strip_prefix_ignoring_case(text, "http://") {
            (false, rest)
        } else {
            return Err(AddressError::Scheme);
        };
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        if rest.contains(['/', '?', '#', '@', '\\']) || rest.chars().any(char::is_whitespace) {
            return Err(AddressError::Path);
        }
        let (host, port) = split_authority(rest)?;
        let port = port.unwrap_or(if secure { 443 } else { 80 });
        if !secure && !is_loopback_name(&host) {
            return Err(AddressError::Insecure);
        }
        let shown = if host.contains(':') {
            format!("[{host}]")
        } else {
            host.clone()
        };
        let default_port = if secure { 443 } else { 80 };
        let authority = if port == default_port {
            shown
        } else {
            format!("{shown}:{port}")
        };
        Ok(Self {
            secure,
            host,
            port,
            authority,
        })
    }

    /// `https://name[:port]`.
    pub fn origin(&self) -> String {
        format!(
            "{}://{}",
            if self.secure { "https" } else { "http" },
            self.authority
        )
    }

    pub fn is_secure(&self) -> bool {
        self.secure
    }
}

fn strip_prefix_ignoring_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

fn split_authority(text: &str) -> Result<(String, Option<u16>), AddressError> {
    let (host, port) = if let Some(rest) = text.strip_prefix('[') {
        let (address, after) = rest.split_once(']').ok_or(AddressError::Host)?;
        address
            .parse::<std::net::Ipv6Addr>()
            .map_err(|_| AddressError::Host)?;
        let port = match after {
            "" => None,
            _ => Some(after.strip_prefix(':').ok_or(AddressError::Port)?),
        };
        (address.to_string(), port)
    } else {
        match text.split_once(':') {
            Some((host, port)) => (host.to_ascii_lowercase(), Some(port)),
            None => (text.to_ascii_lowercase(), None),
        }
    };
    let valid_name = !host.is_empty()
        && host.len() <= 253
        && (host.parse::<IpAddr>().is_ok()
            || host.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && label
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                    && !label.starts_with('-')
                    && !label.ends_with('-')
            }));
    if !valid_name {
        return Err(AddressError::Host);
    }
    let port = match port {
        None => None,
        Some(port) => Some(
            port.parse::<u16>()
                .ok()
                .filter(|port| *port != 0)
                .ok_or(AddressError::Port)?,
        ),
    };
    Ok((host, port))
}

fn is_loopback_name(host: &str) -> bool {
    host == "localhost"
        || host
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

/// The connection to the hub: plain TCP to a hub on this machine, TLS otherwise.
pub enum HubStream {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

impl AsyncRead for HubStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(stream) => Pin::new(stream).poll_read(cx, buf),
            Self::Tls(stream) => Pin::new(stream.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for HubStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(stream) => Pin::new(stream).poll_write(cx, buf),
            Self::Tls(stream) => Pin::new(stream.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(stream) => Pin::new(stream).poll_flush(cx),
            Self::Tls(stream) => Pin::new(stream.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(stream) => Pin::new(stream).poll_shutdown(cx),
            Self::Tls(stream) => Pin::new(stream.as_mut()).poll_shutdown(cx),
        }
    }
}

/// Why opening a WebSocket to the hub failed.
#[derive(Debug, thiserror::Error)]
pub enum DialError {
    /// An automatic ticket expired before any WebSocket request was sent.
    #[error("Device queue wait expired.")]
    QueueExpired,
    /// The hub refused the token (HTTP 401 or 403), with the hub's sentence when it gave one.
    #[error("{0}")]
    Rejected(String),
    /// Anything else: the network, TLS, or an unexpected answer.
    #[error("{0}")]
    Failed(String),
    /// The hub refused before the WebSocket opened, so nothing was done: its sentence and its
    /// code. Only a fleet client ([`Dialer::for_fleet`]) gets every refusal this way; any other
    /// caller gets a decision about its claim ([`crate::refusal::Code::decides_claim`]).
    #[error("{0}")]
    Refused(String, Refusal),
}

/// Opens connections to one hub, reusing one TLS configuration.
#[derive(Clone)]
pub struct Dialer {
    address: HubAddress,
    tls: Option<TlsConnector>,
    /// Headers for an access proxy in front of the hub, read again for each connection, and the
    /// setting they came from.
    headers: Arc<HeaderFile>,
    headers_setting: &'static str,
    /// A client of the fleet, not a Mac: it says its version and reads why it was refused.
    fleet: bool,
    /// Ask for real devices ([`crate::lab::REAL_DEVICES_HEADER`]) on every claim.
    real_devices: bool,
    /// Sent with every claim, for the hub's admission program ([`crate::metadata`]).
    metadata: Option<String>,
    /// Whether the hub said that it used them.
    metadata_ignored: Arc<AtomicBool>,
    /// The claims are a flow run's own.
    flow: bool,
    /// Who asks, sent with every claim once it is known ([`crate::agent_label`]).
    agent: AgentLabel,
    /// A claim that names no wait wants none ([`NO_WAIT_HEADER`]).
    no_wait: bool,
    /// Devices are wanted in the order given, whatever the hub prefers ([`ROUTING_HEADER`]).
    listed: bool,
}

/// Automatic parallel jobs can use the surviving subset of an inventory
/// snapshot. Explicit lists require every revision to remain valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueMode {
    Explicit,
    Automatic,
}

/// Additional submissions after four queue slots may only take idle capacity.
pub const QUEUE_IDLE_HEADER: &str = "tether-queue-idle";
/// The creation time of a run ID made from a CI service's own IDs. Every machine of one CI run
/// has to arrive at the same ID, so it cannot say when it was made. A hub that offers `ci-run`
/// takes such an ID as a run's; as a booking's own ID it is too old.
pub const CI_RUN_STAMP: i64 = 0;

/// The creation time limits retries even after the hub retires its receipt.
pub fn booking_timestamp(id: &str) -> Option<i64> {
    let (stamp, nonce) = id.split_once('-')?;
    let created = stamp.parse::<i64>().ok()?;
    (stamp.len() == 10
        && stamp.bytes().all(|b| b.is_ascii_digit())
        && nonce.len() == 36
        && nonce.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        }))
    .then_some(created)
}

pub const MAX_IDLE_PROBES: usize = 4;
/// The explicit pool route validates the entire set before queueing.
pub const MAX_POOL_TARGETS: usize = 16;

enum Refresh {
    Disabled,
    Append,
    AppendAndProbe,
}

pub const QUEUE_REFRESH_HEADER: &str = "tether-queue-refresh";
pub const QUEUE_REMAINING_HEADER: &str = "tether-queue-remaining-ms";
pub const AUTOMATIC_QUEUE_HEADER: &str = "tether-automatic-queue";
/// Sent with a connection that names no wait and wants none, so that a hub's `queue-wait` does not
/// apply to it. An older hub ignores it, and does not wait anyway.
pub const NO_WAIT_HEADER: &str = "tether-no-wait";
/// Sent with a request for any of several devices: `list` for the order given, `ask` when the
/// caller leaves the choice to the hub. A hub that knows the header names the rule it used in its
/// answer; an older hub ignores it and keeps the order given.
pub const ROUTING_HEADER: &str = "tether-routing";
/// The longest wait any hub takes for a claim or a booking, in seconds. A hub allows less unless
/// its `queue-wait-max` says so.
pub const LONGEST_WAIT_SECONDS: u64 = 3600;

impl Dialer {
    pub fn new(address: HubAddress) -> Result<Self, DialError> {
        let tls = if address.secure {
            Some(crate::tls::connector().map_err(DialError::Failed)?)
        } else {
            None
        };
        Ok(Self {
            address,
            tls,
            headers: HeaderFile::none(),
            headers_setting: service_headers::HUB_VARIABLE,
            fleet: false,
            real_devices: false,
            metadata: None,
            metadata_ignored: Arc::default(),
            flow: false,
            agent: AgentLabel::default(),
            no_wait: false,
            listed: false,
        })
    }

    /// Sends the headers of `headers` with every connection, naming `setting` when a proxy
    /// still asks for a sign-in.
    pub fn with_headers(mut self, headers: Arc<HeaderFile>, setting: &'static str) -> Self {
        self.headers = headers;
        self.headers_setting = setting;
        self
    }

    /// The dialer of the fleet clients (`tether-fleet`, its MCP server, flow runs): it sends the
    /// headers of [`service_headers::FLEET_VARIABLE`]. Every dialer in those clients is made
    /// here, so that none leaves them out.
    pub fn for_fleet(address: HubAddress) -> Result<Self, DialError> {
        let headers = service_headers::fleet().map_err(DialError::Failed)?;
        let mut dialer = Self::new(address)?.with_headers(headers, service_headers::FLEET_VARIABLE);
        dialer.fleet = true;
        Ok(dialer)
    }

    /// With `real`, every claim asks for the enrolled lab phones the token's pool names instead
    /// of virtual devices (`tether mcp fleet --physical`).
    pub fn with_real_devices(mut self, real: bool) -> Self {
        self.real_devices = real;
        self
    }

    /// Sends `pairs` with every claim. They must have passed [`metadata::check`].
    pub fn with_metadata(mut self, pairs: &serde_json::Map<String, serde_json::Value>) -> Self {
        self.metadata = (!pairs.is_empty()).then(|| metadata::header(pairs));
        self.metadata_ignored = Arc::default();
        self
    }

    /// Says that the claims are a flow run's own.
    pub fn for_flow(mut self) -> Self {
        self.flow = true;
        self
    }

    /// Says who asks with every claim made once `label` is set.
    pub fn with_agent_label(mut self, label: AgentLabel) -> Self {
        self.agent = label;
        self
    }

    /// A claim that names no wait does not wait, also on a hub with a `queue-wait`.
    pub fn without_wait(mut self) -> Self {
        self.no_wait = true;
        self
    }

    /// Several devices are tried in the order given, also on a hub that prefers started ones.
    pub fn in_listed_order(mut self) -> Self {
        self.listed = true;
        self
    }

    /// Whether a hub granted a claim of this dialer and had no use for its metadata.
    pub fn metadata_ignored(&self) -> bool {
        self.metadata_ignored.load(Ordering::Relaxed)
    }

    pub fn address(&self) -> &HubAddress {
        &self.address
    }

    /// Opens the WebSocket at `path` on the hub, authenticated with `token`.
    pub async fn open(
        &self,
        path: &str,
        token: &str,
    ) -> Result<WebSocketStream<HubStream>, DialError> {
        self.open_with_config(path, token, websocket_config()).await
    }

    pub async fn open_with_config(
        &self,
        path: &str,
        token: &str,
        config: tokio_tungstenite::tungstenite::protocol::WebSocketConfig,
    ) -> Result<WebSocketStream<HubStream>, DialError> {
        self.connect(path, token, config, None, Refresh::Disabled, None)
            .await
    }

    /// Automatic queues keep the whole-second query for older hubs. Measure
    /// remaining time after DNS, TCP and TLS, immediately before the upgrade.
    pub async fn open_automatic_queue(
        &self,
        path: &str,
        token: &str,
        deadline: Instant,
    ) -> Result<WebSocketStream<HubStream>, DialError> {
        self.connect(
            path,
            token,
            websocket_config(),
            Some(deadline),
            Refresh::Disabled,
            None,
        )
        .await
    }

    /// Only opt in when the caller handles QueueRefresh before a grant.
    pub async fn open_refreshable_queue(
        &self,
        path: &str,
        token: &str,
        deadline: Instant,
    ) -> Result<WebSocketStream<HubStream>, DialError> {
        self.connect(
            path,
            token,
            websocket_config(),
            Some(deadline),
            Refresh::Append,
            None,
        )
        .await
    }

    /// New hubs may continue asking for idle alternatives once all four
    /// ticket slots have been submitted. Older hubs ignore the extra header.
    pub async fn open_queue_with_idle_probes(
        &self,
        path: &str,
        token: &str,
        deadline: Instant,
    ) -> Result<WebSocketStream<HubStream>, DialError> {
        self.connect(
            path,
            token,
            websocket_config(),
            Some(deadline),
            Refresh::AppendAndProbe,
            None,
        )
        .await
    }

    /// Opens the lease channel whose key `key` the hub gave for a hold of `token`'s
    /// ([`crate::lease`]). The key travels in a header, never in the URL.
    pub async fn open_lease_channel(
        &self,
        token: &str,
        key: &str,
    ) -> Result<WebSocketStream<HubStream>, DialError> {
        self.connect(
            crate::lease::CHANNEL_PATH,
            token,
            websocket_config(),
            None,
            Refresh::Disabled,
            Some(key),
        )
        .await
    }

    fn unreachable(&self, error: io::Error) -> DialError {
        DialError::Failed(format!(
            "Could not reach the hub at {}: {error}.",
            self.address.origin()
        ))
    }

    async fn transport(&self) -> Result<HubStream, DialError> {
        let proxy =
            forward_proxy::for_host(&self.address.host, self.address.port, self.address.secure)
                .map_err(|error| self.unreachable(error))?;
        self.transport_through(proxy).await
    }

    /// The connection to the hub, through `proxy` when there is one.
    async fn transport_through(&self, proxy: Option<ForwardProxy>) -> Result<HubStream, DialError> {
        let tcp = match proxy {
            Some(proxy) => proxy
                .connect(&self.address.host, self.address.port)
                .await
                .map_err(|error| self.unreachable(error))?,
            None => self.direct().await?,
        };
        let stream = match &self.tls {
            None => HubStream::Plain(tcp),
            Some(connector) => {
                let name = ServerName::try_from(self.address.host.clone())
                    .map_err(|_| DialError::Failed(AddressError::Host.to_string()))?;
                HubStream::Tls(Box::new(connector.connect(name, tcp).await.map_err(
                    |error| {
                        DialError::Failed(format!(
                            "Could not connect securely to the hub at {}: {}",
                            self.address.origin(),
                            crate::tls::describe_handshake_failure(&error, &self.address.host)
                        ))
                    },
                )?))
            }
        };
        Ok(stream)
    }

    async fn direct(&self) -> Result<TcpStream, DialError> {
        let failed = |error: io::Error| self.unreachable(error);
        let addresses = resolve_within(
            LOOKUP_LIMIT,
            tokio::net::lookup_host((self.address.host.as_str(), self.address.port)),
        )
        .await
        .map_err(failed)?;
        if self.tls.is_none() && addresses.iter().any(|address| !address.ip().is_loopback()) {
            return Err(DialError::Failed(AddressError::Insecure.to_string()));
        }
        let mut last_error = io::Error::new(io::ErrorKind::NotFound, "no address for the name");
        let mut tcp = None;
        for address in addresses {
            match TcpStream::connect(address).await {
                Ok(stream) => {
                    tcp = Some(stream);
                    break;
                }
                Err(error) => last_error = error,
            }
        }
        let tcp = tcp.ok_or_else(|| failed(last_error))?;
        tcp.set_nodelay(true).map_err(failed)?;
        Ok(tcp)
    }

    async fn connect(
        &self,
        path: &str,
        token: &str,
        config: tokio_tungstenite::tungstenite::protocol::WebSocketConfig,
        deadline: Option<Instant>,
        refresh: Refresh,
        lease_key: Option<&str>,
    ) -> Result<WebSocketStream<HubStream>, DialError> {
        // A late reply to a sent upgrade may still describe a live grant.
        // Spend the queue budget on transport only until we send the upgrade.
        let stream = match deadline {
            Some(until) => tokio::time::timeout_at(until, self.transport())
                .await
                .map_err(|_| DialError::QueueExpired)??,
            None => self.transport().await?,
        };
        let uri = format!(
            "{}://{}{path}",
            if self.address.secure { "wss" } else { "ws" },
            self.address.authority
        );
        let request = http::Request::builder()
            .method("GET")
            .uri(uri)
            .header(http::header::HOST, &self.address.authority)
            .header(http::header::CONNECTION, "Upgrade")
            .header(http::header::UPGRADE, "websocket")
            .header(http::header::SEC_WEBSOCKET_VERSION, "13")
            .header(http::header::SEC_WEBSOCKET_KEY, generate_key())
            .header(http::header::AUTHORIZATION, format!("Bearer {token}"))
            .header(
                http::header::USER_AGENT,
                concat!("tether-hub-link/", env!("CARGO_PKG_VERSION")),
            );
        let request = self.headers.current().apply_to(request);
        let request = if self.real_devices {
            request.header(crate::lab::REAL_DEVICES_HEADER, "1")
        } else {
            request
        };
        let request = if self.fleet {
            request.header(crate::client::CLIENT_HEADER, crate::client::THIS_CLIENT)
        } else {
            request
        };
        let claim = path.starts_with("/api/v1/devices/");
        let request = match &self.metadata {
            Some(pairs) if claim => request.header(metadata::HEADER, pairs),
            _ => request,
        };
        let request = if claim {
            request.header(crate::capacity::REASONS_HEADER, "1")
        } else {
            request
        };
        let request = if claim && self.flow {
            request.header(metadata::FLOW_HEADER, "1")
        } else {
            request
        };
        let request = match self.agent.get() {
            Some(label) if claim => request.header(agent_label::HEADER, agent_label::header(label)),
            _ => request,
        };
        let request = if claim && self.no_wait {
            request.header(NO_WAIT_HEADER, "1")
        } else {
            request
        };
        let several = matches!(
            path.split('?').next(),
            Some("/api/v1/devices/any" | "/api/v1/devices/pool")
        );
        let request = if several {
            request.header(ROUTING_HEADER, if self.listed { "list" } else { "ask" })
        } else {
            request
        };
        let request = match deadline {
            Some(until) => {
                let ms = until.saturating_duration_since(Instant::now()).as_millis();
                if ms == 0 {
                    return Err(DialError::QueueExpired);
                }
                let request = match refresh {
                    Refresh::Disabled => request,
                    Refresh::Append => request.header(QUEUE_REFRESH_HEADER, "1"),
                    Refresh::AppendAndProbe => request
                        .header(QUEUE_REFRESH_HEADER, "1")
                        .header(QUEUE_IDLE_HEADER, "1"),
                };
                request
                    .header(AUTOMATIC_QUEUE_HEADER, "1")
                    .header(QUEUE_REMAINING_HEADER, ms.to_string())
            }
            None => request,
        };
        let request = match lease_key {
            Some(key) => request.header(crate::lease::KEY_HEADER, key),
            None => request,
        }
        .body(())
        .map_err(|error| DialError::Failed(error.to_string()))?;
        match tokio_tungstenite::client_async_with_config(request, stream, Some(config)).await {
            Ok((socket, response)) => {
                // A hub from before admission programs says nothing about them.
                if claim && self.metadata.is_some() {
                    let used = response
                        .headers()
                        .get(metadata::HEADER)
                        .is_some_and(|word| word == metadata::USED);
                    self.metadata_ignored.store(!used, Ordering::Relaxed);
                }
                Ok(socket)
            }
            Err(WsError::Http(response))
                if service_headers::asks_for_sign_in(
                    response.status(),
                    response.headers(),
                    self.address.secure,
                    &self.address.authority,
                    path,
                ) =>
            {
                Err(DialError::Rejected(
                    self.headers.sign_in_sentence(self.headers_setting),
                ))
            }
            Err(WsError::Http(response)) => {
                let status = response.status();
                let refusal = Refusal::read(
                    status.as_u16(),
                    response.body().as_deref().unwrap_or_default(),
                );
                let sentence = response
                    .body()
                    .as_deref()
                    .and_then(|body| serde_json::from_slice::<serde_json::Value>(body).ok())
                    .and_then(|value| value.get("error")?.as_str().map(str::to_owned));
                if self.fleet || refusal.named && refusal.code().is_some_and(Code::decides_claim) {
                    return Err(DialError::Refused(
                        sentence.unwrap_or_else(|| {
                            format!("The hub answered HTTP {}.", status.as_u16())
                        }),
                        refusal,
                    ));
                }
                if status == http::StatusCode::UNAUTHORIZED || status == http::StatusCode::FORBIDDEN
                {
                    Err(DialError::Rejected(sentence.unwrap_or_else(|| {
                        "The hub does not accept this Mac's token.".into()
                    })))
                } else {
                    Err(DialError::Failed(sentence.unwrap_or_else(|| {
                        format!("The hub answered HTTP {}.", status.as_u16())
                    })))
                }
            }
            Err(error) => Err(DialError::Failed(format!(
                "Could not open a WebSocket to the hub: {error}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stalled_tls_cannot_consume_the_post_dispatch_grace_period() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address =
            HubAddress::parse(&format!("https://{}", listener.local_addr().unwrap())).unwrap();
        let dialer = Dialer::new(address).unwrap();
        let deadline = Instant::now() + Duration::from_millis(300);
        let request = dialer.open_automatic_queue("/api/v1/devices/any?wait=1", "test", deadline);
        let (connection, reply) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(listener.accept(), request)
        })
        .await
        .unwrap();
        // Keep the peer open without answering the TLS handshake.
        assert!(connection.is_ok());
        assert!(matches!(reply, Err(DialError::QueueExpired)));
    }

    /// The whole way of a claim: the proxy's tunnel, TLS with the hub inside it, the WebSocket.
    #[tokio::test]
    async fn a_websocket_opens_through_a_proxys_tunnel() {
        use futures_util::{SinkExt, StreamExt};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio_tungstenite::tungstenite::Message;

        let key = rcgen::KeyPair::generate().unwrap();
        // A name that no resolver knows: only the proxy may look it up.
        let name = "fleet.example.invalid";
        let certificate = rcgen::CertificateParams::new(vec![name.into()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let served = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![certificate.der().clone()],
                rustls_pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
            )
            .unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(certificate.der().clone()).unwrap();
        let trusted = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = ForwardProxy::at(listener.local_addr().unwrap());
        let serving = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
            }
            socket
                .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                .await
                .unwrap();
            let tls = tokio_rustls::TlsAcceptor::from(Arc::new(served))
                .accept(socket)
                .await
                .unwrap();
            let mut socket = tokio_tungstenite::accept_async(tls).await.unwrap();
            let message = socket.next().await.unwrap().unwrap();
            socket.send(message).await.unwrap();
            String::from_utf8(request).unwrap()
        });

        let mut dialer =
            Dialer::new(HubAddress::parse(&format!("https://{name}")).unwrap()).unwrap();
        dialer.tls = Some(TlsConnector::from(Arc::new(trusted)));
        let stream = dialer.transport_through(Some(proxy)).await.unwrap();
        let (mut socket, _) =
            tokio_tungstenite::client_async(format!("wss://{name}/api/v1/devices/any"), stream)
                .await
                .unwrap();
        socket.send(Message::text("both ways")).await.unwrap();
        let answer = socket.next().await.unwrap().unwrap();
        assert_eq!(answer, Message::text("both ways"));
        let request = serving.await.unwrap();
        assert!(
            request.starts_with(&format!("CONNECT {name}:443 HTTP/1.1\r\n")),
            "{request}"
        );
        assert!(!request.to_ascii_lowercase().contains("authorization"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_name_that_never_resolves_fails_with_the_time_it_waited() {
        let never = std::future::pending::<io::Result<std::vec::IntoIter<SocketAddr>>>();
        let error = resolve_within(Duration::from_secs(10), never)
            .await
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(
            error.to_string(),
            "the name did not resolve within 10 seconds"
        );
        let found = resolve_within(Duration::from_secs(10), async {
            Ok(vec!["127.0.0.1:443".parse().unwrap()].into_iter())
        })
        .await
        .unwrap();
        assert_eq!(found.len(), 1);
        let refused = resolve_within(Duration::from_secs(10), async {
            Err::<std::vec::IntoIter<SocketAddr>, _>(io::Error::other("no such name"))
        })
        .await
        .unwrap_err();
        assert_eq!(refused.to_string(), "no such name");
    }

    /// A stand-in for an access proxy: records the first request and answers `answer`.
    async fn proxy_answering(answer: &'static str) -> (String, tokio::task::JoinHandle<String>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let seen = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.ends_with(b"\r\n\r\n") {
                let read = socket.read(&mut buffer).await.unwrap();
                assert!(read > 0);
                request.extend_from_slice(&buffer[..read]);
            }
            socket.write_all(answer.as_bytes()).await.unwrap();
            socket.shutdown().await.ok();
            String::from_utf8(request).unwrap()
        });
        (origin, seen)
    }

    #[tokio::test]
    async fn service_headers_go_to_the_hub_and_a_sign_in_page_names_the_setting() {
        let headers = HeaderFile::fixed(
            crate::ServiceHeaders::parse(br#"{"X-Access-Client-Id": "id-example"}"#).unwrap(),
        );
        let (origin, seen) = proxy_answering(
            "HTTP/1.1 302 Found\r\nLocation: https://sso.example.com/login\r\nContent-Length: 0\r\n\r\n",
        )
        .await;
        let dialer = Dialer::new(HubAddress::parse(&origin).unwrap())
            .unwrap()
            .with_headers(headers, service_headers::FLEET_VARIABLE);
        let Err(DialError::Rejected(sentence)) = dialer.open("/hub/v1/control", "token").await
        else {
            panic!("a sign-in page must not count as a connection");
        };
        assert!(
            sentence.contains(service_headers::FLEET_VARIABLE),
            "{sentence}"
        );
        let request = seen.await.unwrap().to_ascii_lowercase();
        assert!(
            request.contains("x-access-client-id: id-example\r\n"),
            "{request}"
        );
        assert!(
            request.contains("authorization: bearer token\r\n"),
            "{request}"
        );

        // A sign-in page, and a sign-in path on the hub's own host.
        for answer in [
            "HTTP/1.1 403 Forbidden\r\nContent-Type: text/html\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 302 Found\r\nLocation: /oauth2/sign_in?rd=%2F\r\nContent-Length: 0\r\n\r\n",
        ] {
            let (origin, seen) = proxy_answering(answer).await;
            let dialer = Dialer::new(HubAddress::parse(&origin).unwrap()).unwrap();
            let Err(DialError::Rejected(sentence)) = dialer.open("/hub/v1/control", "token").await
            else {
                panic!("a proxy's sign-in must be reported: {answer}");
            };
            assert!(
                sentence.contains(service_headers::HUB_VARIABLE),
                "{sentence}"
            );
            assert!(
                !seen
                    .await
                    .unwrap()
                    .to_ascii_lowercase()
                    .contains("x-access")
            );
        }
    }

    #[tokio::test]
    async fn a_claim_carries_its_metadata_and_gives_the_hubs_own_sentence() {
        let body =
            r#"{"error":"Release branches only.","code":"admission_refused","retryable":false}"#;
        let answer: &'static str = format!(
            "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .leak();
        for (path, sent) in [
            ("/api/v1/devices/any?wait=1", true),
            ("/api/v1/bookings/one/attach", false),
        ] {
            let (origin, seen) = proxy_answering(answer).await;
            let dialer = Dialer::new(HubAddress::parse(&origin).unwrap())
                .unwrap()
                .with_metadata(&metadata::pairs(["branch=main"]).unwrap())
                .for_flow();
            let Err(DialError::Refused(sentence, _)) = dialer.open(path, "token").await else {
                panic!("the hub's decision must be told");
            };
            assert_eq!(sentence, "Release branches only.");
            // Nothing was granted, so there is nothing to say about the metadata.
            assert!(!dialer.metadata_ignored());
            let request = seen.await.unwrap().to_ascii_lowercase();
            assert_eq!(
                request.contains("tether-metadata: {\"branch\":\"main\"}\r\n"),
                sent
            );
            assert_eq!(request.contains("tether-flow: 1\r\n"), sent);
        }
    }

    #[tokio::test]
    async fn a_proxy_error_page_is_a_failure_to_retry_soon_not_a_sign_in() {
        // What a common reverse proxy sends while the hub restarts, and for a body too large.
        for (answer, status) in [
            (
                "HTTP/1.1 502 Bad Gateway\r\nServer: nginx\r\nContent-Type: text/html\r\nContent-Length: 20\r\n\r\n<h1>Bad Gateway</h1>",
                502,
            ),
            (
                "HTTP/1.1 413 Request Entity Too Large\r\nContent-Type: text/html\r\nContent-Length: 4\r\n\r\n<h1>",
                413,
            ),
        ] {
            let (origin, _seen) = proxy_answering(answer).await;
            let dialer = Dialer::new(HubAddress::parse(&origin).unwrap()).unwrap();
            match dialer.open("/hub/v1/control", "token").await {
                Err(DialError::Failed(sentence)) => {
                    assert_eq!(sentence, format!("The hub answered HTTP {status}."))
                }
                other => panic!("{status}: {:?}", other.err()),
            }
        }
    }

    #[tokio::test]
    async fn a_hub_that_refuses_the_connection_is_described_in_whole_sentences() {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", free.local_addr().unwrap());
        drop(free);
        let dialer = Dialer::new(HubAddress::parse(&origin).unwrap()).unwrap();
        let Err(DialError::Failed(reason)) = dialer.open("/ws", "token").await else {
            panic!("a closed port cannot be dialled");
        };
        assert!(
            reason.starts_with(&format!("Could not reach the hub at {origin}: "))
                && reason.ends_with('.'),
            "{reason}"
        );
    }

    #[test]
    fn reads_hub_addresses() {
        let hub = HubAddress::parse("https://Fleet.Example.com/").unwrap();
        assert_eq!(hub.origin(), "https://fleet.example.com");
        assert_eq!(hub.port, 443);
        let hub = HubAddress::parse("https://fleet.example.com:8443").unwrap();
        assert_eq!(hub.origin(), "https://fleet.example.com:8443");
        let hub = HubAddress::parse("http://127.0.0.1:48640").unwrap();
        assert!(!hub.is_secure());
        assert_eq!(hub.authority, "127.0.0.1:48640");
        let hub = HubAddress::parse("http://[::1]:48640").unwrap();
        assert_eq!(hub.host, "::1");
        assert_eq!(hub.authority, "[::1]:48640");
        assert!(HubAddress::parse("http://localhost").is_ok());
    }

    #[test]
    fn refuses_other_addresses() {
        for (text, error) in [
            ("fleet.example.com", AddressError::Scheme),
            ("ftp://fleet.example.com", AddressError::Scheme),
            ("http://fleet.example.com", AddressError::Insecure),
            ("http://192.0.2.4:48640", AddressError::Insecure),
            ("https://fleet.example.com/hub", AddressError::Path),
            ("https://user@fleet.example.com", AddressError::Path),
            ("https://fleet.example.com:0", AddressError::Port),
            ("https://fleet.example.com:99999", AddressError::Port),
            ("https://-bad.example.com", AddressError::Host),
            ("https://", AddressError::Host),
        ] {
            assert_eq!(HubAddress::parse(text), Err(error), "{text}");
        }
    }
}

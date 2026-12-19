//! Reaching the hub: its address, and opening an authenticated WebSocket to it over TCP, with TLS
//! unless the hub is on this machine.

use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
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

use crate::protocol::websocket_config;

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
}

/// Opens connections to one hub, reusing one TLS configuration.
#[derive(Clone)]
pub struct Dialer {
    address: HubAddress,
    tls: Option<TlsConnector>,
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
pub const MAX_IDLE_PROBES: usize = 4;

enum Refresh {
    Disabled,
    Append,
    AppendAndProbe,
}

pub const QUEUE_REFRESH_HEADER: &str = "tether-queue-refresh";
pub const QUEUE_REMAINING_HEADER: &str = "tether-queue-remaining-ms";
pub const AUTOMATIC_QUEUE_HEADER: &str = "tether-automatic-queue";

impl Dialer {
    pub fn new(address: HubAddress) -> Result<Self, DialError> {
        let tls = if address.secure {
            Some(crate::tls::connector().map_err(|error| {
                DialError::Failed(format!("Could not set up TLS for the hub: {error}"))
            })?)
        } else {
            None
        };
        Ok(Self { address, tls })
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
        self.connect(path, token, config, None, Refresh::Disabled)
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
        )
        .await
    }

    async fn transport(&self) -> Result<HubStream, DialError> {
        let failed = |error: io::Error| {
            DialError::Failed(format!(
                "Could not reach the hub at {}: {error}.",
                self.address.origin()
            ))
        };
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

    async fn connect(
        &self,
        path: &str,
        token: &str,
        config: tokio_tungstenite::tungstenite::protocol::WebSocketConfig,
        deadline: Option<Instant>,
        refresh: Refresh,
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
        }
        .body(())
        .map_err(|error| DialError::Failed(error.to_string()))?;
        match tokio_tungstenite::client_async_with_config(request, stream, Some(config)).await {
            Ok((socket, _)) => Ok(socket),
            Err(WsError::Http(response)) => {
                let status = response.status();
                let sentence = response
                    .body()
                    .as_deref()
                    .and_then(|body| serde_json::from_slice::<serde_json::Value>(body).ok())
                    .and_then(|value| value.get("error")?.as_str().map(str::to_owned));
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

//! The HTTP transport used by the synchronous CLI. The session ID carries the MCP connection
//! across HTTP requests, including when a proxy uses a different upstream connection each time.

use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::TryStreamExt;
use http::header::{ACCEPT, AUTHORIZATION, CONNECTION, CONTENT_TYPE, HOST, RETRY_AFTER};
use http::{HeaderValue, Method, Request, StatusCode};
use http_body_util::{BodyExt, Full, Limited, StreamBody, combinators::UnsyncBoxBody};
use hyper::body::{Frame, Incoming};
use hyper::client::conn::http1::{SendRequest, handshake};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::net::TcpStream;
use tokio::runtime::{Builder, Runtime};
use tokio::task::JoinSet;
use tokio_rustls::TlsConnector;
use tokio_util::io::ReaderStream;
use tokio_util::sync::CancellationToken;

use tether_hub_link::agent_label::{self, AgentLabel};
use tether_hub_link::client::{CLIENT_HEADER, THIS_CLIENT};
use tether_hub_link::forward_proxy;
use tether_hub_link::refusal::{Code, Refusal};
use tether_hub_link::service_headers::{self, HeaderFile, ServiceHeaders};
use tether_hub_link::tls;

use crate::problem::Problem;
use crate::remote_connect::{RemoteUrl, authorization};

#[derive(Debug)]
pub enum RpcError {
    /// The server answered with a JSON-RPC error.
    Server {
        code: i64,
        message: String,
    },
    TimedOut,
    /// The server hung up.
    Closed,
    Io(String),
    /// The server could not be reached, or its certificate was not accepted: one sentence that
    /// says why and what to do.
    Unreachable(String),
    Protocol(String),
}

pub const SESSION_HEADER: &str = "mcp-session-id";
pub const MAX_RESPONSE: usize = 32 * 1024 * 1024;
const EVENT_STREAM: &str = "text/event-stream";
const PROTOCOL_HEADER: &str = "mcp-protocol-version";
/// The largest JSON request the hub takes, except for one flow's result.
const REQUEST_LIMIT: usize = 1024 * 1024;
pub(crate) const SCREENSHOT_LIMIT: usize = 5 * 1024 * 1024;
/// How long a screenshot, a video chunk or another small upload to the hub may take.
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest refusal whose reason is shown.
const MAX_REFUSAL: usize = 4096;
/// The most of a refusal that is read, and how long its body may take. A decision about a new
/// claim can list what the token holds.
const MAX_DECISION: usize = 16 * 1024;
/// How long a new booking waits for the hub's answer, with its admission program's time.
pub(crate) const BOOKING_TIMEOUT: Duration =
    UPLOAD_TIMEOUT.saturating_add(tether_hub_link::metadata::LONGEST_DECISION);
/// How long a renewal waits.
pub(crate) const RENEWAL_TIMEOUT: Duration = UPLOAD_TIMEOUT;
/// The longest answer to an administrator, such as a page of events, and how long it may take: a
/// hub that asks a worker's supervisor for something waits half a minute itself.
const ADMINISTRATION_LIMIT: usize = 8 * 1024 * 1024;
const ADMINISTRATION_TIMEOUT: Duration = Duration::from_secs(45);
/// How long the hub may say nothing on a stream of events: three of its heartbeats.
const SILENCE: Duration = Duration::from_secs(45);
const REFUSAL_TIMEOUT: Duration = Duration::from_secs(2);
/// How many more times a request is sent when the hub had no turn for it. The hub says so with
/// 503, `Retry-After` and its own mark only before it has done anything with the request, so
/// sending it again cannot store anything twice. A 503 without the mark comes from something in
/// between, which may have passed the request on, and is not sent again.
const BUSY_RETRIES: u32 = 5;
/// The longest wait between those tries, whatever the hub asks for.
const LONGEST_RETRY: Duration = Duration::from_secs(10);
/// How long after an answer the next MCP request may use the same connection. Well under the 10
/// seconds after which Tether's own server closes an idle one, so that the two rarely cross.
const KEEP_FOR: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoUploadError {
    StorageFull,
    Transfer,
}

/// Stop sending media and suite evidence. The run can still report its outcome and close a clip.
#[derive(Clone, Default)]
pub(crate) struct UploadGuard {
    pub run: CancellationToken,
    pub withheld: CancellationToken,
    /// Only a lost hold cancels its own uploads. Confirmed release lets them finish.
    pub lost_hold: CancellationToken,
}

impl UploadGuard {
    pub fn stopped(&self) -> bool {
        self.run.is_cancelled() || self.withheld.is_cancelled() || self.lost_hold.is_cancelled()
    }
}

#[derive(Clone, Copy)]
struct HubRequest<'a> {
    path: &'a str,
    mime: &'a str,
    accept: &'static str,
    limit: usize,
    upload_length: Option<u64>,
    video_chunk: Option<u64>,
    upload_guard: Option<&'a UploadGuard>,
}

/// What the hub answered to [`HttpClient::administer`].
pub struct HubAnswer {
    pub status: u16,
    /// Why the hub refused, when the status is not a success.
    pub refusal: Refusal,
    /// The answer's JSON, or null for a refusal that had none.
    pub answer: serde_json::Value,
}

/// How a stream of events ended ([`HttpClient::listen`]).
pub enum Listened {
    /// The hub gave no stream, and this instead.
    Refused(HubAnswer),
    /// The stream was there, and it or the connection ended.
    Lost,
    /// Whoever was told the events wants no more.
    Enough,
}

type Payload = UnsyncBoxBody<Bytes, std::io::Error>;

fn full(body: Bytes) -> Payload {
    Full::new(body)
        .map_err(|never| match never {})
        .boxed_unsync()
}

struct Reply {
    hub_marker: bool,
    status: StatusCode,
    session: Option<HeaderValue>,
    /// When the hub asks for the request again later, having done nothing with it: the
    /// `Retry-After`, in whole seconds, of an answer that carries the hub's mark for that.
    retry_after: Option<Duration>,
    /// What to say when the answer came from an access proxy asking for a sign-in rather than
    /// from the hub.
    sign_in: Option<String>,
    /// Why the hub refused, when the status is not a success.
    refusal: Refusal,
    body: Bytes,
}

/// Check only the explicitly selected origin. No profile, bearer, session,
/// redirect handling or server-provided text enters the diagnostic. The service headers go with
/// it, as with every request to the hub, so that it passes an access proxy that wants them.
pub fn probe_hub_health(
    address: &tether_hub_link::HubAddress,
    headers: &ServiceHeaders,
) -> Result<(), String> {
    let url = RemoteUrl::origin(&address.origin(), "--hub").map_err(|_| "Invalid hub origin.")?;
    let runtime = Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Cannot start the health check.")?;
    let probe = async {
        let request = headers
            .apply_to(Request::get("/healthz"))
            .header(HOST, url.authority())
            .header(CONNECTION, "close")
            .body(full(Bytes::new()))
            .map_err(|_| "Invalid hub origin.")?;
        let proxy = forward_proxy::for_host(url.host(), url.port(), url.tls())
            .map_err(|error| format!("Cannot reach the hub: {error}."))?;
        let stream = match proxy {
            Some(proxy) => proxy
                .connect(url.host(), url.port())
                .await
                .map_err(|error| format!("Cannot reach the hub: {error}."))?,
            None => direct(url.host(), url.port())
                .await
                .map_err(|_| "Cannot reach the hub. Check DNS, port and network access.")?,
        };
        let reply = if address.is_secure() {
            let name =
                ServerName::try_from(url.host().to_owned()).map_err(|_| "Invalid TLS name.")?;
            let connector = tls::connector()?;
            let stream = connector
                .connect(name, stream)
                .await
                .map_err(|error| tls::describe_handshake_failure(&error, url.host()))?;
            exchange(stream, request, 4096, url.tls(), url.authority(), None).await
        } else {
            if !stream.peer_addr().is_ok_and(|peer| peer.ip().is_loopback()) {
                return Err("Plain HTTP requires a loopback peer.".into());
            }
            exchange(stream, request, 4096, url.tls(), url.authority(), None).await
        }
        .map_err(|_| "Invalid or oversized /healthz response.")?;
        if reply.sign_in.is_some() {
            return Err(format!(
                "An access proxy in front of the hub asks for a sign-in at /healthz. Let /healthz through the proxy, or give the proxy's service headers in a file named by {} (see docs/fleet-proxy.md).",
                service_headers::FLEET_VARIABLE
            ));
        }
        if reply.status.is_redirection() {
            return Err(
                "The hub redirected /healthz. Use the final origin and check proxy routing.".into(),
            );
        }
        if reply.status != StatusCode::OK || !reply.hub_marker || reply.body.as_ref() != b"ok\n" {
            return Err(
                "Expected Fleet's /healthz response. Check the hub and proxy routing.".into(),
            );
        }
        Ok::<_, String>(())
    };
    let result =
        runtime.block_on(async { tokio::time::timeout(Duration::from_secs(8), probe).await });
    // A platform DNS lookup may still be running on a blocking thread.
    runtime.shutdown_background();
    result.map_err(|_| "The hub health check timed out.")?
}

/// What proves who asks, with the token itself where it may come from a file.
struct Authorization {
    token: Option<String>,
    /// None for a client that has no token yet and asks for one.
    header: Option<HeaderValue>,
}

pub struct HttpClient {
    runtime: Runtime,
    url: RemoteUrl,
    authorization: Mutex<Authorization>,
    tls: Option<TlsConnector>,
    session: Option<HeaderValue>,
    protocol: Option<HeaderValue>,
    /// The connection of the last MCP request, for the next one. Requests to a hub never use it.
    kept: Option<Kept>,
    /// [`KEEP_FOR`], except in tests.
    keep_for: Duration,
    /// Headers for an access proxy in front of the hub ([`ServiceHeaders::fleet`]); empty for
    /// anything but a hub.
    headers: Arc<HeaderFile>,
    /// Ask the hub's device-control API for real devices instead of virtual ones.
    real_devices: bool,
    /// Who asks, sent with every booking once it is known ([`crate::caller`]).
    agent: AgentLabel,
}

/// The address of a hub, which is spoken to without TLS on this computer only.
fn hub_url(raw: &str, option: &str) -> Result<RemoteUrl, String> {
    let url = RemoteUrl::origin(raw, option)?;
    if !url.tls()
        && url.host() != "localhost"
        && !url
            .host()
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
    {
        return Err(format!("{option} requires HTTPS except on loopback"));
    }
    Ok(url)
}

impl HttpClient {
    pub fn hub(raw: &str, option: &str, token: Option<&str>) -> Result<Self, String> {
        let url = hub_url(raw, option)?;
        let auth = token
            .filter(|value| value.len() <= 4096)
            .and_then(|value| authorization(value).ok())
            .ok_or_else(|| format!("{option} requires a valid TETHER_HUB_API_TOKEN"))?;
        let client = Self::of_hub(url, Some(auth))?;
        client.authorization().token = token.map(str::to_owned);
        Ok(client)
    }

    /// A client without a token, for a command line that is about to be signed in.
    pub fn hub_without_token(raw: &str, option: &str) -> Result<Self, String> {
        Self::of_hub(hub_url(raw, option)?, None)
    }

    fn of_hub(url: RemoteUrl, authorization: Option<HeaderValue>) -> Result<Self, String> {
        let headers = service_headers::fleet()?;
        let mut client = Self::with(url, authorization).map_err(|error| match error {
            RpcError::Unreachable(sentence) => sentence,
            _ => String::from("could not initialize hub transport"),
        })?;
        client.headers = headers;
        Ok(client)
    }

    pub fn new(url: RemoteUrl, authorization: HeaderValue) -> Result<Self, RpcError> {
        Self::with(url, Some(authorization))
    }

    fn with(url: RemoteUrl, authorization: Option<HeaderValue>) -> Result<Self, RpcError> {
        let tls = url.tls().then(tls_connector).transpose()?;
        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(io)?;
        Ok(Self {
            runtime,
            url,
            authorization: Mutex::new(Authorization {
                token: None,
                header: authorization,
            }),
            tls,
            session: None,
            protocol: None,
            kept: None,
            keep_for: KEEP_FOR,
            headers: HeaderFile::none(),
            real_devices: false,
            agent: AgentLabel::default(),
        })
    }

    fn authorization(&self) -> std::sync::MutexGuard<'_, Authorization> {
        self.authorization
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads the token file again after the hub refused the token that came from it. True when
    /// the file holds another token now, which the next request sends.
    fn renew_token(&self) -> bool {
        let mut authorization = self.authorization();
        let Some(token) = authorization
            .token
            .as_deref()
            .and_then(crate::token::replacement)
        else {
            return false;
        };
        let Ok(header) = crate::remote_connect::authorization(&token) else {
            return false;
        };
        *authorization = Authorization {
            token: Some(token),
            header: Some(header),
        };
        true
    }

    /// Device listings and explanations from the hub list only the enrolled lab phones the
    /// token's device pool names (`tether mcp fleet --physical`).
    pub fn with_real_devices(mut self) -> Self {
        self.real_devices = true;
        self
    }

    /// Says who asks with every booking made once `label` is set.
    pub fn with_agent_label(mut self, label: AgentLabel) -> Self {
        self.agent = label;
        self
    }

    /// Whether this client asks for lab phones and nothing else.
    pub(crate) fn asks_for_real_devices(&self) -> bool {
        self.real_devices
    }

    pub fn post(&mut self, body: Vec<u8>, timeout: Duration) -> Result<Bytes, RpcError> {
        let reply = self.send_mcp(Method::POST, Bytes::from(body), timeout)?;
        if !reply.status.is_success() {
            let detail = match reply.status {
                StatusCode::UNAUTHORIZED => " (check --auth-token or TETHER_AUTH_TOKEN)",
                StatusCode::TOO_MANY_REQUESTS => {
                    " (too many failed authorizations; try again in a minute)"
                }
                _ => "",
            };
            return Err(RpcError::Io(format!(
                "remote MCP returned HTTP {}{detail}",
                reply.status
            )));
        }
        if let Some(session) = reply.session {
            self.session = Some(session);
        }
        Ok(reply.body)
    }

    pub(crate) fn post_hub(
        &self,
        path: &str,
        body: Vec<u8>,
        expected: StatusCode,
    ) -> Result<Bytes, Problem> {
        self.post_hub_until(path, body, expected, None)
    }

    pub(crate) fn post_hub_until(
        &self,
        path: &str,
        body: Vec<u8>,
        expected: StatusCode,
        upload_guard: Option<&UploadGuard>,
    ) -> Result<Bytes, Problem> {
        if body.len() > REQUEST_LIMIT {
            return Err("request exceeds 1 MiB".into());
        }
        self.request_hub(
            Method::POST,
            Bytes::from(body),
            expected,
            HubRequest {
                path,
                mime: "application/json",
                accept: "application/json",
                limit: 16 * 1024,
                upload_length: None,
                video_chunk: None,
                upload_guard,
            },
        )
    }

    /// As [`Self::post_hub`] for a booking request: when the hub refuses it with a code, or with
    /// HTTP 400, 409 or 422, its one-sentence reason is part of the error, because it names the
    /// limit that applies (the longest booking the hub allows, say). So is the hub's decision
    /// about a new claim, as its operator wrote it. Nothing else the hub sent is repeated.
    pub(crate) fn post_booking(
        &self,
        path: &str,
        body: Vec<u8>,
        expected: StatusCode,
        limit: Duration,
    ) -> Result<Bytes, Problem> {
        let request = HubRequest {
            path,
            mime: "application/json",
            accept: "application/json",
            limit: 16 * 1024,
            upload_length: None,
            video_chunk: None,
            upload_guard: None,
        };
        let reply = self
            .runtime
            .block_on(self.ask(Method::POST, Bytes::from(body), limit, request))
            .map_err(|error| describe(error, limit))?;
        let status = reply.status.as_u16();
        // Which token to use, and a needed update, are said better here than by the hub.
        if reply.status != expected
            && reply.sign_in.is_none()
            && (matches!(status, 400 | 409 | 422)
                || reply.refusal.named && !matches!(status, 401 | 426))
            && let Some(sentence) =
                decision(&reply.refusal, &reply.body).or_else(|| refusal_sentence(&reply.body))
        {
            return Err(Problem::answered(
                status,
                reply.refusal,
                format!("the hub refused the request (HTTP {status}): {sentence}"),
            ));
        }
        expect(reply, expected)
    }

    pub(crate) fn post_hub_bytes(
        &self,
        path: &str,
        body: Vec<u8>,
        mime: &'static str,
        expected: StatusCode,
        upload_guard: Option<&UploadGuard>,
    ) -> Result<Bytes, Problem> {
        self.post_hub_bytes_while(path, body, mime, expected, upload_guard, || true)
    }

    /// A device-backed upload also needs the control stream checked before
    /// each POST. The caller polls it on a separate runtime.
    pub(crate) fn post_hub_bytes_while(
        &self,
        path: &str,
        body: Vec<u8>,
        mime: &'static str,
        expected: StatusCode,
        upload_guard: Option<&UploadGuard>,
        still_held: impl FnMut() -> bool,
    ) -> Result<Bytes, Problem> {
        if body.len() > SCREENSHOT_LIMIT {
            return Err("request exceeds 5 MiB".into());
        }
        let reply = self
            .send_upload(
                Bytes::from(body),
                HubRequest {
                    path,
                    mime,
                    accept: "application/json",
                    limit: 16 * 1024,
                    upload_length: None,
                    video_chunk: None,
                    upload_guard,
                },
                still_held,
            )
            .map_err(|error| describe(error, UPLOAD_TIMEOUT))?;
        expect(reply, expected)
    }

    pub(crate) fn post_video_chunk(
        &self,
        path: &str,
        sequence: u64,
        bytes: Vec<u8>,
        guard: &UploadGuard,
    ) -> Result<Bytes, VideoUploadError> {
        if bytes.is_empty() || bytes.len() as u64 > tether_hub_link::agent::VIDEO_CHUNK {
            return Err(VideoUploadError::Transfer);
        }
        let response = self
            .send_upload(
                bytes.into(),
                HubRequest {
                    path,
                    mime: "application/octet-stream",
                    accept: "application/json",
                    limit: 16 * 1024,
                    upload_length: None,
                    video_chunk: Some(sequence),
                    upload_guard: Some(guard),
                },
                || true,
            )
            .map_err(|_| VideoUploadError::Transfer)?;
        match response.status {
            StatusCode::OK => Ok(response.body),
            StatusCode::INSUFFICIENT_STORAGE => Err(VideoUploadError::StorageFull),
            _ => Err(VideoUploadError::Transfer),
        }
    }

    pub fn hub_origin(&self) -> String {
        self.url.url()
    }

    pub fn get_hub(
        &self,
        path: &str,
        accept: &'static str,
        limit: usize,
    ) -> Result<Bytes, Problem> {
        self.runtime
            .block_on(self.get_hub_async(path, accept, limit))
    }

    /// Sends one administrator's request. Every answer the hub gave comes back with its status,
    /// refusals included, because a refusal can say what matched. A change is sent once: when no
    /// answer comes, nobody here knows whether it was done.
    pub fn administer(
        &self,
        verb: tether_hub_link::administration::Verb,
        path: &str,
        body: Option<String>,
    ) -> Result<HubAnswer, Problem> {
        use tether_hub_link::administration::Verb;
        let method = match verb {
            Verb::Get => Method::GET,
            Verb::Post => Method::POST,
            Verb::Put => Method::PUT,
        };
        let request = HubRequest {
            path,
            mime: "application/json",
            accept: "application/json",
            limit: ADMINISTRATION_LIMIT,
            upload_length: None,
            video_chunk: None,
            upload_guard: None,
        };
        let body = Bytes::from(body.unwrap_or_default());
        let reply = self
            .runtime
            .block_on(self.ask(method, body, ADMINISTRATION_TIMEOUT, request))
            .map_err(|error| describe(error, ADMINISTRATION_TIMEOUT))?;
        administered(reply)
    }

    /// Follows the hub's stream of events at `path`, after the event `last` if there is one.
    /// `heard` is told each event's data and says whether to go on. `last` is always the ID to
    /// go on from when the stream is lost. An error means that there was no stream at all.
    pub fn listen(
        &self,
        path: &str,
        last: &mut Option<String>,
        heard: &mut dyn FnMut(&str) -> bool,
    ) -> Result<Listened, Problem> {
        self.runtime.block_on(async {
            let mut opened = self.open_stream(path, last.as_deref()).await;
            if let Ok(Err(reply)) = &opened
                && matches!(reply.status.as_u16(), 401 | 403)
                && reply.sign_in.is_none()
                && self.renew_token()
            {
                opened = self.open_stream(path, last.as_deref()).await;
            }
            let mut open = match opened.map_err(|error| describe(error, ADMINISTRATION_TIMEOUT))? {
                Ok(open) => open,
                Err(reply) => return administered(reply).map(Listened::Refused),
            };
            let mut reader = crate::events::Reader::default();
            loop {
                let frame = tokio::time::timeout(SILENCE, open.response.body_mut().frame()).await;
                let Ok(Some(Ok(frame))) = frame else {
                    return Ok(Listened::Lost);
                };
                let Some(bytes) = frame.data_ref() else {
                    continue;
                };
                let Ok(events) = reader.take(bytes) else {
                    return Ok(Listened::Lost);
                };
                for (data, id) in events {
                    if !heard(&data) {
                        return Ok(Listened::Enough);
                    }
                    if id.is_some() {
                        *last = id;
                    }
                }
                if let Some(id) = reader.id() {
                    *last = Some(id.to_owned());
                }
            }
        })
    }

    /// Asks for a stream of events. The inner error is any other answer the hub gave.
    async fn open_stream(
        &self,
        path: &str,
        last: Option<&str>,
    ) -> Result<Result<Open, Reply>, RpcError> {
        let hub = HubRequest {
            path,
            mime: "application/json",
            accept: EVENT_STREAM,
            limit: ADMINISTRATION_LIMIT,
            upload_length: None,
            video_chunk: None,
            upload_guard: None,
        };
        let opening = async {
            let mut request = self.prepared(Method::GET, full(Bytes::new()), Some(&hub))?;
            if let Some(last) = last {
                let last = HeaderValue::from_str(last).map_err(io)?;
                request.headers_mut().insert("last-event-id", last);
            }
            let stream = self.connected(true).await?;
            let open = begin(stream, request, None).await?;
            let headers = open.response.headers();
            let streams = open.response.status() == StatusCode::OK
                && (headers.get(CONTENT_TYPE))
                    .is_some_and(|mime| mime.as_bytes().starts_with(EVENT_STREAM.as_bytes()));
            if streams {
                return Ok(Ok(open));
            }
            finish(open, hub.limit, self.url.tls(), self.url.authority(), path)
                .await
                .map(Err)
        };
        let mut opened = tokio::time::timeout(ADMINISTRATION_TIMEOUT, opening)
            .await
            .unwrap_or(Err(RpcError::TimedOut))?;
        if let Err(reply) = &mut opened {
            self.name_headers(reply);
        }
        Ok(opened)
    }

    /// Asks the hub once for its device list, to learn whether the token may control devices. The
    /// sentence the hub's answer deserves when it refuses the token (HTTP 401 or 403) or this
    /// version (426), and nothing for any other outcome: an unreachable or busy hub is not a verdict on the token.
    pub fn device_token_refusal(&self) -> Option<String> {
        let request = HubRequest {
            path: "/api/v1/devices",
            mime: "application/json",
            accept: "application/json",
            limit: 2 * 1024 * 1024,
            upload_length: None,
            video_chunk: None,
            upload_guard: None,
        };
        let problem = self
            .request_hub(Method::GET, Bytes::new(), StatusCode::OK, request)
            .err()?;
        // An access proxy asking for a sign-in is a verdict on the setup, not the hub.
        let sign_in = service_headers::sign_in_sentence(service_headers::FLEET_VARIABLE);
        (matches!(problem.status, Some(401 | 403 | 426)) || problem.message().starts_with(&sign_in))
            .then(|| problem.message().to_owned())
    }

    pub(crate) async fn get_hub_async(
        &self,
        path: &str,
        accept: &'static str,
        limit: usize,
    ) -> Result<Bytes, Problem> {
        self.request_hub_async(
            Method::GET,
            Bytes::new(),
            StatusCode::OK,
            HubRequest {
                path,
                mime: "application/json",
                accept,
                limit,
                upload_length: None,
                video_chunk: None,
                upload_guard: None,
            },
        )
        .await
    }

    pub(crate) fn upload_build(
        &self,
        file: std::fs::File,
        size: u64,
        prefix: String,
        boundary: &str,
        stop: &tokio_util::sync::CancellationToken,
    ) -> Result<Bytes, Problem> {
        let suffix = format!("\r\n--{boundary}--\r\n");
        let length = size + (prefix.len() + suffix.len()) as u64;
        let reader = std::io::Cursor::new(prefix.into_bytes())
            .chain(tokio::fs::File::from_std(file).take(size))
            .chain(std::io::Cursor::new(suffix.into_bytes()));
        let stream = ReaderStream::with_capacity(reader, 64 * 1024).map_ok(Frame::data);
        let timeout = Duration::from_secs(600);
        // The body streams once. A cancellation can race a committed upload,
        // so the builder must still read the original request's receipt.
        let mime = format!("multipart/form-data; boundary={boundary}");
        let send = self.send_async(
            Method::POST,
            StreamBody::new(stream).boxed_unsync(),
            timeout,
            Some(HubRequest {
                path: "/api/v1/builds",
                mime: &mime,
                accept: "application/json",
                limit: 1024 * 1024,
                upload_length: Some(length),
                video_chunk: None,
                upload_guard: None,
            }),
        );
        let mut reply = self.runtime.block_on(async {
            tokio::select! {
                biased;
                _ = stop.cancelled() => Err(Problem::new(Code::Cancelled, "Build upload interrupted. Check the original request.")),
                reply = send => reply.map_err(|error| describe(error,timeout)),
            }
        })?;
        // Only the hub's untouched marker plus Retry-After permits a new
        // stream. Never infer that from 503 or the JSON refusal alone.
        if reply.refusal.code() == Some(Code::HubBusy) {
            reply.refusal.retry_after = reply.retry_after.map(|delay| delay.as_secs());
        }
        expect(reply, StatusCode::CREATED)
    }

    fn request_hub(
        &self,
        method: Method,
        body: Bytes,
        expected: StatusCode,
        request: HubRequest<'_>,
    ) -> Result<Bytes, Problem> {
        self.runtime
            .block_on(self.request_hub_async(method, body, expected, request))
    }

    async fn request_hub_async(
        &self,
        method: Method,
        body: Bytes,
        expected: StatusCode,
        request: HubRequest<'_>,
    ) -> Result<Bytes, Problem> {
        let reply = self
            .ask(method, body, UPLOAD_TIMEOUT, request)
            .await
            .map_err(|error| describe(error, UPLOAD_TIMEOUT))?;
        expect(reply, expected)
    }

    /// Sends one request to the hub. A refused token that came from a file is read again and,
    /// when the file holds another, the request is sent once more: the hub did nothing with it.
    async fn ask(
        &self,
        method: Method,
        body: Bytes,
        timeout: Duration,
        request: HubRequest<'_>,
    ) -> Result<Reply, RpcError> {
        let reply = self
            .send_async(method.clone(), full(body.clone()), timeout, Some(request))
            .await?;
        if self.retry_with_new_token(&reply, request) {
            return self
                .send_async(method, full(body), timeout, Some(request))
                .await;
        }
        Ok(reply)
    }

    fn retry_with_new_token(&self, reply: &Reply, request: HubRequest<'_>) -> bool {
        matches!(reply.status.as_u16(), 401 | 403)
            && reply.sign_in.is_none()
            && !request.upload_guard.is_some_and(UploadGuard::stopped)
            && self.renew_token()
    }

    /// POSTs `body`, and sends it again, after the wait the hub asks for, while the hub answers
    /// that it had no turn for it.
    fn send_upload(
        &self,
        body: Bytes,
        request: HubRequest<'_>,
        mut still_held: impl FnMut() -> bool,
    ) -> Result<Reply, RpcError> {
        let mut post = || {
            // Poll outside the HTTP runtime, including after a busy response
            // or a refused token. An upload in flight can still finish.
            if request.upload_guard.is_some_and(UploadGuard::stopped) {
                return Err(RpcError::Closed);
            }
            if !still_held() {
                if let Some(guard) = request.upload_guard {
                    guard.lost_hold.cancel();
                }
                return Err(RpcError::Closed);
            }
            self.send(
                Method::POST,
                full(body.clone()),
                UPLOAD_TIMEOUT,
                Some(request),
            )
        };
        let mut retries = 0;
        loop {
            let mut reply = post()?;
            if self.retry_with_new_token(&reply, request) {
                reply = post()?;
            }
            match reply.retry_after {
                Some(wait)
                    if reply.status == StatusCode::SERVICE_UNAVAILABLE
                        && retries < BUSY_RETRIES =>
                {
                    retries += 1;
                    let wait = wait.min(LONGEST_RETRY);
                    self.runtime.block_on(async {
                        let sleep = tokio::time::sleep(wait);
                        if let Some(guard) = request.upload_guard {
                            tokio::select! {
                                _ = sleep => {}
                                _ = guard.run.cancelled() => {}
                                _ = guard.withheld.cancelled() => {}
                                _ = guard.lost_hold.cancelled() => {}
                            }
                        } else {
                            sleep.await;
                        }
                    });
                }
                _ => return Ok(reply),
            }
        }
    }

    pub fn set_protocol(&mut self, version: &str) {
        self.protocol = HeaderValue::from_str(version).ok();
    }

    fn send(
        &self,
        method: Method,
        body: Payload,
        timeout: Duration,
        hub: Option<HubRequest<'_>>,
    ) -> Result<Reply, RpcError> {
        self.runtime
            .block_on(self.send_async(method, body, timeout, hub))
    }

    async fn send_async(
        &self,
        method: Method,
        body: Payload,
        timeout: Duration,
        hub: Option<HubRequest<'_>>,
    ) -> Result<Reply, RpcError> {
        let request = async {
            // Each retry opens another connection. Check again after connecting, before
            // dispatch, and let a request already sent receive its acknowledgement.
            let guard = hub.and_then(|request| request.upload_guard);
            if guard.is_some_and(UploadGuard::stopped) {
                return Err(RpcError::Closed);
            }
            let limit = hub.as_ref().map_or(MAX_RESPONSE, |hub| hub.limit);
            let request = self.prepared(method, body, hub.as_ref())?;
            let stream = self.connected(hub.is_some()).await?;
            exchange(
                stream,
                request,
                limit,
                self.url.tls(),
                self.url.authority(),
                guard,
            )
            .await
        };
        let mut reply = tokio::time::timeout(timeout, request)
            .await
            .unwrap_or(Err(RpcError::TimedOut))?;
        self.name_headers(&mut reply);
        Ok(reply)
    }

    /// Sends one request to a remote MCP server, on the connection of the one before it if that
    /// is still good.
    fn send_mcp(
        &mut self,
        method: Method,
        body: Bytes,
        timeout: Duration,
    ) -> Result<Reply, RpcError> {
        let kept = self
            .kept
            .take()
            .filter(|kept| kept.last_used.elapsed() < self.keep_for);
        let (reply, kept) =
            self.runtime
                .block_on(self.send_mcp_async(method, full(body), timeout, kept))?;
        self.kept = kept;
        Ok(reply)
    }

    /// The answer, with the connection when another request may follow on it. After anything but
    /// a success the connection is closed before this returns: that is what cancels the call.
    async fn send_mcp_async(
        &self,
        method: Method,
        body: Payload,
        timeout: Duration,
        kept: Option<Kept>,
    ) -> Result<(Reply, Option<Kept>), RpcError> {
        let (sender, mut driver) = match kept {
            Some(kept) => (Some(kept.sender), kept.driver),
            None => (None, JoinSet::new()),
        };
        let exchange = async {
            let request = self.prepared(method, body, None)?;
            let (sender, response) = match send_on_kept(sender, request).await? {
                Ok(answered) => answered,
                Err(request) => {
                    let stream = self.connected(false).await?;
                    let (mut sender, connection) =
                        handshake(TokioIo::new(stream)).await.map_err(io)?;
                    driver = JoinSet::new();
                    driver.spawn(connection);
                    let response = sender.send_request(request).await.map_err(io)?;
                    (sender, response)
                }
            };
            let closes = says_close(&response);
            let (secure, authority) = (self.url.tls(), self.url.authority());
            let asked = self.url.mcp_path();
            let reply = read_reply(response, MAX_RESPONSE, secure, authority, asked).await?;
            let keeps = reply.status.is_success() && !closes;
            Ok::<_, RpcError>((reply, keeps.then_some(sender)))
        };
        let outcome = tokio::time::timeout(timeout, exchange)
            .await
            .unwrap_or(Err(RpcError::TimedOut));
        if !matches!(outcome, Ok((_, Some(_)))) {
            driver.shutdown().await;
        }
        outcome.map(|(reply, sender)| {
            let kept = sender.map(|sender| Kept {
                sender,
                driver,
                last_used: Instant::now(),
            });
            (reply, kept)
        })
    }

    /// Where an access proxy asked for a sign-in, says which file has the headers for it.
    fn name_headers(&self, reply: &mut Reply) {
        if reply.sign_in.is_some() {
            reply.sign_in = Some(
                self.headers
                    .sign_in_sentence(service_headers::FLEET_VARIABLE),
            );
        }
    }

    /// A request with everything that goes with it, to the hub or else to a remote MCP server.
    fn prepared(
        &self,
        method: Method,
        body: Payload,
        hub: Option<&HubRequest<'_>>,
    ) -> Result<Request<Payload>, RpcError> {
        let authorization = self.authorization().header.clone();
        let mut request = Request::builder()
            .method(method)
            .uri(hub.map_or_else(|| self.url.mcp_path(), |request| request.path))
            .header(HOST, self.url.authority())
            .header(
                CONTENT_TYPE,
                hub.map_or("application/json", |request| request.mime),
            );
        if let Some(authorization) = authorization {
            request = request.header(AUTHORIZATION, authorization);
        }
        if let Some(hub) = hub {
            request = request
                .header(CONNECTION, "close")
                .header(ACCEPT, hub.accept)
                .header(CLIENT_HEADER, THIS_CLIENT);
            if self.real_devices && hub.path.starts_with("/api/v1/devices") {
                request = request.header(tether_hub_link::lab::REAL_DEVICES_HEADER, "1");
            }
            if let Some(label) = self.agent.get()
                && hub.path.starts_with("/api/v1/bookings/")
            {
                request = request.header(agent_label::HEADER, agent_label::header(label));
            }
            if let Some(sequence) = hub.video_chunk {
                request = request.header("x-start-ms", "0");
                if sequence == 0 {
                    request = request.header("x-keyframe", "1");
                }
            }
            if let Some(length) = hub.upload_length {
                request = request.header(http::header::CONTENT_LENGTH, length);
            }
        } else {
            request = request.header(ACCEPT, "application/json, text/event-stream");
            if let Some(session) = &self.session {
                request = request.header(SESSION_HEADER, session);
            }
            if let Some(version) = &self.protocol {
                request = request.header(PROTOCOL_HEADER, version);
            }
        }
        // Read again when the file changed, so that a replaced service token is used.
        (self.headers.current())
            .apply_to(request)
            .body(body)
            .map_err(io)
    }

    /// A connection to the address of this client. A hub is spoken to without TLS on this
    /// computer only.
    async fn connected(&self, hub: bool) -> Result<Box<dyn Connection>, RpcError> {
        let (host, port) = (self.url.host(), self.url.port());
        let through = |error: std::io::Error| {
            RpcError::Unreachable(format!("Cannot reach {}: {error}.", self.url.authority()))
        };
        let proxy = forward_proxy::for_host(host, port, self.url.tls()).map_err(through)?;
        let stream = match proxy {
            Some(proxy) => proxy.connect(host, port).await.map_err(through)?,
            None => direct(host, port).await.map_err(|error| {
                RpcError::Unreachable(format!(
                    "Cannot reach {}: {error}. Check the address, the port and the network.",
                    self.url.authority()
                ))
            })?,
        };
        if let Some(tls) = &self.tls {
            let name = ServerName::try_from(self.url.host().to_owned()).map_err(io)?;
            let stream = tls.connect(name, stream).await.map_err(|error| {
                RpcError::Unreachable(tls::describe_handshake_failure(&error, self.url.host()))
            })?;
            return Ok(Box::new(stream));
        }
        if hub && !stream.peer_addr().map_err(io)?.ip().is_loopback() {
            return Err(io("plain HTTP requires a loopback connection"));
        }
        Ok(Box::new(stream))
    }
}

/// A connection to the server itself, without a proxy. Small writes go out at once: with TLS the
/// end of the handshake and the request are two of them, and Nagle's algorithm would hold the
/// second until the first is acknowledged.
async fn direct(host: &str, port: u16) -> std::io::Result<TcpStream> {
    let stream = TcpStream::connect((host, port)).await?;
    // It affects speed only, so a socket that refuses it is still used.
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

impl Drop for HttpClient {
    fn drop(&mut self) {
        if self.session.is_some() {
            let _ = self.send_mcp(Method::DELETE, Bytes::new(), Duration::from_secs(1));
        }
    }
}

/// A connection to a remote MCP server whose last answer was read to its end.
struct Kept {
    sender: SendRequest<Payload>,
    /// Runs the connection. Dropping it closes the connection.
    driver: JoinSet<hyper::Result<()>>,
    last_used: Instant,
}

/// An answer whose body has not been read, with what sends the next request after it.
type Answered = (SendRequest<Payload>, http::Response<Incoming>);

/// Sends `request` on a kept connection. Gives it back when there is no such connection or the
/// server closed it, and only if nothing of it was sent. Any other failure is an error, because
/// the server may have acted on the request: sent again, one tap could become two.
async fn send_on_kept(
    sender: Option<SendRequest<Payload>>,
    request: Request<Payload>,
) -> Result<Result<Answered, Request<Payload>>, RpcError> {
    let Some(mut sender) = sender else {
        return Ok(Err(request));
    };
    // The runtime stands still between requests, so nobody has noticed yet if the server closed
    // the connection meanwhile. The first turn hears of it, the second lets the connection end.
    for _ in 0..2 {
        tokio::task::yield_now().await;
    }
    if sender.ready().await.is_err() {
        return Ok(Err(request));
    }
    let sent = sender.try_send_request(request).await;
    match sent {
        Ok(response) => Ok(Ok((sender, response))),
        Err(mut error) => match error.take_message() {
            Some(unsent) => Ok(Err(unsent)),
            None => Err(io(error.into_error())),
        },
    }
}

/// Whether the server closes the connection after this answer.
fn says_close(response: &http::Response<Incoming>) -> bool {
    response
        .headers()
        .get_all(CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|option| option.trim().eq_ignore_ascii_case("close"))
}

async fn exchange(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    request: Request<Payload>,
    limit: usize,
    secure: bool,
    authority: &str,
    guard: Option<&UploadGuard>,
) -> Result<Reply, RpcError> {
    let asked = request.uri().path().to_owned();
    let open = begin(stream, request, guard).await?;
    finish(open, limit, secure, authority, &asked).await
}

/// A connection of either kind.
trait Connection: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Connection for T {}

/// An answer whose body has not been read. The connection lives as long as this.
struct Open {
    response: http::Response<hyper::body::Incoming>,
    _sender: hyper::client::conn::http1::SendRequest<Payload>,
    _connection: tokio::task::JoinSet<hyper::Result<()>>,
}

/// Sends `request` and waits for the head of its answer.
async fn begin(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    request: Request<Payload>,
    guard: Option<&UploadGuard>,
) -> Result<Open, RpcError> {
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(io)?;
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(connection);
    if guard.is_some_and(UploadGuard::stopped) {
        return Err(RpcError::Closed);
    }
    let response = sender.send_request(request).await.map_err(io)?;
    Ok(Open {
        response,
        _sender: sender,
        _connection: tasks,
    })
}

/// Reads the rest of an answer to a request for the path `asked`.
async fn finish(
    open: Open,
    limit: usize,
    secure: bool,
    authority: &str,
    asked: &str,
) -> Result<Reply, RpcError> {
    let Open {
        response,
        _sender,
        _connection,
    } = open;
    read_reply(response, limit, secure, authority, asked).await
}

/// Reads an answer to its end. The caller keeps the connection alive meanwhile.
async fn read_reply(
    response: http::Response<Incoming>,
    limit: usize,
    secure: bool,
    authority: &str,
    asked: &str,
) -> Result<Reply, RpcError> {
    let status = response.status();
    let sign_in =
        service_headers::asks_for_sign_in(status, response.headers(), secure, authority, asked)
            .then(|| service_headers::sign_in_sentence(service_headers::FLEET_VARIABLE));
    if !status.is_success() {
        let headers = response.headers();
        let untouched = headers
            .get(tether_hub_link::health::HUB_HEADER)
            .is_some_and(|value| value == tether_hub_link::health::HUB_BUSY);
        let retry_after = headers
            .get(RETRY_AFTER)
            .filter(|_| untouched)
            .and_then(|value| value.to_str().ok()?.parse().ok())
            .map(Duration::from_secs);
        // The reason of the refusal. The status is the answer: a body that is too long, broken or
        // slow leaves it without a reason.
        let body = Limited::new(response.into_body(), MAX_DECISION).collect();
        let body = match tokio::time::timeout(REFUSAL_TIMEOUT, body).await {
            Ok(Ok(body)) => body.to_bytes(),
            _ => Bytes::new(),
        };
        let mut refusal = Refusal::read(status.as_u16(), &body);
        if untouched && !refusal.named {
            refusal = Code::HubBusy.into();
            refusal.retry_after = retry_after.map(|wait| wait.as_secs());
        }
        return Ok(Reply {
            hub_marker: false,
            status,
            session: None,
            retry_after,
            sign_in,
            refusal,
            body,
        });
    }
    let mut markers = response
        .headers()
        .get_all(tether_hub_link::health::HUB_HEADER)
        .iter();
    let hub_marker = markers.next().is_some_and(|value| value == "ok") && markers.next().is_none();
    let session = response.headers().get(SESSION_HEADER).cloned();
    let body = Limited::new(response.into_body(), limit)
        .collect()
        .await
        .map_err(io)?
        .to_bytes();
    Ok(Reply {
        hub_marker,
        status,
        session,
        retry_after: None,
        sign_in,
        refusal: Code::for_status(status.as_u16()).into(),
        body,
    })
}

/// An administrator's answer: what the hub said, refusals included.
fn administered(reply: Reply) -> Result<HubAnswer, Problem> {
    let status = reply.status;
    if reply.sign_in.is_some() || reply.refusal.required_version.is_some() {
        // Neither is an answer to this request: `expect` has the words for both.
        return Err(match expect(reply, StatusCode::OK) {
            Err(problem) => problem,
            Ok(_) => describe(RpcError::Closed, ADMINISTRATION_TIMEOUT),
        });
    }
    let answer = match serde_json::from_slice(&reply.body) {
        Ok(answer) => answer,
        // A refusal without words is told by its status.
        Err(_) if !status.is_success() => serde_json::Value::Null,
        Err(error) => return Err(describe(io(error), ADMINISTRATION_TIMEOUT)),
    };
    Ok(HubAnswer {
        status: status.as_u16(),
        refusal: reply.refusal,
        answer,
    })
}

/// What a request that got no answer from the hub means, in one sentence.
pub(crate) fn describe(error: RpcError, timeout: Duration) -> Problem {
    match error {
        RpcError::TimedOut => Problem::new(
            Code::ConnectionLost,
            format!(
                "the hub did not answer within {} seconds",
                timeout.as_secs()
            ),
        ),
        RpcError::Unreachable(sentence) => Problem::new(Code::HubUnreachable, sentence),
        _ => Problem::new(
            Code::ConnectionLost,
            "the connection to the hub broke, or its answer was not valid",
        ),
    }
}

fn expect(reply: Reply, expected: StatusCode) -> Result<Bytes, Problem> {
    let status = reply.status.as_u16();
    if let Some(message) = reply.sign_in {
        return Err(Problem::answered(
            status,
            reply.refusal,
            format!("{message} The answer was HTTP {status}."),
        ));
    }
    if reply.status != expected {
        let message = match &reply.refusal.required_version {
            Some(version) => format!(
                "the hub needs {} {version} or newer (HTTP {status}); this is {}. Update it",
                crate::command_name(),
                env!("CARGO_PKG_VERSION")
            ),
            None => own_sentence(&reply).unwrap_or_else(|| status_problem(reply.status)),
        };
        return Err(Problem::answered(status, reply.refusal, message));
    }
    Ok(reply.body)
}

/// What the hub itself says about a request it refused with a code, for a status that says nothing
/// alone: what is wrong with a build, say. The words of a proxy or an older hub are not repeated.
fn own_sentence(reply: &Reply) -> Option<String> {
    let status = reply.status.as_u16();
    let bare = matches!(status, 400 | 409 | 410 | 413 | 415 | 422);
    let sentence = refusal_sentence(&reply.body).filter(|_| bare && reply.refusal.named)?;
    Some(format!(
        "the hub refused the request (HTTP {status}): {sentence}"
    ))
}

fn io(error: impl std::fmt::Display) -> RpcError {
    RpcError::Io(error.to_string())
}

fn tls_connector() -> Result<TlsConnector, RpcError> {
    tls::connector().map_err(RpcError::Unreachable)
}

/// The reason in a hub's `{"error": "..."}` answer, when it is one short plain sentence. A body
/// that is anything else, or that holds a path or a control character, yields nothing.
pub(crate) fn refusal_sentence(body: &[u8]) -> Option<String> {
    if body.len() > MAX_REFUSAL {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let text = value.get("error")?.as_str()?;
    let plain = !text.is_empty()
        && text.chars().count() <= 240
        && text
            .chars()
            .all(|c| !c.is_control() && c != '/' && c != '\\');
    plain.then(|| text.to_owned())
}

/// The hub's decision about a new claim, as the hub's operator wrote it, with what the token
/// already holds when that is the reason.
fn decision(refusal: &Refusal, body: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let sentence = refusal.decision(value["error"].as_str()?)?;
    let clean = |text: &str, most: usize| {
        text.chars()
            .filter(|c| !c.is_control())
            .take(most)
            .collect::<String>()
    };
    let held = value["held"]
        .as_array()
        .into_iter()
        .flatten()
        .take(16)
        .filter_map(|claim| {
            let id = clean(claim["id"].as_str()?, 64);
            Some(match claim["label"].as_str() {
                Some(label) => format!("{} ({id})", clean(label, 128)),
                None => id,
            })
        })
        .collect::<Vec<_>>();
    Some(match held.is_empty() {
        true => sentence,
        false => format!("{sentence} In use: {}.", held.join(", ")),
    })
}

/// What an unexpected answer from the hub means for the token or request that got it. Names no
/// token and repeats nothing the hub sent.
pub(crate) fn status_problem(status: StatusCode) -> String {
    let code = status.as_u16();
    match status {
        StatusCode::UNAUTHORIZED => format!(
            "the hub did not accept the token (HTTP {code}): it is wrong, expired or revoked, or it is a Mac's token. Create a new one in the hub's Settings ▸ Tokens"
        ),
        StatusCode::FORBIDDEN => format!(
            "the token is not allowed to do this (HTTP {code}). Controlling devices and running flows need a Device control token; uploading builds and recording runs need a Build write token (the hub's Settings ▸ Tokens)"
        ),
        StatusCode::NOT_FOUND => format!("the hub has no such item (HTTP {code})"),
        StatusCode::MISDIRECTED_REQUEST => format!(
            "the hub does not answer to this host name (HTTP {code}). Use the origin the hub was started with (--public-origin)"
        ),
        StatusCode::TOO_MANY_REQUESTS => {
            format!("the hub refused too many attempts (HTTP {code}); try again in a minute")
        }
        StatusCode::INSUFFICIENT_STORAGE => {
            format!("the hub is out of disk space (HTTP {code})")
        }
        StatusCode::SERVICE_UNAVAILABLE => format!(
            "the hub is busy, or a proxy in front of it could not reach it (HTTP {code}). Try again in a moment"
        ),
        _ if status.is_server_error() => {
            format!("the hub or a proxy in front of it failed (HTTP {code}). Check the hub's log")
        }
        _ => format!("unexpected HTTP status {code}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use rcgen::{CertificateParams, KeyPair};
    use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
    use tokio::io::AsyncWriteExt;

    #[test]
    fn a_hubs_reason_is_repeated_only_when_it_is_one_short_plain_sentence() {
        assert_eq!(
            refusal_sentence(br#"{"error":"A booking may last 1h at most here."}"#).as_deref(),
            Some("A booking may last 1h at most here.")
        );
        for body in [
            &br#"{"error":"Failed at /Users/someone/hub."}"#[..],
            br#"{"error":"two\nlines"}"#,
            br#"{"error":""}"#,
            br#"{"error":7}"#,
            b"not json",
        ] {
            assert_eq!(refusal_sentence(body), None);
        }
        let long = format!(r#"{{"error":"{}"}}"#, "a".repeat(241));
        assert_eq!(refusal_sentence(long.as_bytes()), None);
    }

    #[test]
    fn a_hubs_decision_is_shown_as_its_operator_wrote_it() {
        let decision = |body: &[u8]| super::decision(&Refusal::read(403, body), body);
        // The operator's own sentence may hold a slash; control characters never reach a terminal.
        assert_eq!(
            decision(br#"{"error":"Ask in /help\u001b[2J first.","code":"admission_refused","retryable":false}"#)
                .as_deref(),
            Some("Ask in /help[2J first.")
        );
        let held = br#"{"error":"One at once.","code":"holder_limit","retryable":true,"held":[{"id":"a1","label":"Test iPhone"},{"id":"b2","label":null},{"label":"no id"}]}"#;
        assert_eq!(
            decision(held).as_deref(),
            Some("One at once. In use: Test iPhone (a1), b2.")
        );
        for body in [
            &br#"{"error":"Something else.","code":"changed","retryable":false}"#[..],
            br#"{"error":"No code."}"#,
            br#"{"error":"","code":"admission_refused","retryable":false}"#,
            br#"{"code":"admission_refused","retryable":false}"#,
            b"not json",
        ] {
            assert_eq!(decision(body), None);
        }
    }

    #[tokio::test]
    async fn a_direct_connection_sends_small_writes_at_once() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let stream = direct("127.0.0.1", port).await.unwrap();
        assert!(stream.nodelay().unwrap());
    }

    const TOKEN: &str = "test-only-private-token";

    /// A loopback HTTPS server whose certificate no system trusts, as a hub behind a private
    /// certificate authority looks to a machine that has not trusted it.
    fn untrusted_hub() -> (u16, std::thread::JoinHandle<()>) {
        let key = KeyPair::generate().unwrap();
        let cert = CertificateParams::new(vec!["localhost".into()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.der().clone()],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
            )
            .unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let runtime = Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(async move {
                listener.set_nonblocking(true).unwrap();
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config));
                for _ in 0..2 {
                    let (stream, _) = listener.accept().await.unwrap();
                    if let Ok(mut stream) = acceptor.accept(stream).await {
                        let _ = stream.shutdown().await;
                    }
                }
            });
        });
        (port, server)
    }

    #[test]
    fn an_untrusted_certificate_authority_is_named_with_how_to_trust_it() {
        let (port, server) = untrusted_hub();
        let origin = format!("https://localhost:{port}");
        let address = tether_hub_link::HubAddress::parse(&origin).unwrap();
        let doctor = probe_hub_health(&address, &ServiceHeaders::default()).unwrap_err();
        let client = HttpClient::hub(&origin, "--hub", Some(TOKEN)).unwrap();
        let request = client
            .get_hub("/api/v1/devices", "application/json", 1024)
            .unwrap_err()
            .to_string();
        server.join().unwrap();
        for message in [&doctor, &request] {
            assert!(message.contains("certificate authority"), "{message}");
            assert!(message.contains("root certificate"), "{message}");
            assert!(!message.contains(TOKEN), "{message}");
            #[cfg(target_os = "macos")]
            assert!(message.contains("security add-trusted-cert"), "{message}");
        }
    }

    #[test]
    fn a_hub_that_cannot_be_reached_is_not_called_a_certificate_problem() {
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let client =
            HttpClient::hub(&format!("http://127.0.0.1:{port}"), "--hub", Some(TOKEN)).unwrap();
        let message = client
            .get_hub("/api/v1/devices", "application/json", 1024)
            .unwrap_err()
            .to_string();
        assert!(message.starts_with("Cannot reach 127.0.0.1:"), "{message}");
        assert!(!message.contains("certificate") && !message.contains(TOKEN));
    }

    #[test]
    fn refused_tokens_say_which_kind_of_token_to_use() {
        let refused = status_problem(StatusCode::UNAUTHORIZED);
        assert!(refused.contains("HTTP 401") && refused.contains("Settings ▸ Tokens"));
        let forbidden = status_problem(StatusCode::FORBIDDEN);
        assert!(forbidden.contains("Device control token") && forbidden.contains("Build write"));
        assert!(status_problem(StatusCode::BAD_GATEWAY).contains("hub's log"));
        assert_eq!(
            status_problem(StatusCode::IM_A_TEAPOT),
            "unexpected HTTP status 418"
        );
    }
}

#[cfg(test)]
mod busy_tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::thread::JoinHandle;
    use std::time::Instant;

    use super::*;

    const BUSY: &str = "HTTP/1.1 503 Service Unavailable\r\nRetry-After: 1\r\nX-Tether-Hub: busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    const BUSY_NOW: &str = "HTTP/1.1 503 Service Unavailable\r\nRetry-After: 0\r\nX-Tether-Hub: busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    /// What a reverse proxy may answer for a hub it could not hear from in time.
    const PROXY_BUSY: &str = "HTTP/1.1 503 Service Unavailable\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    const UNAVAILABLE: &str =
        "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    const STORED: &str = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}";

    /// A hub on loopback that reads one whole request on each connection and gives it the next
    /// of `answers`. Joining it returns the listener, to check that no request came after them.
    fn hub(answers: Vec<&'static str>) -> (HttpClient, JoinHandle<TcpListener>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for answer in answers {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream);
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("content-length")
                    {
                        length = value.trim().parse().unwrap();
                    }
                }
                reader.read_exact(&mut vec![0; length]).unwrap();
                reader.get_mut().write_all(answer.as_bytes()).unwrap();
            }
            listener
        });
        let client = HttpClient::hub(&origin, "--hub", Some("example-token")).unwrap();
        (client, server)
    }

    fn no_more_requests(server: JoinHandle<TcpListener>) {
        let listener = server.join().unwrap();
        listener.set_nonblocking(true).unwrap();
        assert!(
            listener.accept().is_err(),
            "the client sent one more request"
        );
    }

    #[tokio::test]
    async fn sharing_stopped_after_connecting_sends_no_request_bytes() {
        let (stream, mut peer) = tokio::io::duplex(256);
        let request = Request::post("/video/open")
            .body(full(Bytes::from_static(b"{}")))
            .unwrap();
        let guard = UploadGuard::default();
        guard.withheld.cancel();
        let (result, bytes) = tokio::join!(begin(stream, request, Some(&guard)), async move {
            peer.read(&mut [0]).await.unwrap()
        });
        assert!(matches!(result, Err(RpcError::Closed)));
        assert_eq!(bytes, 0);
    }

    #[test]
    fn a_screenshot_the_hub_had_no_turn_for_is_sent_again_after_its_wait() {
        let (client, server) = hub(vec![BUSY_NOW, BUSY, STORED]);
        let started = Instant::now();
        let reply = client.post_hub_bytes(
            "/api/v1/runs/1/flows/0/screenshot",
            vec![1, 2, 3],
            "image/png",
            StatusCode::OK,
            Some(&UploadGuard::default()),
        );
        assert_eq!(reply.unwrap(), Bytes::from_static(b"{\"ok\":true}"));
        assert!(started.elapsed() >= Duration::from_secs(1));
        no_more_requests(server);
    }

    #[test]
    fn each_screenshot_post_requires_a_current_device_connection() {
        for accepted in 0..=2 {
            let (client, server) = hub(vec![BUSY_NOW; accepted]);
            let guard = UploadGuard::default();
            let mut checks = 0;
            let reply = client.post_hub_bytes_while(
                "/api/v1/runs/1/flows/0/screenshot",
                vec![1, 2, 3],
                "image/png",
                StatusCode::OK,
                Some(&guard),
                || {
                    checks += 1;
                    checks <= accepted
                },
            );
            assert!(reply.is_err());
            assert_eq!(checks, accepted + 1);
            assert!(guard.lost_hold.is_cancelled());
            assert!(!guard.run.is_cancelled());
            assert!(!guard.withheld.is_cancelled());
            no_more_requests(server);
        }
    }

    #[test]
    fn a_video_chunk_the_hub_had_no_turn_for_is_sent_again() {
        let (client, server) = hub(vec![BUSY_NOW, STORED]);
        let reply = client.post_video_chunk(
            "/api/v1/runs/1/flows/0/video/chunks/0",
            0,
            vec![1; 16],
            &UploadGuard::default(),
        );
        assert_eq!(reply.unwrap(), Bytes::from_static(b"{\"ok\":true}"));
        no_more_requests(server);
    }

    /// Only the hub's answer that it did nothing with the request is a reason to send it again.
    #[test]
    fn other_failures_are_not_sent_again_and_the_tries_are_bounded() {
        let (client, server) = hub(vec![UNAVAILABLE]);
        let reply = client.post_hub_bytes(
            "/api/v1/runs/1/flows/0",
            vec![1],
            "application/json",
            StatusCode::OK,
            None,
        );
        assert!(reply.unwrap_err().to_string().contains("HTTP 503"));
        no_more_requests(server);

        // The proxy may have passed the request on before it gave up, so a second one could
        // start a second run.
        let (client, server) = hub(vec![PROXY_BUSY]);
        let reply = client.post_hub("/api/v1/runs", b"{}".to_vec(), StatusCode::CREATED);
        assert!(reply.unwrap_err().to_string().contains("HTTP 503"));
        no_more_requests(server);

        let (client, server) = hub(vec![BUSY_NOW; BUSY_RETRIES as usize + 1]);
        let reply = client.post_hub_bytes(
            "/api/v1/runs/1/flows/0/screenshot",
            vec![1],
            "image/png",
            StatusCode::OK,
            Some(&UploadGuard::default()),
        );
        assert!(reply.unwrap_err().to_string().contains("HTTP 503"));
        no_more_requests(server);
    }
}

#[cfg(test)]
mod proxy_tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    use super::*;

    /// An access proxy on loopback: answers one request with `answer` and returns the request's
    /// header lines, in lowercase.
    fn proxy(answer: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let seen = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut request = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                request.push_str(&line.to_ascii_lowercase());
            }
            reader.get_mut().write_all(answer.as_bytes()).unwrap();
            request
        });
        (origin, seen)
    }

    #[test]
    fn service_headers_reach_the_hub_and_a_sign_in_page_names_the_setting() {
        let (origin, seen) = proxy(
            "HTTP/1.1 302 Found\r\nLocation: https://sso.example.com/login?return=%2F\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        let mut client = HttpClient::hub(&origin, "--hub", Some("example-token")).unwrap();
        client.headers = HeaderFile::fixed(
            ServiceHeaders::parse(br#"{"X-Access-Client-Id": "id-example"}"#).unwrap(),
        );
        let message = client
            .get_hub("/api/v1/devices", "application/json", 1024)
            .unwrap_err()
            .to_string();
        assert!(
            message.contains(service_headers::FLEET_VARIABLE) && message.contains("sign-in"),
            "{message}"
        );
        assert!(message.contains("HTTP 302"), "{message}");
        assert!(!message.contains("id-example") && !message.contains("sso.example.com"));
        let request = seen.join().unwrap();
        assert!(
            request.contains("x-access-client-id: id-example"),
            "{request}"
        );

        // A page instead of the hub's JSON, without the headers: the same sentence.
        let (origin, seen) = proxy(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 5\r\nConnection: close\r\n\r\n<p/>\n",
        );
        let client = HttpClient::hub(&origin, "--hub", Some("example-token")).unwrap();
        let message = client
            .get_hub("/api/v1/devices", "application/json", 1024)
            .unwrap_err()
            .to_string();
        assert!(
            message.contains(service_headers::FLEET_VARIABLE),
            "{message}"
        );
        assert!(!seen.join().unwrap().contains("x-access"));

        // A sign-in path on the hub's own host, as self-hosted access proxies send.
        let (origin, _seen) = proxy(
            "HTTP/1.1 302 Found\r\nLocation: /oauth2/sign_in?rd=%2Fapi%2Fv1%2Fdevices\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        let client = HttpClient::hub(&origin, "--hub", Some("example-token")).unwrap();
        let message = client
            .get_hub("/api/v1/devices", "application/json", 1024)
            .unwrap_err()
            .to_string();
        assert!(
            message.contains(service_headers::FLEET_VARIABLE),
            "{message}"
        );
    }

    #[test]
    fn a_proxy_error_page_keeps_its_status_and_the_sentence_it_had() {
        for (answer, status) in [
            (
                "HTTP/1.1 502 Bad Gateway\r\nServer: nginx\r\nContent-Type: text/html\r\nContent-Length: 20\r\nConnection: close\r\n\r\n<h1>Bad Gateway</h1>",
                StatusCode::BAD_GATEWAY,
            ),
            (
                "HTTP/1.1 413 Request Entity Too Large\r\nContent-Type: text/html\r\nContent-Length: 4\r\nConnection: close\r\n\r\n<h1>",
                StatusCode::PAYLOAD_TOO_LARGE,
            ),
        ] {
            let (origin, _seen) = proxy(answer);
            let client = HttpClient::hub(&origin, "--hub", Some("example-token")).unwrap();
            let error = client
                .request_hub(
                    Method::GET,
                    Bytes::new(),
                    StatusCode::OK,
                    HubRequest {
                        path: "/api/v1/devices",
                        mime: "application/json",
                        accept: "application/json",
                        limit: 1024,
                        upload_length: None,
                        video_chunk: None,
                        upload_guard: None,
                    },
                )
                .unwrap_err();
            assert_eq!(error.status, Some(status.as_u16()));
            assert_eq!(error.to_string(), status_problem(status));
        }
    }

    #[test]
    fn the_health_check_sends_the_service_headers() {
        let (origin, seen) = proxy(
            "HTTP/1.1 200 OK\r\nX-Tether-Hub: ok\r\nContent-Length: 3\r\nConnection: close\r\n\r\nok\n",
        );
        let headers = ServiceHeaders::parse(br#"{"X-Access-Client-Id": "id-example"}"#).unwrap();
        let address = tether_hub_link::HubAddress::parse(&origin).unwrap();
        probe_hub_health(&address, &headers).unwrap();
        let request = seen.join().unwrap();
        assert!(
            request.contains("x-access-client-id: id-example"),
            "{request}"
        );
        assert!(!request.contains("authorization"), "{request}");
    }
}

#[cfg(test)]
mod kept_connection_tests {
    use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc::channel;
    use std::thread::{self, sleep};

    use super::*;

    const ANSWER: &str =
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}";
    const LAST_ANSWER: &str = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
    const WITH_SESSION: &str = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nMcp-Session-Id: example\r\nContent-Length: 2\r\n\r\n{}";
    const REFUSED: &str = "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n";
    const LONG: Duration = Duration::from_secs(5);

    type Peer = BufReader<std::net::TcpStream>;

    /// A client of an MCP server on loopback, and the socket that server listens on.
    fn remote() -> (HttpClient, TcpListener) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let url = RemoteUrl::parse(&origin).unwrap();
        let client = HttpClient::new(url, HeaderValue::from_static("Bearer example")).unwrap();
        (client, listener)
    }

    fn accept(listener: &TcpListener) -> Peer {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(LONG)).unwrap();
        BufReader::new(stream)
    }

    /// The next whole request on a connection, or `None` once the client closed it.
    fn next(peer: &mut Peer) -> Option<String> {
        let mut request = String::new();
        while !request.ends_with("\r\n\r\n") {
            match peer.read_line(&mut request) {
                Ok(0) => return None,
                Err(error) if error.kind() == ErrorKind::ConnectionReset => return None,
                read => read.unwrap(),
            };
        }
        let length = request
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .map_or(0, |length| length.parse().unwrap());
        let mut body = vec![0; length];
        peer.read_exact(&mut body).unwrap();
        Some(request + std::str::from_utf8(&body).unwrap())
    }

    fn answer(peer: &mut Peer, answer: &str) {
        peer.get_mut().write_all(answer.as_bytes()).unwrap();
    }

    fn no_other_connection(listener: &TcpListener) {
        listener.set_nonblocking(true).unwrap();
        assert!(listener.accept().is_err(), "the client connected again");
    }

    #[test]
    fn a_whole_command_uses_one_connection() {
        let (mut client, listener) = remote();
        let server = thread::spawn(move || {
            let mut peer = accept(&listener);
            let mut seen = Vec::new();
            while let Some(request) = next(&mut peer) {
                answer(&mut peer, WITH_SESSION);
                seen.push(request);
            }
            (seen, listener)
        });
        let messages = [
            "initialize",
            "notifications/initialized",
            "tools/list",
            "tools/call",
        ];
        for message in messages {
            assert_eq!(client.post(message.into(), LONG).unwrap().as_ref(), b"{}");
        }
        drop(client);
        let (seen, listener) = server.join().unwrap();
        assert_eq!(seen.len(), 5, "{seen:?}");
        for (request, message) in seen.iter().zip(messages) {
            assert!(request.starts_with("POST /mcp ") && request.ends_with(message));
        }
        assert!(seen[4].starts_with("DELETE /mcp "), "{}", seen[4]);
        assert!(!seen.concat().contains("connection: close"), "{seen:?}");
        no_other_connection(&listener);
    }

    #[test]
    fn an_answer_that_closes_or_refuses_leads_to_a_new_connection() {
        for (first_answer, accepted) in [(LAST_ANSWER, true), (REFUSED, false)] {
            let (mut client, listener) = remote();
            let server = thread::spawn(move || {
                let mut first = accept(&listener);
                next(&mut first).unwrap();
                answer(&mut first, first_answer);
                // The client closes it, without waiting for the server to.
                assert_eq!(next(&mut first), None);
                let mut second = accept(&listener);
                let request = next(&mut second).unwrap();
                answer(&mut second, ANSWER);
                request
            });
            assert_eq!(client.post(b"one".to_vec(), LONG).is_ok(), accepted);
            client.post(b"two".to_vec(), LONG).unwrap();
            assert!(server.join().unwrap().ends_with("two"));
        }
    }

    #[test]
    fn a_call_whose_answer_never_came_is_not_sent_again() {
        for on_a_kept_connection in [false, true] {
            let (mut client, listener) = remote();
            let server = thread::spawn(move || {
                let mut peer = accept(&listener);
                if on_a_kept_connection {
                    next(&mut peer).unwrap();
                    answer(&mut peer, ANSWER);
                }
                let call = next(&mut peer).unwrap();
                drop(peer);
                (call, listener)
            });
            if on_a_kept_connection {
                client.post(b"tools/list".to_vec(), LONG).unwrap();
            }
            let error = client.post(b"tools/call".to_vec(), LONG).unwrap_err();
            assert!(matches!(error, RpcError::Io(_)), "{error:?}");
            let (call, listener) = server.join().unwrap();
            assert!(call.ends_with("tools/call"), "{call}");
            no_other_connection(&listener);
        }
    }

    #[test]
    fn a_connection_the_server_closed_between_requests_does_not_fail_the_next() {
        let (mut client, listener) = remote();
        let (close, told_to_close) = channel();
        let (closed, was_closed) = channel();
        let server = thread::spawn(move || {
            let mut idle = accept(&listener);
            next(&mut idle).unwrap();
            answer(&mut idle, ANSWER);
            told_to_close.recv().unwrap();
            drop(idle);
            closed.send(()).unwrap();
            let mut peer = accept(&listener);
            let request = next(&mut peer).unwrap();
            answer(&mut peer, ANSWER);
            request
        });
        client.post(b"one".to_vec(), LONG).unwrap();
        assert!(client.kept.is_some());
        close.send(()).unwrap();
        was_closed.recv().unwrap();
        // Until the close has crossed the loopback interface.
        sleep(Duration::from_millis(20));
        client.post(b"two".to_vec(), LONG).unwrap();
        assert!(server.join().unwrap().ends_with("two"));
    }

    #[test]
    fn a_timeout_closes_the_connection() {
        for on_a_kept_connection in [false, true] {
            let (mut client, listener) = remote();
            let server = thread::spawn(move || {
                let mut peer = accept(&listener);
                if on_a_kept_connection {
                    next(&mut peer).unwrap();
                    answer(&mut peer, ANSWER);
                }
                next(&mut peer).unwrap();
                next(&mut peer)
            });
            if on_a_kept_connection {
                client.post(b"tools/list".to_vec(), LONG).unwrap();
            }
            let error = client
                .post(b"tools/call".to_vec(), Duration::from_millis(100))
                .unwrap_err();
            assert!(matches!(error, RpcError::TimedOut), "{error:?}");
            // The client still exists, so only the timeout can have closed the connection.
            assert_eq!(server.join().unwrap(), None);
        }
    }

    #[test]
    fn a_connection_past_its_limit_is_not_used_again() {
        let (mut client, listener) = remote();
        client.keep_for = Duration::ZERO;
        let server = thread::spawn(move || {
            let mut first = accept(&listener);
            next(&mut first).unwrap();
            answer(&mut first, ANSWER);
            let mut second = accept(&listener);
            let request = next(&mut second).unwrap();
            answer(&mut second, ANSWER);
            assert_eq!(next(&mut first), None);
            request
        });
        client.post(b"one".to_vec(), LONG).unwrap();
        client.post(b"two".to_vec(), LONG).unwrap();
        assert!(server.join().unwrap().ends_with("two"));
    }

    #[test]
    fn requests_to_a_hub_still_ask_to_close() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let client = HttpClient::hub(&origin, "--hub", Some("example-token")).unwrap();
        let server = thread::spawn(move || {
            [(); 2].map(|()| {
                let mut peer = accept(&listener);
                let request = next(&mut peer).unwrap();
                answer(&mut peer, ANSWER);
                request
            })
        });
        client
            .get_hub("/api/v1/devices", "application/json", 1024)
            .unwrap();
        client
            .post_hub_bytes("/api/v1/runs/1", vec![1], "image/png", StatusCode::OK, None)
            .unwrap();
        for request in server.join().unwrap() {
            assert!(request.contains("connection: close\r\n"), "{request}");
        }
    }
}

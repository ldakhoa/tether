//! The HTTP transport used by the synchronous CLI. The session ID carries the MCP connection
//! across HTTP requests, including when a proxy uses a different upstream connection each time.

use std::net::IpAddr;
use std::time::Duration;

use bytes::Bytes;
use futures_util::TryStreamExt;
use http::header::{ACCEPT, AUTHORIZATION, CONNECTION, CONTENT_TYPE, HOST, RETRY_AFTER};
use http::{HeaderValue, Method, Request, StatusCode};
use http_body_util::{BodyExt, Full, Limited, StreamBody, combinators::UnsyncBoxBody};
use hyper::body::Frame;
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::net::TcpStream;
use tokio::runtime::{Builder, Runtime};
use tokio_rustls::TlsConnector;
use tokio_util::io::ReaderStream;

use tether_hub_link::tls;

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

/// A request to the hub's API that did not get the expected answer: the HTTP status when the hub
/// answered, and one sentence about it that names no token and repeats nothing the hub sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubError {
    pub status: Option<u16>,
    message: String,
}

impl std::fmt::Display for HubError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl From<HubError> for String {
    fn from(error: HubError) -> Self {
        error.message
    }
}

pub const SESSION_HEADER: &str = "mcp-session-id";
pub const MAX_RESPONSE: usize = 32 * 1024 * 1024;
const PROTOCOL_HEADER: &str = "mcp-protocol-version";
pub(crate) const SCREENSHOT_LIMIT: usize = 5 * 1024 * 1024;
/// How long a screenshot, a video chunk or another small upload to the hub may take.
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(10);
/// How many more times a request is sent when the hub had no turn for it. The hub says so with
/// 503, `Retry-After` and its own mark only before it has done anything with the request, so
/// sending it again cannot store anything twice. A 503 without the mark comes from something in
/// between, which may have passed the request on, and is not sent again.
const BUSY_RETRIES: u32 = 5;
/// The longest wait between those tries, whatever the hub asks for.
const LONGEST_RETRY: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoUploadError {
    StorageFull,
    Transfer,
}

#[derive(Clone, Copy)]
struct HubRequest<'a> {
    path: &'a str,
    mime: &'a str,
    accept: &'static str,
    limit: usize,
    upload_length: Option<u64>,
    video_chunk: Option<u64>,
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
    body: Bytes,
}

/// Check only the explicitly selected origin. No profile, bearer, session,
/// redirect handling or server-provided text enters the diagnostic.
pub fn probe_hub_health(address: &tether_hub_link::HubAddress) -> Result<(), String> {
    let url = RemoteUrl::origin(&address.origin(), "--hub").map_err(|_| "Invalid hub origin.")?;
    let runtime = Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Cannot start the health check.")?;
    let probe = async {
        let request = Request::get("/healthz")
            .header(HOST, url.authority())
            .header(CONNECTION, "close")
            .body(full(Bytes::new()))
            .map_err(|_| "Invalid hub origin.")?;
        let stream = TcpStream::connect((url.host(), url.port()))
            .await
            .map_err(|_| "Cannot reach the hub. Check DNS, port and network access.")?;
        let reply = if address.is_secure() {
            let name =
                ServerName::try_from(url.host().to_owned()).map_err(|_| "Invalid TLS name.")?;
            let connector = tls::connector().map_err(|_| "Cannot initialize system TLS trust.")?;
            let stream = connector
                .connect(name, stream)
                .await
                .map_err(|error| tls::describe_handshake_failure(&error, url.host()))?;
            exchange(stream, request, 4096).await
        } else {
            if !stream.peer_addr().is_ok_and(|peer| peer.ip().is_loopback()) {
                return Err("Plain HTTP requires a loopback peer.".into());
            }
            exchange(stream, request, 4096).await
        }
        .map_err(|_| "Invalid or oversized /healthz response.")?;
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

pub struct HttpClient {
    runtime: Runtime,
    url: RemoteUrl,
    authorization: HeaderValue,
    tls: Option<TlsConnector>,
    session: Option<HeaderValue>,
    protocol: Option<HeaderValue>,
}

impl HttpClient {
    pub fn hub(raw: &str, option: &str, token: Option<&str>) -> Result<Self, String> {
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
        let auth = token
            .filter(|value| value.len() <= 4096)
            .and_then(|value| authorization(value).ok())
            .ok_or_else(|| format!("{option} requires a valid TETHER_HUB_API_TOKEN"))?;
        Self::new(url, auth).map_err(|_| "could not initialize hub transport".into())
    }

    pub fn new(url: RemoteUrl, authorization: HeaderValue) -> Result<Self, RpcError> {
        let tls = url.tls().then(tls_connector).transpose()?;
        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(io)?;
        Ok(Self {
            runtime,
            url,
            authorization,
            tls,
            session: None,
            protocol: None,
        })
    }

    pub fn post(&mut self, body: Vec<u8>, timeout: Duration) -> Result<Bytes, RpcError> {
        let reply = self.send(Method::POST, full(Bytes::from(body)), timeout, None)?;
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
    ) -> Result<Bytes, String> {
        self.post_hub_checked(path, body, expected)
            .map_err(String::from)
    }

    /// As [`Self::post_hub`], keeping the hub's HTTP status for callers that act on it.
    pub(crate) fn post_hub_checked(
        &self,
        path: &str,
        body: Vec<u8>,
        expected: StatusCode,
    ) -> Result<Bytes, HubError> {
        if body.len() > 1_048_576 {
            return Err(HubError {
                status: None,
                message: "request exceeds 1 MiB".into(),
            });
        }
        self.request_hub(
            Method::POST,
            full(Bytes::from(body)),
            expected,
            HubRequest {
                path,
                mime: "application/json",
                accept: "application/json",
                limit: 16 * 1024,
                upload_length: None,
                video_chunk: None,
            },
        )
    }

    pub(crate) fn post_hub_bytes(
        &self,
        path: &str,
        body: Vec<u8>,
        mime: &'static str,
        expected: StatusCode,
    ) -> Result<Bytes, String> {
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
                },
            )
            .map_err(|error| describe(error, UPLOAD_TIMEOUT))?;
        expect(reply, expected).map_err(String::from)
    }

    pub(crate) fn post_video_chunk(
        &self,
        path: &str,
        sequence: u64,
        bytes: Vec<u8>,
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
                },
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

    pub fn get_hub(&self, path: &str, accept: &'static str, limit: usize) -> Result<Bytes, String> {
        self.runtime
            .block_on(self.get_hub_async(path, accept, limit))
    }

    /// Asks the hub once for its device list, to learn whether the token may control devices. The
    /// sentence the hub's answer deserves when it refuses the token (HTTP 401 or 403), and
    /// nothing for any other outcome: an unreachable or busy hub is not a verdict on the token.
    pub fn device_token_refusal(&self) -> Option<String> {
        let request = HubRequest {
            path: "/api/v1/devices",
            mime: "application/json",
            accept: "application/json",
            limit: 2 * 1024 * 1024,
            upload_length: None,
            video_chunk: None,
        };
        match self.request_hub(Method::GET, full(Bytes::new()), StatusCode::OK, request) {
            Err(HubError {
                status: Some(401 | 403),
                message,
            }) => Some(message),
            _ => None,
        }
    }

    pub(crate) async fn get_hub_async(
        &self,
        path: &str,
        accept: &'static str,
        limit: usize,
    ) -> Result<Bytes, String> {
        self.request_hub_async(
            Method::GET,
            full(Bytes::new()),
            StatusCode::OK,
            HubRequest {
                path,
                mime: "application/json",
                accept,
                limit,
                upload_length: None,
                video_chunk: None,
            },
        )
        .await
        .map_err(String::from)
    }

    pub(crate) fn upload_build(
        &self,
        file: std::fs::File,
        size: u64,
        prefix: String,
        boundary: &str,
    ) -> Result<Bytes, String> {
        let suffix = format!("\r\n--{boundary}--\r\n");
        let length = size + (prefix.len() + suffix.len()) as u64;
        let reader = std::io::Cursor::new(prefix.into_bytes())
            .chain(tokio::fs::File::from_std(file).take(size))
            .chain(std::io::Cursor::new(suffix.into_bytes()));
        let stream = ReaderStream::with_capacity(reader, 64 * 1024).map_ok(Frame::data);
        self.request_hub(
            Method::POST,
            StreamBody::new(stream).boxed_unsync(),
            StatusCode::CREATED,
            HubRequest {
                path: "/api/v1/builds",
                mime: &format!("multipart/form-data; boundary={boundary}"),
                accept: "application/json",
                limit: 1024 * 1024,
                upload_length: Some(length),
                video_chunk: None,
            },
        )
        .map_err(String::from)
    }

    fn request_hub(
        &self,
        method: Method,
        body: Payload,
        expected: StatusCode,
        request: HubRequest<'_>,
    ) -> Result<Bytes, HubError> {
        self.runtime
            .block_on(self.request_hub_async(method, body, expected, request))
    }

    async fn request_hub_async(
        &self,
        method: Method,
        body: Payload,
        expected: StatusCode,
        request: HubRequest<'_>,
    ) -> Result<Bytes, HubError> {
        let timeout = if request.upload_length.is_some() {
            Duration::from_secs(600)
        } else {
            UPLOAD_TIMEOUT
        };
        let reply = self
            .send_async(method, body, timeout, Some(request))
            .await
            .map_err(|error| describe(error, timeout))?;
        expect(reply, expected)
    }

    /// POSTs `body`, and sends it again, after the wait the hub asks for, while the hub answers
    /// that it had no turn for it.
    fn send_upload(&self, body: Bytes, request: HubRequest<'_>) -> Result<Reply, RpcError> {
        let mut retries = 0;
        loop {
            let reply = self.send(
                Method::POST,
                full(body.clone()),
                UPLOAD_TIMEOUT,
                Some(request),
            )?;
            match reply.retry_after {
                Some(wait)
                    if reply.status == StatusCode::SERVICE_UNAVAILABLE
                        && retries < BUSY_RETRIES =>
                {
                    retries += 1;
                    let wait = wait.min(LONGEST_RETRY);
                    self.runtime
                        .block_on(async { tokio::time::sleep(wait).await });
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
            let mut request = Request::builder()
                .method(method)
                .uri(
                    hub.as_ref()
                        .map_or_else(|| self.url.mcp_path(), |request| request.path),
                )
                .header(HOST, self.url.authority())
                .header(AUTHORIZATION, &self.authorization)
                .header(CONNECTION, "close")
                .header(
                    CONTENT_TYPE,
                    hub.as_ref()
                        .map_or("application/json", |request| request.mime),
                );
            let limit = if let Some(hub) = &hub {
                request = request.header(ACCEPT, hub.accept);
                if let Some(sequence) = hub.video_chunk {
                    request = request.header("x-start-ms", "0");
                    if sequence == 0 {
                        request = request.header("x-keyframe", "1");
                    }
                }
                if let Some(length) = hub.upload_length {
                    request = request.header(http::header::CONTENT_LENGTH, length);
                }
                hub.limit
            } else {
                request = request.header(ACCEPT, "application/json, text/event-stream");
                if let Some(session) = &self.session {
                    request = request.header(SESSION_HEADER, session);
                }
                if let Some(version) = &self.protocol {
                    request = request.header(PROTOCOL_HEADER, version);
                }
                MAX_RESPONSE
            };
            let request = request.body(body).map_err(io)?;
            let stream = TcpStream::connect((self.url.host(), self.url.port()))
                .await
                .map_err(|error| {
                    RpcError::Unreachable(format!(
                        "Cannot reach {}: {error}. Check the address, the port and the network.",
                        self.url.authority()
                    ))
                })?;
            if let Some(tls) = &self.tls {
                let name = ServerName::try_from(self.url.host().to_owned()).map_err(io)?;
                let stream = tls.connect(name, stream).await.map_err(|error| {
                    RpcError::Unreachable(tls::describe_handshake_failure(&error, self.url.host()))
                })?;
                exchange(stream, request, limit).await
            } else {
                if hub.is_some() && !stream.peer_addr().map_err(io)?.ip().is_loopback() {
                    return Err(io("plain HTTP requires a loopback connection"));
                }
                exchange(stream, request, limit).await
            }
        };
        tokio::time::timeout(timeout, request)
            .await
            .unwrap_or(Err(RpcError::TimedOut))
    }
}

impl Drop for HttpClient {
    fn drop(&mut self) {
        if self.session.is_some() {
            let _ = self.send(
                Method::DELETE,
                full(Bytes::new()),
                Duration::from_secs(1),
                None,
            );
        }
    }
}

async fn exchange(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    request: Request<Payload>,
    limit: usize,
) -> Result<Reply, RpcError> {
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(io)?;
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(connection);
    let response = sender.send_request(request).await.map_err(io)?;
    let status = response.status();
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
        return Ok(Reply {
            hub_marker: false,
            status,
            session: None,
            retry_after,
            body: Bytes::new(),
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
        body,
    })
}

/// What a request that got no answer from the hub means, in one sentence.
fn describe(error: RpcError, timeout: Duration) -> HubError {
    HubError {
        status: None,
        message: match error {
            RpcError::TimedOut => {
                format!(
                    "the hub did not answer within {} seconds",
                    timeout.as_secs()
                )
            }
            RpcError::Unreachable(sentence) => sentence,
            _ => "the connection to the hub broke, or its answer was not valid".into(),
        },
    }
}

fn expect(reply: Reply, expected: StatusCode) -> Result<Bytes, HubError> {
    if reply.status != expected {
        return Err(HubError {
            status: Some(reply.status.as_u16()),
            message: status_problem(reply.status),
        });
    }
    Ok(reply.body)
}

fn io(error: impl std::fmt::Display) -> RpcError {
    RpcError::Io(error.to_string())
}

fn tls_connector() -> Result<TlsConnector, RpcError> {
    tls::connector().map_err(io)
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
        let doctor = probe_hub_health(&address).unwrap_err();
        let client = HttpClient::hub(&origin, "--hub", Some(TOKEN)).unwrap();
        let request = client
            .get_hub("/api/v1/devices", "application/json", 1024)
            .unwrap_err();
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
            .unwrap_err();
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

    #[test]
    fn a_screenshot_the_hub_had_no_turn_for_is_sent_again_after_its_wait() {
        let (client, server) = hub(vec![BUSY, BUSY, STORED]);
        let started = Instant::now();
        let reply = client.post_hub_bytes(
            "/api/v1/runs/1/flows/0/screenshot",
            vec![1, 2, 3],
            "image/png",
            StatusCode::OK,
        );
        assert_eq!(reply.unwrap(), Bytes::from_static(b"{\"ok\":true}"));
        assert!(started.elapsed() >= Duration::from_secs(2));
        no_more_requests(server);
    }

    #[test]
    fn a_video_chunk_the_hub_had_no_turn_for_is_sent_again() {
        let (client, server) = hub(vec![BUSY_NOW, STORED]);
        let reply =
            client.post_video_chunk("/api/v1/runs/1/flows/0/video/chunks/0", 0, vec![1; 16]);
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
        );
        assert!(reply.unwrap_err().to_string().contains("HTTP 503"));
        no_more_requests(server);
    }
}

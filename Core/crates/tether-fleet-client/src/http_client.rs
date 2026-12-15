//! The HTTP transport used by the synchronous CLI. The session ID carries the MCP connection
//! across HTTP requests, including when a proxy uses a different upstream connection each time.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures_util::TryStreamExt;
use http::header::{ACCEPT, AUTHORIZATION, CONNECTION, CONTENT_TYPE, HOST};
use http::{HeaderValue, Method, Request, StatusCode};
use http_body_util::{BodyExt, Full, Limited, StreamBody, combinators::UnsyncBoxBody};
use hyper::body::Frame;
use hyper_util::rt::TokioIo;
use rustls::ClientConfig;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::net::TcpStream;
use tokio::runtime::{Builder, Runtime};
use tokio_rustls::TlsConnector;
use tokio_util::io::ReaderStream;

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
    Protocol(String),
}

pub const SESSION_HEADER: &str = "mcp-session-id";
pub const MAX_RESPONSE: usize = 32 * 1024 * 1024;
const PROTOCOL_HEADER: &str = "mcp-protocol-version";
pub(crate) const SCREENSHOT_LIMIT: usize = 5 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoUploadError {
    StorageFull,
    Transfer,
}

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
    body: Bytes,
}

/// Check only the explicitly selected origin. No profile, bearer, session,
/// redirect handling or server-provided text enters the diagnostic.
pub fn probe_hub_health(address: &tether_hub_link::HubAddress) -> Result<(), &'static str> {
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
            let name = ServerName::try_from(url.host().to_owned()).map_err(|_| "Invalid TLS name.")?;
            let connector = tls_connector().map_err(|_| "Cannot initialize system TLS trust.")?;
            let stream = connector.connect(name, stream).await
                .map_err(|_| "TLS failed. Check the hostname, certificate chain, expiry and trust on this machine.")?;
            exchange(stream, request, 4096).await
        } else {
            if !stream.peer_addr().is_ok_and(|peer| peer.ip().is_loopback()) {
                return Err("Plain HTTP requires a loopback peer.");
            }
            exchange(stream, request, 4096).await
        }.map_err(|_| "Invalid or oversized /healthz response.")?;
        if reply.status.is_redirection() {
            return Err(
                "The hub redirected /healthz. Use the final origin and check proxy routing.",
            );
        }
        if reply.status != StatusCode::OK || !reply.hub_marker || reply.body.as_ref() != b"ok\n" {
            return Err("Expected Fleet's /healthz response. Check the hub and proxy routing.");
        }
        Ok(())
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
        if body.len() > 1_048_576 {
            return Err("request exceeds 1 MiB".into());
        }
        self.post_hub_bytes(path, body, "application/json", expected)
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
        self.request_hub(
            Method::POST,
            full(Bytes::from(body)),
            expected,
            HubRequest {
                path,
                mime,
                accept: "application/json",
                limit: 16 * 1024,
                upload_length: None,
                video_chunk: None,
            },
        )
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
            .send(
                Method::POST,
                full(bytes.into()),
                Duration::from_secs(10),
                Some(HubRequest {
                    path,
                    mime: "application/octet-stream",
                    accept: "application/json",
                    limit: 16 * 1024,
                    upload_length: None,
                    video_chunk: Some(sequence),
                }),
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
    }

    fn request_hub(
        &self,
        method: Method,
        body: Payload,
        expected: StatusCode,
        request: HubRequest<'_>,
    ) -> Result<Bytes, String> {
        self.runtime
            .block_on(self.request_hub_async(method, body, expected, request))
    }

    async fn request_hub_async(
        &self,
        method: Method,
        body: Payload,
        expected: StatusCode,
        request: HubRequest<'_>,
    ) -> Result<Bytes, String> {
        let timeout = if request.upload_length.is_some() {
            600
        } else {
            10
        };
        let reply = self
            .send_async(method, body, Duration::from_secs(timeout), Some(request))
            .await
            .map_err(|error| match error {
                RpcError::TimedOut => "request timed out",
                _ => "connection, TLS verification or response failed",
            })?;
        if reply.status != expected {
            return Err(format!("unexpected HTTP status {}", reply.status.as_u16()));
        }
        Ok(reply.body)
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
                .map_err(io)?;
            if let Some(tls) = &self.tls {
                let name = ServerName::try_from(self.url.host().to_owned()).map_err(io)?;
                let stream = tls.connect(name, stream).await.map_err(io)?;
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
        return Ok(Reply {
            hub_marker: false,
            status,
            session: None,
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
        body,
    })
}

fn io(error: impl std::fmt::Display) -> RpcError {
    RpcError::Io(error.to_string())
}

fn tls_connector() -> Result<TlsConnector, RpcError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = rustls_platform_verifier::Verifier::new(provider.clone()).map_err(io)?;
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(io)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

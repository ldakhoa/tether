//! The HTTP transport used by the synchronous CLI. The session ID carries the MCP connection
//! across HTTP requests, including when a proxy uses a different upstream connection each time.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::header::{ACCEPT, AUTHORIZATION, CONNECTION, CONTENT_TYPE, HOST};
use http::{HeaderValue, Method, Request, StatusCode};
use http_body_util::{BodyExt, Full, Limited};
use hyper_util::rt::TokioIo;
use rustls::ClientConfig;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::runtime::{Builder, Runtime};
use tokio_rustls::TlsConnector;

use crate::client::RpcError;
use crate::http_bridge::{MAX_RESPONSE, SESSION_HEADER};
use crate::remote_connect::RemoteUrl;

const PROTOCOL_HEADER: &str = "mcp-protocol-version";

pub(crate) struct HttpClient {
    runtime: Runtime,
    url: RemoteUrl,
    authorization: HeaderValue,
    tls: Option<TlsConnector>,
    session: Option<HeaderValue>,
    protocol: Option<HeaderValue>,
}

impl HttpClient {
    pub(crate) fn new(url: RemoteUrl, authorization: HeaderValue) -> Result<Self, RpcError> {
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

    pub(crate) fn post(&mut self, body: Vec<u8>, timeout: Duration) -> Result<Bytes, RpcError> {
        let (session, body) = self.send(Method::POST, Bytes::from(body), timeout)?;
        if let Some(session) = session {
            self.session = Some(session);
        }
        Ok(body)
    }

    pub(crate) fn set_protocol(&mut self, version: &str) {
        self.protocol = HeaderValue::from_str(version).ok();
    }

    fn send(
        &self,
        method: Method,
        body: Bytes,
        timeout: Duration,
    ) -> Result<(Option<HeaderValue>, Bytes), RpcError> {
        let request = async {
            let mut request = Request::builder()
                .method(method)
                .uri(self.url.mcp_path())
                .header(HOST, self.url.authority())
                .header(AUTHORIZATION, &self.authorization)
                .header(CONNECTION, "close")
                .header(ACCEPT, "application/json, text/event-stream")
                .header(CONTENT_TYPE, "application/json");
            if let Some(session) = &self.session {
                request = request.header(SESSION_HEADER, session);
            }
            if let Some(version) = &self.protocol {
                request = request.header(PROTOCOL_HEADER, version);
            }
            let request = request.body(Full::new(body)).map_err(io)?;
            let stream = TcpStream::connect((self.url.host(), self.url.port()))
                .await
                .map_err(io)?;
            if let Some(tls) = &self.tls {
                let name = ServerName::try_from(self.url.host().to_owned()).map_err(io)?;
                let stream = tls.connect(name, stream).await.map_err(io)?;
                exchange(stream, request).await
            } else {
                exchange(stream, request).await
            }
        };
        self.runtime.block_on(async {
            tokio::time::timeout(timeout, request)
                .await
                .unwrap_or(Err(RpcError::TimedOut))
        })
    }
}

impl Drop for HttpClient {
    fn drop(&mut self) {
        if self.session.is_some() {
            let _ = self.send(Method::DELETE, Bytes::new(), Duration::from_secs(1));
        }
    }
}

async fn exchange(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    request: Request<Full<Bytes>>,
) -> Result<(Option<HeaderValue>, Bytes), RpcError> {
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(io)?;
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(connection);
    let response = sender.send_request(request).await.map_err(io)?;
    let status = response.status();
    if !status.is_success() {
        let detail = match status {
            StatusCode::UNAUTHORIZED => " (check --auth-token or TETHER_AUTH_TOKEN)",
            StatusCode::TOO_MANY_REQUESTS => {
                " (too many failed authorizations; try again in a minute)"
            }
            _ => "",
        };
        return Err(RpcError::Io(format!(
            "remote MCP returned HTTP {status}{detail}"
        )));
    }
    let session = response.headers().get(SESSION_HEADER).cloned();
    let body = Limited::new(response.into_body(), MAX_RESPONSE)
        .collect()
        .await
        .map_err(io)?
        .to_bytes();
    Ok((session, body))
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

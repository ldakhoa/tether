//! The proxy listeners: accepting clients, serving proxy requests, CONNECT tunnels and the
//! setup page.

pub(crate) mod body;
mod forward;
mod io;
mod tunnel;
mod upstream;

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use http::{Method, Response, StatusCode};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::device::DeviceState;
use crate::engine::Inner;
use crate::policy;
use crate::setup;
use body::ProxyBody;
use forward::{bare_host, forward, text_response};
use upstream::{Proto, Target, TlsTarget, Upstream};

/// What every task serving one client connection shares.
#[derive(Clone)]
pub(crate) struct Conn {
    pub inner: Arc<Inner>,
    pub device: Arc<DeviceState>,
    /// The client's address, for the target policy.
    pub client: IpAddr,
    /// Cancelled when the listener stops; ends every task of the connection.
    pub token: CancellationToken,
}

/// Accepts clients on `listener` until `token` is cancelled.
pub(crate) fn spawn_listener(
    inner: Arc<Inner>,
    device: Arc<DeviceState>,
    listener: TcpListener,
    token: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let accepted = tokio::select! {
                _ = token.cancelled() => break,
                accepted = listener.accept() => accepted,
            };
            let (stream, peer) = match accepted {
                Ok(accepted) => accepted,
                Err(_) => {
                    // Usually out of file descriptors; give it a moment.
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            };
            if !policy::is_allowed_client(peer.ip()) {
                drop(stream);
                continue;
            }
            let _ = stream.set_nodelay(true);
            let conn = Conn {
                inner: Arc::clone(&inner),
                device: Arc::clone(&device),
                client: peer.ip().to_canonical(),
                token: token.clone(),
            };
            let token = token.clone();
            tokio::spawn(async move {
                tokio::select! {
                    _ = token.cancelled() => {}
                    _ = serve_proxy(conn, stream) => {}
                }
            });
        }
    })
}

/// Serves a connection made to the proxy port itself: proxy requests, CONNECT and the setup page.
async fn serve_proxy(conn: Conn, stream: TcpStream) {
    let upstreams: Arc<Mutex<HashMap<String, Arc<Upstream>>>> = Arc::default();
    let service = service_fn(move |req| {
        let conn = conn.clone();
        let upstreams = Arc::clone(&upstreams);
        async move { Ok::<_, Infallible>(handle_proxy_request(conn, upstreams, req).await) }
    });
    let _ = hyper::server::conn::http1::Builder::new()
        .preserve_header_case(true)
        .timer(TokioTimer::new())
        .serve_connection(TokioIo::new(stream), service)
        .with_upgrades()
        .await;
}

async fn handle_proxy_request(
    conn: Conn,
    upstreams: Arc<Mutex<HashMap<String, Arc<Upstream>>>>,
    req: http::Request<Incoming>,
) -> Response<ProxyBody> {
    if req.method() == Method::CONNECT {
        return tunnel::handle_connect(conn, req).await;
    }
    let uri = req.uri().clone();
    let (scheme, authority) = match (uri.scheme_str(), uri.authority()) {
        (None, None) => return setup::serve(&conn, &req),
        (Some("http"), Some(authority)) => ("http", authority.clone()),
        (Some("https"), Some(authority)) => ("https", authority.clone()),
        _ => {
            return text_response(
                StatusCode::BAD_REQUEST,
                "Tether's proxy takes http:// and https:// addresses.",
            );
        }
    };
    conn.device.saw_traffic();
    let host = bare_host(authority.as_str());
    let tls = scheme == "https";
    let port = authority.port_u16().unwrap_or(if tls { 443 } else { 80 });
    let key = format!("{scheme}://{host}:{port}");
    let upstream = {
        let mut upstreams = upstreams.lock().unwrap_or_else(|e| e.into_inner());
        let upstream = upstreams.entry(key).or_insert_with(|| {
            let target = Target {
                host: host.clone(),
                port,
                tls: tls.then(|| TlsTarget {
                    server_name: host.clone(),
                    alpn: vec![b"http/1.1".to_vec()],
                }),
            };
            Arc::new(Upstream::lazy(conn.clone(), target, Proto::Http1))
        });
        Arc::clone(upstream)
    };
    forward(&conn, req, scheme, upstream, authority.as_str()).await
}

/// Serves HTTP from a client inside a tunnel (decrypted or plain), sending every request to
/// `upstream`.
pub(crate) async fn serve_client<I>(
    conn: Conn,
    io: I,
    scheme: &'static str,
    default_authority: String,
    upstream: Arc<Upstream>,
    proto: Proto,
) where
    I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let default_authority: Arc<str> = default_authority.into();
    let service = service_fn(move |req| {
        let conn = conn.clone();
        let upstream = Arc::clone(&upstream);
        let default_authority = Arc::clone(&default_authority);
        async move {
            Ok::<_, Infallible>(forward(&conn, req, scheme, upstream, &default_authority).await)
        }
    });
    let io = TokioIo::new(io);
    match proto {
        Proto::Http1 => {
            let _ = hyper::server::conn::http1::Builder::new()
                .preserve_header_case(true)
                .timer(TokioTimer::new())
                .serve_connection(io, service)
                .with_upgrades()
                .await;
        }
        Proto::Http2 => {
            let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                .timer(TokioTimer::new())
                .serve_connection(io, service)
                .await;
        }
    }
}

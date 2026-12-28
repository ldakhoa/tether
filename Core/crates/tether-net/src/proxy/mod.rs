//! The proxy listeners: accepting clients, serving proxy requests, CONNECT tunnels and the
//! setup page.

pub(crate) mod body;
mod forward;
pub(crate) mod gate;
mod io;
mod refuse;
mod shape;
mod tunnel;
mod upstream;

use std::collections::HashMap;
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

use crate::conditions::ConnShape;
use crate::device::DeviceState;
use crate::engine::Inner;
use crate::model::Bind;
use crate::policy;
use crate::setup;
use body::ProxyBody;
use forward::{bare_host, forward, text_response};
use shape::Shaped;
use upstream::{Proto, Target, TlsTarget, Upstream};

/// What every task serving one client connection shares.
#[derive(Clone)]
pub(crate) struct Conn {
    pub inner: Arc<Inner>,
    pub device: Arc<DeviceState>,
    /// Whether the proxy may connect to this Mac's loopback for this client.
    pub reaches_loopback: bool,
    /// The user name and password a client has to send, when the proxy asks for them.
    pub gate: Option<Arc<gate::Gate>>,
    /// Cancelled when the listener stops, or when network conditions drop the connection;
    /// ends every task of the connection.
    pub token: CancellationToken,
    /// The connection as network conditions see it.
    pub shape: Arc<ConnShape>,
}

/// The answer to a request or CONNECT that network conditions failed: the connection is reset
/// instead of answered, the way a dropped network looks to the device.
#[derive(Debug)]
pub(crate) struct Dropped;

impl std::fmt::Display for Dropped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("dropped by network conditions")
    }
}

impl std::error::Error for Dropped {}

/// Accepts clients on `listener` until `token` is cancelled.
pub(crate) fn spawn_listener(
    inner: Arc<Inner>,
    device: Arc<DeviceState>,
    listener: TcpListener,
    bind: Bind,
    gate: Option<Arc<gate::Gate>>,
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
            if let Some(conditions) = device.shaper.refusing_new_connections() {
                // Offline: the connection fails at once, as with no network, once it has said
                // what it was after so the network log can show it.
                tokio::spawn(refuse::refuse_offline(
                    Arc::clone(&inner),
                    Arc::clone(&device),
                    conditions,
                    gate.clone(),
                    stream,
                ));
                continue;
            }
            let _ = stream.set_nodelay(true);
            let token = token.child_token();
            let shape = Arc::new(ConnShape::new(token.clone()));
            device.shaper.register(&shape);
            let stream = Shaped::new(stream, Arc::clone(&device.shaper), Arc::clone(&shape));
            let conn = Conn {
                inner: Arc::clone(&inner),
                device: Arc::clone(&device),
                reaches_loopback: policy::reaches_loopback(bind, peer.ip()),
                gate: gate.clone(),
                token: token.clone(),
                shape,
            };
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
async fn serve_proxy(conn: Conn, stream: Shaped<TcpStream>) {
    let upstreams: Arc<Mutex<HashMap<String, Arc<Upstream>>>> = Arc::default();
    let service = service_fn(move |req| {
        let conn = conn.clone();
        let upstreams = Arc::clone(&upstreams);
        async move { handle_proxy_request(conn, upstreams, req).await }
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
    mut req: http::Request<Incoming>,
) -> Result<Response<ProxyBody>, Dropped> {
    let uri = req.uri().clone();
    // Everything but the setup page (a request to the proxy itself) goes somewhere through
    // this Mac, so it needs the password when there is one.
    let to_the_proxy =
        req.method() != Method::CONNECT && uri.scheme_str().is_none() && uri.authority().is_none();
    if let Some(gate) = conn.gate.as_ref().filter(|_| !to_the_proxy) {
        if !gate.admits(req.headers()) {
            return Ok(gate::ask());
        }
        // The password is for the proxy: it is neither recorded nor sent on.
        req.headers_mut().remove(http::header::PROXY_AUTHORIZATION);
    }
    if req.method() == Method::CONNECT {
        return tunnel::handle_connect(conn, req).await;
    }
    let (scheme, authority) = match (uri.scheme_str(), uri.authority()) {
        (None, None) => return Ok(setup::serve(&conn, &req)),
        (Some("http"), Some(authority)) => ("http", authority.clone()),
        (Some("https"), Some(authority)) => ("https", authority.clone()),
        _ => {
            return Ok(text_response(
                StatusCode::BAD_REQUEST,
                "Tether's proxy takes http:// and https:// addresses.",
            ));
        }
    };
    conn.device.saw_traffic();
    let host = bare_host(authority.as_str());
    // One proxy connection can carry requests to several hosts, one after another; the
    // bandwidth limit follows the host of the request being served.
    conn.shape.set_host(&host);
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
        async move { forward(&conn, req, scheme, upstream, &default_authority).await }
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

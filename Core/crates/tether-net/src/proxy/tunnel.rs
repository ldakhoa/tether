//! CONNECT: intercepting TLS, serving plain HTTP inside the tunnel, or passing bytes through.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use http::{Response, StatusCode};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use rustls::ServerConfig;
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::time::timeout;
use tokio_rustls::LazyConfigAcceptor;

use super::body::{ProxyBody, empty};
use super::forward::{bare_host, text_response};
use super::io::{Rewind, Sniffed, classify, splice};
use super::upstream::{self, HANDSHAKE_TIMEOUT, Proto, Target, TlsTarget, Upstream};
use super::{Conn, Dropped, serve_client};
use crate::model::{Request, RequestKind, RequestState};
use crate::policy;
use crate::store::Store;

/// How long to wait for a client's first bytes before treating the tunnel as opaque (some
/// protocols wait for the server to speak first).
const SNIFF_TIMEOUT: Duration = Duration::from_secs(3);

/// Answers a CONNECT request and handles the tunnel it opens. Fails with [`Dropped`] when
/// network conditions fail the tunnel; the connection is then reset.
pub(crate) async fn handle_connect(
    conn: Conn,
    mut req: http::Request<Incoming>,
) -> Result<Response<ProxyBody>, Dropped> {
    let Some(authority) = req.uri().authority().cloned() else {
        return Ok(text_response(
            StatusCode::BAD_REQUEST,
            "CONNECT needs a host and port.",
        ));
    };
    let host = bare_host(authority.as_str());
    let port = authority.port_u16().unwrap_or(443);
    conn.device.saw_traffic();
    // The rest of this connection is the tunnel, so its bandwidth follows this host.
    conn.shape.set_host(&host);
    let conditions = conn.device.shaper.for_host(&host);
    let note = conditions.as_ref().map(|c| c.note(c.latency));
    if let Some(conditions) = &conditions {
        if let Some(refusal) = conn.device.shaper.refusal(conditions) {
            let id = record_tunnel(
                &conn,
                &host,
                port,
                RequestState::Failed(refusal.reason(conditions)),
            );
            conn.inner.store.update(id, |r| r.conditions = note.clone());
            conn.shape.reset();
            return Err(Dropped);
        }
        // Latency is added once per tunnel, before it opens, standing in for the round trips
        // of setting up a connection. Requests read inside the tunnel get their own.
        if !conditions.latency.is_zero() {
            tokio::time::sleep(conditions.latency).await;
        }
    }
    let on_upgrade = hyper::upgrade::on(&mut req);

    let pass_through = policy::matches_suffix(&host, &conn.inner.config.pass_through_suffixes)
        || conn.device.is_pinned(&host);
    if pass_through {
        let id = record_tunnel(&conn, &host, port, RequestState::Pending);
        if note.is_some() {
            conn.inner.store.update(id, |r| r.conditions = note.clone());
        }
        let server = match upstream::connect_tcp(&conn, &host, port).await {
            Ok(server) => server,
            Err(reason) => {
                finish(&conn, id, RequestState::Failed(reason.clone()));
                return Ok(text_response(StatusCode::BAD_GATEWAY, &reason));
            }
        };
        mark_connected(&conn, id);
        tokio::spawn(async move {
            let token = conn.token.clone();
            let work = async {
                match on_upgrade.await {
                    Ok(client) => {
                        let (up, down) = splice(TokioIo::new(client), server).await;
                        finish_tunnel(&conn, id, up, down);
                    }
                    Err(_) => finish(
                        &conn,
                        id,
                        RequestState::Failed("The device closed the tunnel.".into()),
                    ),
                }
            };
            tokio::select! {
                _ = token.cancelled() => {}
                _ = work => {}
            }
        });
        return Ok(Response::new(empty()));
    }

    tokio::spawn(async move {
        let token = conn.token.clone();
        let work = async {
            if let Ok(client) = on_upgrade.await {
                inspect_tunnel(conn.clone(), TokioIo::new(client), host, port, note).await;
            }
        };
        tokio::select! {
            _ = token.cancelled() => {}
            _ = work => {}
        }
    });
    Ok(Response::new(empty()))
}

/// Looks at the client's first bytes and handles the tunnel accordingly.
async fn inspect_tunnel<I>(conn: Conn, mut io: I, host: String, port: u16, note: Option<String>)
where
    I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut first = Vec::new();
    let sniffed = timeout(SNIFF_TIMEOUT, async {
        loop {
            if let Some(kind) = classify(&first) {
                return Some(kind);
            }
            let mut chunk = [0u8; 4096];
            match io.read(&mut chunk).await {
                Ok(0) | Err(_) => return None,
                Ok(n) => first.extend_from_slice(&chunk[..n]),
            }
        }
    })
    .await;
    let kind = match sniffed {
        Ok(Some(kind)) => kind,
        // The client hung up before saying anything.
        Ok(None) => return,
        Err(_) => Sniffed::Other,
    };
    let io = Rewind::new(first, io);
    match kind {
        Sniffed::Tls => intercept_tls(conn, io, host, port).await,
        Sniffed::Http => {
            let target = Target {
                host: host.clone(),
                port,
                tls: None,
            };
            let upstream = Arc::new(Upstream::lazy(conn.clone(), target, Proto::Http1));
            let authority = authority_for("http", &host, port);
            serve_client(conn, io, "http", authority, upstream, Proto::Http1).await;
        }
        Sniffed::Other => opaque_tunnel(conn, io, host, port, note).await,
    }
}

/// Passes the bytes through unread, recording a `tunnel` entry.
async fn opaque_tunnel<I>(conn: Conn, client: I, host: String, port: u16, note: Option<String>)
where
    I: AsyncRead + AsyncWrite + Unpin,
{
    let id = record_tunnel(&conn, &host, port, RequestState::Pending);
    if note.is_some() {
        conn.inner.store.update(id, |r| r.conditions = note);
    }
    let server = match upstream::connect_tcp(&conn, &host, port).await {
        Ok(server) => server,
        Err(reason) => return finish(&conn, id, RequestState::Failed(reason)),
    };
    mark_connected(&conn, id);
    let (up, down) = splice(client, server).await;
    finish_tunnel(&conn, id, up, down);
}

/// Hands out one certificate whatever the client asks for.
#[derive(Debug)]
struct OneCert(Arc<CertifiedKey>);

impl ResolvesServerCert for OneCert {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(Arc::clone(&self.0))
    }
}

/// Reads the ClientHello, connects to the server offering the same protocols, then finishes
/// the client's handshake with a certificate for the host and the protocol the server chose.
async fn intercept_tls<I>(conn: Conn, io: I, host: String, port: u16)
where
    I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let acceptor = LazyConfigAcceptor::new(rustls::server::Acceptor::default(), io);
    let Ok(Ok(start)) = timeout(HANDSHAKE_TIMEOUT, acceptor).await else {
        // Not a TLS handshake after all, or the client went away.
        return;
    };
    let hello = start.client_hello();
    let sni = hello.server_name().map(|s| s.to_ascii_lowercase());
    let client_alpn: Option<Vec<Vec<u8>>> =
        hello.alpn().map(|list| list.map(<[u8]>::to_vec).collect());
    let offered: Vec<Vec<u8>> = client_alpn
        .iter()
        .flatten()
        .filter(|p| p.as_slice() == b"h2" || p.as_slice() == b"http/1.1")
        .cloned()
        .collect();
    let name = sni.unwrap_or_else(|| host.clone());
    let target = Target {
        host: host.clone(),
        port,
        tls: Some(TlsTarget {
            server_name: name.clone(),
            alpn: offered.clone(),
        }),
    };

    let first = upstream::connect(&conn, &target).await;
    let proto = match &first {
        Ok((_, proto)) => *proto,
        Err(_) if offered.is_empty() || offered.iter().any(|p| p == b"http/1.1") => Proto::Http1,
        Err(_) => Proto::Http2,
    };

    let authority = match conn.inner.authority() {
        Ok(authority) => authority,
        Err(e) => {
            record_tunnel(&conn, &host, port, RequestState::Failed(e.to_string()));
            return;
        }
    };
    let leaf = match authority.leaf(&name) {
        Ok(leaf) => leaf,
        Err(e) => {
            let reason = format!("Tether couldn't make a certificate for {name}: {e}");
            record_tunnel(&conn, &host, port, RequestState::Failed(reason));
            return;
        }
    };
    let Ok(builder) = ServerConfig::builder_with_provider(Arc::clone(&conn.inner.provider))
        .with_safe_default_protocol_versions()
    else {
        return;
    };
    let mut config = builder
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(OneCert(leaf)));
    if offered.iter().any(|p| p.as_slice() == proto.alpn()) {
        config.alpn_protocols = vec![proto.alpn().to_vec()];
    }

    let tls = match timeout(HANDSHAKE_TIMEOUT, start.into_stream(Arc::new(config))).await {
        Ok(Ok(tls)) => tls,
        _ => {
            conn.device.handshake_refused(&host);
            record_tunnel(
                &conn,
                &host,
                port,
                RequestState::Failed(format!(
                    "The device refused Tether's certificate for {host}. Trust Tether's root certificate on the device, or the app pins its own."
                )),
            );
            return;
        }
    };
    conn.device.handshake_accepted(&host);

    let upstream = Arc::new(Upstream::with_first(
        conn.clone(),
        target,
        proto,
        first.map(|(sender, _)| sender),
    ));
    let authority = authority_for("https", &name, port);
    serve_client(conn, tls, "https", authority, upstream, proto).await;
}

/// "host" or "host:port" as a URL shows it, leaving out the scheme's default port.
fn authority_for(scheme: &str, host: &str, port: u16) -> String {
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    match (scheme, port) {
        ("https", 443) | ("http", 80) => host,
        _ => format!("{host}:{port}"),
    }
}

fn tunnel_url(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("https://[{host}]:{port}")
    } else {
        format!("https://{host}:{port}")
    }
}

fn record_tunnel(conn: &Conn, host: &str, port: u16, state: RequestState) -> u64 {
    insert_tunnel(&conn.inner.store, &conn.device.id, host, port, state)
}

/// Records a tunnel to `host:port` made by `device_id`.
pub(super) fn insert_tunnel(
    store: &Store,
    device_id: &str,
    host: &str,
    port: u16,
    state: RequestState,
) -> u64 {
    let now = SystemTime::now();
    let finished = state.is_finished().then_some(now);
    store.insert(Request {
        id: 0,
        device_id: device_id.to_owned(),
        kind: RequestKind::Tunnel,
        state,
        method: "CONNECT".into(),
        url: tunnel_url(host, port),
        host: host.to_owned(),
        http_version: None,
        request_headers: Vec::new(),
        request_body_size: 0,
        status: None,
        response_headers: Vec::new(),
        response_body_size: 0,
        started_at: now,
        responded_at: None,
        finished_at: finished,
        conditions: None,
    })
}

fn mark_connected(conn: &Conn, id: u64) {
    conn.inner.store.update(id, |r| {
        r.state = RequestState::Receiving;
        r.responded_at = Some(SystemTime::now());
    });
}

fn finish(conn: &Conn, id: u64, state: RequestState) {
    conn.inner.store.update(id, |r| {
        r.state = state;
        r.finished_at = Some(SystemTime::now());
    });
}

fn finish_tunnel(conn: &Conn, id: u64, up: u64, down: u64) {
    conn.inner.store.update(id, |r| {
        r.request_body_size = up;
        r.response_body_size = down;
        r.state = RequestState::Completed;
        r.finished_at = Some(SystemTime::now());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorities_leave_out_default_ports() {
        assert_eq!(authority_for("https", "a.com", 443), "a.com");
        assert_eq!(authority_for("https", "a.com", 8443), "a.com:8443");
        assert_eq!(authority_for("http", "::1", 80), "[::1]");
        assert_eq!(tunnel_url("::1", 443), "https://[::1]:443");
    }
}

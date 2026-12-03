//! Connections from the proxy to servers.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use hyper::client::conn::{http1, http2};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls_pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;

use super::Conn;
use super::body::ProxyBody;
use crate::policy;

pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
pub(crate) const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);

/// The HTTP version spoken on a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Proto {
    Http1,
    Http2,
}

impl Proto {
    pub fn alpn(self) -> &'static [u8] {
        match self {
            Proto::Http1 => b"http/1.1",
            Proto::Http2 => b"h2",
        }
    }
}

/// Where requests go: a host and port, over TLS or not.
#[derive(Clone, Debug)]
pub(crate) struct Target {
    pub host: String,
    pub port: u16,
    pub tls: Option<TlsTarget>,
}

#[derive(Clone, Debug)]
pub(crate) struct TlsTarget {
    /// The name the server's certificate must carry (the client's SNI when it sent one).
    pub server_name: String,
    /// The protocols to offer, in order.
    pub alpn: Vec<Vec<u8>>,
}

/// A ready HTTP connection to a server.
pub(crate) enum Sender {
    Http1(http1::SendRequest<ProxyBody>),
    Http2(http2::SendRequest<ProxyBody>),
}

/// Opens a TCP connection to `host:port`, if the policy lets this client reach it.
pub(crate) async fn connect_tcp(conn: &Conn, host: &str, port: u16) -> Result<TcpStream, String> {
    let addrs: Vec<SocketAddr> = match host.parse::<IpAddr>() {
        Ok(ip) => vec![SocketAddr::new(ip, port)],
        Err(_) => match timeout(CONNECT_TIMEOUT, tokio::net::lookup_host((host, port))).await {
            Ok(Ok(addrs)) => addrs.collect(),
            Ok(Err(_)) => return Err(format!("Couldn't find the server {host}.")),
            Err(_) => return Err(format!("Looking up {host} took too long.")),
        },
    };
    if addrs.is_empty() {
        return Err(format!("Couldn't find the server {host}."));
    }
    let allowed: Vec<SocketAddr> = addrs
        .into_iter()
        .filter(|a| policy::is_allowed_target(conn.client, a.ip()))
        .collect();
    if allowed.is_empty() {
        return Err(format!(
            "Tether doesn't let devices on the network reach {host}, which is this Mac's own loopback address."
        ));
    }
    let mut last = None;
    for addr in allowed {
        match timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => {
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Ok(Err(e)) => last = Some(e),
            Err(_) => last = Some(io::Error::new(io::ErrorKind::TimedOut, "timed out")),
        }
    }
    Err(describe_connect_error(host, port, last))
}

fn describe_connect_error(host: &str, port: u16, error: Option<io::Error>) -> String {
    match error {
        Some(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
            format!("The server {host}:{port} refused the connection.")
        }
        Some(e) if e.kind() == io::ErrorKind::TimedOut => format!(
            "The server {host}:{port} didn't answer within {} seconds.",
            CONNECT_TIMEOUT.as_secs()
        ),
        Some(e) => format!("Couldn't connect to {host}:{port}: {e}."),
        None => format!("Couldn't connect to {host}:{port}."),
    }
}

/// Opens a TLS connection to the target and returns it with the protocol the server chose.
pub(crate) async fn connect_tls(
    conn: &Conn,
    tcp: TcpStream,
    tls: &TlsTarget,
) -> Result<(tokio_rustls::client::TlsStream<TcpStream>, Option<Vec<u8>>), String> {
    let mut config = (*conn.inner.upstream_tls).clone();
    config.alpn_protocols = tls.alpn.clone();
    let name = ServerName::try_from(tls.server_name.clone())
        .map_err(|_| format!("\"{}\" is not a valid server name.", tls.server_name))?;
    let connector = TlsConnector::from(Arc::new(config));
    match timeout(HANDSHAKE_TIMEOUT, connector.connect(name, tcp)).await {
        Ok(Ok(stream)) => {
            let alpn = stream.get_ref().1.alpn_protocol().map(<[u8]>::to_vec);
            Ok((stream, alpn))
        }
        Ok(Err(e)) => Err(describe_tls_error(&tls.server_name, &e)),
        Err(_) => Err(format!(
            "The secure connection to {} didn't finish within {} seconds.",
            tls.server_name,
            HANDSHAKE_TIMEOUT.as_secs()
        )),
    }
}

fn describe_tls_error(server: &str, error: &io::Error) -> String {
    let tls = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>());
    match tls {
        Some(rustls::Error::InvalidCertificate(reason)) => {
            format!("The certificate of {server} isn't trusted: {reason}.")
        }
        Some(other) => format!("The secure connection to {server} failed: {other}."),
        None if error.kind() == io::ErrorKind::UnexpectedEof => {
            format!("{server} closed the connection during the secure handshake.")
        }
        None => format!("The secure connection to {server} failed: {error}."),
    }
}

/// Opens an HTTP connection to the target: TCP, TLS when the target has it, then HTTP/1.1 or
/// HTTP/2 as ALPN decided.
pub(crate) async fn connect(conn: &Conn, target: &Target) -> Result<(Sender, Proto), String> {
    let tcp = connect_tcp(conn, &target.host, target.port).await?;
    match &target.tls {
        None => Ok((handshake(conn, tcp, Proto::Http1).await?, Proto::Http1)),
        Some(tls) => {
            let (stream, alpn) = connect_tls(conn, tcp, tls).await?;
            let proto = if alpn.as_deref() == Some(b"h2") {
                Proto::Http2
            } else {
                Proto::Http1
            };
            Ok((handshake(conn, stream, proto).await?, proto))
        }
    }
}

async fn handshake<I>(conn: &Conn, io: I, proto: Proto) -> Result<Sender, String>
where
    I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let token = conn.token.clone();
    match proto {
        Proto::Http1 => {
            let (sender, connection) = http1::Builder::new()
                .preserve_header_case(true)
                .handshake(TokioIo::new(io))
                .await
                .map_err(|e| format!("The server's HTTP/1.1 handshake failed: {e}."))?;
            tokio::spawn(async move {
                tokio::select! {
                    _ = token.cancelled() => {}
                    _ = connection.with_upgrades() => {}
                }
            });
            Ok(Sender::Http1(sender))
        }
        Proto::Http2 => {
            let (sender, connection) = http2::Builder::new(TokioExecutor::new())
                .handshake(TokioIo::new(io))
                .await
                .map_err(|e| format!("The server's HTTP/2 handshake failed: {e}."))?;
            tokio::spawn(async move {
                tokio::select! {
                    _ = token.cancelled() => {}
                    _ = connection => {}
                }
            });
            Ok(Sender::Http2(sender))
        }
    }
}

/// The server side of one client connection: connected on demand, reconnected when the server
/// closes it, always speaking the protocol the client connection was set up with.
pub(crate) struct Upstream {
    conn: Conn,
    target: Target,
    proto: Proto,
    slot: tokio::sync::Mutex<Slot>,
}

#[derive(Default)]
struct Slot {
    sender: Option<Sender>,
    /// Why the first connection failed, answered to the first request instead of trying again.
    first_failure: Option<String>,
}

impl Upstream {
    /// Connects when the first request comes.
    pub fn lazy(conn: Conn, target: Target, proto: Proto) -> Self {
        Self {
            conn,
            target,
            proto,
            slot: tokio::sync::Mutex::default(),
        }
    }

    /// Starts from a connection (or failure) made while setting up the client connection.
    pub fn with_first(
        conn: Conn,
        target: Target,
        proto: Proto,
        first: Result<Sender, String>,
    ) -> Self {
        let slot = match first {
            Ok(sender) => Slot {
                sender: Some(sender),
                first_failure: None,
            },
            Err(reason) => Slot {
                sender: None,
                first_failure: Some(reason),
            },
        };
        Self {
            conn,
            target,
            proto,
            slot: tokio::sync::Mutex::new(slot),
        }
    }

    /// A connection ready for one request. An HTTP/1.1 connection is lent out and comes back
    /// through [`Upstream::give_back`]; HTTP/2 connections are shared.
    pub async fn take(&self) -> Result<Sender, String> {
        let mut slot = self.slot.lock().await;
        if let Some(reason) = slot.first_failure.take() {
            return Err(reason);
        }
        match slot.sender.take() {
            Some(Sender::Http2(sender)) if !sender.is_closed() => {
                slot.sender = Some(Sender::Http2(sender.clone()));
                return Ok(Sender::Http2(sender));
            }
            Some(Sender::Http1(mut sender)) if !sender.is_closed() => {
                if sender.ready().await.is_ok() {
                    return Ok(Sender::Http1(sender));
                }
            }
            _ => {}
        }
        let mut target = self.target.clone();
        if let Some(tls) = &mut target.tls {
            tls.alpn = match self.proto {
                Proto::Http2 => vec![b"h2".to_vec()],
                Proto::Http1 => vec![b"http/1.1".to_vec()],
            };
        }
        let (sender, proto) = connect(&self.conn, &target).await?;
        if proto != self.proto {
            return Err(format!(
                "{} stopped offering HTTP/2 on a new connection.",
                self.target.host
            ));
        }
        if let Sender::Http2(shared) = &sender {
            slot.sender = Some(Sender::Http2(shared.clone()));
        }
        Ok(sender)
    }

    /// Returns a lent HTTP/1.1 connection for the next request.
    pub async fn give_back(&self, sender: Sender) {
        if let Sender::Http1(_) = sender {
            let mut slot = self.slot.lock().await;
            if slot.sender.is_none() {
                slot.sender = Some(sender);
            }
        }
    }
}

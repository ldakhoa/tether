//! Test origins, clients and engines for the proxy tests.

#![allow(dead_code)]

use std::convert::Infallible;
use std::io::Write as _;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http::{HeaderMap, HeaderValue, Request as HttpRequest, Response, StatusCode};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, SanType,
};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use tether_net::{Bind, Engine, EngineConfig, Request};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub type TestBody = BoxBody<Bytes, Infallible>;

pub fn full(bytes: impl Into<Bytes>) -> TestBody {
    Full::new(bytes.into()).boxed()
}

// MARK: Certificates

/// A test root and a server certificate for localhost and 127.0.0.1 signed by it.
pub struct Pki {
    pub root_der: CertificateDer<'static>,
    pub server_chain: Vec<CertificateDer<'static>>,
    pub server_key: Vec<u8>,
}

fn now() -> time::OffsetDateTime {
    time::OffsetDateTime::now_utc()
}

pub fn pki(name: &str) -> Pki {
    let root_key = KeyPair::generate().unwrap();
    let mut root = CertificateParams::default();
    root.distinguished_name
        .push(DnType::CommonName, format!("{name} Test Root"));
    root.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    root.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    root.not_before = now() - time::Duration::days(1);
    root.not_after = now() + time::Duration::days(30);
    let root_cert = root.self_signed(&root_key).unwrap();
    let issuer = Issuer::new(root, root_key);

    let key = KeyPair::generate().unwrap();
    let mut leaf = CertificateParams::default();
    leaf.distinguished_name
        .push(DnType::CommonName, "localhost");
    leaf.subject_alt_names = vec![
        SanType::DnsName("localhost".try_into().unwrap()),
        SanType::IpAddress("127.0.0.1".parse().unwrap()),
    ];
    leaf.is_ca = IsCa::ExplicitNoCa;
    leaf.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    leaf.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    leaf.not_before = now() - time::Duration::days(1);
    leaf.not_after = now() + time::Duration::days(30);
    let leaf_cert = leaf.signed_by(&key, &issuer).unwrap();
    Pki {
        root_der: root_cert.der().clone(),
        server_chain: vec![leaf_cert.der().clone()],
        server_key: key.serialize_der(),
    }
}

// MARK: Origins

/// An origin's routes, the same over every protocol.
async fn route(req: HttpRequest<Incoming>) -> Result<Response<TestBody>, Infallible> {
    let path = req.uri().path().to_owned();
    let query = req.uri().query().unwrap_or("").to_owned();
    let version = format!("{:?}", req.version());
    let method = req.method().to_string();
    let host = req
        .headers()
        .get("host")
        .and_then(|h| h.to_str().ok())
        .map(str::to_owned)
        .or_else(|| req.uri().authority().map(|a| a.to_string()))
        .unwrap_or_default();
    let mut response = match path.as_str() {
        "/echo" => {
            let body = req.into_body().collect().await.unwrap().to_bytes();
            let mut r = Response::new(full(body));
            r.headers_mut()
                .insert("content-type", HeaderValue::from_static("text/plain"));
            r
        }
        "/gzip" => {
            let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            e.write_all(&b"hello gzip ".repeat(100)).unwrap();
            let mut r = Response::new(full(e.finish().unwrap()));
            r.headers_mut()
                .insert("content-encoding", HeaderValue::from_static("gzip"));
            r.headers_mut()
                .insert("content-type", HeaderValue::from_static("text/plain"));
            r
        }
        "/br" => {
            let mut out = Vec::new();
            {
                let mut w = brotli::CompressorWriter::new(&mut out, 4096, 5, 22);
                w.write_all(&b"hello brotli ".repeat(100)).unwrap();
            }
            let mut r = Response::new(full(out));
            r.headers_mut()
                .insert("content-encoding", HeaderValue::from_static("br"));
            r
        }
        "/chunked" => {
            let (mut tx, body) = http_body_util::channel::Channel::<Bytes, Infallible>::new(4);
            tokio::spawn(async move {
                for i in 0..5 {
                    let _ = tx.send_data(Bytes::from(format!("chunk{i};"))).await;
                }
            });
            Response::new(body.boxed())
        }
        "/big" => {
            let n: usize = query
                .strip_prefix("n=")
                .and_then(|n| n.parse().ok())
                .unwrap_or(1000);
            let data: Vec<u8> = (0..n).map(|i| (i % 251) as u8).collect();
            Response::new(full(data))
        }
        "/slow" => {
            let (mut tx, body) = http_body_util::channel::Channel::<Bytes, Infallible>::new(1);
            tokio::spawn(async move {
                for part in ["first\n", "second\n", "third\n"] {
                    if tx.send_data(Bytes::from(part)).await.is_err() {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(700)).await;
                }
            });
            Response::new(body.boxed())
        }
        "/trailers" => {
            let (mut tx, body) = http_body_util::channel::Channel::<Bytes, Infallible>::new(2);
            tokio::spawn(async move {
                let _ = tx.send_data(Bytes::from_static(b"payload")).await;
                let mut trailers = HeaderMap::new();
                trailers.insert("grpc-status", HeaderValue::from_static("0"));
                trailers.insert("grpc-message", HeaderValue::from_static("fine"));
                let _ = tx.send_trailers(trailers).await;
            });
            Response::new(body.boxed())
        }
        "/hang" => {
            let (tx, body) = http_body_util::channel::Channel::<Bytes, Infallible>::new(1);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(60)).await;
                drop(tx);
            });
            Response::new(body.boxed())
        }
        _ => {
            let mut r = Response::new(full("not found"));
            *r.status_mut() = StatusCode::NOT_FOUND;
            r
        }
    };
    let h = response.headers_mut();
    h.insert("x-version", HeaderValue::from_str(&version).unwrap());
    h.insert("x-method", HeaderValue::from_str(&method).unwrap());
    h.insert("x-host", HeaderValue::from_str(&host).unwrap());
    Ok(response)
}

/// A plain HTTP/1.1 origin on 127.0.0.1.
pub async fn http_origin() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service_fn(route))
                    .await;
            });
        }
    });
    addr
}

/// An HTTPS origin on 127.0.0.1 offering `alpn` and serving HTTP/2 or HTTP/1.1 as negotiated.
pub async fn tls_origin(pki: &Pki, alpn: &[&[u8]]) -> SocketAddr {
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        pki.server_chain.clone(),
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pki.server_key.clone())),
    )
    .unwrap();
    config.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(stream).await else {
                    return;
                };
                let h2 = tls.get_ref().1.alpn_protocol() == Some(b"h2");
                if h2 {
                    let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(tls), service_fn(route))
                        .await;
                } else {
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(tls), service_fn(route))
                        .await;
                }
            });
        }
    });
    addr
}

/// A WebSocket echo origin, plain or over TLS.
pub async fn ws_origin(pki: Option<&Pki>) -> SocketAddr {
    let acceptor = pki.map(|pki| {
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            pki.server_chain.clone(),
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pki.server_key.clone())),
        )
        .unwrap();
        tokio_rustls::TlsAcceptor::from(Arc::new(config))
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                match acceptor {
                    Some(acceptor) => {
                        if let Ok(tls) = acceptor.accept(stream).await {
                            echo_ws(tls).await;
                        }
                    }
                    None => echo_ws(stream).await,
                }
            });
        }
    });
    addr
}

async fn echo_ws<S>(stream: S)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
        return;
    };
    while let Some(Ok(message)) = ws.next().await {
        if message.is_text() || message.is_binary() {
            if ws.send(message).await.is_err() {
                return;
            }
        } else if message.is_close() {
            return;
        }
    }
}

/// Sends one text message and returns the echo.
pub async fn ws_round_trip<S>(ws: &mut tokio_tungstenite::WebSocketStream<S>, text: &str) -> String
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    ws.send(tokio_tungstenite::tungstenite::Message::text(text))
        .await
        .unwrap();
    loop {
        let message = ws.next().await.unwrap().unwrap();
        if message.is_text() {
            return message.into_text().unwrap().to_string();
        }
    }
}

// MARK: Engines

pub struct Harness {
    pub engine: Engine,
    pub port: u16,
    pub device: String,
    pub dir: PathBuf,
}

impl Harness {
    /// Tether's root, for clients that trust it.
    pub fn tether_root(&self) -> CertificateDer<'static> {
        CertificateDer::from(self.engine.root_certificate_der().unwrap())
    }

    /// The device's requests exported as HAR, parsed.
    pub fn har(&self, ids: Option<&[u64]>) -> serde_json::Value {
        let file = self.dir.join("export.har");
        let count = self.engine.export_har(&self.device, ids, &file).unwrap();
        let har: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(har["log"]["entries"].as_array().unwrap().len(), count);
        har
    }

    /// Waits until a recorded request matches.
    pub async fn wait_for(&self, what: &str, pred: impl Fn(&Request) -> bool) -> Request {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(r) = self.engine.requests(&self.device).into_iter().find(&pred) {
                return r;
            }
            if Instant::now() > deadline {
                panic!(
                    "timed out waiting for {what}; recorded: {:#?}",
                    self.engine.requests(&self.device)
                );
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

pub async fn harness(name: &str, pki: &Pki, change: impl FnOnce(&mut EngineConfig)) -> Harness {
    let dir = tether_scratch::path(name);
    let mut config = EngineConfig::new(&dir);
    config.extra_root_certificates = vec![pki.root_der.to_vec()];
    change(&mut config);
    let engine = Engine::new(config).unwrap();
    let device = format!("{name}-device");
    // Any free port, so tests running side by side do not race for the same ones.
    let port = engine
        .start_with_port(&device, Bind::Loopback, Some(0))
        .await
        .unwrap();
    Harness {
        engine,
        port,
        device,
        dir,
    }
}

// MARK: Clients

/// An HTTP/1.1 connection to the proxy itself, for absolute-form requests.
pub async fn proxy_client(port: u16) -> hyper::client::conn::http1::SendRequest<TestBody> {
    let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let (sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .unwrap();
    tokio::spawn(conn.with_upgrades());
    sender
}

/// Opens a CONNECT tunnel through the proxy and returns the stream once it answered 200.
pub async fn connect_tunnel(port: u16, authority: &str) -> TcpStream {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    stream
        .write_all(format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let head = read_head(&mut stream).await;
    assert!(
        head.starts_with("HTTP/1.1 200"),
        "CONNECT answered {head:?}"
    );
    stream
}

/// Reads a response head byte by byte, leaving the rest unread.
pub async fn read_head<S: tokio::io::AsyncRead + Unpin>(stream: &mut S) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0u8; 1];
        if stream.read(&mut byte).await.unwrap() == 0 {
            break;
        }
        head.push(byte[0]);
    }
    String::from_utf8_lossy(&head).into_owned()
}

pub fn client_tls(roots: &[CertificateDer<'static>], alpn: &[&[u8]]) -> tokio_rustls::TlsConnector {
    let mut store = rustls::RootCertStore::empty();
    for root in roots {
        store.add(root.clone()).unwrap();
    }
    let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(store)
    .with_no_client_auth();
    config.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    tokio_rustls::TlsConnector::from(Arc::new(config))
}

/// TLS through a CONNECT tunnel.
pub async fn tls_through(
    port: u16,
    authority: &str,
    server_name: &str,
    roots: &[CertificateDer<'static>],
    alpn: &[&[u8]],
) -> std::io::Result<tokio_rustls::client::TlsStream<TcpStream>> {
    let stream = connect_tunnel(port, authority).await;
    let name = ServerName::try_from(server_name.to_owned()).unwrap();
    client_tls(roots, alpn).connect(name, stream).await
}

pub enum Client {
    H1(hyper::client::conn::http1::SendRequest<TestBody>),
    H2(hyper::client::conn::http2::SendRequest<TestBody>),
}

impl Client {
    pub async fn send(&mut self, req: HttpRequest<TestBody>) -> Response<Incoming> {
        match self {
            Client::H1(s) => s.send_request(req).await.unwrap(),
            Client::H2(s) => s.send_request(req).await.unwrap(),
        }
    }
}

/// An HTTPS client through the proxy, and the protocol it negotiated.
pub async fn https_client(
    port: u16,
    authority: &str,
    server_name: &str,
    roots: &[CertificateDer<'static>],
    alpn: &[&[u8]],
) -> (Client, Option<Vec<u8>>) {
    let tls = tls_through(port, authority, server_name, roots, alpn)
        .await
        .unwrap();
    let negotiated = tls.get_ref().1.alpn_protocol().map(<[u8]>::to_vec);
    let client = if negotiated.as_deref() == Some(b"h2") {
        let (sender, conn) =
            hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(tls))
                .await
                .unwrap();
        tokio::spawn(conn);
        Client::H2(sender)
    } else {
        let (sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .unwrap();
        tokio::spawn(conn);
        Client::H1(sender)
    };
    (client, negotiated)
}

/// A request for an HTTPS client: absolute URI for HTTP/2, origin-form plus Host for HTTP/1.1.
pub fn https_request(
    client: &Client,
    method: &str,
    authority: &str,
    path: &str,
    body: &[u8],
) -> HttpRequest<TestBody> {
    let builder = HttpRequest::builder().method(method);
    let builder = match client {
        Client::H2(_) => builder
            .uri(format!("https://{authority}{path}"))
            .version(http::Version::HTTP_2),
        Client::H1(_) => builder.uri(path).header("host", authority),
    };
    builder.body(full(body.to_vec())).unwrap()
}

pub async fn body_bytes(response: Response<Incoming>) -> Bytes {
    response.into_body().collect().await.unwrap().to_bytes()
}

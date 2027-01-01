//! Optional local page for the Android-only host. One ephemeral host identity per run.
mod control;
mod page;
mod touches;
mod upload;
mod video;
use super::android::Instance;
pub use control::Control;
use futures_util::{SinkExt, StreamExt};
use http_body_util::Full;
use hyper::{
    Request, Response, StatusCode,
    body::{Bytes, Incoming},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use std::{
    collections::HashMap,
    convert::Infallible,
    io::Write,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tether_android_host::AndroidHost;
use tether_core::tools::ToolHost;
use tether_remote::{
    HostConnection, HostEvent, PairingGate, VersionRange,
    connection::{HostConfig, TrustedClient},
};
use tokio::{net::TcpListener, sync::Semaphore, time::timeout};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, handshake::derive_accept_key, protocol::Role},
};
use tokio_util::sync::CancellationToken;

type Sockets = WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>;
type Body = Full<Bytes>;
type Devices = HashMap<String, Arc<AndroidHost>>;
const TIMEOUT: Duration = Duration::from_secs(12);
// Keep direct control for the one paired browser. Version 16 also carries
// device registrations, independent of the optional shared-host session book.
const VERSION: VersionRange = VersionRange { min: 9, max: 16 };

struct Site {
    root: PathBuf,
    scratch: PathBuf,
    port: u16,
    config: HostConfig,
    trusted: Mutex<Vec<TrustedClient>>,
    upgrades: Arc<Semaphore>,
    gate: Arc<PairingGate>,
    control: Arc<Control>,
    host: Arc<ToolHost>,
    devices: Devices,
    stop: CancellationToken,
}

pub struct Server {
    _stop: tokio_util::sync::DropGuard,
    _pair: tempfile::NamedTempFile,
}

pub async fn start(
    port: u16,
    scratch: &Path,
    instances: &[Instance],
    host: Arc<ToolHost>,
    control: Arc<Control>,
    json: bool,
) -> Result<Server, String> {
    let root = std::env::current_exe()
        .ok()
        .and_then(|p| Some(p.parent()?.parent()?.join("web")))
        .ok_or("Cannot locate the packaged page.")?;
    let root = root
        .canonicalize()
        .map_err(|_| "Build the package with WITH_WEB=1 or pass --no-web.")?;
    if !root.join("index.html").is_file() {
        return Err("Missing browser page. Build with WITH_WEB=1.".into());
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let devices = instances
        .iter()
        .map(|i| (i.id.clone(), i.host.clone()))
        .collect::<Devices>();
    if devices.len() != instances.len() || devices.is_empty() {
        return Err("Choose unique Android slots.".into());
    }
    let stop = CancellationToken::new();
    let site = Arc::new(Site {
        root,
        scratch: scratch.to_owned(),
        port,
        devices,
        host,
        control,
        stop: stop.clone(),
        gate: Arc::new(PairingGate::new()),
        trusted: Mutex::default(),
        upgrades: Arc::new(Semaphore::new(4)),
        config: HostConfig {
            host_id: tether_remote::crypto::random_id(),
            host_name: "Tether on Linux".into(),
            identity: tether_remote::generate_keypair(),
            versions: VERSION,
        },
    });
    let mut pair = tempfile::Builder::new()
        .prefix("pair-")
        .tempfile_in(scratch)
        .map_err(|e| e.to_string())?;
    let url = format!("http://localhost:{port}/");
    writeln!(pair, "{}", site.gate.open().code).map_err(|e| e.to_string())?;
    if json {
        println!(
            "{}",
            serde_json::json!({"event":"browser","url":url,"code_file":pair.path()})
        );
    } else {
        println!(
            "Open {url} and enter the single-use code from {} within five minutes.",
            pair.path().display()
        );
    }
    tokio::spawn(listen(listener, site));
    Ok(Server {
        _stop: stop.drop_guard(),
        _pair: pair,
    })
}

async fn listen(listener: TcpListener, site: Arc<Site>) {
    let limit = Arc::new(Semaphore::new(32));
    loop {
        let socket = tokio::select! {
            _ = site.stop.cancelled() => return,
            next = listener.accept() => match next {
                Ok((socket, _)) => socket,
                Err(_) => return,
            }
        };
        let Ok(permit) = limit.clone().try_acquire_owned() else {
            continue;
        };
        let site = site.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let service = service_fn(move |request| serve(request, site.clone()));
            let connection = http1::Builder::new()
                .keep_alive(false)
                .serve_connection(TokioIo::new(socket), service)
                .with_upgrades();
            let _ = timeout(TIMEOUT, connection).await;
        });
    }
}

fn response(status: StatusCode, mime: &str, body: Vec<u8>) -> Response<Body> {
    Response::builder()
        .status(status)
        .header("Content-Type", mime)
        .header("X-Content-Type-Options", "nosniff")
        .header("X-Frame-Options", "DENY")
        .header("Cache-Control", "no-store")
        .header("Cross-Origin-Resource-Policy", "same-origin")
        .body(Full::new(Bytes::from(body)))
        .unwrap()
}

fn asset(path: &str) -> Option<(&str, &'static str)> {
    match path {
        "/" | "/index.html" => return Some(("index.html", "text/html")),
        "/THIRD-PARTY-LICENSES.txt" => return Some(("THIRD-PARTY-LICENSES.txt", "text/plain")),
        _ => {}
    }
    let file = path.strip_prefix("/assets/")?;
    if file.starts_with('.')
        || !file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.@".contains(&b))
    {
        return None;
    }
    let mime = match file.rsplit_once('.')?.1 {
        "js" => "text/javascript",
        "css" => "text/css",
        "wasm" => "application/wasm",
        "png" => "image/png",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "woff2" => "font/woff2",
        "json" => "application/json",
        _ => return None,
    };
    Some((&path[1..], mime))
}

fn local(host: &str, port: u16) -> bool {
    host == format!("localhost:{port}") || host == format!("127.0.0.1:{port}")
}

async fn serve(
    mut request: Request<Incoming>,
    site: Arc<Site>,
) -> Result<Response<Body>, Infallible> {
    let bad = || Ok(response(StatusCode::FORBIDDEN, "text/plain", vec![]));
    let headers = request.headers();
    let header = |key: &str| headers.get(key).and_then(|v| v.to_str().ok()).unwrap_or("");
    let host = header("host");
    if request.method() != hyper::Method::GET
        || !local(host, site.port)
        || request.uri().authority().is_some()
    {
        return bad();
    }
    let path = request.uri().path();
    if path == "/config.json" {
        let config = serde_json::json!({"hostId":site.config.host_id,"hostName":site.config.host_name,"versions":VERSION});
        return Ok(response(
            StatusCode::OK,
            "application/json",
            config.to_string().into_bytes(),
        ));
    }
    if path == "/ws" {
        if !header("upgrade").eq_ignore_ascii_case("websocket")
            || header("origin") != format!("http://{host}")
            || header("sec-websocket-version") != "13"
            || header("sec-websocket-key").len() != 24
            || !header("connection")
                .split(',')
                .any(|v| v.trim().eq_ignore_ascii_case("upgrade"))
        {
            return bad();
        }
        let Ok(permit) = site.upgrades.clone().try_acquire_owned() else {
            return bad();
        };
        let accept = derive_accept_key(header("sec-websocket-key").as_bytes());
        let upgraded = hyper::upgrade::on(&mut request);
        tokio::spawn(async move {
            let _permit = permit;
            if let Ok(Ok(io)) = timeout(TIMEOUT, upgraded).await {
                let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
                    .max_message_size(Some(1024 * 1024))
                    .max_frame_size(Some(1024 * 1024));
                let socket =
                    WebSocketStream::from_raw_socket(TokioIo::new(io), Role::Server, Some(config))
                        .await;
                tokio::select! {
                    _ = site.stop.cancelled() => {}
                    _ = connected(socket, site.clone()) => {}
                }
            }
        });
        return Ok(Response::builder()
            .status(101)
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Accept", accept)
            .body(Full::default())
            .unwrap());
    }
    let Some((name, mime)) = asset(path) else {
        return bad();
    };
    let Ok(file) = tokio::fs::canonicalize(site.root.join(name)).await else {
        return bad();
    };
    if !file.starts_with(&site.root) {
        return bad();
    }
    let Ok(body) = tokio::fs::read(file).await else {
        return bad();
    };
    Ok(response(StatusCode::OK, mime, body))
}

async fn flush(socket: &mut Sockets, wire: &mut HostConnection) -> Option<()> {
    let bytes = wire.take_outgoing();
    if !bytes.is_empty() {
        timeout(TIMEOUT, socket.send(Message::Binary(bytes.into())))
            .await
            .ok()?
            .ok()?;
    }
    Some(())
}

async fn connected(mut socket: Sockets, site: Arc<Site>) -> Option<()> {
    let mut wire = HostConnection::new(
        site.config.clone(),
        site.trusted.lock().unwrap().clone(),
        site.gate.clone(),
    )
    .ok()?;
    let mut page: Option<page::Page> = None;
    let mut deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => return None,
            message = socket.next() => {
                let bytes = match message?.ok()? {
                    Message::Binary(bytes) => bytes,
                    Message::Ping(_) | Message::Pong(_) => continue,
                    _ => return None,
                };
                for event in wire.receive(&bytes).ok()? {
                    match event {
                        HostEvent::ClientPaired(client) => {
                            let mut trusted = site.trusted.lock().unwrap();
                            if !trusted.is_empty() { return None; }
                            trusted.push(client);
                            site.gate.close();
                        }
                        HostEvent::Established { version, .. } => {
                            page = Some(page::Page::new(site.clone(), site.control.take()?, version));
                        }
                        HostEvent::Message(message) => {
                            if let Some(reply) = page.as_mut()?.receive(message).await? {
                                wire.send(reply).ok()?;
                            }
                        }
                        HostEvent::Rejected(_) => {}
                    }
                }
                // A live browser sends periodic encrypted pings. Release control on link loss.
                if wire.is_established() {
                    deadline = tokio::time::Instant::now() + Duration::from_secs(90);
                }
            }
            out = async { page.as_mut()?.next().await }, if page.is_some() => {
                wire.send(out?).ok()?;
            }
        }
        flush(&mut socket, &mut wire).await?;
        if wire.is_closed() {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn a_browser_pairs_and_reconnects_on_loopback_without_a_second_code() {
        use tether_remote::{
            ClientConnection, ClientEvent, ClientMessage, HostMessage, connection::ClientConfig,
        };
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let folder = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let host = ToolHost::new(
            tether_core::device::DeviceRegistry::new(vec![]),
            Arc::new(crate::Approvals {
                allowed: Default::default(),
            }),
            Arc::new(tether_core::host::NoObserver),
        );
        let site = Arc::new(Site {
            root: folder.path().into(),
            scratch: folder.path().into(),
            port,
            devices: Devices::new(),
            host: Arc::new(host),
            control: Arc::new(Control::default()),
            stop: CancellationToken::new(),
            gate: Arc::new(PairingGate::new()),
            trusted: Mutex::default(),
            upgrades: Arc::new(Semaphore::new(4)),
            config: HostConfig {
                host_id: "local".into(),
                host_name: "Test".into(),
                identity: tether_remote::generate_keypair(),
                versions: VERSION,
            },
        });
        let server = tokio::spawn(listen(listener, site.clone()));
        let client = ClientConfig {
            client_id: "browser".into(),
            client_name: "Browser".into(),
            identity: tether_remote::generate_keypair(),
            versions: VersionRange::CURRENT,
        };
        let connect = async |origin: String| {
            let mut request = format!("ws://127.0.0.1:{port}/ws")
                .into_client_request()
                .unwrap();
            request
                .headers_mut()
                .insert("Origin", origin.parse().unwrap());
            let tcp = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))
                .await
                .unwrap();
            tokio_tungstenite::client_async(request, tcp).await
        };
        assert!(connect("https://example.com".into()).await.is_err());
        let mut identity = None;
        for attempt in 0..2 {
            let mut client = client.clone();
            let expected = if attempt == 0 { 9 } else { 16 };
            client.versions.max = expected;
            let (mut socket, _) = connect(format!("http://127.0.0.1:{port}")).await.unwrap();
            let mut wire = match identity.take() {
                Some(paired) => ClientConnection::connect(client.clone(), paired),
                None => ClientConnection::pair(client.clone(), &site.gate.open().code),
            }
            .unwrap();
            let mut listed = false;
            for _ in 0..8 {
                let bytes = wire.take_outgoing();
                if !bytes.is_empty() {
                    socket.send(Message::Binary(bytes.into())).await.unwrap();
                }
                let data = timeout(Duration::from_secs(3), socket.next())
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap()
                    .into_data();
                for event in wire.receive(&data).unwrap() {
                    match event {
                        ClientEvent::Paired(host) => {
                            assert_eq!(attempt, 0);
                            identity = Some(host);
                        }
                        ClientEvent::Established { version, .. } => {
                            assert_eq!(version, expected);
                            assert!(site.control.take().is_none());
                            wire.send(&ClientMessage::SubscribeDevices).unwrap();
                        }
                        ClientEvent::Message(HostMessage::Devices { devices }) => {
                            assert_eq!(expected, 9);
                            assert!(devices.is_empty());
                            listed = true;
                        }
                        ClientEvent::Message(HostMessage::RegisteredDevices { devices }) => {
                            assert_eq!(expected, 16);
                            assert!(devices.is_empty());
                            listed = true;
                        }
                        _ => panic!("Unexpected protocol event"),
                    }
                }
                if listed {
                    break;
                }
            }
            assert!(listed);
            socket.close(None).await.unwrap();
            timeout(Duration::from_secs(2), async {
                while site.control.take().is_none() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
        }
        site.stop.cancel();
        server.await.unwrap();
    }

    #[test]
    fn only_our_page_and_packaged_assets() {
        assert!(local("localhost:5040", 5040));
        assert!(!local("localhost:5041", 5040));
        assert!(!local("example.com:5040", 5040));
        for name in [
            "/../bin/tether",
            "/assets/../a.js",
            "/assets/%2e%2e.js",
            "/assets/a.env",
            "/code",
            "/.git/config",
        ] {
            assert!(asset(name).is_none());
        }
        assert_eq!(asset("/assets/test.wasm").unwrap().1, "application/wasm");
        assert_eq!(
            asset("/assets/empty-state@2x-test.png").unwrap().1,
            "image/png"
        );
    }
}

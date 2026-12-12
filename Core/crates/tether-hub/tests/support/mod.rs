//! What the hub's integration tests share: a stand-in for a Mac's page server, stand-in host
//! actions, a hub with a Mac and an invite, and small HTTP and WebSocket clients.

#![allow(dead_code)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http::{Request, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper_util::rt::TokioIo;
use tether_hub::store::StateDir;
use tether_hub::{Hub, HubConfig, admin};
use tether_hub_link::{Connector, ConnectorConfig, DeviceSummary, HostActions, LinkStatus};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{WebSocketStream, client_async_with_config};

pub const WAIT: Duration = Duration::from_secs(20);

pub fn scratch(name: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "tether-hub-test-{name}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&path);
    path
}

// MARK: A Mac's page server

/// One request the page server answered.
#[derive(Clone, Debug)]
pub struct Seen {
    pub path: String,
    pub headers: HashMap<String, String>,
}

/// A stand-in for a Mac's page server, with the same `Host` and `Origin` rules: one request per
/// connection, `/` and `/config.json`, an echoing WebSocket at `/ws`, and `/flood`, a WebSocket
/// that sends as fast as it is read.
pub struct PageServer {
    pub address: SocketAddr,
    pub seen: Arc<Mutex<Vec<Seen>>>,
    /// Bytes `/flood` has handed to its socket.
    pub flooded: Arc<AtomicU64>,
}

fn loopback_host(host: &str) -> bool {
    let name = host.rsplit_once(':').map_or(host, |(name, port)| {
        if port.chars().all(|c| c.is_ascii_digit()) && !name.ends_with(':') {
            name
        } else {
            host
        }
    });
    matches!(name, "localhost" | "127.0.0.1" | "[::1]")
}

pub fn page_socket_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(8 << 20))
        .max_frame_size(Some(8 << 20))
}

impl PageServer {
    pub async fn start(host_id: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let flooded = Arc::new(AtomicU64::new(0));
        let host_id = host_id.to_owned();
        tokio::spawn({
            let seen = seen.clone();
            let flooded = flooded.clone();
            async move {
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        return;
                    };
                    let _ = stream.set_nodelay(true);
                    tokio::spawn(serve_page(
                        stream,
                        host_id.clone(),
                        seen.clone(),
                        flooded.clone(),
                    ));
                }
            }
        });
        Self {
            address,
            seen,
            flooded,
        }
    }

    pub fn last(&self) -> Seen {
        self.seen.lock().unwrap().last().cloned().unwrap()
    }
}

async fn serve_page(
    mut stream: TcpStream,
    host_id: String,
    seen: Arc<Mutex<Vec<Seen>>>,
    flooded: Arc<AtomicU64>,
) {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 16 * 1024 || stream.read(&mut byte).await.unwrap_or(0) == 0 {
            return;
        }
        head.push(byte[0]);
    }
    let text = String::from_utf8_lossy(&head).into_owned();
    let mut lines = text.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let path = request_line
        .split(' ')
        .nth(1)
        .unwrap_or_default()
        .to_owned();
    let headers: HashMap<String, String> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    seen.lock().unwrap().push(Seen {
        path: path.clone(),
        headers: headers.clone(),
    });
    let host = headers.get("host").cloned().unwrap_or_default();
    let reply = |status: &str, kind: &str, body: &str| {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
             Content-Security-Policy: default-src 'self'; connect-src 'self' ws://{host} wss://{host}\r\n\
             Set-Cookie: page=1\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    };
    if !loopback_host(&host) {
        let _ = stream
            .write_all(reply("421 Misdirected Request", "text/plain", "host").as_bytes())
            .await;
        return;
    }
    let route = path.split('?').next().unwrap_or_default();
    match route {
        "/" => {
            let _ = stream
                .write_all(reply("200 OK", "text/html", "<!doctype html>page").as_bytes())
                .await;
        }
        "/config.json" => {
            let body = format!(r#"{{"hostId":"{host_id}","hostName":"{host_id}"}}"#);
            let _ = stream
                .write_all(reply("200 OK", "application/json", &body).as_bytes())
                .await;
        }
        "/ws" | "/flood" => {
            // The real page server takes a WebSocket only from its own loopback origin.
            let origin = headers.get("origin").cloned().unwrap_or_default();
            let same = origin
                .strip_prefix("http://")
                .is_some_and(|rest| rest == host && loopback_host(rest));
            let Some(key) = headers.get("sec-websocket-key").filter(|_| same) else {
                let _ = stream
                    .write_all(reply("403 Forbidden", "text/plain", "origin").as_bytes())
                    .await;
                return;
            };
            let accept = derive_accept_key(key.as_bytes());
            let _ = stream
                .write_all(
                    format!(
                        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
                         Connection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
                    )
                    .as_bytes(),
                )
                .await;
            let mut socket =
                WebSocketStream::from_raw_socket(stream, Role::Server, Some(page_socket_config()))
                    .await;
            if route == "/flood" {
                let chunk = Bytes::from(vec![7u8; 64 * 1024]);
                while socket.send(Message::Binary(chunk.clone())).await.is_ok() {
                    flooded.fetch_add(chunk.len() as u64, Ordering::Relaxed);
                }
                return;
            }
            while let Some(Ok(message)) = socket.next().await {
                match message {
                    Message::Binary(_) | Message::Text(_) => {
                        if socket.send(message).await.is_err() {
                            return;
                        }
                    }
                    Message::Close(_) => return,
                    _ => {}
                }
            }
        }
        _ => {
            let _ = stream
                .write_all(reply("404 Not Found", "text/plain", "missing").as_bytes())
                .await;
        }
    }
}

// MARK: Host actions

pub struct StandIn {
    pub devices: Vec<DeviceSummary>,
    pub code: String,
    pub requesters: Mutex<Vec<String>>,
}

impl StandIn {
    pub fn new(device_name: &str) -> Arc<Self> {
        Arc::new(Self {
            devices: vec![DeviceSummary {
                id: "00000000-0000-0000-0000-00000000A001".into(),
                name: device_name.into(),
                kind: "simulator".into(),
                platform: "iOS".into(),
                os_version: Some("26.0".into()),
                state: "booted".into(),
            }],
            code: "123456".into(),
            requesters: Mutex::new(Vec::new()),
        })
    }
}

#[async_trait]
impl HostActions for StandIn {
    async fn start_pairing(&self, requester: &str) -> Result<String, String> {
        self.requesters.lock().unwrap().push(requester.to_owned());
        Ok(self.code.clone())
    }

    async fn devices(&self) -> Vec<DeviceSummary> {
        self.devices.clone()
    }
}

// MARK: The hub

pub struct Fleet {
    pub state_dir: PathBuf,
    pub state: StateDir,
    pub hub: Option<Hub>,
    pub address: SocketAddr,
    pub invite: String,
}

impl Fleet {
    /// A hub on a free loopback port with one invite, "Test team".
    pub async fn start(name: &str) -> Self {
        tether_hub::set_quiet(std::env::var_os("TETHER_HUB_TEST_LOG").is_none());
        let state_dir = scratch(name);
        let state = StateDir::open(&state_dir).unwrap();
        let (_, invite) = admin::add_invite(&state, "Test team").unwrap();
        let hub = Hub::start(HubConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            state_dir: state_dir.clone(),
            public_origin: None,
        })
        .await
        .unwrap();
        let address = hub.local_addr();
        Self {
            state_dir,
            state,
            hub: Some(hub),
            address,
            invite,
        }
    }

    pub fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.address.port())
    }

    pub fn host(&self) -> String {
        format!("127.0.0.1:{}", self.address.port())
    }

    /// Adds a Mac and returns its token.
    pub fn add_mac(&self, name: &str) -> String {
        admin::add_host(&self.state, name).unwrap().1
    }

    /// Starts a connector for a Mac with `token` and its page server, and waits until the hub
    /// welcomed it.
    pub async fn connect(
        &self,
        token: &str,
        page: &PageServer,
        actions: Arc<StandIn>,
    ) -> Connector {
        let connector = Connector::start(
            ConnectorConfig::new(self.origin(), token, page.address),
            actions,
        )
        .unwrap();
        wait_for(&connector, |status| {
            matches!(status, LinkStatus::Connected { .. })
        })
        .await;
        connector
    }

    /// Joins with the invite and returns the `Cookie` header to send.
    pub async fn join(&self) -> String {
        let response = self
            .send(
                "POST",
                "/api/join",
                &[
                    ("origin", &self.origin()),
                    ("content-type", "application/json"),
                ],
                format!(r#"{{"secret":"{}"}}"#, self.invite),
            )
            .await;
        assert_eq!(response.status, StatusCode::OK, "{}", response.text());
        let cookie = response.header("set-cookie").unwrap();
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
        assert!(!cookie.contains("Secure"));
        cookie.split(';').next().unwrap().to_owned()
    }

    /// Sends one request with `Host` set to the hub's loopback address unless given.
    pub async fn send(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: impl Into<Bytes>,
    ) -> Answer {
        View(self.address).send(method, path, headers, body).await
    }

    pub async fn get(&self, path: &str, cookie: &str) -> Answer {
        View(self.address).get(path, cookie).await
    }

    /// A handle to send requests from another task.
    pub fn view(address: SocketAddr) -> View {
        View(address)
    }

    /// Opens a WebSocket through the hub as a browser on the hub's page would.
    pub async fn socket(
        &self,
        path: &str,
        cookie: Option<&str>,
        origin: Option<&str>,
    ) -> Result<WebSocketStream<TcpStream>, WsError> {
        let stream = TcpStream::connect(self.address).await.unwrap();
        stream.set_nodelay(true).unwrap();
        let mut request = format!("ws://{}{path}", self.host())
            .into_client_request()
            .unwrap();
        let headers = request.headers_mut();
        let own = self.origin();
        if let Some(origin) = origin.or(Some(&own)) {
            headers.insert("origin", origin.parse().unwrap());
        }
        if let Some(cookie) = cookie {
            headers.insert("cookie", cookie.parse().unwrap());
        }
        client_async_with_config(request, stream, Some(page_socket_config()))
            .await
            .map(|(socket, _)| socket)
    }

    pub async fn stop(&mut self) {
        if let Some(hub) = self.hub.take() {
            hub.shutdown().await;
        }
    }

    pub async fn restart(&mut self) {
        self.stop().await;
        let hub = Hub::start(HubConfig {
            listen: self.address,
            state_dir: self.state_dir.clone(),
            public_origin: None,
        })
        .await
        .unwrap();
        self.hub = Some(hub);
    }
}

impl Drop for Fleet {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.state_dir);
    }
}

/// The hub's address, to send requests to.
#[derive(Clone, Copy)]
pub struct View(pub SocketAddr);

impl View {
    pub async fn send(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: impl Into<Bytes>,
    ) -> Answer {
        let stream = TcpStream::connect(self.0).await.unwrap();
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .unwrap();
        tokio::spawn(connection);
        let mut request = Request::builder().method(method).uri(path);
        if !headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("host"))
        {
            request = request.header("host", format!("127.0.0.1:{}", self.0.port()));
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = tokio::time::timeout(
            WAIT,
            sender.send_request(request.body(Full::new(body.into())).unwrap()),
        )
        .await
        .expect("the hub answered in time")
        .unwrap();
        let (parts, body) = response.into_parts();
        let body = body
            .collect()
            .await
            .map(|b| b.to_bytes())
            .unwrap_or_default();
        Answer {
            status: parts.status,
            headers: parts.headers,
            body,
        }
    }

    pub async fn get(&self, path: &str, cookie: &str) -> Answer {
        self.send("GET", path, &[("cookie", cookie)], Bytes::new())
            .await
    }
}

pub struct Answer {
    pub status: StatusCode,
    pub headers: http::HeaderMap,
    pub body: Bytes,
}

impl Answer {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn header(&self, name: &str) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

pub async fn wait_for(connector: &Connector, wanted: impl Fn(&LinkStatus) -> bool) -> LinkStatus {
    let mut status = connector.subscribe();
    tokio::time::timeout(WAIT, async {
        loop {
            let current = status.borrow_and_update().clone();
            if wanted(&current) {
                return current;
            }
            status.changed().await.unwrap();
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "the link reached the state in time; it is {:?}",
            connector.status()
        )
    })
}

/// Waits until `check` holds, polling.
pub async fn eventually(what: &str, mut check: impl AsyncFnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !check().await {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

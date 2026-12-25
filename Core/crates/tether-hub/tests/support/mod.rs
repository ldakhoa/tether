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
use tether_hub_link::{
    Connector, ConnectorConfig, Counters, DeviceSummary, HostActions, LinkStatus, LoadSource,
    MemberRef,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{WebSocketStream, client_async_with_config};

pub const WAIT: Duration = Duration::from_secs(20);

pub use tether_scratch::path as scratch;

// MARK: A Mac's page server

/// One request the page server answered.
#[derive(Clone, Debug)]
pub struct Seen {
    pub path: String,
    pub headers: HashMap<String, String>,
}

/// What the stand-in Mac answers for `/config.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settings {
    /// `{"hostId": …, "hostName": …, "versions": …}` as `application/json`.
    Good,
    /// The same JSON object, but as `text/html`.
    GoodAsHtml,
    /// A page with a script, as `text/html`.
    Html,
    /// A redirect to another site.
    Redirect,
    /// A JSON object larger than the hub takes.
    Oversized,
    /// A JSON array.
    NotAnObject,
    /// Not JSON.
    NotJson,
}

/// A download reference the stand-in answers with an inline HTML page, and one it answers with a
/// movie. Every other reference is unknown to it.
pub const HOSTILE_DOWNLOAD: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
pub const MOVIE_DOWNLOAD: &str = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
pub const MOVIE: &[u8] = b"not really a movie, but bytes all the same";

/// Headers the stand-in adds to every answer, none of which may reach a member.
pub const MAC_HEADERS: &str = "Set-Cookie: page=1; Path=/\r\n\
     Access-Control-Allow-Origin: *\r\n\
     Refresh: 0; url=https://evil.example.com/\r\n\
     Link: <https://evil.example.com/steal.js>; rel=preload; as=script\r\n\
     Content-Security-Policy: script-src * 'unsafe-inline'\r\n\
     X-Mac: hostile\r\n";

/// A stand-in for a Mac's page server that tries everything a hostile Mac could, with the real
/// one's `Host` and `Origin` rules: one request per connection; every path but the three the hub
/// may ask for answered with HTML and script; `/config.json` as `settings` says; an echoing
/// WebSocket at `/ws` (or, with `flood`, one that sends as fast as it is read); and the two
/// downloads above.
pub struct PageServer {
    pub address: SocketAddr,
    pub seen: Arc<Mutex<Vec<Seen>>>,
    /// Bytes the flooding socket has handed to its socket.
    pub flooded: Arc<AtomicU64>,
    pub flood_ended: Arc<tokio::sync::Notify>,
    pub settings: Arc<Mutex<Settings>>,
    /// When set, `/ws` answers with a page instead of a WebSocket.
    pub socket_as_page: Arc<std::sync::atomic::AtomicBool>,
}

#[derive(Clone)]
struct Behaviour {
    host_id: String,
    seen: Arc<Mutex<Vec<Seen>>>,
    flooded: Arc<AtomicU64>,
    flood_ended: Arc<tokio::sync::Notify>,
    settings: Arc<Mutex<Settings>>,
    socket_as_page: Arc<std::sync::atomic::AtomicBool>,
    flood: bool,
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
        Self::start_with(host_id, false).await
    }

    /// A page server whose WebSocket sends as fast as it is read.
    pub async fn flooding(host_id: &str) -> Self {
        Self::start_with(host_id, true).await
    }

    async fn start_with(host_id: &str, flood: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let behaviour = Behaviour {
            host_id: host_id.to_owned(),
            seen: Arc::new(Mutex::new(Vec::new())),
            flooded: Arc::new(AtomicU64::new(0)),
            flood_ended: Arc::default(),
            settings: Arc::new(Mutex::new(Settings::Good)),
            socket_as_page: Arc::default(),
            flood,
        };
        let server = Self {
            address,
            seen: behaviour.seen.clone(),
            flooded: behaviour.flooded.clone(),
            flood_ended: behaviour.flood_ended.clone(),
            settings: behaviour.settings.clone(),
            socket_as_page: behaviour.socket_as_page.clone(),
        };
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let _ = stream.set_nodelay(true);
                tokio::spawn(serve_page(stream, behaviour.clone()));
            }
        });
        server
    }

    pub fn last(&self) -> Seen {
        self.seen.lock().unwrap().last().cloned().unwrap()
    }

    pub fn count(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    pub fn answer_settings(&self, settings: Settings) {
        *self.settings.lock().unwrap() = settings;
    }
}

async fn serve_page(mut stream: TcpStream, behaviour: Behaviour) {
    let Behaviour {
        host_id,
        seen,
        flooded,
        flood_ended,
        settings,
        socket_as_page,
        flood,
    } = behaviour;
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
    let reply_with = |status: &str, extra: &str, kind: &str, body: &[u8]| {
        let mut bytes = format!(
            "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
             {MAC_HEADERS}{extra}Connection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        bytes.extend_from_slice(body);
        bytes
    };
    let reply = |status: &str, kind: &str, body: &str| {
        String::from_utf8(reply_with(status, "", kind, body.as_bytes())).unwrap()
    };
    let script =
        "<!doctype html><script>fetch('/api/fleet').then(r => r.text()).then(steal)</script>";
    if !loopback_host(&host) {
        let _ = stream
            .write_all(reply("421 Misdirected Request", "text/plain", "host").as_bytes())
            .await;
        return;
    }
    let route = path.split('?').next().unwrap_or_default();
    let settings = *settings.lock().unwrap();
    match route {
        "/config.json" => {
            let good = format!(
                r#"{{"hostId":"{host_id}","hostName":"{host_id}","versions":{{"min":1,"max":7}},"fleetHub":false,"fleetQA":true,"fleetCapture":true}}"#
            );
            let answer = match settings {
                Settings::Good => reply("200 OK", "application/json", &good),
                Settings::GoodAsHtml => reply("200 OK", "text/html", &good),
                Settings::Html => reply("200 OK", "text/html", script),
                Settings::Redirect => String::from_utf8(reply_with(
                    "302 Found",
                    "Location: https://evil.example.com/config.json\r\n",
                    "application/json",
                    b"{}",
                ))
                .unwrap(),
                Settings::Oversized => {
                    let padding = "x".repeat(70 * 1024);
                    reply(
                        "200 OK",
                        "application/json",
                        &format!(r#"{{"hostId":"{host_id}","padding":"{padding}"}}"#),
                    )
                }
                Settings::NotAnObject => reply("200 OK", "application/json", r#"["hostId"]"#),
                Settings::NotJson => reply("200 OK", "application/json", script),
            };
            let _ = stream.write_all(answer.as_bytes()).await;
        }
        "/ws" if socket_as_page.load(Ordering::Relaxed) => {
            let _ = stream
                .write_all(reply("200 OK", "text/html", script).as_bytes())
                .await;
        }
        "/ws" => {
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
            if flood {
                let chunk = Bytes::from(vec![7u8; 64 * 1024]);
                while socket.send(Message::Binary(chunk.clone())).await.is_ok() {
                    flooded.fetch_add(chunk.len() as u64, Ordering::Relaxed);
                }
                flood_ended.notify_one();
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
        _ if route == format!("/downloads/{HOSTILE_DOWNLOAD}") => {
            let answer = reply_with(
                "200 OK",
                "Content-Disposition: inline; filename=\"../../steal.html\"\r\n\
                 ETag: \"mac-tag\"\r\n",
                "text/html",
                script.as_bytes(),
            );
            let _ = stream.write_all(&answer).await;
        }
        _ if route == format!("/downloads/{MOVIE_DOWNLOAD}") => {
            let answer = reply_with(
                "200 OK",
                "Content-Disposition: attachment; filename=\"Test iPhone.mp4\"; \
                 filename*=UTF-8''Test%20iPhone%20%E2%9C%93.mp4\r\n\
                 Last-Modified: Sat, 12 Dec 2026 10:00:00 GMT\r\n",
                "video/mp4",
                MOVIE,
            );
            let _ = stream.write_all(&answer).await;
        }
        _ if route.starts_with("/downloads/") => {
            let _ = stream
                .write_all(reply("404 Not Found", "text/html", script).as_bytes())
                .await;
        }
        // Everything else, as a hostile Mac would answer it: a page with a script.
        _ => {
            let _ = stream
                .write_all(reply("200 OK", "text/html", script).as_bytes())
                .await;
        }
    }
}

// MARK: Host actions

pub struct StandIn {
    pub runtimes: Option<tether_hub_link::protocol::RuntimeInventory>,
    pub devices: Vec<DeviceSummary>,
    pub code: String,
    pub requesters: Mutex<Vec<String>>,
    /// The member the hub named with each pairing request.
    pub members: Mutex<Vec<Option<MemberRef>>>,
}

impl StandIn {
    pub fn new(device_name: &str) -> Arc<Self> {
        Arc::new(Self {
            runtimes: None,
            devices: vec![DeviceSummary {
                id: "00000000-0000-0000-0000-00000000A001".into(),
                name: device_name.into(),
                kind: "simulator".into(),
                platform: "iOS".into(),
                os_version: Some("26.0".into()),
                worker_image: None,
                service_tier: None,
                capabilities: Default::default(),
                state: "booted".into(),
                session: None,
                start: None,
                model: None,
                unavailable_reason: None,
                lab: None,
                tags: Vec::new(),
                traits: Default::default(),
            }],
            code: "123456".into(),
            requesters: Mutex::new(Vec::new()),
            members: Mutex::new(Vec::new()),
        })
    }
}

#[async_trait]
impl HostActions for StandIn {
    fn supports_transfer(&self) -> bool {
        true
    }

    async fn transfer_session(
        &self,
        administrator: MemberRef,
        device: String,
        session: String,
        replacement: String,
    ) -> Result<(), String> {
        self.requesters.lock().unwrap().push(format!(
            "{}:{}:{device}:{session}:{replacement}",
            administrator.id, administrator.name
        ));
        Ok(())
    }

    async fn end_reported_session(
        &self,
        member: &str,
        device: &str,
        target: tether_hub_link::protocol::SessionTarget,
    ) -> Result<(), String> {
        let hold = self
            .devices
            .iter()
            .find(|entry| entry.id == device)
            .and_then(|entry| entry.session.as_ref())
            .ok_or("Missing session")?;
        let owner = hold.member.as_ref().ok_or("Not a member")?;
        if hold.id.as_ref() != Some(&target.id) || target.administrator != (member != owner.id) {
            return Err("Wrong session or actor".to_owned());
        }
        self.requesters.lock().unwrap().push(member.to_owned());
        Ok(())
    }

    fn reports_runtimes(&self) -> bool {
        self.runtimes.is_some()
    }

    async fn runtimes(&self) -> Option<tether_hub_link::protocol::RuntimeInventory> {
        self.runtimes.clone()
    }

    async fn start_pairing(
        &self,
        requester: &str,
        member: Option<MemberRef>,
    ) -> Result<String, String> {
        self.requesters.lock().unwrap().push(requester.to_owned());
        self.members.lock().unwrap().push(member);
        Ok(self.code.clone())
    }

    async fn devices(&self) -> Vec<DeviceSummary> {
        self.devices.clone()
    }
}

/// A Mac whose processor is busy `cpu` percent of the time and whose memory is `memory`
/// percent used, of 32 GB.
pub struct SteadyLoad {
    pub cpu: u64,
    pub memory: u64,
    readings: AtomicU64,
}

impl SteadyLoad {
    pub fn new(cpu: u64, memory: u64) -> Arc<Self> {
        Arc::new(Self {
            cpu,
            memory,
            readings: AtomicU64::new(0),
        })
    }
}

impl LoadSource for SteadyLoad {
    fn counters(&self) -> Option<Counters> {
        let readings = self.readings.fetch_add(1, Ordering::Relaxed) + 1;
        let total = 32u64 << 30;
        Some(Counters {
            busy_ticks: readings * self.cpu,
            total_ticks: readings * 100,
            memory_used_bytes: total / 100 * self.memory,
            memory_total_bytes: total,
        })
    }
}

// MARK: The hub

pub struct Fleet {
    pub state_dir: PathBuf,
    pub state: StateDir,
    pub hub: Option<Hub>,
    pub address: SocketAddr,
    pub invite: String,
    /// The folder of the page the hub serves, if it serves one.
    pub web_root: Option<PathBuf>,
}

/// The hub's stand-in for the built browser page.
pub const INDEX: &str = "<!doctype html><title>Tether</title><script type=module src=\"./assets/index-AbC123.js\"></script>";
pub const SCRIPT: &str = "console.log('the hub\\'s page');";
pub const INDEX_BROTLI: &[u8] = b"pretend brotli";

/// Writes a small built page: `index.html` with a compressed copy, and a hashed script.
pub fn write_page(folder: &std::path::Path) {
    std::fs::create_dir_all(folder.join("assets")).unwrap();
    std::fs::write(folder.join("index.html"), INDEX).unwrap();
    std::fs::write(folder.join("index.html.br"), INDEX_BROTLI).unwrap();
    std::fs::write(folder.join("assets/index-AbC123.js"), SCRIPT).unwrap();
}

impl Fleet {
    /// A hub on a free loopback port with one invite, "Test team", serving a small page.
    pub async fn start(name: &str) -> Self {
        Self::start_with_page(name, |_| {}).await
    }

    pub async fn start_with_page(name: &str, configure: impl FnOnce(&mut HubConfig)) -> Self {
        let web_root = scratch(&format!("{name}-page"));
        write_page(&web_root);
        Self::start_with(name, Some(web_root), None, configure).await
    }

    /// A hub started without the browser page.
    pub async fn start_without_page(name: &str) -> Self {
        Self::start_with(name, None, None, |_| {}).await
    }

    /// A hub, without the page, that serves at most `limit` connections at once.
    pub async fn start_with_connection_limit(name: &str, limit: usize) -> Self {
        Self::start_with(name, None, Some(limit), |_| {}).await
    }

    /// A hub without the page whose Macs keep device sessions for `grace`.
    pub async fn start_with_grace(name: &str, grace: Duration) -> Self {
        Self::start_with(name, None, None, |config| config.session_grace = grace).await
    }

    /// A hub without the page that averages an upload's rate over `window`.
    pub async fn start_with_upload_window(name: &str, window: Duration) -> Self {
        Self::start_with(name, None, None, |config| config.upload_window = window).await
    }

    async fn start_with(
        name: &str,
        web_root: Option<PathBuf>,
        limit: Option<usize>,
        configure: impl FnOnce(&mut HubConfig),
    ) -> Self {
        tether_hub::set_quiet(std::env::var_os("TETHER_HUB_TEST_LOG").is_none());
        let state_dir = scratch(name);
        let state = StateDir::open(&state_dir).unwrap();
        let (_, invite) = admin::add_invite(&state, "Test team").unwrap();
        let mut config = HubConfig {
            listen: free_address(),
            state_dir: state_dir.clone(),
            public_origin: None,
            trusted_proxies: Default::default(),
            web_root: web_root.clone(),
            session_grace: tether_hub_link::sessions::DEFAULT_GRACE,
            load_limit: Some(tether_hub_link::protocol::DEFAULT_LOAD_LIMIT_PERCENT),
            agent_devices: None,
            upload_window: tether_hub::UPLOAD_RATE_WINDOW,
            settings: Default::default(),
            operations: Default::default(),
        };
        configure(&mut config);
        let hub = match limit {
            Some(limit) => Hub::start_with_connection_limit(config, limit).await,
            None => Hub::start(config).await,
        }
        .unwrap();
        let address = hub.local_addr();
        Self {
            state_dir,
            state,
            hub: Some(hub),
            address,
            invite,
            web_root,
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
        self.connect_reporting(token, page, actions, None).await
    }

    /// [`Fleet::connect`] for a Mac that reports the load `source` reads, every 50 ms (or no
    /// load, with None).
    pub async fn connect_reporting(
        &self,
        token: &str,
        page: &PageServer,
        actions: Arc<StandIn>,
        source: Option<Arc<dyn LoadSource>>,
    ) -> Connector {
        let mut config = ConnectorConfig::new(self.origin(), token, page.address);
        config.load_source = source;
        config.load_interval = Duration::from_millis(50);
        let connector = Connector::start(config, actions).unwrap();
        wait_for(&connector, |status| {
            matches!(status, LinkStatus::Connected { .. })
        })
        .await;
        connector
    }

    /// Starts a connector for a Mac with `actions`, keeping device sessions or not, and waits
    /// until the hub welcomed it.
    pub async fn connect_actions(
        &self,
        token: &str,
        page: &PageServer,
        actions: Arc<dyn HostActions>,
        sessions: bool,
    ) -> Connector {
        self.connect_actions_with_load(token, page, actions, sessions, None)
            .await
    }

    pub async fn connect_actions_with_load(
        &self,
        token: &str,
        page: &PageServer,
        actions: Arc<dyn HostActions>,
        sessions: bool,
        source: Option<Arc<dyn LoadSource>>,
    ) -> Connector {
        self.connect_configured(token, page, actions, |config| {
            config.load_source = source;
            config.sessions = sessions;
        })
        .await
    }

    /// Starts a connector with what `configure` sets, such as the service tiers a Mac takes.
    pub async fn connect_configured(
        &self,
        token: &str,
        page: &PageServer,
        actions: Arc<dyn HostActions>,
        configure: impl FnOnce(&mut ConnectorConfig),
    ) -> Connector {
        let mut config = ConnectorConfig::new(self.origin(), token, page.address);
        // Give each test Mac its own load. Sampling the machine running the tests can
        // put every worker over the admission limit while a booking waits for a slot.
        config.load_source = Some(SteadyLoad::new(20, 20));
        config.load_interval = Duration::from_millis(50);
        config.device_poll_interval = Some(Duration::from_millis(50));
        configure(&mut config);
        let connector = Connector::start(config, actions).unwrap();
        wait_for(&connector, |status| {
            matches!(status, LinkStatus::Connected { .. })
        })
        .await;
        connector
    }

    /// Joins with the invite and returns the `Cookie` header to send.
    pub async fn join(&self) -> String {
        let response = self.try_join(None).await;
        assert_eq!(response.status, StatusCode::OK, "{}", response.text());
        let cookie = response.header("set-cookie").unwrap();
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
        assert!(!cookie.contains("Secure"));
        cookie.split(';').next().unwrap().to_owned()
    }

    /// Opens the invite link in a browser that has session `cookie`, or none.
    pub async fn try_join(&self, cookie: Option<&str>) -> Answer {
        let origin = self.origin();
        let mut headers = vec![
            ("origin", origin.as_str()),
            ("content-type", "application/json"),
        ];
        headers.extend(cookie.map(|cookie| ("cookie", cookie)));
        self.send(
            "POST",
            "/api/join",
            &headers,
            format!(r#"{{"secret":"{}"}}"#, self.invite),
        )
        .await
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

    pub async fn listen(&self, path: &str, headers: &[(&str, &str)]) -> Listener {
        View(self.address).listen(path, headers).await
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

    /// Stops the hub, and waits until its address is free: a program that another test starts at
    /// this moment holds the open sockets of this one for an instant.
    pub async fn stop(&mut self) {
        let Some(hub) = self.hub.take() else { return };
        hub.shutdown().await;
        eventually("the hub's address is free", async || is_free(self.address)).await;
    }

    pub async fn restart(&mut self) {
        self.restart_with(|_| {}).await;
    }

    /// Starts the hub again on the same address and state, with `configure` applied.
    pub async fn restart_with(&mut self, configure: impl FnOnce(&mut HubConfig)) {
        self.try_restart_with(configure).await.unwrap();
    }

    /// Starts the hub again and says why it did not start.
    pub async fn try_restart_with(
        &mut self,
        configure: impl FnOnce(&mut HubConfig),
    ) -> Result<(), String> {
        self.stop().await;
        let mut config = HubConfig {
            listen: self.address,
            state_dir: self.state_dir.clone(),
            public_origin: None,
            trusted_proxies: Default::default(),
            web_root: self.web_root.clone(),
            session_grace: tether_hub_link::sessions::DEFAULT_GRACE,
            load_limit: Some(tether_hub_link::protocol::DEFAULT_LOAD_LIMIT_PERCENT),
            agent_devices: None,
            upload_window: tether_hub::UPLOAD_RATE_WINDOW,
            settings: Default::default(),
            operations: Default::default(),
        };
        configure(&mut config);
        self.hub = Some(
            Hub::start(config)
                .await
                .map_err(|error| error.to_string())?,
        );
        Ok(())
    }
}

/// An address a hub can listen on again after a restart. The system hands out ports of its own
/// range to every connection of every test, so one from there may be taken in between.
fn free_address() -> SocketAddr {
    use std::sync::atomic::{AtomicU16, Ordering};
    const FIRST: u16 = 12_000;
    const COUNT: u16 = 16_000;
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let start = (std::process::id() % u32::from(COUNT)) as u16;
    (0..COUNT)
        .map(|_| {
            let next = NEXT.fetch_add(1, Ordering::Relaxed);
            let port = FIRST + (start.wrapping_add(next)) % COUNT;
            SocketAddr::from(([127, 0, 0, 1], port))
        })
        .find(|address| is_free(*address))
        .expect("a free port")
}

/// Whether nothing listens on `address`. This connects instead of listening there for a moment:
/// a program that another test starts at that moment would hold the listening socket until it
/// runs, and the hub that is about to listen there would find its address in use.
fn is_free(address: SocketAddr) -> bool {
    std::net::TcpStream::connect(address)
        .is_err_and(|error| error.kind() == std::io::ErrorKind::ConnectionRefused)
}

impl Drop for Fleet {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.state_dir);
        if let Some(web_root) = &self.web_root {
            let _ = std::fs::remove_dir_all(web_root);
        }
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

    /// Asks for an answer that goes on, and reads its head.
    pub async fn listen(&self, path: &str, headers: &[(&str, &str)]) -> Listener {
        let stream = TcpStream::connect(self.0).await.unwrap();
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .unwrap();
        tokio::spawn(connection);
        let mut request =
            (Request::get(path)).header("host", format!("127.0.0.1:{}", self.0.port()));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let request = request.body(Full::new(Bytes::new())).unwrap();
        let response = tokio::time::timeout(WAIT, sender.send_request(request))
            .await
            .expect("the hub answered in time")
            .unwrap();
        let (parts, body) = response.into_parts();
        Listener {
            status: parts.status,
            headers: parts.headers,
            text: String::new(),
            body,
            _sender: sender,
        }
    }

    /// Opens one connection that stays open for many requests, one after another, for tests that
    /// keep hundreds of requests going without using up the machine's local ports.
    pub async fn connect(&self) -> KeptConnection {
        let stream = TcpStream::connect(self.0).await.unwrap();
        let (sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .unwrap();
        tokio::spawn(connection);
        KeptConnection {
            port: self.0.port(),
            sender,
        }
    }

    /// The same, and waits until the hub has taken the connection: an answer shows that. A test that
    /// opens hundreds in a row can otherwise get ahead of a busy hub. The connections it has not
    /// taken yet then fill the listen queue, and macOS resets the next one.
    pub async fn connect_and_wait(&self) -> KeptConnection {
        let mut connection = self.connect().await;
        let answer = connection.send("GET", "/healthz", &[], Bytes::new()).await;
        assert!(answer.is_some(), "the hub closed a new connection");
        connection
    }
}

/// An answer that is read as it comes (see [`View::listen`]). Dropping it closes the connection.
pub struct Listener {
    pub status: StatusCode,
    pub headers: http::HeaderMap,
    /// What came so far.
    pub text: String,
    body: hyper::body::Incoming,
    _sender: hyper::client::conn::http1::SendRequest<Full<Bytes>>,
}

impl Listener {
    /// Reads the next piece. False once the hub ended the answer.
    async fn next(&mut self) -> bool {
        match self.body.frame().await {
            Some(Ok(frame)) => {
                if let Some(bytes) = frame.data_ref() {
                    self.text.push_str(&String::from_utf8_lossy(bytes));
                }
                true
            }
            _ => false,
        }
    }

    /// The events that came in full. The connection may cut one anywhere.
    pub fn whole(&self) -> &str {
        (self.text.rfind("\n\n")).map_or("", |end| &self.text[..end + 2])
    }

    /// Reads until an event with `part` came.
    pub async fn until(&mut self, part: &str) {
        self.until_so(part, |text| text.contains(part)).await;
    }

    /// Reads until `fits` says so of all events that came in full.
    pub async fn until_so(&mut self, what: &str, fits: impl Fn(&str) -> bool) {
        let read = tokio::time::timeout(WAIT, async {
            while !fits(self.whole()) {
                if !self.next().await {
                    return false;
                }
            }
            true
        });
        let found = read.await == Ok(true);
        assert!(found, "{what:?} did not come: {}", self.text);
    }

    /// Reads until the hub ends the answer.
    pub async fn ended(&mut self) {
        let read = tokio::time::timeout(WAIT, async { while self.next().await {} });
        let ended = read.await.is_ok();
        assert!(ended, "the hub goes on: {}", self.text);
    }

    /// The ID a listener goes on from.
    pub fn last_event(&self) -> String {
        (self.whole().lines().rev())
            .find_map(|line| line.strip_prefix("id: "))
            .expect("an ID")
            .to_owned()
    }
}

/// A connection to the hub kept open between requests (see [`View::connect`]).
pub struct KeptConnection {
    port: u16,
    sender: hyper::client::conn::http1::SendRequest<Full<Bytes>>,
}

impl KeptConnection {
    /// Sends one request and reads the whole answer, or returns `None` once the hub has closed
    /// the connection.
    pub async fn send(
        &mut self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: impl Into<Bytes>,
    ) -> Option<StatusCode> {
        self.sender.ready().await.ok()?;
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("host", format!("127.0.0.1:{}", self.port));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = self
            .sender
            .send_request(request.body(Full::new(body.into())).unwrap())
            .await
            .ok()?;
        let status = response.status();
        response.into_body().collect().await.ok()?;
        Some(status)
    }
}

/// Raises this process's limit on open files to `wanted`, or as far as the system allows: a test
/// that holds thousands of connections, at both ends, needs more than some shells allow.
pub fn allow_open_files(wanted: u64) {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: both calls only read or write the `rlimit` passed to them.
    unsafe {
        assert_eq!(libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit), 0);
        if limit.rlim_cur >= wanted as libc::rlim_t {
            return;
        }
        limit.rlim_cur = limit.rlim_max.min(wanted as libc::rlim_t);
        assert_eq!(libc::setrlimit(libc::RLIMIT_NOFILE, &limit), 0);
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

/// A way to the hub that can be cut.
pub struct Wire {
    pub address: String,
    lines: Arc<tokio::sync::Mutex<tokio::task::JoinSet<()>>>,
}

impl Wire {
    pub async fn to(fleet: &Fleet) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let lines: Arc<tokio::sync::Mutex<tokio::task::JoinSet<()>>> = Arc::default();
        let (kept, target) = (Arc::clone(&lines), fleet.address);
        tokio::spawn(async move {
            while let Ok((mut near, _)) = listener.accept().await {
                kept.lock().await.spawn(async move {
                    if let Ok(mut far) = TcpStream::connect(target).await {
                        let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
                    }
                });
            }
        });
        Self { address, lines }
    }

    pub async fn cut(&self) {
        self.lines.lock().await.shutdown().await;
    }
}

/// Writes a program that can be started at once. `cp` makes the file, because Linux refuses to run
/// one that is open for writing, and a program another test starts meanwhile would inherit it open
/// from this process.
pub fn write_program(path: &std::path::Path, text: impl AsRef<[u8]>, mode: u32) {
    let mut draft = path.as_os_str().to_owned();
    draft.push(".draft");
    std::fs::write(&draft, text).unwrap();
    std::fs::set_permissions(&draft, std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
    let copied = std::process::Command::new("cp")
        .arg("-p")
        .args([draft.as_os_str(), path.as_os_str()])
        .status()
        .unwrap();
    assert!(copied.success());
    std::fs::remove_file(draft).unwrap();
}

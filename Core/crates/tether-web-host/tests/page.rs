//! What a browser sees of the page's server: its files, pairing, the device list, pictures, input,
//! the tools of its panels, and uploads. The devices are made up.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use http::HeaderValue;
use image::ImageFormat;
use serde_json::{Value, json};
use tether_core::browser_host::{BrowserHost, BrowserManagement, BrowserPairingRequest};
use tether_core::device::{DeviceBackend, DeviceRegistry};
use tether_core::host::{ApprovalDecision, FixedApprovals, RecordingService};
use tether_core::model::{DeviceResult, Recording};
use tether_core::testing::FakeBackend;
use tether_core::tools::ToolHost;
use tether_remote::connection::{ClientConfig, ClientEvent, PairedHost};
use tether_remote::messages::{
    ClientMessage, ErrorCode, GoodbyeReason, HostMessage, ReplyResult, StreamInfo, StreamRequest,
    ToolResult, TouchPhase, TouchPoint, VideoCodec,
};
use tether_remote::{ClientConnection, VersionRange, generate_keypair};
use tether_web_host::{AgentSetup, Feed, LiveScreen, Page, PageOptions, Picture, Pixels, Screens};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_util::sync::CancellationToken;

const PHONE: &str = "FAKE-IPHONE";

/// Writes its movie when the recording stops.
struct Recorder(PathBuf, Mutex<bool>);

#[async_trait]
impl RecordingService for Recorder {
    async fn start_recording(
        &self,
        device_id: &str,
        path: Option<PathBuf>,
    ) -> Result<Recording, String> {
        assert_eq!(path, None, "a page cannot name a file");
        *self.1.lock().unwrap() = true;
        Ok(Recording {
            device_id: device_id.into(),
            path: self.0.display().to_string(),
            started_at: std::time::SystemTime::now(),
        })
    }

    async fn recording_status(&self, _: &str) -> Result<bool, String> {
        Ok(*self.1.lock().unwrap())
    }

    async fn stop_recording(&self, _: &str) -> Result<PathBuf, String> {
        *self.1.lock().unwrap() = false;
        std::fs::write(&self.0, "a movie").unwrap();
        Ok(self.0.clone())
    }
}

/// A phone's display that is blue and changes its picture whenever it is asked.
struct Blue;

#[async_trait]
impl LiveScreen for Blue {
    async fn next(&self, after: u64) -> DeviceResult<Picture> {
        Ok(Picture {
            sequence: after + 1,
            age: Duration::ZERO,
            pixels: Pixels::Bgra {
                width: 4,
                height: 8,
                stride: 20,
                // The last pixel of a row is padding.
                rows: [[250, 0, 0, 0].repeat(4), vec![0, 255, 0, 0]]
                    .concat()
                    .repeat(8),
            },
        })
    }
}

#[async_trait]
impl Screens for Blue {
    async fn open(&self, device_id: &str) -> Option<Arc<dyn LiveScreen>> {
        (device_id == PHONE).then(|| Arc::new(Self) as Arc<dyn LiveScreen>)
    }
}

struct Setup {
    folder: tempfile::TempDir,
    devices: Arc<FakeBackend>,
    access: Arc<tether_web_host::Access>,
    stop: CancellationToken,
}

impl Drop for Setup {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

async fn setup() -> Setup {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("web");
    std::fs::create_dir_all(root.join("assets")).unwrap();
    std::fs::create_dir(folder.path().join("scratch")).unwrap();
    for (name, text) in [
        ("web/index.html", "<title>Tether</title>"),
        ("web/assets/app.js", "plain"),
        ("web/assets/app.js.br", "compressed"),
        ("web/.hidden", "hidden"),
        ("secret", "secret"),
    ] {
        std::fs::write(folder.path().join(name), text).unwrap();
    }
    std::os::unix::fs::symlink("../secret", root.join("link")).unwrap();

    let page = Page::bind(PageOptions {
        root: Some(root),
        port: 0,
        allowed_hosts: vec!["tether.example.com".into()],
        host_name: "Workbench".into(),
        scratch: folder.path().join("scratch"),
        unavailable: vec!["set_camera_feed"],
    })
    .await
    .unwrap();
    let devices = Arc::new(FakeBackend::new());
    let backends = vec![devices.clone() as Arc<dyn DeviceBackend>];
    let feed = Arc::new(Feed::new(&AgentSetup {
        address: "/tmp/mcp.sock".into(),
        helper: "/opt/tether-mcp".into(),
        environment: vec![],
    }));
    let yes = Arc::new(FixedApprovals(ApprovalDecision::AllowOnce));
    let mut host = ToolHost::new(DeviceRegistry::new(backends), yes, feed.clone());
    let movie = folder.path().join("Fake \"iPhone\".mp4");
    host.recording = Some(Arc::new(Recorder(movie, Mutex::default())));
    let (access, stop) = (page.access(), CancellationToken::new());
    tokio::spawn(page.serve(Arc::new(host), feed, Arc::new(Blue), stop.clone()));
    Setup {
        folder,
        devices,
        access,
        stop,
    }
}

impl Setup {
    /// One request, and the answer's head and body.
    async fn ask(&self, line: &str, headers: &str) -> (String, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", self.access.port()))
            .await
            .unwrap();
        let request = format!("{line} HTTP/1.1\r\n{headers}\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).await.unwrap();
        let answer = String::from_utf8(answer).unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        (head.to_ascii_lowercase(), body.to_owned())
    }

    async fn get(&self, path: &str) -> (String, String) {
        self.ask(&format!("GET {path}"), "Host: localhost\r\n")
            .await
    }

    async fn socket(
        &self,
        host: &str,
        origin: &str,
    ) -> Result<WebSocketStream<TcpStream>, tokio_tungstenite::tungstenite::Error> {
        let stream = TcpStream::connect(("127.0.0.1", self.access.port()))
            .await
            .unwrap();
        let mut request = format!("ws://{host}/ws").into_client_request().unwrap();
        request
            .headers_mut()
            .insert("Origin", HeaderValue::from_str(origin).unwrap());
        tokio_tungstenite::client_async(request, stream)
            .await
            .map(|(socket, _)| socket)
    }

    fn code(&self) -> String {
        let link = self.access.link().unwrap();
        link.rsplit_once("#pair=").unwrap().1.to_owned()
    }

    async fn browser(&self) -> Browser {
        let connection = ClientConnection::pair(config(), &self.code()).unwrap();
        Browser::open(self, connection).await
    }
}

fn config() -> ClientConfig {
    ClientConfig {
        client_id: "browser".into(),
        client_name: "Test Browser".into(),
        identity: generate_keypair(),
        versions: VersionRange::CURRENT,
    }
}

/// A browser with the page open.
struct Browser {
    socket: WebSocketStream<TcpStream>,
    connection: ClientConnection,
    heard: Vec<ClientEvent>,
    requests: u32,
}

impl Browser {
    async fn open(setup: &Setup, connection: ClientConnection) -> Self {
        let here = format!("localhost:{}", setup.access.port());
        let socket = setup.socket(&here, &format!("http://{here}")).await;
        let mut browser = Self {
            socket: socket.unwrap(),
            connection,
            heard: vec![],
            requests: 0,
        };
        browser.flush().await;
        browser
    }

    async fn flush(&mut self) {
        let bytes = self.connection.take_outgoing();
        if !bytes.is_empty() {
            self.socket.send(Message::from(bytes)).await.unwrap();
        }
    }

    async fn send(&mut self, message: ClientMessage) {
        self.connection.send(&message).unwrap();
        self.flush().await;
    }

    /// The first thing heard that `wanted` takes. What came before it is forgotten.
    async fn hear<T>(&mut self, wanted: impl Fn(&ClientEvent) -> Option<T>) -> T {
        let listen = async {
            loop {
                while !self.heard.is_empty() {
                    if let Some(found) = wanted(&self.heard.remove(0)) {
                        return found;
                    }
                }
                let message = self.socket.next().await.expect("the host hung up").unwrap();
                if let Message::Binary(bytes) = message {
                    self.heard = self.connection.receive(&bytes).unwrap();
                    self.flush().await;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(20), listen)
            .await
            .expect("the host stayed silent")
    }

    async fn message<T>(&mut self, wanted: impl Fn(&HostMessage) -> Option<T>) -> T {
        self.hear(|event| match event {
            ClientEvent::Message(message) => wanted(message),
            _ => None,
        })
        .await
    }

    async fn ask(&mut self, request: impl FnOnce(u32) -> ClientMessage) -> ReplyResult {
        self.requests += 1;
        let id = self.requests;
        self.send(request(id)).await;
        self.message(|message| match message {
            HostMessage::Reply { request_id, result } if *request_id == id => Some(result.clone()),
            _ => None,
        })
        .await
    }

    async fn call(&mut self, tool: &str, arguments: Value) -> ReplyResult {
        self.ask(|request_id| ClientMessage::CallTool {
            request_id,
            device_id: PHONE.into(),
            tool: tool.into(),
            arguments_json: arguments.to_string(),
        })
        .await
    }

    async fn tool(&mut self, tool: &str, arguments: Value) -> ToolResult {
        match self.call(tool, arguments).await {
            ReplyResult::Tool(result) => result,
            other => panic!("{tool}: {other:?}"),
        }
    }

    async fn stream(&mut self) -> StreamInfo {
        let request = StreamRequest {
            device_id: PHONE.into(),
            max_fps: 60,
            max_long_side: 100,
            codecs: vec![VideoCodec::Hevc, VideoCodec::Mjpeg],
        };
        let started = self
            .ask(|request_id| ClientMessage::StartStream {
                request_id,
                request,
            })
            .await;
        match started {
            ReplyResult::StreamStarted(info) => info,
            other => panic!("{other:?}"),
        }
    }
}

fn refusal(result: ReplyResult) -> (ErrorCode, String) {
    match result {
        ReplyResult::Failed(error) => (error.code, error.message),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn the_page_is_served_under_its_own_names_only() {
    let setup = setup().await;
    let (head, body) = setup.get("/").await;
    assert!(head.starts_with("http/1.1 200"), "{head}");
    assert_eq!(body, "<title>Tether</title>");
    for header in [
        "content-security-policy: default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; ",
        "wss://tether.example.com:*",
        "frame-ancestors 'none'",
        "x-content-type-options: nosniff",
        "cache-control: no-cache",
    ] {
        assert!(head.contains(header), "{header} is not in {head}");
    }

    let (head, body) = setup.get("/assets/app.js").await;
    assert!(head.contains("immutable") && !head.contains("content-encoding"));
    assert_eq!(body, "plain");
    let takes = "Host: localhost\r\nAccept-Encoding: gzip;q=0, br\r\n";
    let (head, body) = setup.ask("GET /assets/app.js", takes).await;
    assert!(head.contains("content-encoding: br") && head.contains("text/javascript"));
    assert_eq!(body, "compressed");

    let (_, config) = setup.get("/config.json").await;
    let config: Value = serde_json::from_str(&config).unwrap();
    assert_eq!(config["hostName"], "Workbench");

    for path in [
        "/missing",
        "/../secret",
        "/%2e%2e/secret",
        "/link",
        "/.hidden",
        "/assets",
        "/downloads/guess",
    ] {
        let (head, body) = setup.get(path).await;
        assert!(head.starts_with("http/1.1 404"), "{path}: {head}");
        assert_eq!(body, "Not Found\n");
    }

    for (request, headers, wanted) in [
        ("GET /", "Host: evil.example.com\r\n", "403"),
        ("GET /", "", "400"),
        ("GET /", "Host: localhost\r\nHost: localhost\r\n", "400"),
        ("GET /", "Host: tether.example.com\r\n", "200"),
        ("POST /", "Host: localhost\r\n", "405"),
        ("GET /ws", "Host: localhost\r\n", "426"),
    ] {
        let (head, _) = setup.ask(request, headers).await;
        assert!(head.starts_with(&format!("http/1.1 {wanted}")), "{head}");
    }
}

#[tokio::test]
async fn only_the_page_itself_may_open_the_connection() {
    let setup = setup().await;
    let own = format!("localhost:{}", setup.access.port());
    for (host, origin, opens) in [
        (own.as_str(), format!("http://{own}"), true),
        (
            "tether.example.com",
            "https://tether.example.com".into(),
            true,
        ),
        // A proxy may pass its own name for this computer on.
        (&own, "https://tether.example.com".into(), true),
        (&own, "http://tether.example.com".into(), false),
        (&own, "https://evil.example.com".into(), false),
        (&own, "http://localhost:1".into(), false),
        (&own, "null".into(), false),
    ] {
        let opened = setup.socket(host, &origin).await.is_ok();
        assert_eq!(opened, opens, "{origin} at {host}");
    }
}

#[tokio::test]
async fn a_browser_pairs_once_and_comes_back_until_it_is_disconnected() {
    let setup = setup().await;
    let config = config();
    let connection = ClientConnection::pair(config.clone(), &setup.code()).unwrap();
    let mut browser = Browser::open(&setup, connection).await;
    let paired: PairedHost = browser
        .hear(|event| match event {
            ClientEvent::Paired(host) => Some(host.clone()),
            _ => None,
        })
        .await;
    assert_eq!(paired.host_name, "Workbench");
    drop(browser);

    let connection = ClientConnection::connect(config.clone(), paired.clone()).unwrap();
    let mut browser = Browser::open(&setup, connection).await;
    let established =
        |event: &ClientEvent| matches!(event, ClientEvent::Established { .. }).then_some(());
    browser.hear(established).await;
    browser.send(ClientMessage::SubscribeDevices).await;
    let names = browser
        .message(|message| match message {
            HostMessage::RegisteredDevices { devices } => {
                let names = devices.iter().map(|listed| listed.device.name.clone());
                Some(names.collect::<Vec<_>>())
            }
            _ => None,
        })
        .await;
    assert!(names.contains(&"Fake iPhone".into()), "{names:?}");

    let clients = setup.access.manage_clients(BrowserManagement::Clients);
    let clients: Value = serde_json::from_str(&clients.await.unwrap()).unwrap();
    assert_eq!(clients["clients"][0]["name"], "Test Browser");
    let gone = BrowserManagement::Disconnect {
        id: "browser".into(),
    };
    setup.access.manage_clients(gone).await.unwrap();
    let reason = browser
        .message(|message| match message {
            HostMessage::Goodbye { reason } => Some(*reason),
            _ => None,
        })
        .await;
    assert_eq!(reason, GoodbyeReason::Revoked);

    // Its keys are worth nothing now.
    let connection = ClientConnection::connect(config, paired).unwrap();
    let mut browser = Browser::open(&setup, connection).await;
    let rejected = |event: &ClientEvent| matches!(event, ClientEvent::Rejected(_)).then_some(());
    browser.hear(rejected).await;
}

#[tokio::test]
async fn a_changed_link_ends_the_old_one_and_the_network_is_refused() {
    let setup = setup().await;
    let old = setup.code();
    let rotated = setup.access.manage_clients(BrowserManagement::Rotate).await;
    let rotated: Value = serde_json::from_str(&rotated.unwrap()).unwrap();
    assert_eq!(rotated["url"], setup.access.link().unwrap());
    assert_ne!(old, setup.code());
    let mut late = Browser::open(&setup, ClientConnection::pair(config(), &old).unwrap()).await;
    late.hear(|event| matches!(event, ClientEvent::Rejected(_)).then_some(()))
        .await;

    let network = BrowserPairingRequest {
        network: true,
        ..Default::default()
    };
    let refused = setup.access.start_browser_pairing(network).await;
    assert!(refused.unwrap_err().contains("this computer only"));
}

#[tokio::test]
async fn the_picture_is_live_and_a_finger_reaches_the_device() {
    let setup = setup().await;
    let mut browser = setup.browser().await;
    browser
        .hear(|event| matches!(event, ClientEvent::Established { .. }).then_some(()))
        .await;
    let info = browser.stream().await;
    assert_eq!(info.codec, VideoCodec::Mjpeg);
    assert_eq!(info.height, 100);
    for sequence in 1..=6 {
        let frame = browser
            .message(|message| match message {
                HostMessage::VideoFrame(frame) => Some(frame.clone()),
                _ => None,
            })
            .await;
        assert_eq!(frame.sequence, sequence);
        let picture = image::load_from_memory_with_format(&frame.data, ImageFormat::Jpeg);
        let picture = picture.unwrap().to_rgb8();
        assert_eq!(picture.dimensions(), (info.width, info.height));
        let [red, green, blue] = picture.get_pixel(info.width - 1, 50).0;
        assert!(red < 10 && green < 10 && blue > 240, "{red} {green} {blue}");
        browser
            .send(ClientMessage::VideoAck {
                stream_id: info.stream_id,
                sequence,
            })
            .await;
    }

    for (phase, y) in [(TouchPhase::Began, 0.5), (TouchPhase::Ended, 0.25)] {
        let touches = vec![TouchPoint {
            finger: 0,
            phase,
            x: 0.5,
            y,
        }];
        let device_id = PHONE.into();
        browser
            .send(ClientMessage::Touches { device_id, touches })
            .await;
    }
    let phone = setup.devices.fake_session(PHONE).unwrap();
    let arrived = async {
        while phone.touches().len() < 2 {
            // real-time: the touches cross a real socket, and the made-up phone tells nobody.
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), arrived)
        .await
        .unwrap();
    let touches = phone.touches();
    assert!(touches[0].1.y > touches[1].1.y, "{touches:?}");

    // The picture ends with the device.
    let stopped = browser
        .ask(|request_id| ClientMessage::Shutdown {
            request_id,
            device_id: PHONE.into(),
        })
        .await;
    assert_eq!(stopped, ReplyResult::Done);
}

#[tokio::test]
async fn the_panels_call_what_the_host_offers() {
    let setup = setup().await;
    let mut browser = setup.browser().await;
    browser
        .hear(|event| matches!(event, ClientEvent::Established { .. }).then_some(()))
        .await;
    let listed = browser
        .ask(|request_id| ClientMessage::ListTools { request_id })
        .await;
    let ReplyResult::Tools { tools } = listed else {
        panic!("{listed:?}")
    };
    let offers = |name: &str| tools.iter().any(|tool| tool.name == name);
    assert!(offers("get_device_settings") && offers("linux_host") && offers("start_recording"));
    assert!(!offers("set_camera_feed") && !offers("build_and_run"));

    let settings = browser.tool("get_device_settings", json!({})).await;
    assert!(!settings.is_error, "{settings:?}");
    let camera = browser
        .call("set_camera_feed", json!({"source": "off"}))
        .await;
    assert_eq!(refusal(camera).0, ErrorCode::Unsupported);
    // A page is not an agent: what only agents may do is not there.
    refusal(browser.call("build_and_run", json!({})).await);
    refusal(browser.call("list_devices", json!("text")).await);

    // The browser that made a recording gets it, once.
    browser.tool("start_recording", json!({})).await;
    let stopped = browser.tool("stop_recording", json!({})).await;
    assert!(!stopped.text.contains(setup.folder.path().to_str().unwrap()));
    let stopped: Value = serde_json::from_str(&stopped.text).unwrap();
    let path = format!("/{}", stopped["download"]["path"].as_str().unwrap());
    let (head, _) = setup
        .ask(&format!("HEAD {path}"), "Host: localhost\r\n")
        .await;
    assert!(head.starts_with("http/1.1 405"), "{head}");
    let (head, movie) = setup.get(&path).await;
    assert!(head.contains("filename=\"fake _iphone_.mp4\""), "{head}");
    assert_eq!(movie, "a movie");
    assert!(setup.get(&path).await.0.starts_with("http/1.1 404"));
}

#[tokio::test]
async fn an_app_arrives_in_pieces_and_leaves_no_copy_behind() {
    let setup = setup().await;
    let mut browser = setup.browser().await;
    browser
        .hear(|event| matches!(event, ClientEvent::Established { .. }).then_some(()))
        .await;
    let piece = |name: &str, offset: u32, total: u32, data: &[u8]| {
        let (file_name, data) = (name.to_owned(), data.to_vec());
        move |request_id| ClientMessage::AppUploadChunk {
            request_id,
            device_id: PHONE.into(),
            file_name,
            offset,
            total_bytes: total,
            data,
        }
    };
    let text = browser.ask(piece("Notes.ipa", 0, 4, b"text")).await;
    assert!(refusal(text).1.contains("not a ZIP archive"));
    let other = browser.ask(piece("Notes.apk", 0, 4, b"PK\x03\x04")).await;
    assert!(refusal(other).1.contains("Choose an .ipa file"));
    let late = browser.ask(piece("Notes.ipa", 4, 8, b"rest")).await;
    assert!(refusal(late).1.contains("Start the app upload again"));

    let first = browser
        .ask(piece("../Notes.ipa", 0, 8, b"PK\x03\x04"))
        .await;
    assert_eq!(first, ReplyResult::Done);
    let scratch = setup.folder.path().join("scratch");
    let kept = |folder: &Path| std::fs::read_dir(folder).unwrap().count();
    assert_eq!(kept(&scratch), 1);
    let gap = browser.ask(piece("../Notes.ipa", 6, 8, b"st")).await;
    refusal(gap);
    assert_eq!(kept(&scratch), 0);

    browser.ask(piece("Notes.ipa", 0, 8, b"PK\x03\x04")).await;
    let installed = browser.ask(piece("Notes.ipa", 4, 8, b"rest")).await;
    assert_eq!(installed, ReplyResult::Done);
    assert_eq!(kept(&scratch), 0);
}

#[tokio::test]
async fn a_host_that_stops_says_goodbye() {
    let setup = setup().await;
    let mut browser = setup.browser().await;
    browser
        .hear(|event| matches!(event, ClientEvent::Established { .. }).then_some(()))
        .await;
    setup.stop.cancel();
    let reason = browser
        .message(|message| match message {
            HostMessage::Goodbye { reason } => Some(*reason),
            _ => None,
        })
        .await;
    assert_eq!(reason, GoodbyeReason::ServerStopping);
}

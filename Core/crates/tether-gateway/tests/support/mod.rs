//! A real hub with a stand-in for a Mac, whose devices show one fixed screen, and the gateway in
//! front of it.

#[path = "../../../tether-hub/tests/library/archives.rs"]
mod archives;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use tether_gateway::Gateway;
use tether_hub::store::StateDir;
use tether_hub::{Hub, HubConfig, admin};
use tether_hub_link::agent::{self, DeviceAgent, Reply, Request};
use tether_hub_link::watch::FrameSize;
use tether_hub_link::{
    Connector, ConnectorConfig, Counters, DeviceSummary, HostActions, LoadSource, MemberRef,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

pub fn png() -> Vec<u8> {
    STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap()
}

/// What the Mac was asked to do, as `<device> <tool>`, in order, with `take` and `free` for the
/// start and the end of a hold.
#[derive(Clone, Default)]
pub struct Asked(Arc<Mutex<Vec<String>>>, Arc<AtomicUsize>);

/// How many claims the tablet refuses after a hold, for which it was started, as if it were still
/// shutting down.
const REFUSED: usize = 2;

impl Asked {
    /// The steps, without the holds around them.
    pub fn all(&self) -> Vec<String> {
        let mut all = self.with_holds();
        all.retain(|step| !step.ends_with(" take") && !step.ends_with(" free"));
        all
    }

    pub fn with_holds(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }

    fn note(&self, device: &str, step: &str) {
        self.0.lock().unwrap().push(format!("{device} {step}"));
    }
}

struct TestMac(Asked);

struct TestDevice {
    id: String,
    asked: Asked,
    /// What was typed into the one field, and whether the button was tapped.
    screen: Mutex<(String, bool)>,
    claimed: AtomicBool,
}

/// A Mac with nothing else to do, whatever the machine of the test does.
struct Idle(std::sync::atomic::AtomicU64);

impl LoadSource for Idle {
    fn counters(&self) -> Option<Counters> {
        let readings = 1 + self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(Counters {
            busy_ticks: readings,
            total_ticks: readings * 100,
            memory_used_bytes: 1 << 30,
            memory_total_bytes: 32 << 30,
        })
    }
}

fn device(id: &str, name: &str, kind: &str, platform: &str, state: &str) -> DeviceSummary {
    serde_json::from_value(json!({
        "id": id, "name": name, "kind": kind, "platform": platform, "state": state,
        "os_version": "26.0", "capabilities": ["ui_tree"],
    }))
    .unwrap()
}

#[async_trait]
impl HostActions for TestMac {
    async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
        Err("Nobody pairs a browser here.".into())
    }

    fn allows_agents(&self) -> bool {
        true
    }

    async fn devices(&self) -> Vec<DeviceSummary> {
        vec![
            device("ipad", "Test iPad", "simulator", "iPadOS", "shutdown"),
            device("iphone", "Test iPhone", "simulator", "iOS", "booted"),
            device("pixel", "Test Pixel", "emulator", "Android", "booted"),
        ]
    }

    fn agent(&self, device: String, _: FrameSize) -> Option<Arc<dyn DeviceAgent>> {
        Some(Arc::new(TestDevice {
            id: device,
            asked: self.0.clone(),
            screen: Mutex::new(("Sam".into(), false)),
            claimed: AtomicBool::new(false),
        }))
    }
}

#[async_trait]
impl DeviceAgent for TestDevice {
    async fn claim(&self) -> Result<(), agent::ClaimError> {
        let left = |left: usize| left.checked_sub(1);
        if self.id == "ipad" && self.asked.1.try_update(Relaxed, Relaxed, left).is_ok() {
            return Err(agent::ClaimError::Waiting(agent::Admission::Capacity));
        }
        self.claimed.store(true, Relaxed);
        self.asked.note(&self.id, "take");
        Ok(())
    }

    async fn renew(&self) -> bool {
        true
    }

    async fn frame(&self) -> Option<Vec<u8>> {
        None
    }

    async fn call(&self, request: Request, _: CancellationToken) -> Reply {
        self.asked.note(&self.id, &request.tool);
        let done = || Reply::Done {
            text: "Done.".into(),
        };
        let argument = |name: &str| request.arguments.get(name).cloned().unwrap_or_default();
        match request.tool.as_str() {
            "boot_device" | "open_url" | "settle" => done(),
            "launch_app" if argument("bundle_id") == "com.example.lakeside" => done(),
            "launch_app" => Reply::Failed {
                message: agent::LAUNCH_NOT_INSTALLED.into(),
            },
            "tap" if argument("ref") == "@e99" => Reply::Failed {
                message: "unknown_ref: @e99 was never issued on this device.".into(),
            },
            "tap" => {
                // real-time: long enough to hang up in the middle. A later one fails nothing.
                tokio::time::sleep(Duration::from_millis(100)).await;
                if argument("ref") == "@e3" {
                    self.screen.lock().unwrap().1 = true;
                }
                Reply::Gesture {
                    point: [160.0, 222.0],
                    end: None,
                    pinch_radii: None,
                    verified: None,
                }
            }
            "type_text" => {
                assert_eq!(argument("clear"), true);
                self.screen.lock().unwrap().0 = argument("text").as_str().unwrap().into();
                done()
            }
            "screenshot" => Reply::Image {
                mime: "image/png".into(),
                data: STANDARD.encode(png()),
            },
            "query_ui_tree" => {
                let (name, reserved) = self.screen.lock().unwrap().clone();
                let button = if reserved { "Reserved" } else { "Reserve" };
                let text = json!({
                    "screen": {"width": 320, "height": 640},
                    "elements": [
                        {"ref": "@e1", "role": "StaticText", "label": "Lakeside", "enabled": true,
                         "selected": false, "frame": {"x": 20, "y": 60, "width": 280, "height": 40}},
                        {"ref": "@e2", "role": "TextField", "label": "Name", "value": name,
                         "identifier": "name", "enabled": true, "selected": false,
                         "frame": {"x": 20, "y": 120, "width": 280, "height": 44}},
                        {"ref": "@e3", "role": "Button", "label": button, "enabled": true,
                         "selected": false, "frame": {"x": 20, "y": 200, "width": 280, "height": 44}},
                        {"ref": "@e4", "role": "Button", "label": "Below the screen",
                         "enabled": true, "selected": false, "offscreen": true,
                         "frame": {"x": 20, "y": 900, "width": 280, "height": 44}},
                    ],
                });
                Reply::Done {
                    text: text.to_string(),
                }
            }
            other => Reply::Failed {
                message: format!("This stand-in has no {other}."),
            },
        }
    }

    async fn install(&self, build: &agent::build::Staged, _: CancellationToken) -> Reply {
        self.asked.note(&self.id, "install_app");
        assert_eq!(build.target(), agent::build::Target::Virtual);
        assert!(self.claimed.load(Relaxed));
        // The hub repacks the simulator archive before transferring it to the Mac.
        let bytes = std::fs::read(build.path()).unwrap();
        let archive = rawzip::ZipArchive::from_slice(&bytes).unwrap();
        assert!(
            archive
                .entries()
                .any(|file| file.unwrap().file_path().as_bytes() == b"Payload/Notes.app/Notes")
        );
        if self.id == "iphone" {
            Reply::Done {
                text: "Installed.".into(),
            }
        } else {
            Reply::Failed {
                message: agent::INSTALL_DECLINED.into(),
            }
        }
    }

    async fn release(&self) {
        // A refused claim ends in a release too.
        if self.id == "ipad" && self.claimed.load(Relaxed) {
            self.asked.1.store(REFUSED, Relaxed);
        }
        self.asked.note(&self.id, "free");
    }
}

pub struct Answer {
    pub status: u16,
    pub head: String,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

/// Sends one request on a connection of its own.
pub async fn send(
    address: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: impl AsRef<[u8]>,
) -> Answer {
    let body = body.as_ref();
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nhost: 127.0.0.1:{}\r\nconnection: close\r\ncontent-length: {}\r\n",
        address.port(),
        body.len()
    );
    for (name, value) in headers {
        request += &format!("{name}: {value}\r\n");
    }
    request += "\r\n";
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    // The server may answer and close before it has read a body it refuses.
    let _ = stream.write_all(body).await;
    let mut reply = Vec::new();
    let _ = stream.read_to_end(&mut reply).await;
    let split = (reply.windows(4))
        .position(|bytes| bytes == b"\r\n\r\n")
        .expect("an HTTP answer");
    let head = String::from_utf8(reply[..split].to_vec()).unwrap();
    Answer {
        status: head.split(' ').nth(1).unwrap().parse().unwrap(),
        body: reply[split + 4..].to_vec(),
        head,
    }
}

pub fn body(token: &str, command: &str, words: &[&str], flags: Value, session: &str) -> Value {
    json!({
        "jsonrpc": "2.0", "id": "1", "method": "tool.command",
        "params": {"session": session, "command": command, "positionals": words,
            "flags": flags, "token": token},
    })
}

pub struct Fleet {
    pub gateway: Gateway,
    pub asked: Asked,
    /// A token that may use devices, another one, and one that only reads reports.
    pub token: String,
    pub second: String,
    pub reports: String,
    _connector: Connector,
    _page: TcpListener,
    _hub: Hub,
    address: SocketAddr,
    cookie: String,
}

impl Fleet {
    pub async fn start(idle: Duration) -> Self {
        tether_hub::set_quiet(true);
        let folder = tether_scratch::folder("gateway");
        let state = StateDir::open(&folder).unwrap();
        // A hub needs to know its own port, so it cannot be left to choose one.
        let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = free.local_addr().unwrap();
        drop(free);
        let hub = Hub::start(HubConfig {
            listen: address,
            state_dir: folder,
            public_origin: None,
            trusted_proxies: Default::default(),
            web_root: None,
            session_grace: tether_hub_link::sessions::DEFAULT_GRACE,
            load_limit: Some(tether_hub_link::protocol::DEFAULT_LOAD_LIMIT_PERCENT),
            agent_devices: None,
            settings: Default::default(),
            operations: Default::default(),
            upload_window: tether_hub::UPLOAD_RATE_WINDOW,
        })
        .await
        .unwrap();
        let origin = format!("http://127.0.0.1:{}", address.port());

        let page = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (_, host_token) = admin::add_host(&state, "Test Mac").unwrap();
        let mut config = ConnectorConfig::new(&origin, host_token, page.local_addr().unwrap());
        config.load_source = Some(Arc::new(Idle(Default::default())));
        config.load_interval = Duration::from_millis(50);
        config.sessions = true;
        let asked = Asked::default();
        let connector = Connector::start(config, Arc::new(TestMac(asked.clone()))).unwrap();

        let account = |cookie: String, fields: Value| {
            let origin = origin.clone();
            async move {
                let headers = [
                    ("origin", origin.as_str()),
                    ("cookie", cookie.as_str()),
                    ("content-type", "application/json"),
                ];
                let answer = send(
                    address,
                    "POST",
                    "/api/account",
                    &headers,
                    &fields.to_string(),
                )
                .await;
                assert_eq!(answer.status / 100, 2, "{}", answer.head);
                answer
            }
        };
        let setup = json!({"action": "setup", "name": "Admin", "email": "admin@example.com",
            "password": "correct horse passing"});
        let signed_in = account(String::new(), setup).await;
        let cookie = (signed_in.head.lines())
            .find_map(|line| line.strip_prefix("set-cookie: "))
            .and_then(|cookie| cookie.split(';').next())
            .unwrap()
            .to_owned();
        let mut tokens = Vec::new();
        for (name, devices) in [("One", true), ("Two", true), ("Reports", false)] {
            let fields = json!({"action": "token", "name": name, "host": false, "write": false,
                "devices": devices});
            let made = account(cookie.clone(), fields).await.json();
            tokens.push(made["token"].as_str().unwrap().to_owned());
        }

        let gateway = Gateway::start(
            "127.0.0.1:0".parse().unwrap(),
            tether_gateway::Hub::new(&origin).unwrap(),
            idle,
        )
        .await
        .unwrap();
        let reports = tokens.pop().unwrap();
        let second = tokens.pop().unwrap();
        let fleet = Self {
            gateway,
            asked,
            token: tokens.pop().unwrap(),
            second,
            reports,
            _connector: connector,
            _page: page,
            _hub: hub,
            address,
            cookie,
        };
        fleet.wait_for_devices().await;
        fleet
    }

    /// Upload as a member, independently of the device token the gateway sees.
    pub async fn add_build(&self) -> i64 {
        let bytes = archives::simulator_bundle();
        let answer = send(
            self.address,
            "POST",
            "/api/v1/builds",
            &[
                ("origin", &format!("http://{}", self.address)),
                ("cookie", &self.cookie),
                ("content-type", archives::FORM),
            ],
            archives::multipart("Notes.app.zip", &bytes, &[]),
        )
        .await;
        assert_eq!(answer.status / 100, 2);
        answer.json()["id"].as_i64().unwrap()
    }

    /// Waits until the Mac's devices are listed and can be read.
    async fn wait_for_devices(&self) {
        let ready = async {
            loop {
                let reply = self.run(&self.token, "snapshot", json!({}), "ready").await;
                if reply["result"]["ok"] == true {
                    break;
                }
                // real-time: a look over HTTP, repeated until the Mac is there.
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        (tokio::time::timeout(Duration::from_secs(20), ready).await).expect("the Mac's devices");
        self.run(&self.token, "close", json!({}), "ready").await;
        self.asked.0.lock().unwrap().clear();
    }

    /// Sends a command as the tool does and returns the whole reply.
    pub async fn run(&self, token: &str, command: &str, flags: Value, session: &str) -> Value {
        self.post(token, command, flags, session).await.json()
    }

    pub async fn post(&self, token: &str, command: &str, flags: Value, session: &str) -> Answer {
        let body = body(token, command, &[], flags, session);
        self.request("POST", "/rpc", token, &body.to_string()).await
    }

    /// A command with its words, in the session `default`.
    pub async fn act(&self, token: &str, words: &[&str], flags: Value) -> Value {
        let body = body(token, words[0], &words[1..], flags, "default");
        self.request("POST", "/rpc", token, &body.to_string())
            .await
            .json()
    }

    pub async fn request(&self, method: &str, path: &str, token: &str, body: &str) -> Answer {
        let bearer = format!("Bearer {token}");
        let headers = [("authorization", bearer.as_str())];
        send(self.gateway.address(), method, path, &headers, body).await
    }
}

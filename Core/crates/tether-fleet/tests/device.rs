//! `tether-fleet device` end to end: real holder processes against a fake loopback hub that speaks
//! the booking API and the agent protocol.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tether_hub_link::{
    WsByteStream,
    agent::{self, Reply},
    lease::{
        self, AdbAbout, Code, DeviceOperation, Feature,
        adb::{AdbDevice, Services},
        commands::{self, CommandDevice},
        markers::HoldMarkers,
        ports::{Arrivals, PortDevice, Ports},
        scope::Io,
        server::{self, Channel, LeaseDevice, Outcome},
        store::Store,
    },
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[path = "device/borrow.rs"]
mod borrow;

const TOKEN: &str = "device-token-private-value";
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

fn session(letter: char) -> String {
    letter.to_string().repeat(43)
}

fn revision() -> String {
    "r".repeat(43)
}

/// What a lying Mac or hub might send to drive the terminal of whoever reads it.
const HOSTILE: &str = "\u{1b}]0;x\u{7}\r\u{7f}\u{9b}2J";

fn assert_printable(text: &str) {
    assert!(
        !text.chars().any(|ch| ch.is_control() && ch != '\n'),
        "{text:?}"
    );
}

#[derive(Default)]
struct Hub {
    /// Replaces the booking status, for ends the hub decides (takeover, revocation).
    status: Option<String>,
    /// Answers booking reads with this HTTP status, for a revoked token or a restarted hub.
    error: Option<u16>,
    /// Every agent tool the Mac received, in order.
    tools: Vec<String>,
    /// Close the connection the next time this tool arrives, before sending its reply.
    lose_reply: Option<&'static str>,
    creates: Vec<Value>,
    /// Every create request, including the ones the hub refused before making a booking.
    attempts: Vec<(String, Value)>,
    renewals: Vec<u64>,
    cancels: usize,
    attaches: usize,
    closed: usize,
    bookings: std::collections::HashMap<String, Booking>,
    busy: bool,
    unauthorized: usize,
    /// How far the hub's clock is from this machine's, in seconds.
    skew: i64,
    /// Refuse renewals with this HTTP status.
    renew_error: Option<u16>,
    /// The arguments of every agent tool the Mac received, beside `tools`.
    arguments: Vec<Value>,
    /// The text of every type_text request.
    typed: Vec<String>,
    /// The longest booking the hub allows; a longer one is refused with its sentence.
    ceiling: Option<u64>,
    /// The hub has no default length, and refuses a booking that names none.
    no_default: bool,
    /// Added to every device row, such as the Mac's own idle limit.
    row: Value,
    /// The readiness report before the holder asks for its booking.
    explain: Value,
    /// The hub has lab phones, and lists them to whoever asks for real devices.
    lab: bool,
    lab_tags: Vec<String>,
    /// The proxy's header on every request, as (is a WebSocket, value).
    proxied: Vec<(bool, Option<String>)>,
    /// Requests that asked for real devices, by path.
    real: Vec<String>,
    /// The hub and the Mac offer files and ports, kept in this folder.
    channel: Option<PathBuf>,
    /// The hub books by what a device must be, and says which device a booking has.
    books: bool,
    advertises_retention: bool,
    /// The hub lends a device by its name, and makes a client wait in line.
    lends: bool,
    /// The hub also has a Mac install a system for a booking.
    downloads: bool,
    /// What the next answers about a booking say instead of the usual: fields of the receipt, or
    /// with `http` a refusal of that status. Null accepts the request but drops the reply.
    line: std::collections::VecDeque<Value>,
    /// The ID of every booking made.
    made: Vec<String>,
    /// Closes the Mac's side of every attachment.
    hang_up: bool,
    /// How the Mac answers a save of the held device: it began, or why not. It closes without an
    /// answer when unset.
    save_answer: Option<Result<&'static str, &'static str>>,
    /// What a booking's receipt says about its save, one after the other. The last one stays.
    saves: Vec<Value>,
}

#[derive(Default)]
struct Booking {
    lease: u64,
    max: u64,
    attached_at: Option<i64>,
    /// What was asked for.
    asked: Value,
    /// The Mac was asked to save its device, and did not refuse.
    given: bool,
}

type Shared = Arc<Mutex<Hub>>;

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// The value of a header in a lowercased request head.
fn header(head: &str, name: &str) -> Option<String> {
    head.lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(": "))
        .map(|value| value.trim().to_owned())
}

/// The one lab phone, as the hub lists it: busy while someone holds it.
fn phones(hub: &Hub) -> Value {
    let held = hub.attaches > hub.closed;
    json!({"items":[{"host":"Lab Mac","sessionId":session('P'),"revision":revision(),
        "name":"lab-phone-1","displayName":"lab-phone-1","kind":"physical","platform":"iOS","pools":["mobile"],
        "osVersion":"26.0","model":"Test iPhone","capabilities":[],"state":"booted","busy":held,
        "hidden":false,"hostOverLimit":false,
        "lab":{"tags":hub.lab_tags,"state":if held { "held" } else { "ready" }}}]})
}

fn devices(busy: bool, extra: &Value) -> Value {
    let row = |letter, name: &str, platform: &str, kind: &str| {
        let mut row = json!({"host":"Test Mac","sessionId":session(letter),"revision":revision(),
            "name":name,"displayName":name,"kind":kind,"platform":platform,"osVersion":"26.0",
            "model":name,"capabilities":[],"state":"booted","busy":busy,"hidden":false,
            "hostOverLimit":false});
        for (key, value) in extra.as_object().into_iter().flatten() {
            row[key] = value.clone();
        }
        row
    };
    json!({"items":[
        row('A', "Test iPhone", "iOS", "simulator"),
        row('B', "Test Pixel", "Android", "emulator"),
    ]})
}

fn receipt(hub: &Hub, id: &str) -> Value {
    let booking = &hub.bookings[id];
    // The hub ends a booking at its limit on its own clock.
    let status = hub.status.clone().unwrap_or_else(|| {
        match booking.attached_at {
            Some(start) if now() >= start + booking.lease as i64 => "expired",
            Some(_) => "attached",
            None => "reserved",
        }
        .into()
    });
    let mut receipt = json!({"status":status,"revision":revision(),"leaseSeconds":booking.lease,
        "maxLeaseSeconds":booking.max,"queueMs":12,
        "expiresAt":booking.attached_at.map(|start| start + booking.lease as i64 + hub.skew)});
    if hub.books {
        let wanted = &booking.asked["match"];
        let (letter, name, platform, kind) = if wanted["kind"] == "device" {
            ('P', "lab-phone-1", "iOS", "physical")
        } else if wanted["platform"] == "android" {
            ('B', "Test Pixel", "Android", "emulator")
        } else {
            ('A', "Test iPhone", "iOS", "simulator")
        };
        receipt["sessionId"] = json!(session(letter));
        receipt["device"] = json!({"name":name,"host":"Test Mac","platform":platform,
            "kind":kind,"osVersion":"26.0","model":name});
        let tier =
            tether_hub_link::agent::services::ServiceTier::asked(&booking.asked["serviceTier"]);
        receipt["serviceTier"] = json!({"asked":tier.ok()});
    }
    receipt
}

/// Keeps a new booking.
fn make(hub: &mut Hub, id: &str, asked: Value) {
    let lease = asked["leaseSeconds"].as_u64().unwrap_or(600);
    let booking = Booking {
        lease,
        max: asked["maxLeaseSeconds"].as_u64().unwrap_or(lease),
        attached_at: None,
        asked: asked.clone(),
        given: false,
    };
    hub.bookings.insert(id.to_owned(), booking);
    hub.made.push(id.to_owned());
    hub.creates.push(asked);
}

/// Starts the fake hub on a loopback port in a thread of its own.
fn start_hub() -> (String, Shared) {
    let shared = Shared::default();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let state = shared.clone();
    thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    continue;
                };
                tokio::spawn(serve(socket, state.clone()));
            }
        });
    });
    (origin, shared)
}

async fn serve(mut socket: tokio::net::TcpStream, hub: Shared) {
    let mut head = vec![0; 16 * 1024];
    let size = loop {
        let size = socket.peek(&mut head).await.unwrap_or(0);
        if size == 0 {
            return;
        }
        if head[..size].windows(4).any(|w| w == b"\r\n\r\n") {
            break size;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    };
    let text = String::from_utf8_lossy(&head[..size]).to_lowercase();
    if !text.contains(&format!("authorization: bearer {TOKEN}")) {
        hub.lock().unwrap().unauthorized += 1;
    }
    let upgrade = text.contains("upgrade: websocket");
    let real = header(&text, "x-tether-real-devices").as_deref() == Some("1");
    {
        let mut hub = hub.lock().unwrap();
        hub.proxied
            .push((upgrade, header(&text, "x-access-client-secret")));
        if real {
            let path = text.split_whitespace().nth(1).unwrap_or_default();
            hub.real.push(path.to_owned());
        }
    }
    if upgrade {
        let ws = tokio_tungstenite::accept_async(socket).await.unwrap();
        if text.contains(lease::CHANNEL_PATH) {
            let folder = hub.lock().unwrap().channel.clone().unwrap();
            serve_channel(WsByteStream::new(ws), folder).await;
            return;
        }
        let id = text.split('/').nth(4).unwrap_or_default().to_owned();
        agent_session(WsByteStream::new(ws), hub, id).await;
        return;
    }
    let end = text.find("\r\n\r\n").unwrap() + 4;
    let mut request = vec![0; end];
    socket.read_exact(&mut request).await.unwrap();
    let request = String::from_utf8_lossy(&request).to_string();
    let length = request
        .lines()
        .find_map(|line| {
            line.to_lowercase()
                .strip_prefix("content-length: ")
                .map(str::to_owned)
        })
        .and_then(|size| size.trim().parse::<usize>().ok())
        .unwrap_or_default();
    let mut body = vec![0; length];
    socket.read_exact(&mut body).await.unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let mut words = request.split_whitespace();
    let (method, target) = (
        words.next().unwrap().to_owned(),
        words.next().unwrap().to_owned(),
    );
    let path = target.split('?').next().unwrap().to_owned();
    let (status, reply) = {
        let mut hub = hub.lock().unwrap();
        let parts = path.trim_start_matches('/').split('/').collect::<Vec<_>>();
        if let ("POST", ["api", "v1", "bookings", id]) = (method.as_str(), parts.as_slice()) {
            hub.attempts.push(((*id).to_owned(), body.clone()));
        }
        match (method.as_str(), parts.as_slice()) {
            ("GET", ["api", "v1", "devices"]) => {
                if let (true, Some(code)) = (real, hub.error) {
                    (code, json!({"error":"No device pools."}))
                } else if real && hub.lab {
                    (200, phones(&hub))
                } else {
                    (200, devices(hub.busy, &hub.row))
                }
            }
            ("GET", ["api", "v1", "devices", "explain"]) => (200, hub.explain.clone()),
            ("GET", ["api", "v1", "token"]) if hub.books => (
                200,
                json!({"kind":"device","scope":"devices","pools":null,
                "limits":{"leaseMax":7200},"hub":{"features":if hub.lends {
                    match hub.downloads {
                        true => json!([
                            "booking-match",
                            "booking-borrow",
                            "booking-create",
                            "booking-download"
                        ]),
                        false => json!(["booking-match", "booking-borrow", "booking-create"]),
                    }
                } else if hub.advertises_retention {
                    json!(["booking-match", "booking-retention"])
                } else {
                    json!(["booking-match"])
                }}}),
            ),
            ("POST" | "GET", ["api", "v1", "bookings", id]) if !hub.line.is_empty() => {
                let mut told = hub.line.pop_front().unwrap();
                match told["http"].as_u64() {
                    Some(code) => {
                        told.as_object_mut().unwrap().remove("http");
                        (code as u16, told)
                    }
                    None => {
                        if method == "POST" {
                            make(&mut hub, id, body);
                        }
                        if told.is_null() {
                            return;
                        }
                        let mut receipt = receipt(&hub, id);
                        for (key, value) in told.as_object().unwrap() {
                            receipt[key] = value.clone();
                        }
                        (200, receipt)
                    }
                }
            }
            ("POST", ["api", "v1", "bookings", _])
                if body["leaseSeconds"].as_u64() > hub.ceiling && hub.ceiling.is_some() =>
            {
                let sentence = "This hub books a device for 1h at most. Ask for a shorter lease.";
                (400, json!({"error":sentence}))
            }
            ("POST", ["api", "v1", "bookings", _])
                if hub.no_default && body.get("leaseSeconds").is_none() =>
            {
                (
                    400,
                    json!({"error":"This hub has no default lease length."}),
                )
            }
            ("GET", ["api", "v1", "bookings", id]) if !hub.bookings.contains_key(*id) => {
                (404, json!({"error":"No such booking."}))
            }
            ("POST", ["api", "v1", "bookings", id]) => {
                make(&mut hub, id, body);
                (200, receipt(&hub, id))
            }
            ("GET", ["api", "v1", "bookings", id]) => match hub.error {
                Some(code) => (code, json!({"error":"nope"})),
                None => {
                    let mut reply = receipt(&hub, id);
                    if hub.bookings[*id].given
                        && let Some(save) = hub.saves.first().cloned()
                    {
                        reply["status"] = json!("completed");
                        reply["baseline"] = save;
                        if hub.saves.len() > 1 {
                            hub.saves.remove(0);
                        }
                    }
                    (200, reply)
                }
            },
            ("POST", ["api", "v1", "bookings", _, "renew"]) if hub.renew_error.is_some() => (
                hub.renew_error.unwrap(),
                json!({"error":"Renewal is off for this team."}),
            ),
            ("POST", ["api", "v1", "bookings", id, "renew"]) => {
                let lease = body["leaseSeconds"].as_u64().unwrap();
                hub.bookings.get_mut(*id).unwrap().lease = lease;
                hub.renewals.push(lease);
                (200, receipt(&hub, id))
            }
            ("POST", ["api", "v1", "bookings", _, "cancel"]) => {
                hub.cancels += 1;
                (200, json!({"status":"cancelled"}))
            }
            _ => (404, json!({"error":"not found"})),
        }
    };
    // A hub answers a look at a booking that waits when something changes.
    if reply["status"] == "pending" && target.contains("wait=") {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let body = reply.to_string();
    let response = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = socket.write_all(response.as_bytes()).await;
    let _ = socket.shutdown().await;
}

/// The Mac's side of a lease channel, on a device whose ports and adb services all echo.
async fn serve_channel(socket: WsByteStream<tokio::net::TcpStream>, folder: PathBuf) {
    let channel = Arc::new(Channel {
        store: Store::new(folder.clone(), Arc::new(|_: &Path| Ok(u64::MAX / 4))),
        device: Some(Arc::new(Emulator)),
        allow: Feature::ALL.to_vec(),
        pool_ports: None,
        cancel: Default::default(),
        stall: Duration::from_secs(5),
        operations: Default::default(),
        working: Duration::from_secs(1),
        installs: Default::default(),
        on_device: Default::default(),
        markers: HoldMarkers::begin(&folder, "device").unwrap(),
        ports: Some(Ports::new(
            Arc::new(Echo::default()),
            Default::default(),
            None,
        )),
        adb: Some(Services::new(Arc::new(Echo::default()), Default::default())),
        activity: Default::default(),
        transfers: Arc::new(tokio::sync::Semaphore::new(lease::MAX_STREAMS)),
    });
    let mut tasks = tokio::task::JoinSet::new();
    server::serve(socket, channel, &mut tasks).await;
    while tasks.join_next().await.is_some() {}
}

/// An emulator whose shell knows a few words. `wait` runs until it is ended and then leaves the
/// file it was given.
struct Emulator;

#[async_trait::async_trait]
impl LeaseDevice for Emulator {
    async fn run(&self, _: DeviceOperation, _: tokio_util::sync::CancellationToken) -> Outcome {
        Code::Unsupported.into()
    }

    fn commands(&self) -> Option<Arc<dyn CommandDevice>> {
        Some(Arc::new(Emulator))
    }
}

#[async_trait::async_trait]
impl CommandDevice for Emulator {
    async fn run(
        &self,
        command: commands::Command,
        output: tokio::sync::mpsc::Sender<commands::Output>,
        cancel: tokio_util::sync::CancellationToken,
    ) -> Result<u8, Code> {
        use commands::Output;
        if command.words[0] == "refuse" {
            return Err(Code::NeedsApproval);
        }
        let _ = output.send(Output::Started).await;
        match command.words[0].as_str() {
            "cat" => {
                for piece in command.input.chunks(lease::MAX_CHUNK) {
                    let _ = output.send(Output::Stdout(piece.to_vec())).await;
                }
                let _ = output.send(Output::Stderr(b"read it\n".to_vec())).await;
                Ok(7)
            }
            "slow" => Err(Code::CommandTimedOut),
            _ => {
                let _ = output.send(Output::Stdout(b"waiting\n".to_vec())).await;
                cancel.cancelled().await;
                std::fs::write(&command.words[1], b"ended").unwrap();
                Err(Code::Ended)
            }
        }
    }
}

/// Sends back what a port is told. A rule stays until it is ended.
#[derive(Default)]
struct Echo {
    rules: Mutex<std::collections::HashMap<u16, Arrivals>>,
}

#[async_trait::async_trait]
impl PortDevice for Echo {
    async fn reverse(&self, port: u16, arrivals: Arrivals) -> Result<(), Code> {
        if port == 8082 {
            return Err(Code::PortInUse);
        }
        self.rules.lock().unwrap().insert(port, arrivals);
        Ok(())
    }

    async fn end_reverse(&self, port: u16) -> Result<(), Code> {
        self.rules.lock().unwrap().remove(&port);
        Ok(())
    }

    async fn set_proxy(&self, _: u16) -> Result<(), Code> {
        Ok(())
    }

    async fn check_forward(&self, _: u16) -> Result<(), Code> {
        Ok(())
    }

    async fn connect(&self, _: u16) -> Result<Box<dyn Io>, Code> {
        Ok(echo())
    }

    async fn close(&self) -> bool {
        true
    }
}

#[async_trait::async_trait]
impl AdbDevice for Echo {
    async fn about(&self) -> Result<AdbAbout, Code> {
        Ok(AdbAbout::default())
    }

    async fn open(&self, _: &str) -> Result<Box<dyn Io>, Code> {
        Ok(echo())
    }

    async fn close(&self) {}
}

fn echo() -> Box<dyn Io> {
    let (ours, server) = tokio::io::duplex(1024);
    tokio::spawn(async move {
        let (mut read, mut write) = tokio::io::split(server);
        let _ = tokio::io::copy(&mut read, &mut write).await;
    });
    Box::new(ours)
}

async fn hung_up(hub: &Shared) {
    while !hub.lock().unwrap().hang_up {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The Mac's side of an attachment. `press_key pagedown` takes three seconds; `press_key pageup`
/// closes the connection without an answer.
async fn agent_session(mut stream: WsByteStream<tokio::net::TcpStream>, hub: Shared, id: String) {
    {
        let mut hub = hub.lock().unwrap();
        hub.attaches += 1;
        if let Some(booking) = hub.bookings.get_mut(&id) {
            booking.attached_at = Some(now());
        }
    }
    agent::send(&mut stream, &Reply::Ready, agent::MAX_REPLY)
        .await
        .unwrap();
    loop {
        let request = tokio::select! {
            request = agent::receive::<agent::Request>(&mut stream, agent::MAX_REQUEST) => request,
            () = hung_up(&hub) => break,
        };
        let Ok(request) = request else {
            break;
        };
        {
            let mut hub = hub.lock().unwrap();
            hub.tools.push(request.tool.clone());
            hub.arguments.push(json!(request.arguments));
            if hub.lose_reply == Some(request.tool.as_str()) {
                hub.lose_reply = None;
                break;
            }
        }
        if let Some(text) = request.arguments.get("text").and_then(Value::as_str) {
            hub.lock().unwrap().typed.push(text.to_owned());
        }
        let key = request.arguments.get("key").and_then(Value::as_str);
        let hostile = request.arguments.get("text").and_then(Value::as_str) == Some("hostile");
        let reply = match (request.tool.as_str(), key) {
            ("type_text", _) if hostile => Reply::Failed {
                message: HOSTILE.into(),
            },
            ("press_key", Some("pageup")) => break,
            (agent::SAVE_BASELINE, _) => {
                let answer = hub.lock().unwrap().save_answer;
                if let Some(Err(message)) = answer {
                    let message = message.into();
                    let refused = Reply::Failed { message };
                    let _ = agent::send(&mut stream, &refused, agent::MAX_REPLY).await;
                    continue;
                }
                if let Some(booking) = hub.lock().unwrap().bookings.get_mut(&id) {
                    booking.given = true;
                }
                if let Some(Ok(text)) = answer {
                    let text = text.into();
                    let began = Reply::Done { text };
                    let _ = agent::send(&mut stream, &began, agent::MAX_REPLY).await;
                }
                break;
            }
            // A reason this client has never heard of, as a newer Mac may send.
            ("press_key", Some("escape")) => Reply::Failed {
                message: "ack_lost_later: the device did not say what happened.".into(),
            },
            ("press_key", Some("pagedown")) => {
                tokio::time::sleep(Duration::from_secs(3)).await;
                Reply::Done {
                    text: "Done.".into(),
                }
            }
            ("screenshot", _) => Reply::Image {
                mime: "image/png".into(),
                data: PNG.into(),
            },
            (lease::TOOL, _) if hub.lock().unwrap().channel.is_some() => Reply::Done {
                text: json!({
                    "key":"k".repeat(43),
                    "allow":["files","ports","commands","egress","adb"]
                })
                .to_string(),
            },
            ("disconnect_device", _) => {
                let _ = agent::send(&mut stream, &Reply::Released, agent::MAX_REPLY).await;
                break;
            }
            _ => Reply::Done {
                text: "Done.".into(),
            },
        };
        if agent::send(&mut stream, &reply, agent::MAX_REPLY)
            .await
            .is_err()
        {
            break;
        }
    }
    hub.lock().unwrap().closed += 1;
}

struct Machine {
    root: tempfile::TempDir,
    origin: String,
}

impl Machine {
    fn new(origin: &str) -> Self {
        // A short folder keeps socket paths well under the platform limit.
        let root = tempfile::Builder::new()
            .prefix("td")
            .tempdir_in("/tmp")
            .unwrap();
        Self {
            root,
            origin: origin.into(),
        }
    }

    fn state(&self) -> PathBuf {
        self.root.path().join("tether/fleet-devices")
    }

    fn fleet(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tether-fleet"));
        command
            .env_clear()
            .current_dir(self.root.path())
            .env("HOME", self.root.path())
            .env("XDG_STATE_HOME", self.root.path())
            .env("TETHER_HUB_URL", &self.origin)
            .env("TETHER_HUB_API_TOKEN", TOKEN)
            .args(args);
        command
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        output(self.fleet(args).output().unwrap())
    }

    fn expect(&self, args: &[&str], code: i32) -> String {
        let (actual, stdout, stderr) = self.run(args);
        assert_eq!(actual, code, "{args:?}\nstdout: {stdout}\nstderr: {stderr}");
        format!("{stdout}{stderr}")
    }

    fn status(&self, name: &str) -> Value {
        let text = self.expect(&["device", "status", name, "--json"], 0);
        serde_json::from_str(&text).unwrap()
    }

    fn wait_for(&self, name: &str, state: &str, within: Duration) -> Value {
        let start = Instant::now();
        loop {
            let status = self.status(name);
            if status["state"] == state {
                return status;
            }
            assert!(
                start.elapsed() < within,
                "{name} never became {state}: {status}"
            );
            thread::sleep(Duration::from_millis(100));
        }
    }

    /// Nothing secret in any file the commands wrote.
    fn check_files_hold_no_token(&self) {
        for entry in std::fs::read_dir(self.state()).unwrap().flatten() {
            if entry.file_type().unwrap().is_file() {
                let bytes = std::fs::read(entry.path()).unwrap();
                assert!(
                    !String::from_utf8_lossy(&bytes).contains(TOKEN),
                    "{:?}",
                    entry.file_name()
                );
            }
        }
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = self.fleet(&["device", "disconnect", "--all"]).output();
        // A holder that ignored the disconnect still must not outlive the test.
        for entry in std::fs::read_dir(self.state())
            .into_iter()
            .flatten()
            .flatten()
        {
            if let Ok(text) = std::fs::read_to_string(entry.path())
                && let Ok(record) = serde_json::from_str::<Value>(&text)
                && record["state"] != "ended"
                && let Some(pid) = record["pid"].as_i64()
            {
                let _ = Command::new("/bin/kill")
                    .args(["-9", &pid.to_string()])
                    .status();
            }
        }
    }
}

fn output(output: Output) -> (i32, String, String) {
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!stdout.contains(TOKEN) && !stderr.contains(TOKEN));
    (output.status.code().unwrap_or(-1), stdout, stderr)
}

fn arguments_of(pid: i64) -> String {
    let output = Command::new("/bin/ps")
        .args(["-o", "args=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn wait_until(within: Duration, what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < within, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_whole_session_runs_one_command_per_action_and_ends_for_good() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);

    let none = machine.expect(&["device", "key", "return"], 9);
    assert!(none.contains("Confirm the intended device"), "{none}");
    assert!(!none.contains("device connect"), "{none}");
    assert!(hub.lock().unwrap().proxied.is_empty());

    let held = machine.expect(
        &[
            "device",
            "connect",
            "phone",
            "--platform",
            "ios",
            "--allow-screenshots",
        ],
        0,
    );
    assert!(held.contains("Holding Test iPhone"), "{held}");
    assert!(held.contains("as phone"), "{held}");
    let status = machine.status("phone");
    assert_eq!(status["state"], "held");
    assert_eq!(status["sessionId"], session('A'));
    assert_eq!(status["queueMs"], 12);
    assert!(status["timeLeftSeconds"].as_i64().unwrap() > 590);
    let created = hub.lock().unwrap().creates[0].clone();
    // Without --lease-seconds the length is the hub's: this one's own is 600.
    assert!(created.get("leaseSeconds").is_none(), "{created}");
    assert_eq!(created["sessionId"], session('A'));

    // The holder's command line carries no token, and no file does.
    let pid = status["pid"].as_i64().unwrap();
    let arguments = arguments_of(pid);
    assert!(
        arguments.contains("__hold") && !arguments.contains(TOKEN),
        "{arguments}"
    );
    machine.check_files_hold_no_token();
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&machine.state()), 0o700);
    assert_eq!(mode(&machine.state().join("phone.sock")), 0o600);

    // A live name cannot be connected again.
    let again = machine.expect(&["device", "connect", "phone"], 2);
    assert!(again.contains("already held"), "{again}");

    // Actions, with the only session chosen by default.
    machine.expect(&["device", "key", "return"], 0);
    machine.expect(&["device", "elements"], 0);
    machine.expect(&["device", "tap", "--x", "10", "--y", "20"], 0);
    let shot = machine.root.path().join("screen.png");
    let saved = machine.expect(&["device", "screenshot", shot.to_str().unwrap()], 0);
    assert!(saved.contains("Saved"), "{saved}");
    assert!(std::fs::read(&shot).unwrap().starts_with(b"\x89PNG"));
    // An existing file is never replaced without --force, and the device is not asked.
    let before = hub.lock().unwrap().tools.len();
    let exists = machine.expect(&["device", "screenshot", shot.to_str().unwrap()], 2);
    assert!(exists.contains("--force"), "{exists}");
    assert_eq!(hub.lock().unwrap().tools.len(), before);
    // A permission not given at connect is named, with the way to get it.
    let install = machine.expect(&["device", "install", "7"], 2);
    assert!(install.contains("--allow-installs"), "{install}");
    let record = machine.expect(&["device", "record", "start"], 2);
    assert!(record.contains("--allow-recordings"), "{record}");

    // A second session needs a different name, and then commands must say which.
    machine.expect(&["device", "connect", "pixel", "--platform", "android"], 0);
    let ambiguous = machine.expect(&["device", "key", "return"], 2);
    assert!(
        ambiguous.contains("--name") && ambiguous.contains("TETHER_FLEET_DEVICE"),
        "{ambiguous}"
    );
    machine.expect(&["device", "key", "return", "--name", "pixel"], 0);
    let mut named = machine.fleet(&["device", "key", "return"]);
    named.env("TETHER_FLEET_DEVICE", "pixel");
    assert_eq!(output(named.output().unwrap()).0, 0);
    let missing = machine.expect(&["device", "key", "return", "--name", "tablet"], 9);
    assert!(
        missing.contains("No device session named tablet"),
        "{missing}"
    );
    assert!(missing.contains("tether-fleet device list"), "{missing}");
    assert!(missing.contains("different device"), "{missing}");
    assert!(!missing.contains("device connect"), "{missing}");
    let list = machine.expect(&["device", "list"], 0);
    assert!(list.contains("phone") && list.contains("pixel"), "{list}");

    // Disconnect releases the device, cancels the booking and ends the name for good.
    let released = machine.expect(&["device", "disconnect", "phone"], 0);
    assert!(released.contains("Released phone"), "{released}");
    let ended = machine.wait_for("phone", "ended", Duration::from_secs(10));
    assert_eq!(ended["reason"], "Disconnected.");
    assert_eq!(ended["lastAction"]["action"], "device disconnect");
    let after = machine.expect(&["device", "key", "return", "--name", "phone"], 8);
    assert!(after.contains("phone has ended: Disconnected."), "{after}");
    assert!(after.contains("device status phone"), "{after}");
    assert!(after.contains("verify the same device"), "{after}");
    assert!(!after.contains("device connect"), "{after}");
    let previous = machine.expect(&["device", "status", "phone"], 0);
    assert!(previous.contains(&session('A')), "{previous}");
    machine.expect(&["device", "disconnect", "--all"], 0);
    machine.wait_for("pixel", "ended", Duration::from_secs(10));
    let none = machine.expect(&["device", "key", "return"], 9);
    assert!(none.contains("tether-fleet device list"), "{none}");
    assert!(!none.contains("device connect"), "{none}");

    let hub = hub.lock().unwrap();
    assert_eq!((hub.creates.len(), hub.attaches), (2, 2));
    assert_eq!(
        hub.tools
            .iter()
            .filter(|tool| *tool == "disconnect_device")
            .count(),
        2
    );
    assert_eq!(hub.cancels, 2);
    assert_eq!(hub.closed, 2);
    assert_eq!(hub.unauthorized, 0);
    // Each command reached the device once.
    assert_eq!(
        hub.tools.iter().filter(|tool| *tool == "press_key").count(),
        3
    );
    assert_eq!(
        hub.tools
            .iter()
            .filter(|tool| *tool == "screenshot")
            .count(),
        1
    );
    drop(hub);
    // The ended name may be connected again.
    machine.expect(&["device", "connect", "phone", "--platform", "ios"], 0);
    machine.check_files_hold_no_token();
}

#[test]
fn device_env_names_the_held_session_for_a_shell_and_nothing_after_it_ends() {
    let (origin, _hub) = start_hub();
    let machine = Machine::new(&origin);
    machine.expect(&["device", "connect", "phone", "--platform", "ios"], 0);
    let status = machine.status("phone");
    let booking = status["bookingId"].as_str().unwrap();

    let block = machine.expect(&["device", "env"], 0);
    assert_eq!(
        block,
        format!(
            "export TETHER_FLEET_DEVICE='phone'\nexport TETHER_FLEET_SESSION='{}'\n\
             export TETHER_FLEET_BOOKING='{booking}'\nexport TETHER_HUB_URL='{origin}'\n\
             export TETHER_PLATFORM='ios'\n",
            session('A')
        )
    );
    // A shell reads the block and gets the values.
    let read = Command::new("/bin/sh")
        .args(["-c", &format!("{block}printf %s \"$TETHER_FLEET_DEVICE\"")])
        .env_clear()
        .output()
        .unwrap();
    assert_eq!(read.stdout, b"phone");

    let fish = machine.expect(&["device", "env", "phone", "--shell", "fish"], 0);
    assert!(fish.contains("set -gx TETHER_PLATFORM 'ios'\n"), "{fish}");
    let powershell = machine.expect(&["device", "env", "--shell", "powershell"], 0);
    assert!(
        powershell.contains("$env:TETHER_PLATFORM = 'ios'\n"),
        "{powershell}"
    );
    for form in [
        &["device", "env", "--json"][..],
        &["device", "env", "--shell", "json"],
    ] {
        let object: Value = serde_json::from_str(&machine.expect(form, 0)).unwrap();
        assert_eq!(object["TETHER_FLEET_SESSION"], session('A'));
        assert_eq!(object["TETHER_HUB_URL"], origin.as_str());
    }
    let unknown = machine.expect(&["device", "env", "--shell", "cmd"], 2);
    assert!(
        unknown.contains("sh, fish, powershell or json"),
        "{unknown}"
    );
    machine.expect(&["device", "env", "tablet"], 9);

    // An ended session writes nothing a shell could run.
    machine.expect(&["device", "disconnect"], 0);
    let (code, stdout, stderr) = machine.run(&["device", "env", "phone"]);
    assert_eq!((code, stdout.as_str()), (8, ""), "{stderr}");
    assert!(stderr.contains("phone has ended"), "{stderr}");

    // The hub lists the system's version beside the platform; the variable has the platform alone.
    machine.expect(&["device", "connect", "pixel", "--platform", "android"], 0);
    let block = machine.expect(&["device", "env", "pixel"], 0);
    assert!(
        block.contains("export TETHER_PLATFORM='android'\n"),
        "{block}"
    );
    machine.expect(&["device", "disconnect", "pixel"], 0);
}

#[test]
fn one_action_at_a_time_and_a_lost_holder_never_repeats_an_action() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    machine.expect(&["device", "connect", "phone", "--platform", "ios"], 0);
    let pid = machine.status("phone")["pid"].as_i64().unwrap();

    let slow = machine
        .fleet(&["device", "key", "pagedown"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_until(Duration::from_secs(5), "the slow key", || {
        hub.lock()
            .unwrap()
            .tools
            .iter()
            .any(|tool| tool == "press_key")
    });
    let refused = machine.expect(&["device", "key", "return"], 10);
    assert!(refused.contains("still running"), "{refused}");
    let running = machine.status("phone");
    assert_eq!(running["lastAction"]["outcome"], "running", "{running}");

    // The holder dies during the action: the outcome is unknown and has its own exit status.
    Command::new("/bin/kill")
        .args(["-9", &pid.to_string()])
        .status()
        .unwrap();
    let (code, _, stderr) = output(slow.wait_with_output().unwrap());
    assert_eq!(code, 8, "{stderr}");
    assert!(stderr.contains("outcome is unknown"), "{stderr}");
    assert!(stderr.contains("Check the same device"), "{stderr}");
    assert!(stderr.contains("Do not repeat"), "{stderr}");
    let ended = machine.status("phone");
    assert_eq!(ended["state"], "ended");
    assert_eq!(ended["lastAction"]["outcome"], "unknown", "{ended}");
    assert!(
        ended["reason"]
            .as_str()
            .unwrap()
            .contains("stopped unexpectedly")
    );
    // The Mac sees the connection close, so the device goes to the next owner.
    wait_until(Duration::from_secs(10), "the attachment to close", || {
        hub.lock().unwrap().closed == 1
    });
    let next = machine.expect(&["device", "key", "return"], 8);
    assert!(next.contains("has ended"), "{next}");
    let hub = hub.lock().unwrap();
    assert_eq!(hub.tools, ["press_key"], "nothing was sent again");
}

#[test]
fn a_command_right_after_another_never_ends_the_hold() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    machine.expect(&["device", "connect", "phone", "--platform", "ios"], 0);
    for _ in 0..3 {
        let started = Instant::now();
        let quick = machine
            .fleet(&["device", "key", "return"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let slow = machine
            .fleet(&["device", "key", "pagedown"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let quick = output(quick.wait_with_output().unwrap());
        // The quick command answers on its own: it never waits for the slow one (3 seconds) to
        // tell whether the device is still held, and never takes that wait for a lost hold.
        assert!(
            started.elapsed() < Duration::from_millis(2500),
            "{:?}",
            started.elapsed()
        );
        let slow = output(slow.wait_with_output().unwrap());
        for (code, _, stderr) in [&quick, &slow] {
            // Done, or refused because the other one still runs.
            assert!(matches!(code, 0 | 10), "{code} {stderr}");
        }
        assert_eq!(machine.status("phone")["state"], "held");
    }
    assert_eq!(hub.lock().unwrap().closed, 0);
}

#[test]
fn disconnect_stops_a_running_action_and_returns_when_the_name_is_free() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    machine.expect(
        &[
            "device",
            "connect",
            "ci",
            "--platform",
            "ios",
            "--idle",
            "2",
        ],
        0,
    );
    // Idle time does not run during an action longer than --idle.
    machine.expect(&["device", "key", "pagedown"], 0);
    assert_eq!(machine.status("ci")["state"], "held");

    let slow = machine
        .fleet(&["device", "key", "pagedown"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_until(Duration::from_secs(5), "the slow key", || {
        hub.lock().unwrap().tools.len() == 2
    });
    let released = machine.expect(&["device", "disconnect", "ci"], 0);
    assert!(
        released.contains("Stopped the running action and released ci"),
        "{released}"
    );
    let (code, _, stderr) = output(slow.wait_with_output().unwrap());
    assert_eq!(code, 8, "{stderr}");
    assert!(stderr.contains("outcome is unknown"), "{stderr}");
    assert!(stderr.contains("Check the same device"), "{stderr}");
    assert!(stderr.contains("Do not repeat"), "{stderr}");
    assert_eq!(machine.status("ci")["reason"], "Disconnected.");

    // A script can connect the same name as soon as disconnect returns.
    for _ in 0..20 {
        machine.expect(&["device", "connect", "ci", "--platform", "ios"], 0);
        machine.expect(&["device", "disconnect", "ci"], 0);
    }
    assert_eq!(hub.lock().unwrap().creates.len(), 21);
}

#[test]
fn a_second_disconnect_only_waits_for_the_first() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    machine.expect(&["device", "connect", "ci", "--platform", "ios"], 0);
    let spawn = |args: &[&str]| {
        machine
            .fleet(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let slow = spawn(&["device", "key", "pagedown"]);
    wait_until(Duration::from_secs(5), "the slow key", || {
        hub.lock().unwrap().tools.len() == 1
    });
    let both = [0, 1].map(|_| spawn(&["device", "disconnect", "ci"]));
    let texts = both.map(|child| {
        let (code, stdout, stderr) = output(child.wait_with_output().unwrap());
        assert_eq!(code, 0, "{stdout}{stderr}");
        stdout
    });
    let stopped = texts
        .iter()
        .filter(|text| text.contains("Stopped the running action"))
        .count();
    assert_eq!(stopped, 1, "{texts:?}");
    assert_eq!(output(slow.wait_with_output().unwrap()).0, 8);

    // Also when the later ones arrive while the holder is already exiting.
    for _ in 0..10 {
        machine.expect(&["device", "connect", "ci", "--platform", "ios"], 0);
        let many = [0, 15, 30, 45].map(|delay| {
            thread::sleep(Duration::from_millis(delay));
            spawn(&["device", "disconnect", "ci"])
        });
        for child in many {
            let (code, stdout, stderr) = output(child.wait_with_output().unwrap());
            assert_eq!(code, 0, "{stdout}{stderr}");
        }
    }
}

#[test]
fn an_input_failure_the_client_does_not_know_is_not_reported_as_unsent() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    machine.expect(&["device", "connect", "phone", "--platform", "ios"], 0);
    let said = machine.expect(&["device", "key", "escape"], 1);
    assert!(said.contains("ack_lost_later"), "{said}");
    assert!(
        !said.contains("Nothing was sent") && !said.contains("reconnect"),
        "{said}"
    );
    // The action stays on record as failed, not as refused before it was sent, and the hold lasts.
    let status = machine.status("phone");
    assert_eq!(status["lastAction"]["outcome"], "failed", "{status}");
    machine.expect(&["device", "key", "tab"], 0);
    assert_eq!(hub.lock().unwrap().tools, ["press_key", "press_key"]);
}

#[test]
fn the_typing_choice_of_a_hold_is_sent_with_every_typing() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    let connect = [
        "device",
        "connect",
        "phone",
        "--platform",
        "ios",
        "--typing",
    ];
    let refused = machine.expect(&[&connect[..], &["paste"]].concat(), 2);
    assert!(refused.contains("auto, direct or keys"), "{refused}");
    assert_eq!(hub.lock().unwrap().attaches, 0, "nothing was held");

    machine.expect(&[&connect[..], &["keys"]].concat(), 0);
    machine.expect(&["device", "type", "hello"], 0);
    machine.expect(&["device", "key", "tab"], 0);
    let hub = hub.lock().unwrap();
    assert_eq!(hub.tools, ["type_text", "press_key"]);
    assert_eq!(hub.arguments[0]["typing"], "keys");
    assert!(hub.arguments[1].get("typing").is_none());
}

#[test]
fn a_refused_action_leaves_the_last_action_as_it_was() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    machine.expect(&["device", "connect", "phone", "--platform", "ios"], 0);
    machine.expect(&["device", "key", "nonsense"], 2);
    assert!(machine.status("phone")["lastAction"].is_null());
    let internal = machine.expect(&["device", "--json", "__hold"], 2);
    assert!(internal.contains("unknown device command"), "{internal}");
    machine.expect(&["device", "key", "tab"], 0);
    let before = machine.status("phone")["lastAction"].clone();
    assert_eq!(before["outcome"], "done", "{before}");
    machine.expect(&["device", "key", "nonsense"], 2);
    assert_eq!(machine.status("phone")["lastAction"], before);
    assert_eq!(hub.lock().unwrap().tools, ["press_key"]);

    // The default name matches the format that was asked for.
    machine.expect(&["device", "disconnect"], 0);
    machine.expect(
        &[
            "device",
            "connect",
            "phone",
            "--platform",
            "ios",
            "--allow-screenshots",
        ],
        0,
    );
    let saved = machine.expect(&["device", "screenshot", "--format", "jpeg"], 0);
    assert!(saved.contains(".jpg"), "{saved}");
}

#[test]
fn every_action_of_the_guide_reaches_the_mac() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    machine.expect(
        &[
            "device",
            "connect",
            "phone",
            "--platform",
            "ios",
            "--allow-installs",
            "--allow-clear-state",
        ],
        0,
    );
    for (words, tool, arguments) in [
        (
            "tap @e3 --hold-ms 700",
            "tap",
            json!({"ref":"@e3","holdMs":700}),
        ),
        ("tap --id sign-in", "tap", json!({"identifier":"sign-in"})),
        ("tap --label Save", "tap", json!({"label":"Save"})),
        (
            "swipe --from 10,400 --to 10,100 --duration 300",
            "swipe",
            json!({"from_x":10.0,"from_y":400.0,"to_x":10.0,"to_y":100.0,"duration_ms":300}),
        ),
        (
            "tap --label Tags --at 0.9,0.5",
            "tap",
            json!({"label":"Tags","at":[0.9,0.5]}),
        ),
        (
            "open lakeside://cabins/7",
            "open_url",
            json!({"url":"lakeside://cabins/7"}),
        ),
        (
            "terminate com.example.lakeside",
            "terminate_app",
            json!({"bundle_id":"com.example.lakeside"}),
        ),
        (
            "rotate landscape_left",
            "rotate",
            json!({"orientation":"landscape_left"}),
        ),
        ("restart 7", "restart_with_build", json!({"buildId":7})),
        ("button home", "press_button", json!({"button":"home"})),
        ("keyboard hide", "hide_keyboard", json!({})),
        ("keyboard toggle", "toggle_keyboard", json!({})),
        ("boot", "boot_device", json!({})),
        ("shutdown", "shutdown_device", json!({})),
        (
            "launch com.example.lakeside",
            "launch_app",
            json!({"bundle_id":"com.example.lakeside"}),
        ),
        (
            "launch com.example.lakeside --env APP_MODE=test",
            "launch_app",
            json!({"bundle_id":"com.example.lakeside","environment":{"APP_MODE":"test"},
                "terminate_running":true}),
        ),
        (
            "launch com.example.lakeside --arg demo=1 --wait-seconds 60",
            "launch_app",
            json!({"bundle_id":"com.example.lakeside","arguments":{"demo":"1"},
                "wait_seconds":60,"terminate_running":true}),
        ),
    ] {
        let mut args = vec!["device"];
        args.extend(words.split(' '));
        machine.expect(&args, 0);
        let hub = hub.lock().unwrap();
        assert_eq!(hub.tools.last().unwrap(), tool, "{words}");
        assert_eq!(hub.arguments.last().unwrap(), &arguments, "{words}");
    }
    // Refused before anything reaches the Mac: the same checks as the MCP tools'.
    let before = hub.lock().unwrap().tools.len();
    for words in [
        "open file:///etc/hosts",
        "open cabins",
        "terminate ../lakeside",
        "tap --x 1 --y 1 --at 0.5,0.5",
        "tap --label Tags --at 90,50",
        "launch com.example.lakeside --wait-seconds 121",
        "restart latest",
    ] {
        let mut args = vec!["device"];
        args.extend(words.split(' '));
        machine.expect(&args, 2);
    }
    assert_eq!(hub.lock().unwrap().tools.len(), before);
}

#[test]
fn an_apk_request_keeps_its_selection_and_never_takes_an_incompatible_device() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    let run = |filters: &[&str], code: i32| {
        let mut args = vec![
            "device",
            "connect",
            "phone",
            "--allow-installs",
            "--install-url",
            "https://127.0.0.1:1/app.apk",
        ];
        args.extend_from_slice(filters);
        machine.expect(&args, code)
    };
    for filters in [
        ["--platform", "ios"],
        ["--kind", "simulator"],
        ["--kind", "device"],
    ] {
        let said = run(&filters, 2);
        assert!(said.contains("Android emulator"), "{said}");
        assert!(!said.contains("allow-private-downloads"), "{said}");
    }
    assert!(hub.lock().unwrap().proxied.is_empty());
    // This old hub lists both platforms even if asked for just one. Do not take
    // the other row when a pin or a name cannot satisfy the APK request.
    for filters in [
        ["--session", &session('A')[..]],
        ["--device", "Test iPhone"],
    ] {
        let said = run(&filters, 10);
        assert!(said.contains("Android emulator"), "{said}");
        assert!(!said.contains("allow-private-downloads"), "{said}");
    }
    // An eligible emulator reaches the independent download policy.
    let said = run(&["--session", &session('B')], 2);
    assert!(said.contains("--allow-private-downloads"), "{said}");
    let hub = hub.lock().unwrap();
    assert!(hub.creates.is_empty());
    assert_eq!(hub.attaches, 0);
    assert!(hub.tools.is_empty());
}

/// A build named by a web address is refused, or fails to download, before anything is booked.
#[test]
fn an_install_url_that_cannot_be_fetched_holds_no_device() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    let address = "https://127.0.0.1:1/app.apk";
    for (words, sentence) in [
        (
            &["--install-url", address][..],
            "--install-url needs --allow-installs",
        ),
        (
            &["--allow-installs", "--sha256", "abc"][..],
            "--sha256 goes with --install-url",
        ),
        (
            &[
                "--allow-installs",
                "--install-url",
                "http://127.0.0.1/app.apk",
            ][..],
            "Give an https address",
        ),
        (
            &["--allow-installs", "--install-url", address][..],
            "--allow-private-downloads",
        ),
        (
            &[
                "--allow-installs",
                "--allow-private-downloads",
                "--install-url",
                address,
            ][..],
            "Could not connect to the server",
        ),
    ] {
        let mut args = vec!["device", "connect", "phone"];
        args.extend(words);
        let (code, stdout, stderr) = machine.run(&args);
        assert_ne!(code, 0, "{words:?}");
        let said = format!("{stdout}{stderr}");
        assert!(said.contains(sentence), "{words:?}: {said}");
    }
    let hub = hub.lock().unwrap();
    assert!(hub.bookings.is_empty());
    assert_eq!(hub.attaches, 0);
}

#[test]
fn files_and_ports_go_through_the_holds_own_channel() {
    use std::io::{Read, Write};
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    let mac = machine.root.path().join("mac");
    hub.lock().unwrap().channel = Some(mac);
    let shared = machine.root.path().join("shared");
    std::fs::create_dir(&shared).unwrap();
    std::fs::write(shared.join("seed.json"), b"{}").unwrap();
    let seed = shared.join("seed.json");
    let seed = seed.to_str().unwrap();

    machine.expect(&["device", "connect", "plain"], 0);
    let refused = machine.expect(&["device", "files", "list"], 2);
    assert!(refused.contains("--allow-files"), "{refused}");
    let refused = machine.expect(&["device", "forward", "9000"], 2);
    assert!(refused.contains("--allow-ports"), "{refused}");
    machine.expect(&["device", "disconnect"], 0);
    assert!(!hub.lock().unwrap().tools.iter().any(|t| t == lease::TOOL));

    let connect = [
        "device",
        "connect",
        "phone",
        "--allow-ports",
        "--allow-files",
        shared.to_str().unwrap(),
    ];
    let connected = machine.expect(&connect, 0);
    assert!(
        connected.contains("allow-files, allow-ports"),
        "{connected}"
    );
    machine.expect(&["device", "files", "put", seed], 0);
    let listed = machine.expect(&["device", "files", "list"], 0);
    assert!(listed.contains("seed.json (file, 2 bytes)"), "{listed}");
    // A second put needs --force, and the refusal carries its code.
    let exists = machine.expect(&["device", "files", "put", seed], 1);
    assert!(exists.contains("(exists)"), "{exists}");
    machine.expect(&["device", "files", "put", seed, "--force"], 0);
    let back = shared.join("back.json");
    let back = back.to_str().unwrap();
    machine.expect(&["device", "files", "get", "seed.json", back], 0);
    assert_eq!(std::fs::read(back).unwrap(), b"{}");
    // Nothing outside the folder is read or written.
    let outside = machine.root.path().join("other.json");
    std::fs::write(&outside, b"private").unwrap();
    let outside = machine.expect(&["device", "files", "put", outside.to_str().unwrap()], 2);
    assert!(outside.contains("--allow-files"), "{outside}");

    let none = machine.expect(&["device", "ports"], 0);
    assert!(none.contains("No port rules."), "{none}");
    machine.expect(&["device", "reverse", "8081"], 0);
    let taken = machine.expect(&["device", "reverse", "8082"], 1);
    assert!(taken.contains("(port_in_use)"), "{taken}");
    let opened = machine.expect(&["device", "forward", "9000", "--json"], 0);
    let opened: Value = serde_json::from_str(&opened).unwrap();
    let opened: Value = serde_json::from_str(opened["text"].as_str().unwrap()).unwrap();
    let local = opened["rule"]["localPort"].as_u64().unwrap() as u16;
    let mut program = std::net::TcpStream::connect(("127.0.0.1", local)).unwrap();
    program.write_all(b"ping").unwrap();
    let mut read = [0; 4];
    program.read_exact(&mut read).unwrap();
    assert_eq!(&read, b"ping");
    let rules = machine.expect(&["device", "ports"], 0);
    assert!(
        rules.contains("localhost:8081 on the device leads to localhost:8081 on this computer"),
        "{rules}"
    );
    assert!(
        rules.contains(&format!("localhost:{local} on this computer")),
        "{rules}"
    );
    machine.expect(&["device", "reverse", "--close", "8081"], 0);
    let missing = machine.expect(&["device", "reverse", "--close", "8081"], 1);
    assert!(missing.contains("(no_rule)"), "{missing}");

    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port().to_string();
    let port = format!("{port}:9000");
    let refused = machine.expect(&["device", "forward", &port, "--json"], 2);
    assert!(refused.contains("local_port_in_use"), "{refused}");

    // The forwarded port closes with the hold.
    machine.expect(&["device", "disconnect"], 0);
    assert!(matches!(program.read(&mut read), Ok(0) | Err(_)));
    assert!(std::net::TcpStream::connect(("127.0.0.1", local)).is_err());
}

#[test]
fn adb_leads_the_tools_of_this_machine_to_the_held_device_until_the_hold_ends() {
    use std::io::{Read, Write};
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    hub.lock().unwrap().channel = Some(machine.root.path().join("mac"));

    machine.expect(&["device", "connect", "plain", "--allow-ports"], 0);
    let refused = machine.expect(&["device", "adb"], 2);
    assert!(refused.contains("--allow-adb"), "{refused}");
    machine.expect(&["device", "disconnect"], 0);
    assert!(!hub.lock().unwrap().tools.iter().any(|t| t == lease::TOOL));

    let connected = machine.expect(&["device", "connect", "phone", "--allow-adb"], 0);
    assert!(connected.contains("allow-adb"), "{connected}");
    let before = machine.expect(&["device", "env", "phone"], 0);
    assert!(!before.contains("ADB"), "{before}");
    let environment = machine.expect(&["device", "adb", "phone"], 0);
    let variable = |name: &str| {
        let lines = environment.lines();
        let mut values = lines.filter_map(|line| {
            let line = line.strip_prefix("export ")?;
            line.strip_prefix(name)?.strip_prefix('=')
        });
        values.next().expect("the variable is there").to_owned()
    };
    let port: u16 = variable("ANDROID_ADB_SERVER_PORT").parse().unwrap();
    assert_eq!(
        variable("ADB_SERVER_SOCKET"),
        format!("tcp:127.0.0.1:{port}")
    );
    // Asked again, the same endpoint.
    assert_eq!(machine.expect(&["device", "adb"], 0), environment);
    // Every shell form of `device env` leads there now, after what it said before.
    let serial = variable("ANDROID_SERIAL");
    let sh = machine.expect(&["device", "env", "phone"], 0);
    assert_eq!(
        sh,
        format!(
            "{before}export ADB_SERVER_SOCKET='tcp:127.0.0.1:{port}'\n\
             export ANDROID_ADB_SERVER_PORT='{port}'\nexport ANDROID_SERIAL='{serial}'\n"
        )
    );
    for (shell, line) in [
        ("fish", format!("set -gx ANDROID_SERIAL '{serial}'\n")),
        ("powershell", format!("$env:ANDROID_SERIAL = '{serial}'\n")),
        ("json", format!(r#""ANDROID_SERIAL":"{serial}""#)),
    ] {
        let block = machine.expect(&["device", "env", "--shell", shell], 0);
        assert!(block.contains(&line), "{block}");
    }

    let ask = |request: &str| {
        let mut tool = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        tool.set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        write!(tool, "{:04x}{request}", request.len()).unwrap();
        let mut answer = [0; 4];
        tool.read_exact(&mut answer).unwrap();
        assert_eq!(&answer, b"OKAY", "{request}");
        tool
    };
    let mut version = String::new();
    ask("host:version").read_to_string(&mut version).unwrap();
    assert_eq!(version, "00040029");
    let mut tool = ask(&format!("host:transport:{}", variable("ANDROID_SERIAL")));
    tool.write_all(b"0009shell:catping").unwrap();
    let mut read = [0; 8];
    tool.read_exact(&mut read).unwrap();
    assert_eq!(&read, b"OKAYping");

    // The endpoint and what runs on it end with the hold.
    machine.expect(&["device", "disconnect"], 0);
    assert!(matches!(tool.read(&mut read), Ok(0) | Err(_)));
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
    let (code, stdout, stderr) = machine.run(&["device", "env", "phone"]);
    assert_eq!((code, stdout.as_str()), (8, ""), "{stderr}");
    assert_eq!(machine.status("phone")["adb"], Value::Null);
}

#[test]
fn a_port_leads_to_another_host_only_when_the_hold_was_given_it() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    hub.lock().unwrap().channel = Some(machine.root.path().join("mac"));
    machine.expect(&["device", "connect", "plain", "--allow-ports"], 0);
    let refused = machine.expect(&["device", "reverse", "8081:api.internal:443"], 2);
    assert!(refused.contains("--allow-hosts"), "{refused}");
    machine.expect(&["device", "disconnect"], 0);

    let wide = [
        "device",
        "connect",
        "wide",
        "--allow-ports",
        "--allow-hosts",
        "*",
    ];
    let refused = machine.expect(&wide, 2);
    assert!(refused.contains("only wildcard"), "{refused}");
    let connect = [
        "device",
        "connect",
        "phone",
        "--allow-ports",
        "--allow-hosts",
        "api.internal:443",
    ];
    let connected = machine.expect(&connect, 0);
    assert!(
        connected.contains("allow-ports, allow-hosts"),
        "{connected}"
    );
    let refused = machine.expect(&["device", "reverse", "8081:api.internal:80"], 2);
    assert!(
        refused.contains("does not name api.internal:80"),
        "{refused}"
    );
    // Opening the rule looks nothing up.
    machine.expect(&["device", "reverse", "8081:api.internal:443"], 0);
    let rules = machine.expect(&["device", "ports"], 0);
    assert!(
        rules.contains(
            "localhost:8081 on the device leads to api.internal:443 through this computer"
        ),
        "{rules}"
    );
    machine.expect(&["device", "disconnect"], 0);
}

#[test]
fn an_emulators_traffic_comes_here_only_when_the_hold_was_given_it() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    hub.lock().unwrap().channel = Some(machine.root.path().join("mac"));
    let alone = ["device", "connect", "alone", "--allow-egress"];
    let refused = machine.expect(&alone, 2);
    assert!(refused.contains("requires --allow-ports"), "{refused}");
    machine.expect(&["device", "connect", "plain", "--allow-ports"], 0);
    let refused = machine.expect(&["device", "egress", "on"], 2);
    assert!(refused.contains("--allow-egress"), "{refused}");
    machine.expect(&["device", "disconnect"], 0);

    let connect = [
        "device",
        "connect",
        "phone",
        "--allow-ports",
        "--allow-egress",
        "--allow-hosts",
        "api.internal",
    ];
    let connected = machine.expect(&connect, 0);
    assert!(connected.contains("allow-egress"), "{connected}");
    machine.expect(&["device", "egress", "sideways"], 2);
    let on = machine.expect(&["device", "egress", "on"], 0);
    let sentence = "the emulator's web traffic goes through this computer";
    assert!(on.contains(sentence), "{on}");
    let again = machine.expect(&["device", "egress", "on"], 1);
    assert!(again.contains("(rule_exists)"), "{again}");
    let rules = machine.expect(&["device", "ports"], 0);
    assert!(rules.contains(&format!("open  {sentence}")), "{rules}");
    machine.expect(&["device", "egress", "off"], 0);
    let missing = machine.expect(&["device", "egress", "off"], 1);
    assert!(missing.contains("(no_rule)"), "{missing}");
    machine.expect(&["device", "disconnect"], 0);
}

#[test]
fn a_port_command_after_the_hold_ended_says_why() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    hub.lock().unwrap().channel = Some(machine.root.path().join("mac"));
    machine.expect(&["device", "connect", "phone", "--allow-ports"], 0);
    machine.expect(&["device", "reverse", "8081"], 0);
    {
        let mut hub = hub.lock().unwrap();
        hub.status = Some("expired".into());
        hub.hang_up = true;
    }
    // A command that runs while the connection closes ends with an unknown outcome instead.
    wait_until(Duration::from_secs(10), "the connection to close", || {
        hub.lock().unwrap().closed == 1
    });
    // The command succeeds until the holder notices. Whether it or the holder's own check meets
    // the end first, the answer carries its reason.
    let mut refused = None;
    wait_until(Duration::from_secs(10), "the hold to end", || {
        let (code, stdout, stderr) = machine.run(&["device", "ports"]);
        if code != 0 {
            refused = Some((code, format!("{stdout}{stderr}")));
        }
        refused.is_some()
    });
    let (code, refused) = refused.unwrap();
    assert_eq!(code, 8, "{refused}");
    assert!(refused.contains("time limit"), "{refused}");
}

#[test]
fn commands_inside_the_device_reach_the_mac_with_their_permission() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    machine.expect(&["device", "connect", "plain"], 0);
    for (words, option) in [
        ("apps", "--allow-device-changes"),
        ("settings", "--allow-device-changes"),
        ("logs", "--allow-logs"),
        ("shell -- id", "--allow-guest-commands"),
        ("save-baseline shop@1 --yes", "--allow-save-baseline"),
    ] {
        let mut args = vec!["device"];
        args.extend(words.split(' '));
        let refused = machine.expect(&args, 2);
        assert!(refused.contains(option), "{refused}");
    }
    machine.expect(&["device", "disconnect"], 0);
    assert_eq!(
        hub.lock().unwrap().tools,
        ["disconnect_device"],
        "a refused command reached the Mac"
    );

    let connected = machine.expect(
        &[
            "device",
            "connect",
            "phone",
            "--allow-device-changes",
            "--allow-logs",
        ],
        0,
    );
    assert!(
        connected.contains("allow-device-changes, allow-logs"),
        "{connected}"
    );
    let app = "com.example.lakeside";
    for (words, tool, arguments) in [
        ("apps --system", "list_apps", json!({"include_system":true})),
        (
            "uninstall com.example.lakeside",
            "uninstall_app",
            json!({"bundle_id":app}),
        ),
        (
            "permissions grant photos com.example.lakeside",
            "set_app_permission",
            json!({"bundle_id":app,"service":"photos","action":"grant"}),
        ),
        (
            "defaults com.example.lakeside set tour false",
            "set_user_default",
            json!({"bundle_id":app,"key":"tour","value":false}),
        ),
        (
            "settings set appearance dark",
            "set_device_setting",
            json!({"setting":"appearance","value":"dark"}),
        ),
        (
            "location set 59.5,18.5",
            "set_location",
            json!({"latitude":59.5,"longitude":18.5}),
        ),
        (
            "biometric face-id match",
            "simulate_biometric",
            json!({"sensor":"face_id","action":"match"}),
        ),
        (
            "sms 5550100 Hello there",
            "incoming_sms",
            json!({"number":"5550100","text":"Hello there"}),
        ),
        (
            "logs --process Lakeside",
            "read_logs",
            json!({"process":"Lakeside"}),
        ),
        (
            "crash --latest",
            "read_crash_report",
            json!({"latest":true}),
        ),
    ] {
        let mut args = vec!["device"];
        args.extend(words.split(' '));
        machine.expect(&args, 0);
        let hub = hub.lock().unwrap();
        assert_eq!(hub.tools.last().unwrap(), tool, "{words}");
        assert_eq!(hub.arguments.last().unwrap(), &arguments, "{words}");
    }
    assert_eq!(
        machine.status("phone")["lastAction"]["action"],
        "device crash"
    );
    // Refused before anything reaches the Mac.
    let before = hub.lock().unwrap().tools.len();
    for words in [
        "uninstall ../lakeside",
        "permissions grant photos",
        "settings set posture folded",
        "logs --last 0",
        "apps extra",
    ] {
        let mut args = vec!["device"];
        args.extend(words.split(' '));
        machine.expect(&args, 2);
    }
    assert_eq!(hub.lock().unwrap().tools.len(), before);
}

#[test]
fn a_shell_command_passes_bytes_and_ends_with_its_caller_or_the_hold() {
    use std::io::{BufRead, BufReader, Write};
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    hub.lock().unwrap().channel = Some(machine.root.path().join("mac"));
    machine.expect(&["device", "connect", "phone", "--allow-guest-commands"], 0);

    // Both streams byte for byte, more than one piece of them, and the command's own status.
    let input: Vec<u8> = (0..200_000_u32).map(|n| (n % 256) as u8).collect();
    let mut child = machine
        .fleet(&["device", "shell", "--stdin", "--", "cat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&input).unwrap();
    let done = child.wait_with_output().unwrap();
    assert_eq!(done.status.code(), Some(7));
    assert!(done.stdout == input, "the output came back changed");
    assert_eq!(done.stderr, b"read it\n");
    assert_eq!(
        machine.status("phone")["lastAction"]["action"],
        "device shell"
    );

    // Its own failures say so, with a code.
    let slow = machine.expect(&["device", "shell", "--", "slow"], 1);
    assert!(slow.contains("(command_timed_out)"), "{slow}");
    let (code, stdout, stderr) = machine.run(&["device", "shell", "--json", "--", "refuse"]);
    assert_eq!((code, stdout.as_str()), (7, ""), "{stderr}");
    let refused: Value = serde_json::from_str(&stderr).unwrap();
    assert_eq!(refused["code"], "needs_approval");
    assert_eq!(refused["outcome"], "declined");

    let wait = |name: &str| {
        let left = machine.root.path().join(name);
        let mut child = machine
            .fleet(&["device", "shell", "--", "wait", left.to_str().unwrap()])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line, "waiting\n");
        (child, left)
    };
    // Control-C ends the command in the emulator and leaves the hold.
    let (mut child, left) = wait("interrupted");
    Command::new("/bin/kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    child.wait().unwrap();
    wait_until(Duration::from_secs(60), "the command to end", || {
        left.exists()
    });
    wait_until(Duration::from_secs(60), "the next command to run", || {
        machine.run(&["device", "shell", "--", "cat"]).0 == 7
    });
    // The end of the hold ends it too, and its caller hears that nobody knows how it went.
    let (child, left) = wait("released");
    machine.expect(&["device", "disconnect"], 0);
    let ended = child.wait_with_output().unwrap();
    assert_eq!(ended.status.code(), Some(8));
    assert!(String::from_utf8_lossy(&ended.stderr).contains("device shell"));
    wait_until(Duration::from_secs(60), "the command to end", || {
        left.exists()
    });
}

#[test]
fn a_saved_device_ends_the_hold_and_the_command_waits_for_the_outcome() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    let saving = json!({"asked":"shop@1","state":"saving"});
    let connect = || {
        machine.expect(&["device", "connect", "prep", "--allow-save-baseline"], 0);
    };
    let save = |words: &[&str], code: i32| {
        machine.expect(&[&["device", "save-baseline"][..], words].concat(), code)
    };
    connect();
    // Nothing is asked of the Mac without a yes, a version's name and a wait that makes sense.
    let unasked = save(&["shop@1"], 2);
    assert!(unasked.contains("--yes"), "{unasked}");
    assert!(
        unasked.contains("Every token whose pool has the saved device"),
        "{unasked}"
    );
    let unasked = save(&["shop@1", "--json"], 2);
    let problem: Value = serde_json::from_str(&unasked).unwrap();
    assert!(problem["message"].as_str().unwrap().contains("--yes"));
    save(&["shop", "--yes"], 2);
    save(&["shop@1", "--yes", "--wait", "0"], 2);
    assert!(hub.lock().unwrap().tools.is_empty());

    // A refusal keeps the hold.
    hub.lock().unwrap().save_answer = Some(Err(agent::SAVE_NAME));
    let refused = save(&["shop@1", "--yes"], 10);
    assert!(refused.contains("the hold goes on"), "{refused}");
    assert_eq!(machine.status("prep")["state"], "held");

    {
        let mut hub = hub.lock().unwrap();
        hub.save_answer = Some(Ok(agent::SAVE_BEGAN));
        hub.saves = vec![
            saving.clone(),
            json!({"asked":"shop@1","state":"saved","digest":"ab".repeat(32)}),
        ];
    }
    let saved = save(&["shop@1", "--yes", "--wait", "30"], 0);
    assert!(
        saved.contains(&format!("Saved shop@1 ({}).", "ab".repeat(32))),
        "{saved}"
    );
    let ended = machine.wait_for("prep", "ended", Duration::from_secs(10));
    assert!(
        ended["reason"].as_str().unwrap().contains("shop@1"),
        "{ended}"
    );
    // The Mac hears the name alone: how long the command waits is its own business.
    let sent = hub.lock().unwrap().arguments.last().cloned();
    assert_eq!(sent, Some(json!({"name":"shop@1"})));

    // The Mac could not save it.
    hub.lock().unwrap().saves =
        vec![json!({"asked":"shop@1","state":"failed","reason":"not_quiet"})];
    connect();
    let status = machine.status("prep");
    let booking = status["bookingId"].as_str().unwrap();
    let failed = save(&["shop@1", "--yes", "--json"], 1);
    let problem: Value = serde_json::from_str(&failed).unwrap();
    assert_eq!(problem["code"], "baseline_save_failed");
    assert_eq!(problem["retryable"], false);
    let message = problem["message"].as_str().unwrap();
    assert!(message.contains("still busy"), "{message}");
    assert!(
        message.contains(&format!("bookings status {booking}")),
        "{message}"
    );
    assert!(message.contains("shop@1 in the pool"), "{message}");
    assert!(
        message.contains("confirm cleanup of the worker slot"),
        "{message}"
    );
    assert!(!message.contains("deleted"), "{message}");

    // The wait ends first: the outcome is open, and the save goes on.
    hub.lock().unwrap().saves = vec![saving];
    connect();
    let open = save(&["shop@1", "--yes", "--wait", "1"], 8);
    assert!(open.contains("bookings status"), "{open}");

    // The answer was lost, and the receipt says that it was saved.
    {
        let mut hub = hub.lock().unwrap();
        hub.save_answer = None;
        hub.saves = vec![json!({"asked":"shop@1","state":"saved","digest":"ab".repeat(32)})];
    }
    connect();
    save(&["shop@1", "--yes"], 0);

    // A receipt for another version or without a complete digest proves no outcome.
    for receipt in [
        json!({"asked":"shop@2","state":"saved","digest":"ab".repeat(32)}),
        json!({"asked":"shop@2","state":"failed","reason":"not_quiet"}),
        json!({"asked":"shop@1","state":"saved"}),
        json!({"asked":"shop@1","state":"saved","digest":"sha256:0a1b"}),
        json!({"asked":"shop@1","state":"saved","digest":"z".repeat(64)}),
    ] {
        hub.lock().unwrap().saves = vec![receipt];
        connect();
        let before = hub.lock().unwrap().tools.len();
        let unknown = save(&["shop@1", "--yes", "--wait", "1"], 8);
        assert!(unknown.contains("bookings status"), "{unknown}");
        assert!(!unknown.contains("shop@2") && !unknown.contains("Saved shop@1"));
        assert_eq!(hub.lock().unwrap().tools.len(), before + 1);
    }

    // The connection broke before the request: the hub knows of no save.
    hub.lock().unwrap().saves = Vec::new();
    connect();
    let unknown = save(&["shop@1", "--yes"], 8);
    assert!(unknown.contains("knows of no save"), "{unknown}");
    let ended = machine.wait_for("prep", "ended", Duration::from_secs(10));
    let reason = ended["reason"].as_str().unwrap();
    assert_eq!(ended["lastAction"]["outcome"], "unknown");
    assert!(reason.contains("unknown"), "{reason}");
    let booking = ended["bookingId"].as_str().unwrap();
    assert!(
        reason.contains(&format!("bookings status {booking}")),
        "{reason}"
    );
    assert!(reason.contains("Do not repeat the save"), "{reason}");
}

#[test]
fn a_restart_with_a_build_needs_both_permissions() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    machine.expect(&["device", "connect", "phone", "--allow-installs"], 0);
    let refused = machine.expect(&["device", "restart", "7"], 2);
    assert!(refused.contains("--allow-clear-state"), "{refused}");
    assert!(hub.lock().unwrap().tools.is_empty());
}

#[test]
fn a_length_up_to_twelve_hours_is_sent_and_the_hubs_refusal_is_shown() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    let connect = |lease: &str, code| {
        machine.expect(
            &["device", "connect", "long", "--lease-seconds", lease],
            code,
        )
    };
    connect("43200", 0);
    assert_eq!(hub.lock().unwrap().creates[0]["leaseSeconds"], 43200);
    assert!(machine.status("long")["timeLeftSeconds"].as_i64().unwrap() > 43_000);
    machine.expect(&["device", "disconnect", "long"], 0);
    let refused = connect("43201", 2);
    assert!(refused.contains("1 to 43200"), "{refused}");

    hub.lock().unwrap().ceiling = Some(3600);
    let refused = connect("7200", 2);
    assert!(
        refused.contains("This hub books a device for 1h at most. Ask for a shorter lease."),
        "{refused}"
    );
    assert_eq!(hub.lock().unwrap().creates.len(), 1);
}

#[test]
fn grant_filters_keep_the_named_pool_on_both_attempts_of_one_booking() {
    let (origin, hub) = start_hub();
    {
        let mut hub = hub.lock().unwrap();
        hub.books = true;
        hub.no_default = true;
        hub.row = json!({"pools":["other","mobile"]});
    }
    let machine = Machine::new(&origin);
    machine.expect(
        &[
            "device",
            "connect",
            "phone",
            "--device",
            "Test iPhone",
            "--pool",
            "mobile",
            "--wait",
            "5",
        ],
        0,
    );
    machine.expect(&["device", "disconnect", "phone"], 0);
    let hub = hub.lock().unwrap();
    let mut expected = json!({
        "sessionId":session('A'), "revision":revision(), "waitSeconds":5,
        "filters":{"pool":"mobile"}
    });
    assert_eq!(hub.attempts.len(), 2);
    assert_eq!(hub.attempts[0].0, hub.attempts[1].0);
    assert_eq!(hub.attempts[0].1, expected);
    expected["leaseSeconds"] = json!(600);
    assert_eq!(hub.attempts[1].1, expected);
    assert_eq!(hub.creates, [expected]);
    assert_eq!(hub.attaches, 1);
}

#[test]
fn grant_filters_keep_the_host_mode_if_a_named_device_has_to_wait_for_its_mac() {
    let (origin, hub) = start_hub();
    {
        let mut hub = hub.lock().unwrap();
        hub.books = true;
        hub.row = json!({"capabilities":["agents_only","ui_tree","logs"]});
    }
    let machine = Machine::new(&origin);
    for (name, capabilities) in [("ordinary", "ui_tree,logs"), ("dedicated", "agents_only")] {
        machine.expect(
            &[
                "device",
                "connect",
                name,
                "--session",
                &session('A'),
                "--capabilities",
                capabilities,
                "--wait",
                "30",
            ],
            0,
        );
        machine.expect(&["device", "disconnect", name], 0);
    }
    let hub = hub.lock().unwrap();
    assert_eq!(hub.attempts.len(), 2);
    for (_, asked) in &hub.attempts {
        assert_eq!(asked["sessionId"], session('A'));
        assert_eq!(asked["revision"], revision());
        assert_eq!(asked["waitSeconds"], 30);
    }
    // Keep the legacy request for stable device features only.
    assert!(hub.attempts[0].1.get("filters").is_none());
    assert_eq!(
        hub.attempts[1].1["filters"],
        json!({"capabilities":"agents_only"})
    );
}

#[test]
fn grant_filters_keep_the_screen_requirement_on_a_named_booking() {
    let (origin, hub) = start_hub();
    {
        let mut hub = hub.lock().unwrap();
        hub.books = true;
        hub.row = json!({"capabilities":["screen","screen_h264"]});
    }
    let machine = Machine::new(&origin);
    machine.expect(
        &[
            "device",
            "connect",
            "phone",
            "--device",
            "Test iPhone",
            "--capabilities",
            "screen,screen_h264",
        ],
        0,
    );
    machine.expect(&["device", "disconnect", "phone"], 0);
    let hub = hub.lock().unwrap();
    assert_eq!(hub.attempts.len(), 1);
    let body = &hub.attempts[0].1;
    assert_eq!(body["sessionId"], session('A'));
    assert_eq!(body["revision"], revision());
    assert_eq!(
        body["filters"],
        json!({"capabilities":"screen,screen_h264"})
    );
}

#[test]
fn grant_filters_require_a_measured_model_before_requesting_a_named_hold() {
    const KEY: &str = "apple/iphone-17-pro";
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    let id = session('A');
    let pinned = [
        "device",
        "connect",
        "phone",
        "--session",
        &id,
        "--model",
        KEY,
    ];
    for traits in [json!({}), json!({"modelKey":"apple/iphone-17"})] {
        hub.lock().unwrap().row = json!({"model":KEY, "traits":traits});
        let message = machine.expect(&pinned, 10);
        assert!(message.contains("No matching fleet device"), "{message}");
        let hub = hub.lock().unwrap();
        assert!(hub.attempts.is_empty() && hub.creates.is_empty());
        assert_eq!(hub.attaches, 0);
    }

    // Resolve duplicate names and stale pins before testing the measurement.
    hub.lock().unwrap().row = json!({"name":"Shared", "model":KEY});
    let message = machine.expect(
        &[
            "device", "connect", "phone", "--device", "Shared", "--model", KEY,
        ],
        2,
    );
    assert!(message.contains("Several fleet devices"), "{message}");
    let stale = "X".repeat(43);
    let message = machine.expect(&[&pinned[..], &["--revision", &stale]].concat(), 10);
    assert!(message.contains("discovery revision changed"), "{message}");
    assert!(hub.lock().unwrap().attempts.is_empty());

    hub.lock().unwrap().row = json!({"traits":{"modelKey":KEY}});
    machine.expect(&pinned, 0);
    machine.expect(&["device", "disconnect", "phone"], 0);
    let hub = hub.lock().unwrap();
    assert_eq!(hub.attempts.len(), 1);
    assert_eq!(hub.attempts[0].1["filters"], json!({"model":KEY}));
    assert_eq!(hub.attaches, 1);
}

#[test]
fn grant_filters_never_drop_the_pool_after_a_pinned_session_is_refused() {
    let (origin, hub) = start_hub();
    {
        let mut hub = hub.lock().unwrap();
        hub.row = json!({"pools":["mobile"]});
        hub.busy = true;
        hub.line.push_back(json!({
            "http":409,"code":"requirements","error":"The group changed."
        }));
    }
    let machine = Machine::new(&origin);
    machine.expect(
        &[
            "device",
            "connect",
            "phone",
            "--session",
            &session('A'),
            "--wait",
            "5",
            "--pool",
            "mobile",
        ],
        10,
    );
    let hub = hub.lock().unwrap();
    assert_eq!(hub.attempts.len(), 1);
    assert_eq!(
        hub.attempts[0].1,
        json!({
            "sessionId":session('A'), "revision":revision(), "waitSeconds":5, "filters":{"pool":"mobile"}
        })
    );
    assert_eq!((hub.creates.len(), hub.attaches), (0, 0));
}

#[test]
fn grant_filters_require_a_booking_for_a_lab_pool_and_keep_matches_and_adoption_distinct() {
    let (origin, hub) = start_hub();
    hub.lock().unwrap().lab = true;
    let machine = Machine::new(&origin);
    let direct = [
        "device",
        "connect",
        "direct",
        "--physical",
        "--pool",
        "mobile",
    ];
    let refused = machine.expect(&direct, 2);
    assert!(
        refused.contains("--pool") && refused.contains("--physical"),
        "{refused}"
    );
    hub.lock().unwrap().books = true;
    let refused = machine.expect(&[&direct[..], &["--session", &session('P')]].concat(), 2);
    assert!(
        refused.contains("--pool") && refused.contains("--session"),
        "{refused}"
    );
    assert!(!refused.contains("leave out"), "{refused}");
    for (option, value) in [
        ("--model", "apple/iphone-17-pro"),
        ("--capabilities", "screen"),
    ] {
        let refused = machine.expect(
            &[
                "device",
                "connect",
                "direct",
                "--physical",
                "--session",
                &session('P'),
                option,
                value,
            ],
            2,
        );
        assert!(
            refused.contains(option) && refused.contains("--physical"),
            "{refused}"
        );
        assert!(
            !refused.contains("Use a booking for a matching phone"),
            "{refused}"
        );
    }
    machine.expect(
        &[
            "device",
            "connect",
            "adopt",
            "--booking",
            "1767225600-00000000-0000-4000-8000-00000000a001",
            "--pool",
            "mobile",
        ],
        2,
    );
    {
        let hub = hub.lock().unwrap();
        assert_eq!((hub.attempts.len(), hub.attaches), (0, 0));
    }
    machine.expect(
        &["device", "connect", "lab", "--physical", "--pool", "mobile"],
        0,
    );
    machine.expect(&["device", "disconnect", "lab"], 0);
    let hub = hub.lock().unwrap();
    assert_eq!((hub.creates.len(), hub.attaches), (1, 1));
    assert_eq!(
        hub.creates[0]["match"],
        json!({"kind":"device","pool":"mobile"})
    );
    assert!(hub.creates[0].get("filters").is_none());
}

#[test]
fn a_hub_without_a_default_length_is_asked_for_ten_minutes_or_what_it_allows() {
    let (origin, hub) = start_hub();
    hub.lock().unwrap().no_default = true;
    let machine = Machine::new(&origin);
    machine.expect(&["device", "connect", "phone"], 0);
    machine.expect(&["device", "disconnect", "phone"], 0);
    hub.lock().unwrap().row = json!({"maxLeaseSeconds":300});
    machine.expect(&["device", "connect", "short"], 0);
    machine.expect(&["device", "disconnect", "short"], 0);
    machine.expect(
        &["device", "connect", "own", "--max-lease-seconds", "120"],
        0,
    );
    let hub = hub.lock().unwrap();
    let lengths = hub.creates.iter().map(|created| &created["leaseSeconds"]);
    assert_eq!(lengths.collect::<Vec<_>>(), [600, 300, 120]);
}

#[test]
fn the_idle_limit_of_the_hub_explains_the_end_and_shows_in_status() {
    let (origin, hub) = start_hub();
    hub.lock().unwrap().row = json!({"idleTimeoutSeconds":1});
    let machine = Machine::new(&origin);
    machine.expect(&["device", "connect", "phone", "--lease-seconds", "20"], 0);
    let shown = machine.expect(&["device", "status", "phone"], 0);
    assert!(shown.contains("idle limit 1s"), "{shown}");
    thread::sleep(Duration::from_millis(1200));
    hub.lock().unwrap().status = Some("ended".into());
    let ended = machine.wait_for("phone", "ended", Duration::from_secs(10));
    assert_eq!(
        ended["reason"],
        "No action came for 1 second, so the Mac released the device."
    );

    // A booking made elsewhere gets the limit from the device's listing too.
    let booking = "1767225600-00000000-0000-4000-8000-00000000a001";
    {
        let mut hub = hub.lock().unwrap();
        hub.status = None;
        hub.bookings.insert(
            booking.into(),
            Booking {
                lease: 60,
                max: 60,
                ..Booking::default()
            },
        );
    }
    machine.expect(
        &[
            "device",
            "connect",
            "booked",
            "--booking",
            booking,
            "--session",
            &session('A'),
            "--revision",
            &revision(),
        ],
        0,
    );
    assert_eq!(machine.status("booked")["idleLimitSeconds"], 1);
}

#[test]
fn the_proxys_headers_go_with_bookings_and_with_the_devices_websocket() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    let file = machine.root.path().join("headers.json");
    let secret = "synthetic-proxy-secret";
    std::fs::write(&file, json!({"X-Access-Client-Secret":secret}).to_string()).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let run = |args: &[&str]| {
        let mut command = machine.fleet(args);
        command.env("TETHER_FLEET_HEADERS_FILE", &file);
        output(command.output().unwrap())
    };
    let (code, stdout, stderr) = run(&["device", "connect", "phone"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(!stdout.contains(secret) && !stderr.contains(secret));
    machine.expect(&["device", "key", "return"], 0);
    {
        let hub = hub.lock().unwrap();
        assert!(hub.proxied.iter().any(|(websocket, _)| *websocket));
        assert!(
            hub.proxied
                .iter()
                .all(|(_, value)| value.as_deref() == Some(secret)),
            "{:?}",
            hub.proxied
        );
    }
    for entry in std::fs::read_dir(machine.state()).unwrap().flatten() {
        if entry.file_type().unwrap().is_file() {
            let bytes = std::fs::read(entry.path()).unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains(secret));
        }
    }
    // A file others can read is refused, without its content.
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let (code, stdout, stderr) = run(&["device", "connect", "other"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(!stdout.contains(secret) && !stderr.contains(secret));
}

#[test]
fn a_lab_phone_is_held_only_when_asked_for_and_without_a_booking() {
    let (origin, hub) = start_hub();
    hub.lock().unwrap().lab = true;
    let machine = Machine::new(&origin);
    // Without the option the hub is never asked for real devices.
    let held = machine.expect(&["device", "connect", "virtual", "--platform", "ios"], 0);
    assert!(held.contains("Test iPhone"), "{held}");
    assert!(hub.lock().unwrap().real.is_empty());
    machine.expect(&["device", "disconnect", "virtual"], 0);
    wait_until(Duration::from_secs(5), "the release", || {
        hub.lock().unwrap().closed == 1
    });

    machine.expect(
        &[
            "device",
            "connect",
            "lab",
            "--physical",
            "--lease-seconds",
            "20",
            "--allow-installs",
            "--allow-clear-state",
        ],
        0,
    );
    let status = machine.status("lab");
    assert_eq!(status["physical"], true, "{status}");
    assert_eq!(status["device"], "lab-phone-1");
    assert!(status.get("bookingId").is_none(), "{status}");
    // Apps come and go; the phone itself is left running.
    machine.expect(&["device", "install", "7"], 0);
    machine.expect(&["device", "uninstall", "com.example.Lakeside"], 0);
    {
        let hub = hub.lock().unwrap();
        assert!(
            hub.tools
                .ends_with(&["install_app".into(), "uninstall_app".into()])
        );
        assert_eq!(
            hub.arguments.last().unwrap(),
            &json!({"bundle_id":"com.example.Lakeside"})
        );
    }
    for verb in ["boot", "shutdown"] {
        let refused = machine.expect(&["device", verb], 2);
        assert!(refused.contains("never started"), "{refused}");
    }
    let refused = machine.expect(&["device", "restart", "7"], 2);
    assert!(refused.contains("never started"), "{refused}");
    machine.expect(&["device", "tap", "--x", "1", "--y", "2"], 0);
    // Longer than one look at the listing: it says the phone is busy, and the hold goes on.
    thread::sleep(Duration::from_secs(3));
    assert_eq!(machine.status("lab")["state"], "held");
    let refused = machine.expect(&["device", "connect", "second", "--physical"], 11);
    assert!(refused.contains("Pass --wait SECONDS"), "{refused}");
    let claim = format!("/api/v1/devices/{}?", session('p'));
    {
        let hub = hub.lock().unwrap();
        assert_eq!(hub.creates.len(), 1, "the phone was not booked");
        assert!(
            hub.real.iter().any(|path| path.starts_with(&claim)),
            "{:?}",
            hub.real
        );
        assert_eq!(hub.tools.last().unwrap(), "tap");
    }
    machine.expect(&["device", "disconnect", "lab"], 0);

    wait_until(Duration::from_secs(5), "the phone's release", || {
        hub.lock().unwrap().closed == 2
    });

    // The holder counts the time itself.
    machine.expect(
        &[
            "device",
            "connect",
            "short",
            "--physical",
            "--lease-seconds",
            "1",
        ],
        0,
    );
    let ended = machine.wait_for("short", "ended", Duration::from_secs(10));
    assert!(
        ended["reason"]
            .as_str()
            .unwrap()
            .contains("--lease-seconds"),
        "{ended}"
    );
}

#[test]
fn a_lab_phone_is_refused_by_a_hub_without_them_and_with_options_it_cannot_have() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    // Neither a virtual device nor a physical row without a lab record is a usable phone.
    for row in [json!({}), json!({"kind":"physical"})] {
        hub.lock().unwrap().row = row;
        let refused = machine.expect(&["device", "connect", "lab", "--physical"], 10);
        assert!(
            refused.contains("does not lend lab phones. Update the hub."),
            "{refused}"
        );
        assert!(!refused.contains("without --physical"), "{refused}");
    }
    for option in [
        &["--boot"][..],
        &["--keep"],
        &["--allow-ports"],
        &["--allow-adb"],
        &["--allow-device-changes"],
        &["--allow-logs"],
        &["--allow-guest-commands"],
        &["--allow-save-baseline"],
        &["--create"],
        &["--kind", "simulator"],
    ] {
        let mut args = vec!["device", "connect", "lab", "--physical"];
        args.extend_from_slice(option);
        let refused = machine.expect(&args, 2);
        assert!(refused.contains("--physical"), "{refused}");
    }
    // A hub whose operator set up no pools answers 403.
    hub.lock().unwrap().error = Some(403);
    let refused = machine.expect(&["device", "connect", "lab", "--physical"], 10);
    assert!(refused.contains("your token's pool"), "{refused}");
    // Never a virtual device instead.
    let hub = hub.lock().unwrap();
    assert_eq!((hub.creates.len(), hub.attaches), (0, 0));
}

#[test]
fn control_characters_from_a_mac_or_a_record_never_reach_the_terminal() {
    let (origin, _hub) = start_hub();
    let machine = Machine::new(&origin);
    machine.expect(&["device", "connect", "phone", "--platform", "ios"], 0);
    let answer = machine.expect(&["device", "type", "hostile"], 1);
    assert!(answer.contains("]0;x"), "{answer:?}");
    assert_printable(&answer);
    // The only held session is named, though the command did not name it.
    let released = machine.expect(&["device", "disconnect"], 0);
    assert!(released.contains("phone"), "{released}");

    let file = machine.state().join("phone.json");
    let mut record: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    record["reason"] = json!(HOSTILE);
    std::fs::write(&file, record.to_string()).unwrap();
    for (words, code) in [("status", 0), ("disconnect", 0), ("key return", 8)] {
        let mut args = vec!["device"];
        args.extend(words.split(' '));
        let shown = machine.expect(&args, code);
        assert!(shown.contains("]0;x"), "{words}: {shown:?}");
        assert!(shown.contains("phone"), "{words}: {shown:?}");
        assert_printable(&shown);
    }
}

#[test]
fn a_lost_create_reply_waits_for_the_original_booking_and_attaches_once() {
    let (origin, hub) = start_hub();
    {
        let mut hub = hub.lock().unwrap();
        hub.books = true;
        // The POST reaches the hub. Only a later GET can tell the holder it is in line.
        hub.line = [
            Value::Null,
            json!({"status":"pending","queuePosition":1,"sessionId":null,"revision":null,"device":null}),
            json!({"status":"reserved"}),
        ]
        .into();
    }
    let machine = Machine::new(&origin);
    machine.expect(
        &[
            "device",
            "connect",
            "phone",
            "--platform",
            "ios",
            "--wait",
            "60",
        ],
        0,
    );
    let held = machine.status("phone");
    assert_eq!(held["state"], "held");
    let id = held["bookingId"].as_str().unwrap();
    machine.expect(&["device", "disconnect", "phone"], 0);
    let hub = hub.lock().unwrap();
    assert_eq!(hub.made, [id]);
    assert!(hub.bookings[id].attached_at.is_some());
    assert_eq!((hub.attaches, hub.cancels), (1, 1));
}

#[test]
fn an_interrupted_receipt_after_a_lost_create_never_starts_a_second_booking() {
    let (origin, hub) = start_hub();
    hub.lock().unwrap().line = [
        Value::Null,
        json!({"status":"interrupted","code":"interrupted"}),
    ]
    .into();
    let machine = Machine::new(&origin);
    let refused = machine.expect(&["device", "connect", "phone", "--platform", "ios"], 8);
    assert!(refused.contains("interrupted"), "{refused}");
    let hub = hub.lock().unwrap();
    assert_eq!(hub.made.len(), 1);
    assert_eq!((hub.attaches, hub.cancels), (0, 1));
    assert!(hub.tools.is_empty());
}

#[test]
fn a_connecting_session_takes_no_action_and_can_be_stopped() {
    let (origin, hub) = start_hub();
    hub.lock().unwrap().status = Some("pending".into());
    let machine = Machine::new(&origin);
    let connect = machine
        .fleet(&[
            "device",
            "connect",
            "phone",
            "--platform",
            "ios",
            "--wait",
            "60",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_until(Duration::from_secs(10), "the booking", || {
        hub.lock().unwrap().creates.len() == 1
    });
    // Refused at once: it must not wait and then act on the device minutes later.
    let started = Instant::now();
    let early = machine.expect(&["device", "key", "return", "--name", "phone"], 10);
    assert!(early.contains("still connecting"), "{early}");
    assert!(started.elapsed() < Duration::from_secs(5));
    machine.expect(&["device", "disconnect", "phone"], 0);
    let (code, _, stderr) = output(connect.wait_with_output().unwrap());
    assert_ne!(code, 0, "{stderr}");
    {
        let mut hub = hub.lock().unwrap();
        assert_eq!((hub.cancels, hub.attaches), (1, 0));
        assert!(hub.tools.is_empty());
        hub.status = None;
    }
    // The name is free again.
    machine.expect(&["device", "connect", "phone", "--platform", "ios"], 0);
}

#[test]
fn a_renewal_made_elsewhere_keeps_the_hold() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    machine.expect(
        &[
            "device",
            "connect",
            "phone",
            "--platform",
            "ios",
            "--lease-seconds",
            "4",
        ],
        0,
    );
    // As `tether-fleet bookings renew` does.
    for booking in hub.lock().unwrap().bookings.values_mut() {
        booking.lease = 60;
    }
    // Past the first lease and the holder's own allowance on top of it.
    thread::sleep(Duration::from_secs(8));
    let status = machine.status("phone");
    assert_eq!(status["state"], "held", "{status}");
    assert!(status["timeLeftSeconds"].as_i64().unwrap() > 20, "{status}");
    machine.expect(&["device", "key", "return"], 0);
}

#[test]
fn leases_are_counted_on_this_machine_whatever_the_hub_clock_says() {
    let mut machines = Vec::new();
    for skew in [3600, -3600] {
        let (origin, hub) = start_hub();
        hub.lock().unwrap().skew = skew;
        let machine = Machine::new(&origin);
        machine.expect(
            &[
                "device",
                "connect",
                "phone",
                "--platform",
                "ios",
                "--lease-seconds",
                "4",
                "--keep",
                "--max-lease-seconds",
                "8",
            ],
            0,
        );
        let left = machine.status("phone")["timeLeftSeconds"].as_i64().unwrap();
        assert!((2..=4).contains(&left), "{skew}: {left}");
        machines.push((machine, hub));
    }
    thread::sleep(Duration::from_secs(5));
    for (machine, hub) in &machines {
        let status = machine.status("phone");
        assert_eq!(status["state"], "held", "{status}");
        assert_eq!(hub.lock().unwrap().renewals, [8]);
    }
    for (machine, _) in &machines {
        let ended = machine.wait_for("phone", "ended", Duration::from_secs(10));
        assert!(
            ended["reason"].as_str().unwrap().contains("time limit"),
            "{ended}"
        );
    }
}

#[test]
fn a_refused_renewal_is_shown_in_status() {
    let (origin, hub) = start_hub();
    hub.lock().unwrap().renew_error = Some(409);
    let machine = Machine::new(&origin);
    machine.expect(
        &[
            "device",
            "connect",
            "phone",
            "--platform",
            "ios",
            "--lease-seconds",
            "4",
            "--keep",
        ],
        0,
    );
    let start = Instant::now();
    let problem = loop {
        let status = machine.status("phone");
        if let Some(problem) = status["renewalProblem"].as_str() {
            break problem.to_owned();
        }
        assert!(start.elapsed() < Duration::from_secs(10), "{status}");
        thread::sleep(Duration::from_millis(100));
    };
    assert!(problem.contains("renewal"), "{problem}");
    let shown = machine.expect(&["device", "status", "phone"], 0);
    assert!(shown.contains("renewal"), "{shown}");
}

#[test]
fn a_connection_lost_during_an_action_ends_the_hold_with_the_outcome_unknown() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    machine.expect(&["device", "connect", "phone", "--platform", "ios"], 0);
    let lost = machine.expect(&["device", "key", "pageup"], 8);
    assert!(lost.contains("outcome is unknown"), "{lost}");
    assert!(lost.contains("Check the same device"), "{lost}");
    assert!(lost.contains("Do not repeat"), "{lost}");
    let ended = machine.wait_for("phone", "ended", Duration::from_secs(10));
    assert!(
        ended["reason"].as_str().unwrap().contains("unknown"),
        "{ended}"
    );
    assert_eq!(ended["lastAction"]["outcome"], "unknown");
    assert_eq!(hub.lock().unwrap().tools, ["press_key"]);
}

#[test]
fn reusing_a_name_never_replays_a_tap_or_install_that_lost_its_reply() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    let connect = [
        "device",
        "connect",
        "phone",
        "--platform",
        "ios",
        "--allow-installs",
        "--agent-label",
        "runner",
    ];
    for (tool, command) in [
        ("tap", &["device", "tap", "--x", "10", "--y", "20"][..]),
        ("install_app", &["device", "install", "7"][..]),
    ] {
        machine.expect(&connect, 0);
        hub.lock().unwrap().lose_reply = Some(tool);
        let lost = machine.expect(command, 8);
        assert!(lost.contains("outcome is unknown"), "{lost}");
        let ended = machine.wait_for("phone", "ended", Duration::from_secs(10));
        assert_eq!(ended["lastAction"]["outcome"], "unknown");
        assert_eq!(ended["agentLabel"], "runner");
    }

    // Only an explicit new connection and a fresh command can use the name again.
    machine.expect(&connect, 0);
    machine.expect(&["device", "key", "return"], 0);
    let hub = hub.lock().unwrap();
    assert_eq!(hub.tools, ["tap", "install_app", "press_key"]);
    assert_eq!(hub.made.len(), 3);
    assert_eq!(hub.bookings.len(), 3);
    assert_eq!(hub.attaches, 3);
}

#[test]
fn holds_end_at_the_time_limit_when_idle_or_when_the_bound_process_exits() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    machine.expect(
        &[
            "device",
            "connect",
            "limit",
            "--platform",
            "ios",
            "--lease-seconds",
            "2",
        ],
        0,
    );
    machine.expect(
        &[
            "device",
            "connect",
            "idle",
            "--platform",
            "android",
            "--idle",
            "1",
        ],
        0,
    );
    let mut bound = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    let pid = bound.id().to_string();
    machine.expect(
        &[
            "device",
            "connect",
            "bound",
            "--platform",
            "ios",
            "--bind-pid",
            &pid,
        ],
        0,
    );

    let limit = machine.wait_for("limit", "ended", Duration::from_secs(10));
    assert!(
        limit["reason"].as_str().unwrap().contains("time limit"),
        "{limit}"
    );
    let idle = machine.wait_for("idle", "ended", Duration::from_secs(10));
    assert!(
        idle["reason"].as_str().unwrap().contains("--idle"),
        "{idle}"
    );
    assert_eq!(machine.status("bound")["state"], "held");
    bound.kill().unwrap();
    bound.wait().unwrap();
    let ended = machine.wait_for("bound", "ended", Duration::from_secs(10));
    assert!(
        ended["reason"].as_str().unwrap().contains("--bind-pid"),
        "{ended}"
    );
    let missing = machine.expect(&["device", "connect", "late", "--bind-pid", &pid], 2);
    assert!(missing.contains("No process"), "{missing}");
    wait_until(Duration::from_secs(10), "three releases", || {
        hub.lock().unwrap().cancels == 3
    });
}

#[test]
fn keep_renews_up_to_the_ceiling_and_then_the_hold_ends() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    machine.expect(
        &[
            "device",
            "connect",
            "phone",
            "--platform",
            "ios",
            "--lease-seconds",
            "2",
            "--keep",
            "--max-lease-seconds",
            "4",
        ],
        0,
    );
    let ended = machine.wait_for("phone", "ended", Duration::from_secs(15));
    assert!(
        ended["reason"].as_str().unwrap().contains("time limit"),
        "{ended}"
    );
    let hub = hub.lock().unwrap();
    assert_eq!(hub.renewals, [4]);
    assert_eq!(hub.creates[0]["maxLeaseSeconds"], 4);
}

#[test]
fn ends_decided_by_the_hub_are_explained() {
    for (status, error, reason) in [
        (Some("ended"), None, "takeover"),
        (Some("revoked"), None, "revoked"),
        (None, Some(401), "refused the token"),
        (None, Some(404), "may have restarted"),
    ] {
        let (origin, hub) = start_hub();
        let machine = Machine::new(&origin);
        machine.expect(
            &[
                "device",
                "connect",
                "phone",
                "--platform",
                "ios",
                "--lease-seconds",
                "20",
            ],
            0,
        );
        {
            let mut hub = hub.lock().unwrap();
            hub.status = status.map(str::to_owned);
            hub.error = error;
        }
        let ended = machine.wait_for("phone", "ended", Duration::from_secs(10));
        assert!(
            ended["reason"].as_str().unwrap().contains(reason),
            "{ended}"
        );
        let next = machine.expect(&["device", "key", "return"], 8);
        assert!(next.contains(reason), "{next}");
    }
}

#[test]
fn a_signal_disconnects_first_and_busy_devices_need_wait() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    machine.expect(&["device", "connect", "phone", "--platform", "ios"], 0);
    let pid = machine.status("phone")["pid"].as_i64().unwrap();
    Command::new("/bin/kill")
        .args(["-TERM", &pid.to_string()])
        .status()
        .unwrap();
    let ended = machine.wait_for("phone", "ended", Duration::from_secs(10));
    assert!(
        ended["reason"].as_str().unwrap().contains("signal"),
        "{ended}"
    );
    wait_until(Duration::from_secs(5), "the release", || {
        let hub = hub.lock().unwrap();
        hub.tools.contains(&"disconnect_device".to_owned()) && hub.cancels == 1
    });

    hub.lock().unwrap().busy = true;
    let busy = machine.expect(&["device", "connect", "other", "--platform", "ios"], 11);
    assert!(busy.contains("--wait"), "{busy}");
}

#[test]
fn two_connects_for_one_name_hold_one_device() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    let first = machine
        .fleet(&["device", "connect", "phone", "--platform", "ios"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let second = machine
        .fleet(&["device", "connect", "phone", "--platform", "ios"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut codes = [first, second].map(|child| output(child.wait_with_output().unwrap()).0);
    codes.sort();
    assert_eq!(codes, [0, 2]);
    assert_eq!(machine.status("phone")["state"], "held");
    // The losing holder never reached the hub.
    assert_eq!(hub.lock().unwrap().creates.len(), 1);
}

#[test]
fn stale_files_loose_folders_and_other_versions_are_refused_or_recognised() {
    let (origin, _hub) = start_hub();
    let machine = Machine::new(&origin);
    machine.expect(&["device", "list"], 0);
    let state = machine.state();

    // A record and socket left by a holder that is gone: recognised by its lock, not its age.
    let record = json!({"name":"old","state":"held","version":"0.0.1","pid":999999,"since":now(),
        "keep":false,"permissions":[]});
    std::fs::write(state.join("old.json"), record.to_string()).unwrap();
    std::os::unix::net::UnixListener::bind(state.join("old.sock")).unwrap();
    let old = machine.status("old");
    assert_eq!(old["state"], "ended");
    assert!(!state.join("old.sock").exists());
    machine.expect(&["device", "connect", "old", "--platform", "ios"], 0);

    // A command from another version is refused with a sentence that says what to do.
    let mut socket = std::os::unix::net::UnixStream::connect(state.join("old.sock")).unwrap();
    let call =
        json!({"version":"0.0.1","tool":"press_key","arguments":{"key":"return"}}).to_string();
    use std::io::{Read, Write};
    socket
        .write_all(&(call.len() as u32).to_be_bytes())
        .unwrap();
    socket.write_all(call.as_bytes()).unwrap();
    let mut size = [0; 4];
    socket.read_exact(&mut size).unwrap();
    let mut answer = vec![0; u32::from_be_bytes(size) as usize];
    socket.read_exact(&mut answer).unwrap();
    let answer: Value = serde_json::from_slice(&answer).unwrap();
    assert_eq!(answer["outcome"], "refused");
    assert!(
        answer["text"].as_str().unwrap().contains("0.0.1"),
        "{answer}"
    );
    machine.expect(&["device", "disconnect", "old"], 0);

    // A folder others can read is refused with the fix.
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o755)).unwrap();
    let loose = machine.expect(&["device", "list"], 2);
    assert!(loose.contains("chmod 700"), "{loose}");
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();

    // No token: nothing starts.
    let mut bare = machine.fleet(&["device", "connect", "new", "--platform", "ios"]);
    bare.env_remove("TETHER_HUB_API_TOKEN");
    let (code, _, stderr) = output(bare.output().unwrap());
    assert_eq!(code, 2);
    assert!(stderr.contains("TETHER_HUB_API_TOKEN"), "{stderr}");
}

#[test]
fn type_reads_text_from_stdin_or_a_file_and_keeps_it_out_of_the_process_list() {
    use std::io::Write;
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    machine.expect(&["device", "connect", "phone", "--platform", "ios"], 0);
    let mut typing = machine
        .fleet(&["device", "type", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    typing
        .stdin
        .take()
        .unwrap()
        .write_all(b"pass word from stdin")
        .unwrap();
    let (code, _, stderr) = output(typing.wait_with_output().unwrap());
    assert_eq!(code, 0, "{stderr}");
    let secret = machine.root.path().join("secret.txt");
    std::fs::write(&secret, "from a file").unwrap();
    machine.expect(
        &[
            "device",
            "type",
            "--file",
            secret.to_str().unwrap(),
            "--clear",
        ],
        0,
    );
    machine.expect(&["device", "type", "plain"], 0);
    for wrong in [
        &["device", "type", "plain", "--stdin"][..],
        &["device", "type", "--stdin", "--file", "secret.txt"],
        &["device", "type"],
        &["device", "type", "--file", "missing.txt"],
    ] {
        machine.expect(wrong, 2);
    }
    std::fs::write(&secret, "x".repeat(61 * 1024)).unwrap();
    machine.expect(&["device", "type", "--file", secret.to_str().unwrap()], 2);
    assert_eq!(
        hub.lock().unwrap().typed,
        ["pass word from stdin", "from a file", "plain"]
    );
}

#[test]
fn pinned_requirements_ask_for_confirmation_when_the_revision_changes() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    let stale = machine.expect(
        &[
            "device",
            "connect",
            "phone",
            "--session",
            &session('A'),
            "--revision",
            &"s".repeat(43),
        ],
        10,
    );
    assert!(stale.contains("confirm the same device"), "{stale}");
    let hub = hub.lock().unwrap();
    assert_eq!((hub.creates.len(), hub.attaches), (0, 0));
    assert!(hub.tools.is_empty());
}

#[test]
fn pinned_requirements_stay_with_the_named_device_on_a_lease_retry() {
    let require = "device_location=eu,tag=ci";
    check_named_retry(&["--require", require], require);
}

#[test]
fn pinned_requirements_join_all_tags_to_the_location_on_both_attempts() {
    check_named_retry(
        &["--tag", "ci,gpu", "--require", "device_location=eu"],
        "tag=ci,tag=gpu,device_location=eu",
    );
}

#[test]
fn a_named_retry_keeps_the_selected_group_tags_and_location_on_the_same_booking() {
    check_named_retry(
        &[
            "--pool",
            "mobile",
            "--tag",
            "ci,gpu",
            "--require",
            "device_location=eu",
        ],
        "tag=ci,tag=gpu,device_location=eu",
    );
}

fn check_named_retry(options: &[&str], require: &str) {
    let grouped = options.contains(&"--pool");
    let (origin, hub) = start_hub();
    let id = session('A');
    {
        let mut hub = hub.lock().unwrap();
        hub.no_default = true;
        hub.row = json!({"tags":["ci","gpu"]});
        if grouped {
            hub.row["pools"] = json!(["other", "mobile"]);
        }
        hub.explain = json!({"status":"ready","advice":"Available.",
            "items":[{"sessionId":id,"revision":revision(),"status":"ready"}]});
    }
    let machine = Machine::new(&origin);
    let mut args = vec!["device", "connect", "phone", "--device", "Test iPhone"];
    args.extend_from_slice(options);
    machine.expect(&args, 0);
    assert_eq!(machine.status("phone")["sessionId"], id);
    machine.expect(&["device", "disconnect", "phone"], 0);
    let hub = hub.lock().unwrap();
    assert_eq!((hub.made.len(), hub.attaches), (1, 1));
    assert_eq!(hub.attempts.len(), 2);
    assert_eq!(hub.attempts[0].0, hub.made[0]);
    assert_eq!(hub.attempts[1].0, hub.made[0]);
    let mut expected =
        json!({"sessionId":id,"revision":revision(),"require":require,"waitSeconds":0});
    if grouped {
        expected["filters"] = json!({"pool":"mobile"});
    }
    assert_eq!(hub.attempts[0].1, expected);
    expected["leaseSeconds"] = json!(600);
    assert_eq!(hub.attempts[1].1, expected);
    assert_eq!(hub.creates, [expected]);
}

#[test]
fn pinned_requirements_follow_a_queued_session_even_when_its_revision_does_not_change() {
    check_queued_pin("--require", "device_location=eu", "device_location=eu");
}

#[test]
fn pinned_requirements_keep_each_tag_when_a_queued_device_is_retagged() {
    check_queued_pin("--tag", "ci,nightly", "tag=ci,tag=nightly");
}

fn check_queued_pin(option: &str, value: &str, require: &str) {
    let (origin, hub) = start_hub();
    let id = session('A');
    let rev = revision();
    {
        let mut hub = hub.lock().unwrap();
        hub.books = true;
        hub.row = json!({"tags":["ci","nightly"]});
        hub.explain = json!({"status":"ready","advice":"Another device is ready.","items":[
            {"sessionId":id,"revision":rev,"status":"busy","reason":"account_full"},
            {"sessionId":session('B'),"revision":rev,"status":"ready"}
        ]});
        // The operator changes the location or removes a tag while the account is at its limit.
        hub.line.extend([
            json!({"status":"pending","code":"account_full","queuePosition":1}),
            json!({"status":"unavailable","code":"requirements"}),
        ]);
    }
    let machine = Machine::new(&origin);
    let (code, stdout, stderr) = machine.run(&[
        "device",
        "connect",
        "phone",
        "--session",
        &id,
        "--revision",
        &rev,
        option,
        value,
        "--wait",
        "60",
        "--json",
    ]);
    assert_eq!((code, stdout.as_str()), (10, ""), "{stderr}");
    let refused: Value = serde_json::from_str(&stderr).unwrap();
    assert_eq!(refused["code"], "requirements");
    let hub = hub.lock().unwrap();
    assert_eq!(
        hub.creates,
        [json!({"sessionId":id,"revision":rev,"require":require,"waitSeconds":60})]
    );
    assert!(hub.line.is_empty());
    assert_eq!((hub.attaches, hub.tools.len()), (0, 0));
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("requirements")
    );
}

#[test]
fn pinned_requirements_reject_duplicate_tags_across_options_before_booking() {
    let (origin, hub) = start_hub();
    let id = session('A');
    {
        let mut hub = hub.lock().unwrap();
        hub.row = json!({"tags":["ci"]});
        hub.explain = json!({"status":"ready","advice":"Available.",
            "items":[{"sessionId":id,"revision":revision(),"status":"ready"}]});
    }
    let machine = Machine::new(&origin);
    let mut args = vec!["device", "connect", "phone", "--session", &id];
    args.extend(["--tag", "ci", "--require", "tag=ci"]);
    let refusal = machine.expect(&args, 2);
    assert!(refusal.contains("requested device traits"), "{refusal}");
    let hub = hub.lock().unwrap();
    assert_eq!((hub.creates.len(), hub.attaches), (0, 0));
}

#[test]
fn pinned_requirements_cannot_be_added_to_a_direct_claim_or_an_existing_booking() {
    check_lab_requirements("--require", "device_location=eu", "device_location=eu");
}

#[test]
fn pinned_requirements_refuse_a_direct_lab_tag_but_keep_it_on_a_matching_booking() {
    check_lab_requirements("--tag", "ci", "tag=ci");
}

fn check_lab_requirements(option: &str, value: &str, require: &str) {
    let (origin, hub) = start_hub();
    let id = session('P');
    {
        let mut hub = hub.lock().unwrap();
        hub.books = true;
        hub.lab = true;
        hub.lab_tags.push("ci".into());
        hub.explain = json!({"status":"ready","advice":"Available.",
            "items":[{"sessionId":id,"revision":revision(),"kind":"physical","status":"ready"}]});
    }
    let machine = Machine::new(&origin);
    let refused = machine.expect(
        &[
            "device",
            "connect",
            "lab",
            "--physical",
            "--session",
            &id,
            option,
            value,
        ],
        2,
    );
    assert!(
        refused.contains(option) && refused.contains("--physical"),
        "{refused}"
    );
    let booking = "1767225600-00000000-0000-4000-8000-00000000a001";
    let refused = machine.expect(
        &[
            "device",
            "connect",
            "given",
            "--booking",
            booking,
            option,
            value,
        ],
        2,
    );
    assert!(
        refused.contains(option) && refused.contains("--booking"),
        "{refused}"
    );
    {
        let hub = hub.lock().unwrap();
        assert_eq!((hub.creates.len(), hub.attaches, hub.cancels), (0, 0, 0));
    }
    // A hub that books matching phones checks the requirements itself.
    machine.expect(
        &["device", "connect", "lab", "--physical", option, value],
        0,
    );
    let hub = hub.lock().unwrap();
    assert_eq!(
        hub.creates,
        [json!({"match":{"kind":"device","require":require}})]
    );
    assert_eq!(hub.attaches, 1);
}

#[test]
fn the_hub_chooses_the_device_in_one_booking() {
    let (origin, hub) = start_hub();
    {
        let mut hub = hub.lock().unwrap();
        hub.books = true;
        hub.row = json!({"idleTimeoutSeconds":90});
    }
    let machine = Machine::new(&origin);
    let held = machine.expect(
        &[
            "device",
            "connect",
            "phone",
            "--platform",
            "android",
            "--tag",
            "ci",
            "--label",
            "Checkout, PR 42",
            "--wait",
            "5",
        ],
        0,
    );
    // The answer and the record name what the hub chose, not what was asked for.
    assert!(held.contains("Test Pixel (Android 26.0)"), "{held}");
    assert!(held.contains(&session('B')), "{held}");
    let status = machine.status("phone");
    assert_eq!(status["sessionId"], session('B'));
    assert_eq!(status["idleLimitSeconds"], 90);
    machine.expect(&["device", "key", "return"], 0);
    machine.expect(&["device", "disconnect", "phone"], 0);
    // Alone, --keep renews up to the longest booking the hub allows.
    machine.expect(&["device", "connect", "long", "--keep"], 0);
    let hub = hub.lock().unwrap();
    assert_eq!(
        hub.creates[0],
        json!({"match":{"platform":"android","require":"tag=ci"},
            "label":"Checkout, PR 42","waitSeconds":5})
    );
    assert_eq!(hub.creates[1]["maxLeaseSeconds"], 7200);
    assert_eq!((hub.creates.len(), hub.attaches), (2, 2));
    assert_eq!(hub.tools[0], "press_key");
}

#[test]
fn a_pinned_booking_checks_the_receipt_before_consuming_the_only_attachment() {
    let (origin, hub) = start_hub();
    let booking = "1767225600-00000000-0000-4000-8000-00000000a001";
    {
        let mut hub = hub.lock().unwrap();
        hub.books = true;
        hub.bookings.insert(
            booking.into(),
            Booking {
                lease: 60,
                max: 60,
                asked: json!({"match":{"platform":"android"}}),
                ..Booking::default()
            },
        );
    }
    let machine = Machine::new(&origin);
    let (id, rev) = (session('B'), revision());
    let args = [
        "device",
        "connect",
        "given",
        "--booking",
        booking,
        "--session",
        &id,
        "--revision",
        &rev,
    ];
    for change in [
        json!({"sessionId":session('A')}),
        json!({"revision":"y".repeat(43)}),
        json!({"revision":null}),
        json!({"sessionId":null}),
    ] {
        hub.lock().unwrap().line.push_back(change.clone());
        let reason = machine.expect(&args, 10);
        assert!(reason.contains("session and revision"), "{change} {reason}");
        let hub = hub.lock().unwrap();
        assert_eq!((hub.attaches, hub.cancels), (0, 0));
        assert!(hub.creates.is_empty() && hub.tools.is_empty());
    }
    // The owner can still attach once the receipt and explicit pin agree.
    machine.expect(&args, 0);
    assert_eq!(machine.status("given")["sessionId"], id);
    machine.expect(&["device", "disconnect", "given"], 0);
}

#[test]
fn a_disposable_booking_checks_the_retention_promise_before_attachment() {
    let (origin, hub) = start_hub();
    {
        let mut hub = hub.lock().unwrap();
        hub.books = true;
        hub.advertises_retention = true;
    }
    let machine = Machine::new(&origin);
    let args = [
        "device",
        "connect",
        "clean",
        "--platform",
        "android",
        "--retention",
        "none",
    ];
    for change in [json!({}), json!({"retention":"kept"})] {
        hub.lock().unwrap().line.push_back(change.clone());
        let reason = machine.expect(&args, 10);
        assert!(reason.contains("retention"), "{change} {reason}");
        let hub = hub.lock().unwrap();
        assert_eq!(hub.attaches, 0);
        assert_eq!(hub.creates.len(), hub.cancels);
        assert!(hub.tools.is_empty());
        assert_eq!(hub.creates.last().unwrap()["retention"], "none");
    }
    hub.lock()
        .unwrap()
        .line
        .push_back(json!({"retention":"none"}));
    machine.expect(&args, 0);
    assert_eq!(machine.status("clean")["sessionId"], session('B'));
    machine.expect(&["device", "disconnect", "clean"], 0);
}

#[test]
fn a_service_tier_is_booked_and_the_device_started_in_it_once_held() {
    let (origin, hub) = start_hub();
    hub.lock().unwrap().books = true;
    let machine = Machine::new(&origin);
    machine.expect(
        &[
            "device",
            "connect",
            "phone",
            "--service-tier",
            "lean",
            "--service-except",
            "push",
        ],
        0,
    );
    let tier = json!({"name":"lean","except":["push"]});
    let started = json!({"admission":"immediate",
        "serviceTier":{"name":"lean","keep":[],"except":["push"]}});
    {
        let hub = hub.lock().unwrap();
        assert_eq!(hub.creates[0]["serviceTier"], tier);
        assert_eq!(hub.tools, ["boot_device"]);
        assert_eq!(hub.arguments[0], started);
    }
    // A device named by its session takes the same, and so does a later start.
    machine.expect(&["device", "disconnect", "phone"], 0);
    let id = session('A');
    machine.expect(
        &[
            "device",
            "connect",
            "named",
            "--session",
            &id,
            "--service-tier",
            "stock",
        ],
        0,
    );
    machine.expect(&["device", "boot"], 0);
    let hub = hub.lock().unwrap();
    assert_eq!(hub.creates[1]["sessionId"], id);
    assert_eq!(hub.creates[1]["serviceTier"], json!({"name":"stock"}));
    assert_eq!(
        hub.arguments.last().unwrap()["serviceTier"]["name"],
        "stock"
    );
}

#[test]
fn empty_or_malformed_pins_cannot_turn_into_a_booking_by_id_alone() {
    let (origin, hub) = start_hub();
    let booking = "1767225600-00000000-0000-4000-8000-00000000a001";
    {
        let mut hub = hub.lock().unwrap();
        hub.books = true;
        hub.bookings.insert(
            booking.into(),
            Booking {
                lease: 60,
                max: 60,
                asked: json!({"match":{"platform":"android"}}),
                ..Booking::default()
            },
        );
    }
    let machine = Machine::new(&origin);
    let id = session('B');
    let rev = revision();
    let connect = |session: &str, revision: &str, install: bool, code| {
        let mut args = vec!["device", "connect", "given", "--booking", booking];
        args.extend(["--session", session, "--revision", revision]);
        if install {
            args.extend([
                "--allow-installs",
                "--install-url",
                "https://127.0.0.1:1/app.apk",
            ]);
        }
        machine.expect(&args, code)
    };
    for (session, revision) in [
        ("", "x".repeat(43).as_str()),
        (id.as_str(), ""),
        ("bad", &rev),
        (&id, &" ".repeat(43)),
    ] {
        for install in [false, true] {
            let said = connect(session, revision, install, 2);
            assert!(!said.contains("leave both out"), "{said}");
            assert!(
                said.contains("--session") && said.contains("--revision"),
                "{said}"
            );
        }
    }
    {
        let hub = hub.lock().unwrap();
        assert!(hub.proxied.is_empty());
        assert!(hub.tools.is_empty());
        assert_eq!((hub.attaches, hub.cancels), (0, 0));
    }
    connect(&id, &rev, false, 0);
    assert_eq!(machine.status("given")["sessionId"], id);
    machine.expect(&["device", "disconnect", "given"], 0);
}

#[test]
fn a_booking_is_attached_by_its_id_alone_and_a_lab_phone_is_booked_like_any_device() {
    let (origin, hub) = start_hub();
    let booking = "1767225600-00000000-0000-4000-8000-00000000a001";
    {
        let mut hub = hub.lock().unwrap();
        hub.books = true;
        hub.lab = true;
        hub.bookings.insert(
            booking.into(),
            Booking {
                lease: 60,
                max: 60,
                asked: json!({"match":{"platform":"android"}}),
                ..Booking::default()
            },
        );
    }
    let machine = Machine::new(&origin);
    let refused = machine.expect(
        &[
            "device",
            "connect",
            "given",
            "--booking",
            booking,
            "--session",
            &session('B'),
        ],
        2,
    );
    assert!(
        refused.contains("--session and --revision together"),
        "{refused}"
    );
    assert!(!refused.contains("leave both out"), "{refused}");
    assert!(hub.lock().unwrap().proxied.is_empty());
    machine.expect(&["device", "connect", "given", "--booking", booking], 0);
    let status = machine.status("given");
    assert_eq!(status["sessionId"], session('B'));
    assert_eq!(status["bookingId"], booking);
    // Whoever comes second does not get it, and does not end it for the first.
    let late = machine.expect(&["device", "connect", "late", "--booking", booking], 10);
    assert!(late.contains("already attached"), "{late}");
    assert_eq!(hub.lock().unwrap().cancels, 0);
    machine.expect(&["device", "elements", "--name", "given"], 0);
    machine.expect(&["device", "disconnect", "given"], 0);

    machine.expect(&["device", "connect", "lab", "--physical", "--keep"], 0);
    let status = machine.status("lab");
    assert_eq!(status["physical"], true, "{status}");
    assert_eq!(status["device"], "lab-phone-1");
    assert!(status["bookingId"].is_string(), "{status}");
    let hub = hub.lock().unwrap();
    assert_eq!(hub.creates.len(), 1);
    assert_eq!(hub.creates[0]["match"], json!({"kind":"device"}));
}

#[test]
fn a_hub_from_before_gets_no_request_it_would_misread() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    for option in [
        &["--label", "Checkout"][..],
        &["--service-tier", "lean"],
        &["--form", "tablet"],
        &["--session", &session('A'), "--label", "Checkout"],
    ] {
        let mut args = vec!["device", "connect", "phone"];
        args.extend_from_slice(option);
        let refused = machine.expect(&args, 10);
        assert!(refused.contains("Update the hub"), "{refused}");
    }
    // A conflict with an explicit selection must not suggest dropping it or contact the hub.
    let requests = hub.lock().unwrap().proxied.len();
    let id = session('A');
    let refused = machine.expect(
        &[
            "device",
            "connect",
            "phone",
            "--session",
            &id,
            "--form",
            "tablet",
        ],
        2,
    );
    assert!(
        refused.contains("--form cannot be combined with --session"),
        "{refused}"
    );
    assert!(!refused.contains("leave out --session"), "{refused}");
    let refused = machine.expect(
        &[
            "device",
            "connect",
            "phone",
            "--physical",
            "--device",
            "lab-phone-1",
            "--label",
            "Checkout",
        ],
        2,
    );
    assert!(
        refused.contains("--label with --physical requires a booking"),
        "{refused}"
    );
    assert!(refused.contains("named by --device"), "{refused}");
    assert!(!refused.contains("leave out --device"), "{refused}");
    let hub = hub.lock().unwrap();
    assert_eq!(hub.proxied.len(), requests);
    assert_eq!((hub.creates.len(), hub.attaches), (0, 0));
}

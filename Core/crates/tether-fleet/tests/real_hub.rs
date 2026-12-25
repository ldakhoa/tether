//! `tether-fleet device` against a real hub: the hub of this repository runs in this process with a
//! stand-in Mac connected through the real connector, and the commands are the built program.
//! Each way a hold can end that the hub decides (a takeover on the Mac, a revoked token, a hub
//! restart, the pool's hard limit) must end the session with the reason `device status` shows.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use rawzip::ZipArchiveWriter;
use serde_json::{Value, json};
use tether_hub::store::StateDir;
use tether_hub::{Hub, HubConfig};
use tether_hub_link::agent::{self, DeviceAgent, Reply, Request};
use tether_hub_link::{
    Connector, ConnectorConfig, DeviceSummary, HostActions, LinkStatus, MemberRef,
};
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

// MARK: The stand-in Mac

/// A Mac with one iOS simulator that answers the few tools the commands below use.
#[derive(Clone, Default)]
struct StandInMac {
    held: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
    /// The links opened and the apps restarted with a build, in order.
    acted: Arc<Mutex<Vec<String>>>,
    installs: Arc<AtomicUsize>,
    /// Links and restarts begin and never answer, as when the Mac's reply is lost.
    silent: Arc<AtomicBool>,
}

impl StandInMac {
    async fn act(&self, what: &str) -> Reply {
        self.acted.lock().unwrap().push(what.to_owned());
        if self.silent.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        Reply::Done {
            text: "Done.".into(),
        }
    }

    fn acted(&self) -> Vec<String> {
        self.acted.lock().unwrap().clone()
    }
}

#[async_trait]
impl HostActions for StandInMac {
    async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
        Err("Agent sessions never pair a browser.".into())
    }

    async fn devices(&self) -> Vec<DeviceSummary> {
        vec![DeviceSummary {
            id: "00000000-0000-0000-0000-00000000A001".into(),
            name: "Test iPhone".into(),
            kind: "simulator".into(),
            platform: "iOS".into(),
            os_version: Some("26.0".into()),
            worker_image: None,
            service_tier: None,
            capabilities: vec!["ui_tree".to_owned()].into(),
            state: "booted".into(),
            session: None,
            start: None,
            model: Some("Test iPhone".into()),
            unavailable_reason: None,
            lab: None,
            tags: Vec::new(),
            traits: Default::default(),
        }]
    }

    fn allows_agents(&self) -> bool {
        true
    }

    fn restarts_with_build(&self) -> bool {
        true
    }

    fn agent(
        &self,
        _device: String,
        _size: tether_hub_link::watch::FrameSize,
    ) -> Option<Arc<dyn DeviceAgent>> {
        Some(Arc::new(self.clone()))
    }
}

#[async_trait]
impl DeviceAgent for StandInMac {
    async fn claim(&self) -> Result<(), agent::ClaimError> {
        self.held.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// False once someone took the device over on the Mac.
    async fn renew(&self) -> bool {
        self.held.load(Ordering::SeqCst)
    }

    async fn frame(&self) -> Option<Vec<u8>> {
        None
    }

    async fn release(&self) {
        self.held.store(false, Ordering::SeqCst);
    }

    async fn call(&self, request: Request, _: CancellationToken) -> Reply {
        self.calls.fetch_add(1, Ordering::SeqCst);
        match request.tool.as_str() {
            "query_ui_tree" => Reply::Done {
                text: json!({"screen":{"width":390,"height":844},
                    "elements":[{"ref":"@e1","role":"button","label":"Sign In","enabled":true,"center":{"x":195,"y":722}}]})
                .to_string(),
            },
            "open_url" => self.act(request.arguments["url"].as_str().unwrap()).await,
            "screenshot" => Reply::Image {
                mime: "image/png".into(),
                data: PNG.into(),
            },
            _ => Reply::Done {
                text: "Done.".into(),
            },
        }
    }

    async fn install(&self, _: &agent::build::Staged, _: CancellationToken) -> Reply {
        self.installs.fetch_add(1, Ordering::SeqCst);
        Reply::Done {
            text: "Installed.".into(),
        }
    }

    async fn restart_with_build(
        &self,
        _: &agent::build::Staged,
        app: &str,
        _: &serde_json::Map<String, Value>,
        _: CancellationToken,
    ) -> agent::Rebuilt {
        agent::Rebuilt {
            reply: self.act(app).await,
            changed: true,
        }
    }
}

// MARK: The hub

struct Fleet {
    runtime: Runtime,
    state_dir: tempfile::TempDir,
    hub: Option<Hub>,
    address: SocketAddr,
    mac: Option<Connector>,
    stand_in: StandInMac,
    _page: std::net::TcpListener,
    cookie: String,
    host_token: String,
}

impl Fleet {
    /// A hub with an admin, a Mac token and nothing connected yet.
    fn start() -> Self {
        tether_hub::set_quiet(std::env::var_os("TETHER_HUB_TEST_LOG").is_none());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let state_dir = tempfile::tempdir().unwrap();
        StateDir::open(state_dir.path()).unwrap();
        let hub = runtime
            .block_on(Hub::start(config(
                "127.0.0.1:0".parse().unwrap(),
                state_dir.path().into(),
            )))
            .unwrap();
        let address = hub.local_addr();
        // The Mac's own page is never opened by agent sessions; the connector only needs a port.
        let page = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut fleet = Self {
            runtime,
            state_dir,
            hub: Some(hub),
            address,
            mac: None,
            stand_in: StandInMac::default(),
            _page: page,
            cookie: String::new(),
            host_token: String::new(),
        };
        let setup = fleet.http(
            "POST",
            "/api/account",
            &[],
            json!({"action":"setup","name":"Admin","email":"admin@example.com",
                "password":"correct horse passing"}),
        );
        assert_eq!(setup.0, 200, "{}", setup.2);
        fleet.cookie = setup
            .1
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(": ")?;
                name.eq_ignore_ascii_case("set-cookie").then_some(value)
            })
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        fleet.host_token = fleet.token("Worker", true);
        fleet
    }

    fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.address.port())
    }

    /// Issues a token through the hub's account API and returns its secret.
    fn token(&self, name: &str, host: bool) -> String {
        self.issue(json!({"name":name,"host":host,"devices":!host,"write":false}))
    }

    fn issue(&self, mut token: Value) -> String {
        token["action"] = json!("token");
        let issued = self.account(token);
        issued["token"].as_str().unwrap().to_owned()
    }

    fn token_id(&self, name: &str) -> Value {
        let (status, _, body) = self.http("GET", "/api/account", &[], Value::Null);
        assert_eq!(status, 200, "{body}");
        let settings: Value = serde_json::from_str(&body).unwrap();
        settings["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .find(|token| token["name"] == name)
            .unwrap()["id"]
            .clone()
    }

    fn account(&self, fields: Value) -> Value {
        let (status, _, body) = self.http("POST", "/api/account", &[], fields);
        assert_eq!(status, 200, "{body}");
        serde_json::from_str(&body).unwrap()
    }

    /// Connects the stand-in Mac and waits until the hub lists its device for agents.
    fn connect_mac(&mut self, device_token: &str) {
        let mut config = ConnectorConfig::new(
            self.origin(),
            &self.host_token,
            self._page.local_addr().unwrap(),
        );
        config.load_source = None;
        config.device_poll_interval = Some(Duration::from_millis(50));
        config.sessions = true;
        let actions: Arc<dyn HostActions> = Arc::new(self.stand_in.clone());
        let _guard = self.runtime.enter();
        let connector = Connector::start(config, actions).unwrap();
        wait_until(Duration::from_secs(20), "the Mac connected", || {
            matches!(connector.status(), LinkStatus::Connected { .. })
        });
        self.mac = Some(connector);
        self.wait_for_device(device_token);
    }

    fn wait_for_device(&self, device_token: &str) {
        let auth = format!("Bearer {device_token}");
        let start = Instant::now();
        loop {
            let (status, _, body) = self.http(
                "GET",
                "/api/v1/devices",
                &[("authorization", &auth)],
                Value::Null,
            );
            if status == 200
                && serde_json::from_str::<Value>(&body).unwrap()["items"][0]["sessionId"]
                    .is_string()
            {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "the device was not listed for agents: {status} {body}"
            );
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// Stops the hub and starts it again on the same address and state.
    fn restart(&mut self) {
        if let Some(hub) = self.hub.take() {
            self.runtime.block_on(hub.shutdown());
        }
        let config = config(self.address, self.state_dir.path().into());
        self.hub = Some(self.runtime.block_on(Hub::start(config)).unwrap());
    }

    /// One HTTP/1.1 request as the admin's browser; returns the status, the headers and the body.
    fn http(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Value,
    ) -> (u16, String, String) {
        let body = if body.is_null() {
            String::new()
        } else {
            body.to_string()
        };
        let mut request = format!(
            "{method} {path} HTTP/1.1\r\nhost: 127.0.0.1:{}\r\nconnection: close\r\n\
             content-type: application/json\r\ncontent-length: {}\r\n",
            self.address.port(),
            body.len()
        );
        // A bearer request is an agent's: the hub refuses one with a browser's origin or cookie.
        let bearer = headers.iter().any(|(name, _)| *name == "authorization");
        if !bearer {
            request.push_str(&format!("origin: {}\r\n", self.origin()));
            if !self.cookie.is_empty() {
                request.push_str(&format!("cookie: {}\r\n", self.cookie));
            }
        }
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str("\r\n");
        request.push_str(&body);
        let mut stream = TcpStream::connect(self.address).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).unwrap();
        let text = String::from_utf8_lossy(&response).into_owned();
        let (head, rest) = text.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        let body = if head
            .to_ascii_lowercase()
            .contains("transfer-encoding: chunked")
        {
            dechunk(rest)
        } else {
            rest.to_owned()
        };
        (status, head.to_owned(), body)
    }
}

impl Drop for Fleet {
    fn drop(&mut self) {
        drop(self.mac.take());
        if let Some(hub) = self.hub.take() {
            self.runtime.block_on(hub.shutdown());
        }
    }
}

fn config(listen: SocketAddr, state_dir: PathBuf) -> HubConfig {
    HubConfig {
        listen,
        state_dir,
        public_origin: None,
        trusted_proxies: Default::default(),
        web_root: None,
        session_grace: tether_hub_link::sessions::DEFAULT_GRACE,
        load_limit: None,
        agent_devices: None,
        upload_window: tether_hub::UPLOAD_RATE_WINDOW,
        settings: Default::default(),
        operations: Default::default(),
    }
}

/// A small synthetic simulator app: only its Info.plist and the header of its program are read.
fn simulator_app() -> Vec<u8> {
    let plist = br#"<?xml version="1.0"?><plist version="1.0"><dict>
      <key>CFBundleIdentifier</key><string>com.example.notes</string>
      <key>CFBundleExecutable</key><string>Notes</string></dict></plist>"#;
    // An arm64 Mach-O header with one load command, whose platform is the iOS simulator.
    let program: Vec<u8> = [
        0xfeedfacf,
        0x0100000c,
        0,
        2,
        1,
        24,
        0,
        0,
        0x32,
        24,
        7,
        16 << 16,
        0,
        0,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    let mut archive = ZipArchiveWriter::new(Vec::new());
    for (name, mode, bytes) in [
        ("Notes.app/Info.plist", 0o644, plist.as_slice()),
        ("Notes.app/Notes", 0o755, program.as_slice()),
    ] {
        let (mut entry, config) = archive
            .new_file(name)
            .unix_permissions(mode)
            .start()
            .unwrap();
        let mut writer = config.wrap(&mut entry);
        writer.write_all(bytes).unwrap();
        let (_, description) = writer.finish().unwrap();
        entry.finish(description).unwrap();
    }
    archive.finish().unwrap()
}

fn dechunk(mut rest: &str) -> String {
    let mut body = String::new();
    while let Some((size, after)) = rest.split_once("\r\n") {
        let size = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
        if size == 0 {
            break;
        }
        body.push_str(&after[..size]);
        rest = &after[size + 2..];
    }
    body
}

// MARK: This machine

struct Machine {
    root: tempfile::TempDir,
    origin: String,
    token: String,
}

impl Machine {
    fn new(fleet: &Fleet, token: &str) -> Self {
        // A short folder keeps socket paths well under the platform limit.
        let root = tempfile::Builder::new()
            .prefix("tr")
            .tempdir_in("/tmp")
            .unwrap();
        Self {
            root,
            origin: fleet.origin(),
            token: token.into(),
        }
    }

    fn fleet(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tether-fleet"));
        command
            .env_clear()
            .current_dir(self.root.path())
            .env("HOME", self.root.path())
            .env("XDG_STATE_HOME", self.root.path())
            .env("TETHER_HUB_URL", &self.origin)
            .env("TETHER_HUB_API_TOKEN", &self.token)
            .args(args);
        command
    }

    fn expect(&self, args: &[&str], code: i32) -> String {
        let (actual, text) = self.output(self.fleet(args).output().unwrap());
        assert_eq!(actual, code, "{args:?}\n{text}");
        println!("$ tether-fleet {}\n{text}(exit {actual})", args.join(" "));
        text
    }

    fn output(&self, output: Output) -> (i32, String) {
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!text.contains(&self.token), "a token was printed");
        (output.status.code().unwrap_or(-1), text)
    }

    fn status(&self, name: &str) -> Value {
        let (code, text) = self.output(
            self.fleet(&["device", "status", name, "--json"])
                .output()
                .unwrap(),
        );
        assert_eq!(code, 0, "{text}");
        serde_json::from_str(&text).unwrap()
    }

    /// Waits until the session has ended and returns the reason status shows.
    fn ended(&self, name: &str) -> String {
        let start = Instant::now();
        loop {
            let status = self.status(name);
            if status["state"] == "ended" {
                let reason = status["reason"].as_str().unwrap_or_default().to_owned();
                println!("{name} ended: {reason}");
                return reason;
            }
            assert!(
                start.elapsed() < Duration::from_secs(45),
                "{name} did not end: {status}"
            );
            thread::sleep(Duration::from_millis(200));
        }
    }

    fn connect(&self, name: &str, extra: &[&str]) {
        let mut args = vec!["device", "connect", name, "--platform", "ios"];
        args.extend_from_slice(extra);
        let held = self.expect(&args, 0);
        assert!(held.contains("Holding Test iPhone"), "{held}");
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = self.fleet(&["device", "disconnect", "--all"]).output();
    }
}

fn wait_until(within: Duration, what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < within, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(50));
    }
}

/// Runs `Fleet/Client/device.ts` with `node`: one worker reads the screen, taps and takes a
/// screenshot, and the run is closed.
fn node_client(fleet: &Fleet, machine: &Machine, node: &std::ffi::OsStr, token: &str) {
    let client = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../Fleet/Client/device.ts")
        .canonicalize()
        .unwrap();
    let script = machine.root.path().join("worker.mjs");
    std::fs::write(
        &script,
        format!(
            "import {{ withWorkerDevices }} from {client:?};\n\
             const results = await withWorkerDevices(process.env.ORIGIN, process.env.TOKEN,\n\
               {{ workers: 1, leaseSeconds: 60, platform: 'ios' }}, async (device) => {{\n\
                 const tree = await device.call('query_ui_tree');\n\
                 const tap = await device.call('tap', {{ x: 40, y: 720 }});\n\
                 const shot = await device.call('screenshot', {{ format: 'png' }});\n\
                 return [tree.status, tap.status, shot.status];\n\
               }});\n\
             console.log(JSON.stringify(results.map((r) => ({{ status: r.status,\n\
               value: r.value, error: r.error ? String(r.error) : null }}))));\n",
            client = client.to_str().unwrap(),
        ),
    )
    .unwrap();
    let output = Command::new(node)
        .arg(&script)
        .env_clear()
        .env("ORIGIN", fleet.origin())
        .env("TOKEN", token)
        .output()
        .unwrap();
    let (code, text) = machine.output(output);
    println!("$ node worker.mjs\n{text}(exit {code})");
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains(r#""value":["done","done","image"],"error":null}]"#),
        "{text}"
    );
}

// MARK: The journeys

#[test]
fn a_held_device_runs_commands_through_a_real_hub_and_every_end_is_explained() {
    let mut fleet = Fleet::start();
    let device_token = fleet.token("Device", false);
    fleet.connect_mac(&device_token);
    let machine = Machine::new(&fleet, &device_token);

    // Connect, read the screen, tap, take a screenshot, disconnect.
    // This hub has no default length, so the program asks for ten minutes.
    machine.connect("phone", &["--allow-screenshots"]);
    let left = machine.status("phone")["timeLeftSeconds"].as_i64().unwrap();
    assert!((500..=600).contains(&left), "{left}");
    let elements = machine.expect(&["device", "elements"], 0);
    assert!(elements.contains("Sign In"), "{elements}");
    machine.expect(&["device", "tap", "--x", "40", "--y", "720"], 0);
    machine.expect(&["device", "tap", "Sign In"], 0);
    let shot = machine.root.path().join("screen.png");
    machine.expect(&["device", "screenshot", shot.to_str().unwrap()], 0);
    assert!(std::fs::read(&shot).unwrap().starts_with(b"\x89PNG"));
    machine.expect(&["device", "disconnect", "phone"], 0);
    assert_eq!(machine.status("phone")["state"], "ended");
    let after = machine.expect(&["device", "elements", "--name", "phone"], 8);
    assert!(after.contains("Disconnected"), "{after}");
    wait_until(Duration::from_secs(20), "the Mac released", || {
        !fleet.stand_in.held.load(Ordering::SeqCst)
    });

    // The Node client books, attaches and releases the same device through the same hub.
    if let Some(node) = std::env::var_os("TETHER_TEST_NODE") {
        fleet.wait_for_device(&device_token);
        node_client(&fleet, &machine, &node, &device_token);
        wait_until(Duration::from_secs(20), "the Mac released", || {
            !fleet.stand_in.held.load(Ordering::SeqCst)
        });
    } else {
        println!("TETHER_TEST_NODE is not set: the Node client was not run");
    }

    // Someone takes the device over on the Mac.
    fleet.wait_for_device(&device_token);
    machine.connect("takeover", &["--lease-seconds", "60"]);
    fleet.stand_in.held.store(false, Ordering::SeqCst);
    let reason = machine.ended("takeover");
    assert!(
        reason.contains("takeover") || reason.contains("unavailable"),
        "{reason}"
    );
    machine.expect(&["device", "elements", "--name", "takeover"], 8);

    // The hub restarts while a device is held.
    fleet.wait_for_device(&device_token);
    machine.connect("restart", &["--lease-seconds", "60"]);
    let calls = fleet.stand_in.calls.load(Ordering::SeqCst);
    fleet.restart();
    let reason = machine.ended("restart");
    assert!(
        ["restart", "interrupted", "lost", "ended the connection"]
            .iter()
            .any(|word| reason.contains(word)),
        "{reason}"
    );
    let next = machine.expect(
        &["device", "tap", "--x", "1", "--y", "1", "--name", "restart"],
        8,
    );
    assert!(next.contains(&reason), "{next}");
    // Nothing reached the device after the restart: the ended session never retries.
    assert_eq!(fleet.stand_in.calls.load(Ordering::SeqCst), calls);

    // The admin revokes the token while a device is held.
    drop(fleet.mac.take());
    fleet.stand_in.held.store(false, Ordering::SeqCst);
    fleet.connect_mac(&device_token);
    machine.connect("revoked", &["--lease-seconds", "60"]);
    let id = fleet.token_id("Device");
    fleet.account(json!({"action":"revoke","id":id}));
    let reason = machine.ended("revoked");
    assert!(reason.contains("revoked"), "{reason}");
    let (code, refused) = machine.output(
        machine
            .fleet(&["device", "connect", "again", "--platform", "ios"])
            .output()
            .unwrap(),
    );
    println!("connect with the revoked token: {refused}(exit {code})");
    assert_ne!(code, 0);
}

#[test]
fn the_pools_hard_limit_ends_the_hold_and_says_so() {
    let mut fleet = Fleet::start();
    let device_token = fleet.token("Device", false);
    let policy = json!([{"mac":fleet.token_id("Worker"),"mode":"shared",
        "tokens":[fleet.token_id("Device")],"max_lease_seconds":3}]);
    std::fs::write(
        fleet.state_dir.path().join("device-pools.json"),
        policy.to_string(),
    )
    .unwrap();
    fleet.restart();
    fleet.connect_mac(&device_token);
    let machine = Machine::new(&fleet, &device_token);

    // Asking for ten minutes and to keep renewing gets the pool's three seconds.
    machine.connect("limited", &["--lease-seconds", "600", "--keep"]);
    let status = machine.status("limited");
    assert!(status["timeLeftSeconds"].as_i64().unwrap() <= 3, "{status}");
    let reason = machine.ended("limited");
    assert!(
        reason.contains("time limit") || reason.contains("expired"),
        "{reason}"
    );
    machine.expect(&["device", "elements", "--name", "limited"], 8);
}

/// Starts `args` while the Mac stays silent, cuts the Mac's link once the action began there, and
/// expects an unknown outcome that nothing repeats, also after the Mac is back.
fn lose_the_reply(fleet: &mut Fleet, machine: &Machine, token: &str, name: &str, args: &[&str]) {
    let before = fleet.stand_in.acted().len();
    fleet.stand_in.silent.store(true, Ordering::SeqCst);
    let command = machine
        .fleet(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_until(Duration::from_secs(20), "the action began", || {
        fleet.stand_in.acted().len() > before
    });
    drop(fleet.mac.take());
    let (code, text) = machine.output(command.wait_with_output().unwrap());
    assert_eq!(code, 8, "{text}");
    assert!(text.contains("outcome is unknown"), "{text}");

    fleet.stand_in.silent.store(false, Ordering::SeqCst);
    fleet.stand_in.held.store(false, Ordering::SeqCst);
    fleet.connect_mac(token);
    let reason = machine.ended(name);
    assert!(reason.contains("outcome is unknown"), "{reason}");
    machine.expect(args, 8);
    assert_eq!(fleet.stand_in.acted().len(), before + 1);
}

#[test]
fn a_link_is_opened_once_and_a_lost_answer_is_never_repeated() {
    let mut fleet = Fleet::start();
    let token = fleet.token("Device", false);
    fleet.connect_mac(&token);
    let machine = Machine::new(&fleet, &token);
    machine.connect("links", &["--lease-seconds", "120"]);
    let open = |url| ["device", "open", url, "--name", "links"];
    machine.expect(&open("lakeside://cabins/7"), 0);
    machine.expect(&open("file:///etc/hosts"), 2);
    assert_eq!(fleet.stand_in.acted(), ["lakeside://cabins/7"]);
    lose_the_reply(
        &mut fleet,
        &machine,
        &token,
        "links",
        &open("https://example.com/cabins"),
    );
}

#[test]
fn a_restart_with_a_build_needs_its_install_and_a_lost_answer_is_never_repeated() {
    let mut fleet = Fleet::start();
    let token = fleet.token("Device", false);
    let writer = fleet.issue(json!({"name":"CI","host":false,"devices":false,"write":true}));
    fleet.connect_mac(&token);
    let ci = Machine::new(&fleet, &writer);
    let app = ci.root.path().join("Notes.app.zip");
    std::fs::write(&app, simulator_app()).unwrap();
    ci.expect(&["builds", "upload", app.to_str().unwrap()], 0);

    let machine = Machine::new(&fleet, &token);
    machine.connect(
        "builds",
        &[
            "--lease-seconds",
            "120",
            "--allow-installs",
            "--allow-clear-state",
        ],
    );
    let restart = ["device", "restart", "1", "--name", "builds"];
    // This hold has not installed the build, so the Mac refuses and nothing restarts.
    machine.expect(&restart, 1);
    assert!(fleet.stand_in.acted().is_empty());
    machine.expect(&["device", "install", "1", "--name", "builds"], 0);
    machine.expect(&restart, 0);
    // The hub named the build's app; the command gave only its number.
    assert_eq!(fleet.stand_in.acted(), ["com.example.notes"]);
    lose_the_reply(&mut fleet, &machine, &token, "builds", &restart);
    assert_eq!(fleet.stand_in.installs.load(Ordering::SeqCst), 1);
}

#[test]
fn a_bookings_own_pairs_reach_its_owner_and_the_administrator_and_nobody_it_is_handed_to() {
    let mut fleet = Fleet::start();
    let token = fleet.token("Device", false);
    fleet.connect_mac(&token);
    let machine = Machine::new(&fleet, &token);
    let answer = |mut command: Command| -> Value {
        let output = command.output().unwrap();
        let (code, text) = machine.output(output.clone());
        assert_eq!(code, 0, "{text}");
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let request = machine.expect(&["bookings", "new-id"], 0).trim().to_owned();
    let pairs = json!({"ticket": "QA-1", "shard": "2 of 3"});
    let created = answer(machine.fleet(&[
        "bookings",
        "create",
        &request,
        "--platform",
        "ios",
        "--lease-seconds",
        "60",
        "--booking-meta",
        "ticket=QA-1",
        "--booking-meta",
        "shard=2 of 3",
        "--agent-label",
        "review-agent",
    ]));
    assert_eq!(created["meta"], pairs, "{created}");
    assert_eq!(created["agentLabel"], "review-agent", "{created}");
    let listed = answer(machine.fleet(&["bookings", "list"]));
    assert_eq!(listed["items"][0]["meta"], pairs, "{listed}");
    let (code, _, body) = fleet.http("GET", "/api/operations/bookings", &[], Value::Null);
    assert_eq!(code, 200, "{body}");
    let overview: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(overview["held"]["items"][0]["meta"], pairs, "{body}");

    let handed = answer(machine.fleet(&["bookings", "handover", &request]));
    let mut guest = machine.fleet(&["bookings", "status", &request]);
    guest.env("TETHER_HUB_API_TOKEN", handed["secret"].as_str().unwrap());
    let seen = answer(guest);
    assert_eq!(seen["kind"], "booking", "{seen}");
    assert!(seen.get("meta").is_none(), "{seen}");
    assert!(seen.get("agentLabel").is_none(), "{seen}");

    // Nine pairs are refused before the hub is asked.
    let other = machine.expect(&["bookings", "new-id"], 0).trim().to_owned();
    let many = (0..9).map(|n| format!("k{n}=v")).collect::<Vec<_>>();
    let mut args = vec!["bookings", "create", &other, "--platform", "ios"];
    for pair in &many {
        args.extend(["--booking-meta", pair]);
    }
    let refused = machine.expect(&args, 2);
    assert!(refused.contains("at most 8 pairs"), "{refused}");
    machine.expect(&["bookings", "cancel", &request], 0);
}

#[test]
fn a_ci_jobs_bookings_make_one_run_that_close_run_ends_and_two_agents_read_apart() {
    let mut fleet = Fleet::start();
    let token = fleet.token("Device", false);
    fleet.connect_mac(&token);
    let machine = Machine::new(&fleet, &token);
    // What one job of GitHub Actions sets; no command below is told a run ID.
    let job = |args: &[&str], code: i32| {
        let mut command = machine.fleet(args);
        command.envs([
            ("GITHUB_ACTIONS", "true"),
            ("GITHUB_REPOSITORY", "example/notes"),
            ("GITHUB_RUN_ID", "1001"),
            ("GITHUB_RUN_ATTEMPT", "1"),
            ("TETHER_FLEET_AGENT", "build-agent"),
        ]);
        let (actual, text) = machine.output(command.output().unwrap());
        assert_eq!(actual, code, "{args:?}\n{text}");
        text
    };
    let run = job(&["bookings", "new-id", "--from-ci"], 0)
        .trim()
        .to_owned();
    assert!(run.starts_with("0000000000-"), "{run}");

    let held = job(&["device", "connect", "phone", "--platform", "ios"], 0);
    assert!(
        held.contains(&format!("Run {run} from the IDs of GitHub Actions.")),
        "{held}"
    );
    let status = machine.status("phone");
    assert_eq!(status["runId"], run.as_str(), "{status}");
    assert_eq!(status["agentLabel"], "build-agent", "{status}");

    // A second agent of the same job queues for the busy device under its own label.
    let request = job(&["bookings", "new-id"], 0).trim().to_owned();
    let create = [
        "bookings",
        "create",
        &request,
        "--platform",
        "ios",
        "--lease-seconds",
        "60",
        "--wait-seconds",
        "60",
        "--agent-label",
        "review-agent",
    ];
    let queued = job(&create, 0);
    assert!(queued.contains("review-agent"), "{queued}");
    let listed = job(&["bookings", "list"], 0);
    assert!(
        listed.contains("build-agent") && listed.contains("review-agent"),
        "{listed}"
    );
    let (code, _, body) = fleet.http("GET", "/api/operations/bookings", &[], Value::Null);
    assert_eq!(code, 200, "{body}");
    let overview: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        overview["held"]["items"][0]["agentLabel"], "build-agent",
        "{body}"
    );
    assert_eq!(
        overview["waiting"]["items"][0]["agentLabel"], "review-agent",
        "{body}"
    );

    // The job's last step closes the run by the ID it asks for again.
    let closed = job(&["bookings", "close-run", &run], 0);
    let closed: Value = serde_json::from_str(&closed).unwrap();
    assert_eq!(closed, json!({"runId":run,"status":"closed","matched":2}));
    machine.ended("phone");
    wait_until(Duration::from_secs(20), "the Mac released", || {
        !fleet.stand_in.held.load(Ordering::SeqCst)
    });
    let late = job(&["bookings", "new-id"], 0).trim().to_owned();
    let asks = [
        "bookings",
        "create",
        &late,
        "--platform",
        "ios",
        "--lease-seconds",
        "60",
    ];
    let (code, refused) = machine.output(
        machine
            .fleet(&asks)
            .env("TETHER_FLEET_RUN", &run)
            .output()
            .unwrap(),
    );
    assert_ne!(code, 0);
    assert!(refused.contains("Run closed"), "{refused}");
    // Without a run the same machine still books.
    let free = job(
        &[
            "bookings",
            "create",
            &late,
            "--platform",
            "ios",
            "--lease-seconds",
            "60",
            "--no-run",
        ],
        0,
    );
    assert!(!free.contains(&run), "{free}");
    job(&["bookings", "cancel", &late], 0);
}

//! Files that belong to one hold, through the hub's lease channel.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use http::StatusCode;
use serde_json::{Value, json};
use tether_hub_link::agent::{self, DeviceAgent, MAX_REPLY, MAX_REQUEST, Reply, Request};
use tether_hub_link::dial::Dialer;
use tether_hub_link::lease::adb::AdbDevice;
use tether_hub_link::lease::commands::{Command, CommandDevice, Frame, Output};
use tether_hub_link::lease::data::{self, DataWriter};
use tether_hub_link::lease::ports::{Arrivals, PortDevice};
use tether_hub_link::lease::scope::{Io, LeaseConfig};
use tether_hub_link::lease::screen::ScreenDevice;
use tether_hub_link::lease::server::{LeaseDevice, Outcome};
use tether_hub_link::lease::{
    self, AdbAbout, Answer, Code, DeviceOperation, EntryKind, Feature, Grant, Head, mux,
};
use tether_hub_link::{DeviceSummary, HostActions, HubAddress, MemberRef, WsByteStream};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use super::support::{Fleet, PageServer, StandIn, eventually};
use super::{admin, ok, send};

#[path = "lease/screen.rs"]
mod screen;

/// A Mac with one device whose row claims every lease feature, whatever it offers.
#[derive(Clone)]
struct LeaseMac {
    files: Option<PathBuf>,
    features: Vec<Feature>,
    /// Its device is an Android emulator, and else a simulator.
    android: bool,
    /// It serves agents only, as a Linux worker does.
    agents_only: bool,
    /// Its device goes away with its one hold.
    single_use: bool,
    held: Arc<AtomicBool>,
    /// The screen of its device.
    glass: Arc<screen::Glass>,
    /// What its device's row says beside that.
    words: &'static [&'static str],
}

impl LeaseMac {
    fn new(files: Option<PathBuf>) -> Arc<Self> {
        Self::offering(files, vec![Feature::Files])
    }

    fn offering(files: Option<PathBuf>, features: Vec<Feature>) -> Arc<Self> {
        Arc::new(Self {
            files,
            features,
            android: false,
            agents_only: false,
            single_use: false,
            held: Arc::default(),
            glass: Arc::default(),
            words: &[],
        })
    }

    /// `agents_only` and `single_use` are both on for a disposable worker.
    fn with_an_emulator(
        files: PathBuf,
        features: Vec<Feature>,
        agents_only: bool,
        single_use: bool,
    ) -> Arc<Self> {
        Arc::new(Self {
            files: Some(files),
            features,
            android: true,
            agents_only,
            single_use,
            held: Arc::default(),
            glass: Arc::default(),
            words: &[],
        })
    }

    fn linux_worker(
        files: PathBuf,
        features: Vec<Feature>,
        words: &'static [&'static str],
    ) -> Arc<Self> {
        Arc::new(Self {
            files: Some(files),
            features,
            android: true,
            agents_only: true,
            single_use: false,
            held: Arc::default(),
            glass: Arc::default(),
            words,
        })
    }
}

#[async_trait]
impl HostActions for LeaseMac {
    async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
        Err("Agents never pair a browser.".into())
    }

    async fn devices(&self) -> Vec<DeviceSummary> {
        let mut devices = StandIn::new("Lease").devices.clone();
        // A Mac's row cannot grant what the hub and the pool decide.
        let mut words = vec!["files", "ports", "adb", "commands", "screen", "egress"];
        words.extend(self.words);
        devices[0].capabilities = words.into_iter().map(Into::into).collect::<Vec<_>>().into();
        if self.android {
            devices[0].platform = "android".into();
            devices[0].kind = "emulator".into();
        }
        devices
    }

    fn allows_agents(&self) -> bool {
        true
    }

    fn agents_only(&self) -> bool {
        self.agents_only
    }

    fn single_use(&self) -> bool {
        self.single_use
    }

    fn lease(&self) -> Option<LeaseConfig> {
        Some(LeaseConfig {
            folder: self.files.clone()?,
            features: self.features.clone(),
            ports: None,
            keep_free: tether_hub_link::lease::MIN_FREE_BYTES,
        })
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
impl DeviceAgent for LeaseMac {
    async fn claim(&self) -> Result<(), agent::ClaimError> {
        self.held.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn renew(&self) -> bool {
        self.held.load(Ordering::SeqCst)
    }

    async fn frame(&self) -> Option<Vec<u8>> {
        None
    }

    async fn call(&self, request: Request, _: CancellationToken) -> Reply {
        let typed = ["type_text", "press_key", "press_button", "scroll", "rotate"];
        if typed.contains(&request.tool.as_str()) {
            let arguments = json!(request.arguments);
            self.glass.write(format!("{} {arguments}", request.tool));
        }
        Reply::Done {
            text: format!("{} done.", request.tool),
        }
    }

    async fn install(&self, _: &agent::build::Staged, _: CancellationToken) -> Reply {
        Reply::Done {
            text: "Installed.".into(),
        }
    }

    async fn release(&self) {
        self.held.store(false, Ordering::SeqCst);
    }

    fn lease_device(&self) -> Option<Arc<dyn LeaseDevice>> {
        Some(Arc::new(Held(self.glass.clone())))
    }
}

/// What a hold reaches of the device beside its tools.
struct Held(Arc<screen::Glass>);

/// A device whose every port and adb service sends back what it hears.
struct Echo;

#[async_trait]
impl LeaseDevice for Held {
    async fn run(&self, _: DeviceOperation, _: CancellationToken) -> Outcome {
        Code::Unsupported.into()
    }

    fn ports(&self) -> Option<Arc<dyn PortDevice>> {
        Some(Arc::new(Echo))
    }

    fn adb(&self) -> Option<Arc<dyn AdbDevice>> {
        Some(Arc::new(Echo))
    }

    fn commands(&self) -> Option<Arc<dyn CommandDevice>> {
        Some(Arc::new(Echo))
    }

    fn screen(&self) -> Option<Arc<dyn ScreenDevice>> {
        Some(Arc::new(screen::Shown(self.0.clone())))
    }
}

#[async_trait]
impl AdbDevice for Echo {
    async fn about(&self) -> Result<AdbAbout, Code> {
        Ok(AdbAbout::default())
    }

    async fn open(&self, _: &str) -> Result<Box<dyn Io>, Code> {
        Ok(echo())
    }

    async fn close(&self) {}
}

/// A connection that sends back what it hears.
fn echo() -> Box<dyn Io> {
    let (ours, server) = tokio::io::duplex(1024);
    tokio::spawn(async move {
        let (mut read, mut write) = tokio::io::split(server);
        let _ = tokio::io::copy(&mut read, &mut write).await;
    });
    Box::new(ours)
}

/// Its shell prints the words of a command and what it reads.
#[async_trait]
impl CommandDevice for Echo {
    async fn run(
        &self,
        command: Command,
        output: tokio::sync::mpsc::Sender<Output>,
        _: CancellationToken,
    ) -> Result<u8, Code> {
        let _ = output.send(Output::Started).await;
        let words = command.words.join(" ").into_bytes();
        let _ = output.send(Output::Stdout(words)).await;
        let _ = output.send(Output::Stderr(command.input)).await;
        Ok(7)
    }
}

#[async_trait]
impl PortDevice for Echo {
    async fn reverse(&self, _: u16, _: Arrivals) -> Result<(), Code> {
        Err(Code::Unsupported)
    }

    async fn end_reverse(&self, _: u16) -> Result<(), Code> {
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

struct Hub {
    fleet: Fleet,
    cookie: String,
    page: PageServer,
}

impl Hub {
    async fn start(name: &str) -> Self {
        let fleet = Fleet::start(name).await;
        let cookie = admin(&fleet).await;
        let page = PageServer::start("mac").await;
        Self {
            fleet,
            cookie,
            page,
        }
    }

    async fn token(&self, name: &str, host: bool) -> (String, String) {
        self.token_of(&self.cookie, name, host).await
    }

    /// A token of the member whose session is `cookie`, and its id.
    async fn token_of(&self, cookie: &str, name: &str, host: bool) -> (String, String) {
        let issued = ok(send(
            &self.fleet,
            cookie,
            "POST",
            "/api/account",
            json!({"action":"token","name":name,"host":host,"devices":!host,"write":false}),
        )
        .await);
        let settings = ok(self.fleet.get("/api/account", cookie).await);
        let id = settings["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .find(|token| token["name"] == name)
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        (issued["token"].as_str().unwrap().to_owned(), id)
    }

    async fn connect_linux(
        &self,
        token: &str,
        worker: Arc<LeaseMac>,
    ) -> tether_hub_link::Connector {
        (self.fleet)
            .connect_configured(token, &self.page, worker, |config| {
                config.sessions = true;
                config.system = tether_hub_link::system::HostSystem::LinuxX86;
            })
            .await
    }

    async fn revoke(&self, id: &str) {
        ok(send(
            &self.fleet,
            &self.cookie,
            "POST",
            "/api/account",
            json!({"action":"revoke","id":id}),
        )
        .await);
    }

    fn dialer(&self) -> Dialer {
        Dialer::new(HubAddress::parse(&self.fleet.origin()).unwrap()).unwrap()
    }

    async fn devices(&self, token: &str) -> Vec<Value> {
        let auth = format!("Bearer {token}");
        let listed = ok(self
            .fleet
            .send("GET", "/api/v1/devices", &[("authorization", &auth)], "")
            .await);
        listed["items"].as_array().cloned().unwrap_or_default()
    }

    /// Hold the Mac's device and wait for the Mac's go-ahead.
    async fn hold(&self, token: &str) -> WsByteStream<tether_hub_link::dial::HubStream> {
        let mut items = Vec::new();
        eventually("the device is listed", async || {
            items = self.devices(token).await;
            !items.is_empty()
        })
        .await;
        let route = format!(
            "/api/v1/devices/{}",
            items[0]["sessionId"].as_str().unwrap()
        );
        self.attach(&route, token).await
    }

    /// Open a connection that holds a device, and wait for the Mac's go-ahead.
    async fn attach(
        &self,
        route: &str,
        token: &str,
    ) -> WsByteStream<tether_hub_link::dial::HubStream> {
        let mut stream = WsByteStream::new(self.dialer().open(route, token).await.unwrap());
        assert!(matches!(
            agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
            Reply::Ready
        ));
        stream
    }

    /// Book the Mac's simulator and wait until it is reserved. Returns the path of the booking and
    /// the route that attaches it.
    async fn book(&self, token: &str) -> (String, String) {
        self.book_match(token, json!({"platform": "ios"})).await
    }

    async fn book_match(&self, token: &str, wanted: Value) -> (String, String) {
        let auth = format!("Bearer {token}");
        let headers = [("authorization", auth.as_str())];
        let id = format!(
            "{}-{}",
            chrono::Utc::now().timestamp(),
            uuid::Uuid::new_v4()
        );
        let path = format!("/api/v1/bookings/{id}");
        let body = json!({"match": wanted, "leaseSeconds": 60, "waitSeconds": 60});
        eventually("the simulator is listed", async || {
            let answer = (self.fleet)
                .send("POST", &path, &headers, body.to_string())
                .await;
            answer.status == StatusCode::OK
        })
        .await;
        let mut receipt = Value::Null;
        eventually("the booking has it", async || {
            receipt = ok(self.fleet.send("GET", &path, &headers, "").await);
            receipt["status"] == "reserved"
        })
        .await;
        let attach = format!(
            "{path}/attach?sessionId={}&revision={}",
            receipt["sessionId"].as_str().unwrap(),
            receipt["revision"].as_str().unwrap()
        );
        (path, attach)
    }
}

pub(super) async fn ask_for_channel(
    stream: &mut WsByteStream<tether_hub_link::dial::HubStream>,
) -> Result<Grant, String> {
    let request = Request {
        tool: lease::TOOL.into(),
        arguments: Default::default(),
    };
    agent::send(stream, &request, MAX_REQUEST).await.unwrap();
    match agent::receive(stream, MAX_REPLY).await.unwrap() {
        Reply::Done { text } => Ok(serde_json::from_str(&text).unwrap()),
        Reply::Failed { message } => Err(message),
        _ => panic!("unexpected reply"),
    }
}

pub(super) struct Channel {
    opener: mux::Opener,
    drive: tokio::task::JoinHandle<()>,
}

async fn open_channel(hub: &Hub, token: &str, key: &str) -> Result<Channel, String> {
    dial_channel(&hub.dialer(), token, key).await
}

pub(super) async fn dial_channel(
    dialer: &Dialer,
    token: &str,
    key: &str,
) -> Result<Channel, String> {
    let socket = dialer
        .open_lease_channel(token, key)
        .await
        .map_err(|error| error.to_string())?;
    let (opener, drive) = mux::client_over(WsByteStream::new(socket));
    Ok(Channel {
        opener,
        drive: tokio::spawn(drive),
    })
}

pub(super) async fn ask(channel: &Channel, head: Head) -> Result<(mux::Stream, Answer), String> {
    let mut stream = channel.opener.open().await.map_err(|e| e.to_string())?;
    data::send_head(&mut stream, &head)
        .await
        .map_err(|e| e.to_string())?;
    let answer = data::receive_head(&mut stream, Duration::from_secs(5))
        .await
        .map_err(|e| e.to_string())?;
    Ok((stream, answer))
}

pub(super) async fn put(channel: &Channel, name: &str, bytes: &[u8]) -> Code {
    let head = Head::Put {
        name: name.into(),
        kind: EntryKind::File,
        size: bytes.len() as u64,
        replace: false,
    };
    let (mut stream, answer) = ask(channel, head).await.unwrap();
    if answer.code != Code::Ready {
        return answer.code;
    }
    let mut writer = DataWriter::new(&mut stream);
    writer.write(bytes).await.unwrap();
    writer.finish().await.unwrap();
    data::receive_head::<Answer>(&mut stream, Duration::from_secs(5))
        .await
        .unwrap()
        .code
}

async fn names(channel: &Channel) -> Option<Vec<String>> {
    let (_, answer) = ask(channel, Head::List {}).await.ok()?;
    Some(
        answer
            .entries?
            .into_iter()
            .map(|entry| entry.name)
            .collect(),
    )
}

/// The lease folders the Mac keeps now, below its session folders.
fn lease_folders(root: &std::path::Path) -> usize {
    std::fs::read_dir(root)
        .unwrap()
        .flatten()
        .filter(|session| session.path().is_dir())
        .flat_map(|session| std::fs::read_dir(session.path()).unwrap().flatten())
        .filter(|entry| entry.path().is_dir())
        .count()
}

#[tokio::test]
async fn a_hold_keeps_its_files_behind_a_key_only_its_token_can_use() {
    let hub = Hub::start("lease-files").await;
    let (mac_token, _) = hub.token("Worker", true).await;
    let (token, _) = hub.token("Agent", false).await;
    let (other, _) = hub.token("Other", false).await;
    let folder = tempfile::tempdir().unwrap();
    let files = folder.path().join("Lease Files");
    let _mac = hub
        .fleet
        .connect_actions(
            &mac_token,
            &hub.page,
            LeaseMac::new(Some(files.clone())),
            true,
        )
        .await;
    eventually("the simulator offers files", async || {
        hub.devices(&token).await.first().is_some_and(|device| {
            let capabilities = device["capabilities"].as_array().unwrap();
            capabilities.contains(&json!("files")) && !capabilities.contains(&json!("ports"))
        })
    })
    .await;
    let mut held = hub.hold(&token).await;
    let grant = ask_for_channel(&mut held).await.unwrap();
    assert_eq!(grant.allow, vec![Feature::Files]);
    // Another token cannot use the key, and costs the owner nothing.
    assert!(open_channel(&hub, &other, &grant.key).await.is_err());
    let channel = open_channel(&hub, &token, &grant.key).await.unwrap();
    assert_eq!(put(&channel, "a.txt", b"hello").await, Code::Ok);
    assert_eq!(names(&channel).await.unwrap(), vec!["a.txt"]);
    // A key is used once, and a hold has one channel at a time.
    assert!(open_channel(&hub, &token, &grant.key).await.is_err());
    assert!(
        ask_for_channel(&mut held)
            .await
            .unwrap_err()
            .contains("channel open")
    );
    // A lost channel is replaced once it ended, and the files are still there.
    channel.drive.abort();
    drop(channel);
    let mut replaced = None;
    eventually("a new channel once the old one ended", async || {
        let Ok(grant) = ask_for_channel(&mut held).await else {
            return false;
        };
        replaced = open_channel(&hub, &token, &grant.key).await.ok();
        replaced.is_some()
    })
    .await;
    let channel = replaced.unwrap();
    let mut listed = None;
    eventually("the files of the hold", async || {
        listed = names(&channel).await;
        listed.is_some()
    })
    .await;
    assert_eq!(listed.unwrap(), vec!["a.txt"]);
    assert_eq!(lease_folders(&files), 1);
    // The hold ends: the channel closes and the files are gone before the device goes on.
    drop(held);
    eventually("the channel closes", async || {
        names(&channel).await.is_none()
    })
    .await;
    eventually("the files are deleted", async || lease_folders(&files) == 0).await;
}

#[tokio::test]
async fn the_pool_and_the_mac_decide_what_a_channel_may_do() {
    let mut hub = Hub::start("lease-pool").await;
    let (mac_token, mac_id) = hub.token("Worker", true).await;
    let (token, token_id) = hub.token("Agent", false).await;
    // The pool allows nothing, while the Mac's row claims files, ports and adb.
    std::fs::write(
        hub.fleet.state_dir.join("device-pools.json"),
        json!([{"mac":mac_id,"mode":"shared","tokens":[token_id],"allow":[]}]).to_string(),
    )
    .unwrap();
    hub.fleet.restart().await;
    let folder = tempfile::tempdir().unwrap();
    let _mac = hub
        .fleet
        .connect_actions(
            &mac_token,
            &hub.page,
            LeaseMac::new(Some(folder.path().join("Lease Files"))),
            true,
        )
        .await;
    let mut held = hub.hold(&token).await;
    let capabilities = hub.devices(&token).await[0]["capabilities"].clone();
    for name in ["files", "ports", "adb", "commands", "screen", "egress"] {
        assert!(!capabilities.as_array().unwrap().contains(&json!(name)));
    }
    let refused = ask_for_channel(&mut held).await.unwrap_err();
    assert!(refused.contains("allow list"), "{refused}");
}

/// Whoever finishes a booking for its owner gets files only when the owner said so.
#[tokio::test]
async fn a_booking_that_was_handed_over_opens_files_only_when_its_owner_allowed_them() {
    let hub = Hub::start("lease-guest").await;
    let (mac_token, _) = hub.token("Worker", true).await;
    let (token, _) = hub.token("Agent", false).await;
    let folder = tempfile::tempdir().unwrap();
    let _mac = hub
        .fleet
        .connect_actions(
            &mac_token,
            &hub.page,
            LeaseMac::new(Some(folder.path().join("Lease Files"))),
            true,
        )
        .await;
    let auth = format!("Bearer {token}");
    let headers = [("authorization", auth.as_str())];
    for (allow, files) in [(json!([]), false), (json!(["files"]), true)] {
        let (path, attach) = hub.book(&token).await;
        let made = ok(hub
            .fleet
            .send(
                "POST",
                &format!("{path}/handover"),
                &headers,
                json!({"allow": allow}).to_string(),
            )
            .await);
        assert_eq!(made["allow"], allow);
        let secret = made["secret"].as_str().unwrap();
        let mut held = hub.attach(&attach, secret).await;
        let asked = ask_for_channel(&mut held).await;
        if files {
            let grant = asked.unwrap();
            assert_eq!(grant.allow, vec![Feature::Files]);
            // The channel belongs to whoever holds the device, and that is not the owner now.
            assert!(open_channel(&hub, &token, &grant.key).await.is_err());
            let channel = open_channel(&hub, secret, &grant.key).await.unwrap();
            assert_eq!(put(&channel, "a.txt", b"hello").await, Code::Ok);
        } else {
            assert!(asked.unwrap_err().contains("owner did not allow"));
        }
        drop(held);
        eventually("the booking is over", async || {
            let receipt = ok(hub.fleet.send("GET", &path, &headers, "").await);
            receipt["status"] == "ended"
        })
        .await;
    }
}

#[tokio::test]
async fn a_pool_that_names_only_ports_grants_only_ports() {
    let mut hub = Hub::start("lease-ports").await;
    let (mac_token, mac_id) = hub.token("Worker", true).await;
    let (token, token_id) = hub.token("Agent", false).await;
    std::fs::write(
        hub.fleet.state_dir.join("device-pools.json"),
        json!([{"mac":mac_id,"mode":"shared","tokens":[token_id],"allow":["ports"]}]).to_string(),
    )
    .unwrap();
    hub.fleet.restart().await;
    let folder = tempfile::tempdir().unwrap();
    let mac = LeaseMac::offering(
        Some(folder.path().join("Lease Files")),
        vec![Feature::Files, Feature::Ports],
    );
    let _mac = hub
        .fleet
        .connect_actions(&mac_token, &hub.page, mac, true)
        .await;
    let mut held = hub.hold(&token).await;
    let capabilities = hub.devices(&token).await[0]["capabilities"].clone();
    let capabilities = capabilities.as_array().unwrap();
    assert!(capabilities.contains(&json!("ports")));
    assert!(!capabilities.contains(&json!("files")));
    let grant = ask_for_channel(&mut held).await.unwrap();
    assert_eq!(grant.allow, vec![Feature::Ports]);
    let channel = open_channel(&hub, &token, &grant.key).await.unwrap();
    // The Mac offers files too, and still refuses them on this channel.
    let (_, answer) = ask(&channel, Head::List {}).await.unwrap();
    assert_eq!(answer.code, Code::NotAllowed);
    let (_rule, answer) = ask(&channel, Head::Forward { port: 9000 }).await.unwrap();
    assert_eq!(answer.code, Code::Ok);
    let (mut connection, answer) = ask(&channel, Head::Connect { port: 9000 }).await.unwrap();
    assert_eq!(answer.code, Code::Ok);
    connection.write_all(b"ping").await.unwrap();
    let mut read = [0; 4];
    connection.read_exact(&mut read).await.unwrap();
    assert_eq!(&read, b"ping");
    // The connection ends with the hold.
    drop(held);
    assert!(matches!(connection.read(&mut read).await, Ok(0) | Err(_)));
}

/// A hub with one Mac that offers `features`, held by an agent. `allow` is the list of the Mac's
/// pool, None for a hub without pools.
async fn held_with(
    name: &str,
    features: Vec<Feature>,
    (android, single_use): (bool, bool),
    allow: Option<&[&str]>,
) -> (
    Hub,
    String,
    WsByteStream<tether_hub_link::dial::HubStream>,
    impl Sized,
) {
    let mut hub = Hub::start(name).await;
    let (mac_token, mac_id) = hub.token("Worker", true).await;
    let (token, token_id) = hub.token("Agent", false).await;
    if let Some(allow) = allow {
        let pool = json!([{"mac":mac_id,"mode":"single_use","tokens":[token_id],"allow":allow}]);
        std::fs::write(
            hub.fleet.state_dir.join("device-pools.json"),
            pool.to_string(),
        )
        .unwrap();
        hub.fleet.restart().await;
    }
    let folder = tempfile::tempdir().unwrap();
    let files = folder.path().join("Lease Files");
    let mut mac = LeaseMac::clone(&LeaseMac::with_an_emulator(
        files, features, single_use, single_use,
    ));
    mac.android = android;
    let connector = hub
        .fleet
        .connect_actions(&mac_token, &hub.page, Arc::new(mac), true)
        .await;
    let held = hub.hold(&token).await;
    (hub, token, held, (connector, folder))
}

#[tokio::test]
async fn adb_is_granted_only_on_a_disposable_emulator_of_a_pool_that_names_it() {
    use Feature::{Adb, Files};
    let disposable = (true, true);
    for (name, device, allow, granted) in [
        ("adb-disposable", disposable, None, vec![Files, Adb]),
        // An emulator that goes to the next agent would keep what a shell left in it.
        ("adb-kept", (true, false), None, vec![Files]),
        ("adb-simulator", (false, true), None, vec![Files]),
        ("adb-unnamed", disposable, Some(&["files"][..]), vec![Files]),
        ("adb-named", disposable, Some(&["adb"][..]), vec![Adb]),
    ] {
        let (hub, token, mut held, _mac) = held_with(name, vec![Files, Adb], device, allow).await;
        let listed = hub.devices(&token).await[0]["capabilities"].clone();
        let listed = listed.as_array().unwrap();
        for feature in [Files, Adb] {
            assert_eq!(
                listed.contains(&json!(feature.name())),
                granted.contains(&feature),
                "{name}: {listed:?}"
            );
        }
        // Who asks for adb hears why this device has none.
        let auth = format!("Bearer {token}");
        let explained = ok(hub
            .fleet
            .send(
                "GET",
                "/api/v1/devices/explain?capabilities=adb",
                &[("authorization", &auth)],
                "",
            )
            .await);
        let row = &explained["items"][0];
        let why = match name {
            "adb-kept" => "deleted when its hold ends",
            "adb-simulator" => "Only an Android emulator",
            "adb-unnamed" => "your token's pool does not allow it",
            _ => "",
        };
        if why.is_empty() {
            assert_eq!(row["missing"], json!([]), "{name}: {explained}");
        } else {
            assert_eq!(row["missing"], json!(["adb"]), "{name}: {explained}");
            let blockers = row["blockers"].as_array().unwrap();
            let unmet = (blockers.iter()).find(|one| one["code"] == "requirements");
            let message = unmet.unwrap()["message"].as_str().unwrap();
            assert!(message.contains(why), "{name}: {message}");
            let advice = explained["advice"].as_str().unwrap();
            assert!(advice.contains(why), "{name}: {advice}");
        }
        let grant = ask_for_channel(&mut held).await.unwrap();
        assert_eq!(grant.allow, granted, "{name}");
        let channel = open_channel(&hub, &token, &grant.key).await.unwrap();
        let service = |name: &str| Head::Adb {
            service: name.into(),
        };
        let (mut stream, answer) = ask(&channel, service("shell:cat")).await.unwrap();
        if !granted.contains(&Adb) {
            assert_eq!(answer.code, Code::NotAllowed, "{name}");
            continue;
        }
        assert_eq!(answer.code, Code::Ok, "{name}");
        stream.write_all(b"ping").await.unwrap();
        let mut read = [0; 4];
        stream.read_exact(&mut read).await.unwrap();
        assert_eq!(&read, b"ping");
        // The Mac keeps its own list, whatever the hub granted.
        for refused in ["reverse:forward:tcp:1;tcp:2", "reboot:", "tcpip:5555"] {
            let (_, answer) = ask(&channel, service(refused)).await.unwrap();
            assert_eq!(answer.code, Code::AdbService, "{refused}");
        }
        // The command ends with the hold.
        drop(held);
        assert!(matches!(stream.read(&mut read).await, Ok(0) | Err(_)));
    }
}

#[tokio::test]
async fn a_mac_with_adb_alone_offers_nothing_on_a_simulator() {
    let (_hub, _token, mut held, _mac) =
        held_with("adb-alone", vec![Feature::Adb], (false, true), None).await;
    // Not the pool's sentence: no list of the operator's would change it.
    assert_eq!(
        ask_for_channel(&mut held).await.unwrap_err(),
        lease::OLD_OR_CLOSED_MAC
    );
}

/// Node.js, wherever this machine has it.
fn node() -> Option<PathBuf> {
    ["node", "/opt/homebrew/bin/node", "/usr/local/bin/node"]
        .into_iter()
        .map(PathBuf::from)
        .find(|node| {
            std::process::Command::new(node)
                .arg("--version")
                .output()
                .is_ok_and(|output| output.status.success())
        })
}

/// The client of `docs/fleet-lease-channel.md` is written from the page alone, so it shows that
/// the page says enough: it claims the device, opens the channel and sends bytes through a rule.
#[tokio::test]
async fn the_example_client_of_the_lease_channel_sends_bytes_through_a_port_rule() {
    let Some(node) = node() else {
        eprintln!("Skipped: no Node.js to run docs/examples/lease-channel.mjs.");
        return;
    };
    let hub = Hub::start("lease-example").await;
    let (mac_token, _) = hub.token("Worker", true).await;
    let (token, _) = hub.token("Agent", false).await;
    let folder = tempfile::tempdir().unwrap();
    let mac = LeaseMac::offering(
        Some(folder.path().join("Lease Files")),
        vec![Feature::Ports],
    );
    let _mac = hub
        .fleet
        .connect_actions(&mac_token, &hub.page, mac, true)
        .await;
    let mut listed = Vec::new();
    eventually("the simulator offers ports", async || {
        listed = hub.devices(&token).await;
        listed.first().is_some_and(|device| {
            device["capabilities"]
                .as_array()
                .unwrap()
                .contains(&json!("ports"))
        })
    })
    .await;
    let session = listed[0]["sessionId"].as_str().unwrap().to_owned();
    let origin = hub.fleet.origin();
    let ran = tokio::task::spawn_blocking(move || {
        std::process::Command::new(node)
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../docs/examples/lease-channel.mjs"
            ))
            .args([session.as_str(), "8081", "hello through the channel"])
            .env("TETHER_HUB_URL", origin)
            .env("TETHER_HUB_API_TOKEN", token)
            .output()
    })
    .await
    .unwrap()
    .unwrap();
    assert!(
        ran.status.success(),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    // The fake device sends back what it hears.
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout),
        "hello through the channel"
    );
}

#[tokio::test]
async fn a_disposable_emulator_takes_commands_and_its_answers_cross_the_hub() {
    let hub = Hub::start("lease-commands").await;
    let (mac_token, _) = hub.token("Worker", true).await;
    let (token, _) = hub.token("Agent", false).await;
    let folder = tempfile::tempdir().unwrap();
    let mac = LeaseMac::with_an_emulator(
        folder.path().join("Lease Files"),
        vec![Feature::Commands],
        true,
        true,
    );
    let _mac = hub
        .fleet
        .connect_actions(&mac_token, &hub.page, mac, true)
        .await;
    let mut held = hub.hold(&token).await;
    let capabilities = hub.devices(&token).await[0]["capabilities"].clone();
    let capabilities = capabilities.as_array().unwrap();
    assert!(capabilities.contains(&json!("commands")));
    assert!(!capabilities.contains(&json!("files")));
    let grant = ask_for_channel(&mut held).await.unwrap();
    assert_eq!(grant.allow, vec![Feature::Commands]);
    let channel = open_channel(&hub, &token, &grant.key).await.unwrap();
    let head = Head::Run {
        words: vec!["getprop".into(), "ro.serialno".into()],
        input: 0,
        seconds: 60,
    };
    let (mut stream, answer) = ask(&channel, head).await.unwrap();
    assert_eq!(answer.code, Code::Ok);
    let mut printed = Vec::new();
    let ending = loop {
        match Frame::read(&mut stream).await.unwrap() {
            Frame::Stdout(bytes) => printed.extend(bytes),
            Frame::Ended(ending) => break ending,
            Frame::Alive | Frame::Stderr(_) => {}
        }
    };
    assert_eq!(printed, b"getprop ro.serialno");
    assert_eq!((ending.code, ending.status), (Code::Ok, Some(7)));
}

/// The web traffic of an emulator is led away only where the emulator goes with its hold, on a Mac
/// that shares ports.
#[tokio::test]
async fn egress_is_offered_for_a_disposable_emulator_of_a_mac_that_shares_ports() {
    let both = vec![Feature::Ports, Feature::Egress];
    for (name, offered, single_use, granted) in [
        ("egress-disposable", both.clone(), true, both.clone()),
        ("egress-lasting", both.clone(), false, vec![Feature::Ports]),
        (
            "egress-no-ports",
            vec![Feature::Files, Feature::Egress],
            true,
            vec![Feature::Files],
        ),
    ] {
        let hub = Hub::start(name).await;
        let (mac_token, _) = hub.token("Worker", true).await;
        let (token, _) = hub.token("Agent", false).await;
        let folder = tempfile::tempdir().unwrap();
        let files = folder.path().join("Lease Files");
        let mac = LeaseMac::with_an_emulator(files, offered, true, single_use);
        let _mac = hub
            .fleet
            .connect_actions(&mac_token, &hub.page, mac, true)
            .await;
        let mut held = hub.hold(&token).await;
        let row = hub.devices(&token).await[0].clone();
        let listed = row["capabilities"].as_array().unwrap();
        assert_eq!(
            listed.contains(&json!("egress")),
            granted.contains(&Feature::Egress),
            "{name}"
        );
        let grant = ask_for_channel(&mut held).await.unwrap();
        assert_eq!(grant.allow, granted, "{name}");
    }
}

#[tokio::test]
async fn an_emulator_that_stays_takes_no_commands_whatever_its_mac_offers() {
    for (name, agents_only) in [("lease-lasting", false), ("lease-lasting-agents", true)] {
        let hub = Hub::start(name).await;
        let (mac_token, _) = hub.token("Worker", true).await;
        let (token, _) = hub.token("Agent", false).await;
        let folder = tempfile::tempdir().unwrap();
        let mac = LeaseMac::with_an_emulator(
            folder.path().join("Lease Files"),
            vec![Feature::Files, Feature::Commands],
            agents_only,
            false,
        );
        let _mac = hub
            .fleet
            .connect_actions(&mac_token, &hub.page, mac, true)
            .await;
        let mut held = hub.hold(&token).await;
        let capabilities = hub.devices(&token).await[0]["capabilities"].clone();
        let capabilities = capabilities.as_array().unwrap();
        assert!(capabilities.contains(&json!("files")));
        assert!(!capabilities.contains(&json!("commands")));
        let grant = ask_for_channel(&mut held).await.unwrap();
        assert_eq!(grant.allow, vec![Feature::Files]);
        let channel = open_channel(&hub, &token, &grant.key).await.unwrap();
        let head = Head::Run {
            words: vec!["id".into()],
            input: 0,
            seconds: 60,
        };
        let (_, answer) = ask(&channel, head).await.unwrap();
        assert_eq!(answer.code, Code::NotAllowed);
        assert_eq!(answer.message, lease::commands::NO_COMMANDS);
    }
}

#[tokio::test]
async fn a_simulator_takes_no_commands_whatever_its_mac_offers() {
    let hub = Hub::start("lease-no-commands").await;
    let (mac_token, _) = hub.token("Worker", true).await;
    let (token, _) = hub.token("Agent", false).await;
    let folder = tempfile::tempdir().unwrap();
    let mac = LeaseMac::offering(
        Some(folder.path().join("Lease Files")),
        vec![Feature::Commands],
    );
    let _mac = hub
        .fleet
        .connect_actions(&mac_token, &hub.page, mac, true)
        .await;
    let mut held = hub.hold(&token).await;
    let capabilities = hub.devices(&token).await[0]["capabilities"].clone();
    assert!(
        !capabilities
            .as_array()
            .unwrap()
            .contains(&json!("commands"))
    );
    // Nothing of this Mac is for a simulator, so the pool is not blamed.
    assert_eq!(
        ask_for_channel(&mut held).await.unwrap_err(),
        lease::OLD_OR_CLOSED_MAC
    );
}

#[tokio::test]
async fn a_mac_without_files_says_so() {
    let hub = Hub::start("lease-closed").await;
    let (mac_token, _) = hub.token("Worker", true).await;
    let (token, _) = hub.token("Agent", false).await;
    let _mac = hub
        .fleet
        .connect_actions(&mac_token, &hub.page, LeaseMac::new(None), true)
        .await;
    let mut held = hub.hold(&token).await;
    assert!(
        !hub.devices(&token).await[0]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("files"))
    );
    assert_eq!(
        ask_for_channel(&mut held).await.unwrap_err(),
        lease::OLD_OR_CLOSED_MAC
    );
    // The hold itself goes on.
    let request = Request {
        tool: "screenshot".into(),
        arguments: Default::default(),
    };
    agent::send(&mut held, &request, MAX_REQUEST).await.unwrap();
    assert!(agent::receive::<Reply>(&mut held, MAX_REPLY).await.is_ok());
}

#[tokio::test]
async fn a_linux_worker_says_that_these_need_a_mac() {
    let hub = Hub::start("lease-linux").await;
    let (worker_token, _) = hub.token("Worker", true).await;
    let (token, _) = hub.token("Agent", false).await;
    let folder = tempfile::tempdir().unwrap();
    let worker = LeaseMac::linux_worker(folder.path().join("Leases"), Vec::new(), &[]);
    let _worker = hub.connect_linux(&worker_token, worker).await;
    let mut held = hub.hold(&token).await;
    assert_eq!(
        ask_for_channel(&mut held).await.unwrap_err(),
        lease::NOT_ON_LINUX
    );
}

/// How the channel ends with the hold, each way it can end, mid-transfer.
#[derive(Debug, Clone, Copy)]
enum End {
    Revoked,
    Expired,
    HubRestart,
    MacLost,
}

#[tokio::test]
async fn a_channel_ends_with_its_hold_mid_transfer_and_the_files_go() {
    for end in [End::Revoked, End::Expired, End::HubRestart, End::MacLost] {
        let mut hub = Hub::start(&format!("lease-end-{end:?}")).await;
        let (mac_token, mac_id) = hub.token("Worker", true).await;
        let (token, token_id) = hub.token("Agent", false).await;
        if matches!(end, End::Expired) {
            std::fs::write(
                hub.fleet.state_dir.join("device-pools.json"),
                json!([{"mac":mac_id,"mode":"shared","tokens":[token_id],"max_lease_seconds":2}])
                    .to_string(),
            )
            .unwrap();
            hub.fleet.restart().await;
        }
        let folder = tempfile::tempdir().unwrap();
        let files = folder.path().join("Lease Files");
        let mac = hub
            .fleet
            .connect_actions(
                &mac_token,
                &hub.page,
                LeaseMac::new(Some(files.clone())),
                true,
            )
            .await;
        let held = hub.hold(&token).await;
        let mut held = held;
        let grant = ask_for_channel(&mut held).await.unwrap();
        let channel = open_channel(&hub, &token, &grant.key).await.unwrap();
        assert_eq!(put(&channel, "kept.txt", b"x").await, Code::Ok);
        // A transfer is under way: its head is sent and part of its data.
        let (mut stream, answer) = ask(
            &channel,
            Head::Put {
                name: "big.bin".into(),
                kind: EntryKind::File,
                size: 1 << 20,
                replace: false,
            },
        )
        .await
        .unwrap();
        assert_eq!(answer.code, Code::Ready);
        let mut writer = DataWriter::new(&mut stream);
        writer.write(&[1; 4096]).await.unwrap();
        let mac = match end {
            End::Revoked => {
                hub.revoke(&token_id).await;
                Some(mac)
            }
            End::Expired => Some(mac),
            End::HubRestart => {
                hub.fleet.restart().await;
                Some(mac)
            }
            End::MacLost => {
                drop(mac);
                None
            }
        };
        eventually(&format!("{end:?}: the channel closes"), async || {
            names(&channel).await.is_none()
        })
        .await;
        if mac.is_some() {
            eventually(&format!("{end:?}: the files are deleted"), async || {
                lease_folders(&files) == 0
            })
            .await;
        }
        drop((stream, held, mac));
    }
}

#[tokio::test]
async fn a_key_is_refused_once_its_hold_ended() {
    let hub = Hub::start("lease-ended").await;
    let (mac_token, _) = hub.token("Worker", true).await;
    let (token, _) = hub.token("Agent", false).await;
    let folder = tempfile::tempdir().unwrap();
    let _mac = hub
        .fleet
        .connect_actions(
            &mac_token,
            &hub.page,
            LeaseMac::new(Some(folder.path().join("Lease Files"))),
            true,
        )
        .await;
    let mut held = hub.hold(&token).await;
    let grant = ask_for_channel(&mut held).await.unwrap();
    drop(held);
    eventually("the key is refused", async || {
        open_channel(&hub, &token, &grant.key).await.is_err()
    })
    .await;
    // Without a key, or with a malformed one, the route refuses at once.
    let auth = format!("Bearer {token}");
    let answer = hub
        .fleet
        .send(
            "GET",
            lease::CHANNEL_PATH,
            &[("authorization", auth.as_str())],
            "",
        )
        .await;
    assert_ne!(answer.status, StatusCode::SWITCHING_PROTOCOLS);
}

/// The sentence the hub answers for a key that is not this token's, was used, or whose hold
/// ended: one for all, so the answer tells nobody which.
const KEY_REFUSED: &str =
    "This channel key is not valid for this token, or its hold ended. Ask for a channel again.";
const SEND_A_KEY: &str = "Send the channel key from lease_channel in the tether-lease-key header.";

/// Ask the channel route for a WebSocket with `token`, `keys` and `extra` headers, as a plain
/// HTTP request, and return the status with the sentence of a refusal.
async fn channel_answer(
    hub: &Hub,
    token: &str,
    keys: &[&str],
    extra: &[(&str, &str)],
) -> (StatusCode, String) {
    let auth = format!("Bearer {token}");
    let mut headers = vec![
        ("authorization", auth.as_str()),
        ("connection", "Upgrade"),
        ("upgrade", "websocket"),
        ("sec-websocket-version", "13"),
        ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
    ];
    headers.extend(keys.iter().map(|key| (lease::KEY_HEADER, *key)));
    headers.extend_from_slice(extra);
    let answer = hub
        .fleet
        .send("GET", lease::CHANNEL_PATH, &headers, "")
        .await;
    let sentence = serde_json::from_slice::<Value>(&answer.body)
        .ok()
        .and_then(|body| body["error"].as_str().map(str::to_owned))
        .unwrap_or_default();
    (answer.status, sentence)
}

/// Hold the Mac's simulator if it is free now.
async fn try_hold(
    hub: &Hub,
    token: &str,
) -> Option<WsByteStream<tether_hub_link::dial::HubStream>> {
    let items = hub.devices(token).await;
    let route = format!("/api/v1/devices/{}", items.first()?["sessionId"].as_str()?);
    let mut stream = WsByteStream::new(hub.dialer().open(&route, token).await.ok()?);
    match agent::receive(&mut stream, MAX_REPLY).await {
        Ok(Reply::Ready) => Some(stream),
        _ => None,
    }
}

#[tokio::test]
async fn the_channel_route_answers_each_refusal_exactly() {
    let hub = Hub::start("lease-answers").await;
    let (mac_token, _) = hub.token("Worker", true).await;
    let (token, _) = hub.token("Agent", false).await;
    let (other, _) = hub.token("Other", false).await;
    let folder = tempfile::tempdir().unwrap();
    let _mac = hub
        .fleet
        .connect_actions(
            &mac_token,
            &hub.page,
            LeaseMac::new(Some(folder.path().join("Lease Files"))),
            true,
        )
        .await;
    let mut held = hub.hold(&token).await;
    let grant = ask_for_channel(&mut held).await.unwrap();
    let key = grant.key.as_str();

    // No key, two keys, or a malformed one.
    let bad_request = (StatusCode::BAD_REQUEST, SEND_A_KEY.to_owned());
    assert_eq!(channel_answer(&hub, &token, &[], &[]).await, bad_request);
    assert_eq!(
        channel_answer(&hub, &token, &[key, key], &[]).await,
        bad_request
    );
    assert_eq!(
        channel_answer(&hub, &token, &["not a key"], &[]).await,
        bad_request
    );

    // A browser's request is refused as on the other device routes, and costs the key nothing.
    let browser = (
        StatusCode::UNAUTHORIZED,
        "Use a device control token.".to_owned(),
    );
    for extra in [("origin", "https://example.com"), ("cookie", "session=1")] {
        assert_eq!(
            channel_answer(&hub, &token, &[key], &[extra]).await,
            browser
        );
    }

    // Another token's request is refused, and costs the key nothing.
    let refused = (StatusCode::FORBIDDEN, KEY_REFUSED.to_owned());
    assert_eq!(channel_answer(&hub, &other, &[key], &[]).await, refused);

    // The key opens the channel once; used, it gets the same sentence.
    let channel = open_channel(&hub, &token, key).await.unwrap();
    assert_eq!(channel_answer(&hub, &token, &[key], &[]).await, refused);
    channel.drive.abort();
    drop(channel);

    // A key whose hold ended: an unused one gets the same sentence too.
    let mut fresh = None;
    eventually("a new key once the channel ended", async || {
        fresh = ask_for_channel(&mut held).await.ok();
        fresh.is_some()
    })
    .await;
    let fresh = fresh.unwrap();
    drop(held);
    eventually("the ended hold's key is refused", async || {
        channel_answer(&hub, &token, &[fresh.key.as_str()], &[]).await == refused
    })
    .await;
}

#[tokio::test]
async fn the_first_holders_key_opens_nothing_once_another_token_holds_the_device() {
    let hub = Hub::start("lease-next-holder").await;
    let (mac_token, _) = hub.token("Worker", true).await;
    let (first, _) = hub.token("First", false).await;
    let (second, _) = hub.token("Second", false).await;
    let folder = tempfile::tempdir().unwrap();
    let files = folder.path().join("Lease Files");
    let _mac = hub
        .fleet
        .connect_actions(
            &mac_token,
            &hub.page,
            LeaseMac::new(Some(files.clone())),
            true,
        )
        .await;
    let mut held = hub.hold(&first).await;
    let grant = ask_for_channel(&mut held).await.unwrap();
    let channel = open_channel(&hub, &first, &grant.key).await.unwrap();
    assert_eq!(put(&channel, "first.txt", b"private").await, Code::Ok);
    let unused = ask_for_channel(&mut held).await.unwrap_err();
    assert!(unused.contains("channel open"), "{unused}");
    drop(held);
    eventually("the first channel closes", async || {
        names(&channel).await.is_none()
    })
    .await;

    let mut next = None;
    eventually("the second token holds the device", async || {
        next = try_hold(&hub, &second).await;
        next.is_some()
    })
    .await;
    let mut next = next.unwrap();
    let refused = (StatusCode::FORBIDDEN, KEY_REFUSED.to_owned());
    assert_eq!(
        channel_answer(&hub, &first, &[grant.key.as_str()], &[]).await,
        refused
    );
    assert_eq!(
        channel_answer(&hub, &second, &[grant.key.as_str()], &[]).await,
        refused
    );
    // The second holder starts with no files of the first.
    let grant = ask_for_channel(&mut next).await.unwrap();
    let channel = open_channel(&hub, &second, &grant.key).await.unwrap();
    assert_eq!(names(&channel).await.unwrap(), Vec::<String>::new());
}

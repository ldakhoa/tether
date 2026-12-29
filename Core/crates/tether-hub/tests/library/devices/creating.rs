//! Devices that do not exist yet, through the real routes: what disposable workers could make is
//! one catalog without a Mac's name, held to the token's pools and to the filters of the list, and
//! a booking that allows it gets one made, which is its alone and gone afterwards.
use std::sync::Mutex;

use tether_hub_link::Connector;
use tether_hub_link::agent::services::ServiceTier;
use tether_hub_link::creation::{Entry, Failure, Installed, Loadable, MOST, Offer, Rules};
use tether_hub_link::mac::Tiers;
use tether_hub_link::protocol::DeviceSummary;
use tokio::sync::Notify;

use super::admission::{Setup, booking, one};
use super::choices::attach;
use super::*;

pub(super) fn phone(model: &str, os: &str) -> Entry {
    Entry {
        platform: "iOS".into(),
        model_key: format!("apple/{model}"),
        name: format!("Test {model}"),
        form: Some("phone".into()),
        os_version: os.into(),
        abi: Some("arm64".into()),
        image: format!(
            "com.apple.CoreSimulator.SimRuntime.iOS-{}",
            os.replace('.', "-")
        ),
    }
}

pub(super) fn pixel() -> Entry {
    Entry {
        platform: "android".into(),
        model_key: "google/pixel-9".into(),
        name: "Pixel 9".into(),
        form: Some("phone".into()),
        os_version: "16".into(),
        abi: Some("arm64-v8a".into()),
        image: "android-36.google_apis.arm64-v8a".into(),
    }
}

/// The id of every device a worker of these tests makes.
const MADE: &str = "00000000-0000-0000-0000-00000000A0C1";

/// A disposable worker without a device that has `installed` on its Mac, and makes one of it when
/// the hub asks.
#[derive(Default)]
pub(super) struct Worker {
    installed: Mutex<Vec<Entry>>,
    /// The models it could make with a system it lacks, and the mark of its computer.
    models: Vec<Loadable>,
    mark: Option<String>,
    /// Devices that were there before, which nobody deletes.
    kept: Vec<DeviceSummary>,
    /// Set for a worker that goes on with making the device only when the test lets it.
    held: Option<Notify>,
    fails: Option<Failure>,
    /// Why the Mac has no room now, and when it said so.
    pub(super) no_room: Mutex<Option<Failure>>,
    pub(super) declined: Mutex<Vec<Instant>>,
    /// The pool of a slot that can become either kind of device, and the place it took.
    pool: Option<Arc<Pool>>,
    place: Mutex<Option<usize>>,
    device: Mutex<Option<DeviceSummary>>,
    asked: AtomicUsize,
    discarded: AtomicBool,
    /// The service tier the made device was started with.
    booted_with: Mutex<Option<String>>,
}

/// The places of one Mac's pool. The first ones are for simulators alone.
pub(super) struct Pool {
    simulators_only: usize,
    taken: Mutex<Vec<bool>>,
}

impl Pool {
    pub(super) fn new(simulators_only: usize, total: usize) -> Arc<Self> {
        Arc::new(Self {
            simulators_only,
            taken: Mutex::new(vec![false; total]),
        })
    }

    fn free(&self, taken: &[bool], kind: &str) -> Option<usize> {
        let first = if kind == "simulator" {
            0
        } else {
            self.simulators_only
        };
        (first..taken.len()).find(|place| !taken[*place])
    }

    fn is_full(&self, kind: &str) -> bool {
        self.free(&self.taken.lock().unwrap(), kind).is_none()
    }

    fn take(&self, kind: &str) -> Option<usize> {
        let mut taken = self.taken.lock().unwrap();
        let place = self.free(&taken, kind)?;
        taken[place] = true;
        Some(place)
    }

    fn give_back(&self, place: usize) {
        self.taken.lock().unwrap()[place] = false;
    }
}

impl Worker {
    /// A slot that becomes whatever is asked for first, on a Mac with this pool.
    pub(super) fn either(installed: Vec<Entry>, pool: &Arc<Pool>) -> Arc<Self> {
        Arc::new(Self {
            pool: Some(pool.clone()),
            ..Self::new(installed)
        })
    }

    pub(super) fn new(installed: Vec<Entry>) -> Self {
        Self {
            installed: Mutex::new(installed),
            ..Default::default()
        }
    }

    /// One on the computer `mark` whose tools know `models`.
    pub(super) fn on(mark: &str, installed: Vec<Entry>, models: Vec<Loadable>) -> Self {
        Self {
            models,
            mark: Some(mark.into()),
            ..Self::new(installed)
        }
    }

    /// Its computer has one system more now.
    pub(super) fn gets(&self, entry: Entry) {
        self.installed.lock().unwrap().push(entry);
    }

    /// A Mac that keeps these devices and makes none.
    pub(super) fn keeps(kept: Vec<DeviceSummary>) -> Self {
        Self {
            kept,
            ..Default::default()
        }
    }

    /// One whose Mac has no room for a device.
    pub(super) fn full(installed: Vec<Entry>, reason: Failure) -> Arc<Self> {
        Arc::new(Self {
            no_room: Mutex::new(Some(reason)),
            ..Self::new(installed)
        })
    }

    pub(super) fn goes_on(&self) {
        self.held.as_ref().unwrap().notify_one();
    }

    /// One that waits until the test lets it go on.
    pub(super) fn held(installed: Vec<Entry>) -> Arc<Self> {
        Arc::new(Self {
            held: Some(Notify::new()),
            ..Self::new(installed)
        })
    }

    fn offer(entry: &Entry) -> Offer {
        Offer {
            entry: entry.clone(),
            template: format!("type.{}", entry.model_key),
            runtime: format!("runtime.{}", entry.image),
        }
    }

    pub(super) fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    pub(super) async fn takes_it_away(&self) {
        eventually("the worker takes the device away", async || {
            self.discarded.load(Ordering::SeqCst)
        })
        .await;
    }
}

/// A simulator or an emulator of `entry`, as a Mac lists it.
pub(super) fn device(entry: &Entry, id: &str, state: &str) -> DeviceSummary {
    let mut device = StandIn::new(&entry.name).devices[0].clone();
    device.id = id.into();
    device.kind = entry.kind().into();
    device.platform = entry.platform.clone();
    device.os_version = Some(entry.os_version.clone());
    device.model = Some(entry.name.clone());
    device.worker_image = Some(entry.image.clone());
    device.traits = entry.traits();
    device.state = state.into();
    device
}

/// An agent's hold on the device that was made.
struct Guest;

#[async_trait]
impl DeviceAgent for Guest {
    async fn claim(&self) -> Result<(), agent::ClaimError> {
        Ok(())
    }

    async fn renew(&self) -> bool {
        true
    }

    async fn frame(&self) -> Option<Vec<u8>> {
        None
    }

    async fn release(&self) {}

    async fn call(&self, _: Request, _: CancellationToken) -> Reply {
        panic!("nothing is asked of it")
    }

    async fn install(&self, _: &agent::build::Staged, _: CancellationToken) -> Reply {
        panic!("nothing is installed on it")
    }
}

#[async_trait]
impl HostActions for Worker {
    async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
        Err("no".into())
    }
    async fn devices(&self) -> Vec<DeviceSummary> {
        let made = self.device.lock().unwrap().clone();
        self.kept.iter().cloned().chain(made).collect()
    }
    fn reports_traits(&self) -> bool {
        true
    }
    fn agent(
        &self,
        device: String,
        _: tether_hub_link::watch::FrameSize,
    ) -> Option<Arc<dyn DeviceAgent>> {
        assert!(device == MADE || self.kept.iter().any(|own| own.id == device));
        Some(Arc::new(Guest))
    }
    fn allows_agents(&self) -> bool {
        true
    }
    fn agents_only(&self) -> bool {
        true
    }
    fn single_use(&self) -> bool {
        self.kept.is_empty()
    }
    fn machine(&self) -> Option<String> {
        // Without a mark a worker stands for a Mac of its own.
        self.mark.clone()
    }
    fn supports_rescan(&self) -> bool {
        true
    }
    fn is_full(&self, kind: &str) -> bool {
        self.pool.as_ref().is_some_and(|pool| pool.is_full(kind))
    }
    fn no_room(&self, kind: &str) -> Option<Failure> {
        let mut reason = *self.no_room.lock().unwrap();
        if let Some(pool) = &self.pool {
            let place = pool.take(kind);
            if place.is_none() {
                reason = Some(Failure::PoolFull);
            }
            *self.place.lock().unwrap() = place;
        }
        if reason.is_some() {
            self.declined.lock().unwrap().push(Instant::now());
        }
        reason
    }
    async fn installed(&self) -> Option<Installed> {
        Some(Installed {
            offers: (self.installed.lock().unwrap().iter())
                .map(Self::offer)
                .collect(),
            kinds: ["simulator", "emulator"]
                .map(|kind| (kind.to_owned(), Default::default()))
                .into(),
            models: self.models.clone(),
            ..Installed::default()
        })
    }
    async fn create_device(&self, template: String, runtime: String) -> Result<String, Failure> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if let Some(held) = &self.held {
            held.notified().await;
        }
        if let Some(reason) = self.fails.filter(|reason| *reason != Failure::Boot) {
            return Err(reason);
        }
        let wanted = |entry: &&Entry| {
            let offer = Self::offer(entry);
            offer.template == template && offer.runtime == runtime
        };
        let entry = (self.installed.lock().unwrap().iter())
            .find(wanted)
            .cloned()
            .unwrap();
        *self.device.lock().unwrap() = Some(device(&entry, MADE, "shutdown"));
        Ok(MADE.into())
    }
    async fn boot_created(&self, tier: Option<ServiceTier>) -> Result<(), Failure> {
        *self.booted_with.lock().unwrap() = tier.map(|tier| tier.name().to_owned());
        if let Some(reason) = self.fails {
            return Err(reason);
        }
        if let Some(device) = self.device.lock().unwrap().as_mut() {
            device.state = "booted".into();
        }
        Ok(())
    }
    fn discard_created(&self) {
        self.discarded.store(true, Ordering::SeqCst);
        *self.device.lock().unwrap() = None;
        if let Some(place) = self.place.lock().unwrap().take() {
            self.pool.as_ref().unwrap().give_back(place);
        }
    }
}

pub(super) const PHONES: &str = r#"{"platform":"ios","models":["apple/iphone-17*"],"os":["26.*"]}"#;
const PIXELS: &str = r#"{"platform":"android","models":["*"],"os":["*"]}"#;
/// Slots that become whatever is asked for first.
pub(super) const ANYTHING: &str = r#"{"platform":"any","models":["*"],"os":["*"]}"#;
pub(super) const ALL_PHONES: &str = r#"{"platform":"ios","models":["*"],"os":["*"]}"#;

/// Connects a worker with these rules, which a Mac without a slot of this kind does not have.
pub(super) async fn connect(
    fleet: &Fleet,
    token: &str,
    page: &PageServer,
    worker: impl Into<Arc<Worker>>,
    rules: Option<&str>,
) -> Connector {
    let worker: Arc<Worker> = worker.into();
    fleet
        .connect_configured(token, page, worker, |config| {
            config.sessions = true;
            config.reports_events = true;
            config.creation = rules.map(|rules| Rules::parse(rules).unwrap());
        })
        .await
}

pub(super) async fn host_token(setup: &Setup, name: &str) -> String {
    let body = json!({"action":"token","name":name,"host":true,"devices":false,"write":false});
    let made = ok(send(&setup.fleet, &setup.cookie, "POST", "/api/account", body).await);
    made["token"].as_str().unwrap().to_owned()
}

async fn catalog(setup: &Setup, query: &str) -> Value {
    let path = format!("/api/v1/catalog{query}");
    ok(setup.call("GET", &path, Value::Null).await)
}

fn names(catalog: &Value) -> Vec<String> {
    let items = catalog["items"].as_array().unwrap();
    (items
        .iter()
        .map(|row| row["name"].as_str().unwrap().to_owned()))
    .collect()
}

#[tokio::test]
async fn what_workers_could_make_is_one_list_that_names_no_mac() {
    let setup = Setup::new("catalog", vec![]).await;
    let page = PageServer::start("mac").await;
    assert_eq!(catalog(&setup, "").await, json!({"items": []}));
    let phones = || {
        Worker::new(vec![
            phone("iphone-17", "26.0"),
            phone("iphone-17-pro", "26.4"),
            // Neither is what the operator allows.
            phone("iphone-16", "26.4"),
            phone("iphone-17", "18.6"),
        ])
    };
    let mut macs = Vec::new();
    for (name, worker, rules) in [
        ("Quiet Studio", phones(), Some(PHONES)),
        ("Loud Studio", phones(), Some(PHONES)),
        ("Pixels", Worker::new(vec![pixel()]), Some(PIXELS)),
        // One whose operator offers nothing.
        ("Silent", phones(), None),
    ] {
        let token = host_token(&setup, name).await;
        macs.push(connect(&setup.fleet, &token, &page, worker, rules).await);
    }
    eventually("every catalog arrived", async || {
        let items = catalog(&setup, "").await["items"].clone();
        let workers = |row: &Value| row["workers"].as_u64().unwrap();
        items.as_array().unwrap().iter().map(workers).sum::<u64>() == 5
    })
    .await;
    let seen = catalog(&setup, "").await;
    assert_eq!(names(&seen).len(), 3, "{seen}");
    assert_eq!(seen["cut"], Value::Null);
    let pro = seen["items"].as_array().unwrap();
    let pro = pro.iter().find(|row| row["osVersion"] == "26.4").unwrap();
    assert_eq!(
        *pro,
        json!({
            "platform": "iOS", "kind": "simulator", "modelKey": "apple/iphone-17-pro",
            "name": "Test iphone-17-pro", "form": "phone", "osVersion": "26.4", "abi": "arm64",
            "image": "com.apple.CoreSimulator.SimRuntime.iOS-26-4", "workers": 2, "open": 2,
        })
    );
    for private in ["Studio", "Pixels", "Silent", "type.", "runtime."] {
        assert!(!seen.to_string().contains(private), "{private}: {seen}");
    }

    for (query, wanted) in [
        ("?platform=android", &["Pixel 9"][..]),
        ("?platform=ios&minOs=26.1", &["Test iphone-17-pro"]),
        ("?model=apple/iphone-17", &["Test iphone-17"]),
        ("?imageTag=google_apis", &["Pixel 9"]),
        ("?imageTag=default", &[]),
        ("?form=tablet", &[]),
        ("?form=phone&platform=android", &["Pixel 9"]),
        // A device has no tags before it exists.
        ("?tag=ci", &[]),
    ] {
        assert_eq!(names(&catalog(&setup, query).await), wanted, "{query}");
    }
    for query in ["?platform=windows", "?form=robot", "?form=phone&form=phone"] {
        let path = format!("/api/v1/catalog{query}");
        let answer = setup.call("GET", &path, Value::Null).await;
        assert_eq!(answer.status, 400, "{query}");
    }
    // It lists nothing that could be claimed.
    let devices = ok(setup.call("GET", "/api/v1/devices", Value::Null).await);
    assert_eq!(devices["items"], json!([]));
    for mac in macs {
        mac.stop().await;
    }
    eventually("the catalog left with the Macs", async || {
        catalog(&setup, "").await == json!({"items": []})
    })
    .await;
    setup.stop().await;
}

#[tokio::test]
async fn catalog_and_creation_keep_location_and_runtime_together() {
    let mut setup = Setup::new("catalog-locations", vec![]).await;
    let page = PageServer::start("mac").await;
    let eu = host_token(&setup, "First").await;
    let us = host_token(&setup, "Second").await;
    let account = ok(setup.fleet.get("/api/account", &setup.cookie).await);
    let id = |name: &str| {
        account["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .unwrap()["id"]
            .clone()
    };
    let policy = json!([
        {"mac":id("First"),"mode":"single_use","tokens":[id("Device")],"device_location":"eu"},
        {"mac":id("Second"),"mode":"single_use","tokens":[id("Device")],"device_location":"us"},
    ]);
    std::fs::write(
        setup.fleet.state_dir.join("device-pools.json"),
        policy.to_string(),
    )
    .unwrap();
    setup.fleet.restart().await;
    let mut other = pixel();
    other.image = "android-36.default.arm64-v8a".into();
    let first = Arc::new(Worker::new(vec![pixel(), other.clone()]));
    let second = Arc::new(Worker::new(vec![pixel()]));
    let a = connect(&setup.fleet, &eu, &page, first.clone(), Some(PIXELS)).await;
    let b = connect(&setup.fleet, &us, &page, second.clone(), Some(PIXELS)).await;
    eventually("three distinct offers", async || {
        names(&catalog(&setup, "").await).len() == 3
    })
    .await;
    let query = "?platform=android&require=device_location=eu,abi=arm64-v8a";
    let models = catalog(&setup, query).await;
    let dashboard = format!("/api/account/catalog{query}");
    assert_eq!(ok(setup.fleet.get(&dashboard, &setup.cookie).await), models);
    let offers = models["items"].as_array().unwrap();
    assert_eq!(offers.len(), 2);
    assert!(
        offers
            .iter()
            .all(|one| one["deviceLocation"] == "eu" && one["workers"] == 1)
    );
    let report = ok(setup
        .call(
            "GET",
            &format!("/api/v1/devices/explain{query}"),
            Value::Null,
        )
        .await);
    let available = report["creatable"].as_array().unwrap();
    assert_eq!(available.len(), 2);
    for image in [pixel().image, other.image] {
        assert!(
            available
                .iter()
                .any(|one| one["image"] == image && one["deviceLocation"] == "eu")
        );
    }
    for missing in [
        "gpu=hardware",
        "isolation=vm",
        "play_services=yes",
        "network=private",
        "egress=system_proxy",
        "egress=all_traffic",
        "retention=kept",
    ] {
        assert!(names(&catalog(&setup, &format!("{query},{missing}")).await).is_empty());
    }
    let impossible = format!("/api/v1/devices/explain{query},egress=all_traffic");
    let refused = ok(setup.call("GET", &impossible, Value::Null).await);
    assert!(refused.get("creatable").is_none());
    assert!(refused["advice"].as_str().unwrap().contains("unsupported"));
    assert_eq!((first.asked(), second.asked()), (0, 0));
    let job = booking();
    let wanted = json!({"match":{"platform":"android","require":"device_location=us","create":true},"waitSeconds":60});
    ok(setup.ask(&job, wanted).await);
    let made = setup.reserved(&job).await;
    assert_eq!(made["device"]["host"], "Second");
    assert_eq!((first.asked(), second.asked()), (0, 1));
    setup.cancel(&job).await;
    second.takes_it_away().await;
    a.stop().await;
    b.stop().await;
    setup.stop().await;
}

#[tokio::test]
async fn a_catalog_over_the_limit_says_that_it_was_cut() {
    let setup = Setup::new("catalog-cut", vec![]).await;
    let page = PageServer::start("mac").await;
    let installed = (0..MOST + 20)
        .map(|n| phone(&format!("iphone-{n}"), "26.0"))
        .collect();
    let token = host_token(&setup, "Studio").await;
    let worker = Worker::new(installed);
    let mac = connect(&setup.fleet, &token, &page, worker, Some(ALL_PHONES)).await;
    eventually("the catalog arrived", async || {
        !names(&catalog(&setup, "").await).is_empty()
    })
    .await;
    let seen = catalog(&setup, "").await;
    assert!(names(&seen).len() <= MOST);
    assert_eq!(seen["cut"], true);
    mac.stop().await;
    setup.stop().await;
}

#[tokio::test]
async fn a_token_of_another_pool_learns_of_no_catalog() {
    let mut setup = Setup::new("catalog-pool", vec![]).await;
    let page = PageServer::start("mac").await;
    let host = host_token(&setup, "Studio").await;
    let body = json!({"action":"token","name":"Other","host":false,"devices":true,"write":false});
    let other = ok(send(&setup.fleet, &setup.cookie, "POST", "/api/account", body).await);
    let other = other["token"].as_str().unwrap().to_owned();
    let account = ok(setup.fleet.get("/api/account", &setup.cookie).await);
    let id = |name: &str| {
        let tokens = account["tokens"].as_array().unwrap();
        tokens.iter().find(|one| one["name"] == name).unwrap()["id"].clone()
    };
    std::fs::write(
        setup.fleet.state_dir.join("device-pools.json"),
        json!([{"mac": id("Studio"), "mode": "single_use", "tokens": [id("Device")],"device_location":"eu"}]).to_string(),
    )
    .unwrap();
    setup.fleet.restart().await;
    let worker = Worker::new(vec![pixel()]);
    let mac = connect(&setup.fleet, &host, &page, worker, Some(PIXELS)).await;
    eventually("the pool's token sees it", async || {
        names(&catalog(&setup, "").await) == ["Pixel 9"]
    })
    .await;
    let bearer = format!("Bearer {other}");
    let headers = [("authorization", bearer.as_str())];
    for query in [
        "",
        "?require=device_location=eu",
        "?require=device_location=us",
    ] {
        let path = format!("/api/v1/catalog{query}");
        let answer = setup.fleet.send("GET", &path, &headers, "").await;
        assert_eq!(ok(answer), json!({"items": []}));
    }
    let explain = async |location: &str| {
        let path = format!("/api/v1/devices/explain?require=device_location={location}");
        ok(setup.fleet.send("GET", &path, &headers, "").await)
    };
    assert_eq!(explain("eu").await, explain("us").await);
    mac.stop().await;
    setup.stop().await;
}

/// Macs of workers are mostly added on the hub's computer and belong to no account.
#[tokio::test]
async fn a_pool_lends_a_mac_that_was_added_on_the_hubs_computer() {
    let mut setup = Setup::new("catalog-pool-host", vec![]).await;
    let page = PageServer::start("mac").await;
    let named = setup.fleet.add_mac("Rack 1");
    let unnamed = setup.fleet.add_mac("Rack 2");
    let account = ok(setup.fleet.get("/api/account", &setup.cookie).await);
    let tokens = account["tokens"].as_array().unwrap();
    let device = &tokens.iter().find(|one| one["name"] == "Device").unwrap()["id"];
    std::fs::write(
        setup.fleet.state_dir.join("device-pools.json"),
        json!([{"mac": "rack-1", "mode": "single_use", "tokens": [device]}]).to_string(),
    )
    .unwrap();
    setup.fleet.restart().await;
    let other = connect(
        &setup.fleet,
        &unnamed,
        &page,
        Worker::new(vec![phone("iphone-17-pro", "26.2")]),
        Some(PHONES),
    )
    .await;
    let worker = Worker::new(vec![pixel()]);
    let mac = connect(&setup.fleet, &named, &page, worker, Some(PIXELS)).await;
    eventually("the pool's token sees its Mac", async || {
        names(&catalog(&setup, "").await).contains(&"Pixel 9".to_owned())
    })
    .await;
    // The other Mac connected before, and has no row.
    assert_eq!(names(&catalog(&setup, "").await), ["Pixel 9"]);
    mac.stop().await;
    other.stop().await;
    setup.stop().await;
}

/// A hub with one Mac's token, and the page server its workers use.
pub(super) async fn hub(name: &str) -> (Setup, PageServer, String) {
    let setup = Setup::new(name, vec![]).await;
    let page = PageServer::start("mac").await;
    let token = host_token(&setup, "Studio").await;
    (setup, page, token)
}

pub(super) fn pro() -> Vec<Entry> {
    vec![phone("iphone-17-pro", "26.4")]
}

/// Connects `worker` and waits until its slot is open.
pub(super) async fn open(
    setup: &Setup,
    page: &PageServer,
    token: &str,
    worker: &Arc<Worker>,
) -> Connector {
    let mac = connect(&setup.fleet, token, page, worker.clone(), Some(PHONES)).await;
    eventually("the slot is open", async || slots(setup).await == 1).await;
    mac
}

/// How many devices could be made now.
async fn slots(setup: &Setup) -> u64 {
    let seen = catalog(setup, "").await;
    let rows = seen["items"].as_array().unwrap();
    rows.iter().map(|row| row["open"].as_u64().unwrap()).sum()
}

/// What a booking asks for, which only a new device is.
fn new_phone(create: bool) -> Value {
    let mut asked = json!({"match": {"platform": "ios", "model": "apple/iphone-17-pro"},
        "waitSeconds": 60});
    if create {
        asked["match"]["create"] = true.into();
    }
    asked
}

/// A booking that allows no new device finds none that fits.
async fn not_there(setup: &Setup) {
    let answer = setup.ask(&booking(), new_phone(false)).await;
    assert_eq!(answer.status, 409, "{}", answer.text());
    assert_eq!(answer.json()["code"], "requirements");
}

pub(super) async fn at(setup: &Setup, id: &str, stage: &str) -> Value {
    setup
        .seen(id, stage, |receipt| receipt["creation"]["stage"] == stage)
        .await
}

#[tokio::test]
async fn a_booking_gets_the_device_made_for_it_and_nobody_else_does() {
    let (setup, page, token) = hub("create").await;
    let worker = Worker::held(pro());
    let mac = open(&setup, &page, &token, &worker).await;
    let asked = "/api/v1/devices/explain?platform=ios&minOs=26.4&maxOs=26.4";
    let report = ok(setup.call("GET", asked, Value::Null).await);
    let could = json!([{"platform": "iOS", "kind": "simulator", "model": "Test iphone-17-pro",
        "osVersion": "26.4", "open": true, "modelKey": "apple/iphone-17-pro",
        "image": "com.apple.CoreSimulator.SimRuntime.iOS-26-4", "abi": "arm64"}]);
    assert_eq!(report["creatable"], could, "{report}");

    // One that does not allow it is refused, as for any device nobody has.
    not_there(&setup).await;
    let id = booking();
    ok(setup.ask(&id, new_phone(true)).await);
    let receipt = at(&setup, &id, "creating").await;
    assert_eq!(receipt["status"], "preparing", "{receipt}");
    let made = json!({"host": "Studio", "platform": "iOS", "kind": "simulator",
        "model": "Test iphone-17-pro", "osVersion": "26.4"});
    assert_eq!(receipt["creation"]["device"], made);
    // How long this may take, for whoever waits.
    let limit = receipt["creation"]["limitMs"].as_u64().unwrap();
    let most = tether_hub_link::creation::PREPARE_LIMIT.as_millis() as u64;
    assert!((60_000..=most).contains(&limit), "{receipt}");
    // The time to attach starts when the device is there.
    for field in ["sessionId", "attachBy", "queueMs"] {
        assert_eq!(receipt[field], Value::Null, "{field}: {receipt}");
    }
    assert_eq!(slots(&setup).await, 0);
    worker.held.as_ref().unwrap().notify_one();

    let receipt = setup.reserved(&id).await;
    assert_eq!(receipt["creation"]["stage"], "ready", "{receipt}");
    assert_eq!(receipt["creation"]["reason"], Value::Null);
    assert_eq!(receipt["device"]["host"], "Studio");
    assert!(receipt["queueMs"].is_u64() && receipt["attachBy"].is_i64());
    let rows = ok(setup.call("GET", "/api/v1/devices", Value::Null).await);
    let row = &rows["items"][0];
    assert_eq!(row["sessionId"], receipt["sessionId"], "{rows}");
    assert_eq!(row["madeForBooking"], true);
    // Another token cannot even name it.
    let body = json!({"action":"token","name":"Other","host":false,"devices":true,"write":false});
    let other = ok(send(&setup.fleet, &setup.cookie, "POST", "/api/account", body).await);
    let other = other["token"].as_str().unwrap();
    let seen = ok(setup
        .guest(other, "GET", "/api/v1/devices", Value::Null)
        .await);
    let rows = seen["items"].as_array().unwrap();
    assert!(rows.iter().all(|row| row["revision"].is_null()), "{seen}");
    assert!(setup.connect(&one(&receipt), other).await.is_err());
    // Nor does another booking of the same token get it, nor a claim without one.
    assert!(setup.connect(&one(&receipt), &setup.key).await.is_err());
    not_there(&setup).await;

    let hold = (setup.connect(&attach(&id, &receipt), &setup.key).await).unwrap();
    assert!(!worker.discarded.load(Ordering::SeqCst));
    drop(hold);
    worker.takes_it_away().await;
    eventually("the device is gone from the list", async || {
        ok(setup.call("GET", "/api/v1/devices", Value::Null).await)["items"] == json!([])
    })
    .await;
    // A worker makes one device in its life.
    assert_eq!((worker.asked(), slots(&setup).await), (1, 0));
    mac.stop().await;
    setup.stop().await;
}

#[tokio::test]
async fn two_bookings_never_share_a_slot_and_a_cancelled_one_leaves_nothing() {
    let (setup, page, token) = hub("create-twice").await;
    let first = Worker::held(pro());
    let mac = open(&setup, &page, &token, &first).await;
    let ids = [booking(), booking()];
    let (first_answer, second_answer) = tokio::join!(
        setup.ask(&ids[0], new_phone(true)),
        setup.ask(&ids[1], new_phone(true))
    );
    ok(first_answer);
    ok(second_answer);
    let mut winner = 0;
    eventually("one of them has the slot", async || {
        for (index, id) in ids.iter().enumerate() {
            let receipt = setup.seen(id, "known", |_| true).await;
            if receipt["creation"]["stage"] == "creating" {
                winner = index;
                return true;
            }
        }
        false
    })
    .await;
    let loser = &ids[1 - winner];
    let waits = setup
        .seen(loser, "waits", |receipt| receipt["code"] == "held")
        .await;
    assert_eq!(waits["status"], "pending", "{waits}");
    assert_eq!(waits["creation"], Value::Null);

    // The worker is told while it still makes the device.
    setup.cancel(&ids[winner]).await;
    first.takes_it_away().await;
    let ended = setup
        .seen(&ids[winner], "ended", |receipt| {
            receipt["status"] == "cancelled"
        })
        .await;
    assert_eq!(ended["sessionId"], Value::Null, "{ended}");
    assert_eq!((first.asked(), slots(&setup).await), (1, 0));
    mac.stop().await;

    // The next worker of the Mac serves the one that waited.
    let second = Arc::new(Worker::new(pro()));
    let mac = connect(&setup.fleet, &token, &page, second.clone(), Some(PHONES)).await;
    let receipt = setup.reserved(loser).await;
    assert_eq!(receipt["creation"]["stage"], "ready", "{receipt}");
    // One that is cancelled before anybody attached goes as well.
    setup.cancel(loser).await;
    second.takes_it_away().await;
    assert_eq!(second.asked(), 1);
    mac.stop().await;
    setup.stop().await;
}

#[tokio::test]
async fn a_device_that_could_not_be_made_ends_the_booking_with_a_code() {
    let (setup, page, token) = hub("create-fails").await;
    for (fails, code) in [
        (Failure::Create, "create_failed"),
        (Failure::Boot, "create_failed"),
        (Failure::TimedOut, "create_timed_out"),
    ] {
        let worker = Arc::new(Worker {
            fails: Some(fails),
            ..Worker::new(pro())
        });
        let mac = open(&setup, &page, &token, &worker).await;
        let id = booking();
        let mut asked = new_phone(true);
        asked["waitSeconds"] = 0.into();
        ok(setup.ask(&id, asked).await);
        let ended = setup
            .seen(&id, "ended", |receipt| receipt["status"] == "unavailable")
            .await;
        assert_eq!(ended["creation"]["stage"], "failed", "{ended}");
        assert_eq!(ended["code"], code, "{ended}");
        assert_eq!(ended["creation"]["reason"], fails.name(), "{ended}");
        worker.takes_it_away().await;
        // It is not asked again.
        assert_eq!((worker.asked(), slots(&setup).await), (1, 0));
        mac.stop().await;
        eventually("the worker left", async || {
            catalog(&setup, "").await["items"] == json!([])
        })
        .await;
    }
    setup.stop().await;
}

#[tokio::test]
async fn a_new_device_starts_with_the_bookings_tier_unless_its_mac_refuses_that_tier() {
    let (setup, page, token) = hub("create-tier").await;
    let mut asked = new_phone(true);
    asked["serviceTier"] = json!({"name": "lean"});
    asked["waitSeconds"] = 0.into();

    let worker = Arc::new(Worker::new(pro()));
    let mac = open(&setup, &page, &token, &worker).await;
    let id = booking();
    ok(setup.ask(&id, asked.clone()).await);
    let receipt = setup.reserved(&id).await;
    assert_eq!(receipt["creation"]["stage"], "ready", "{receipt}");
    assert_eq!(receipt["serviceTier"]["asked"]["name"], "lean", "{receipt}");
    assert_eq!(worker.booted_with.lock().unwrap().as_deref(), Some("lean"));
    ok(setup
        .call("POST", &format!("/api/v1/bookings/{id}/cancel"), json!({}))
        .await);
    worker.takes_it_away().await;
    mac.stop().await;
    eventually("the worker left", async || {
        catalog(&setup, "").await["items"] == json!([])
    })
    .await;

    // This Mac's owner starts stock simulators only, so a booking for another tier is refused.
    let worker = Arc::new(Worker::new(pro()));
    let mac = setup
        .fleet
        .connect_configured(&token, &page, worker.clone(), |config| {
            config.sessions = true;
            config.reports_events = true;
            config.creation = Some(Rules::parse(PHONES).unwrap());
            config.tiers = Tiers::parse("stock", "--service-tier").unwrap();
        })
        .await;
    eventually("its slot", async || slots(&setup).await == 1).await;
    let refused = setup.ask(&booking(), asked.clone()).await;
    assert_eq!(refused.status, 409, "{}", refused.text());
    assert_eq!(refused.json()["code"], "requirements", "{}", refused.text());
    assert_eq!(worker.asked(), 0);
    // The same booking for the tier it takes has its device made.
    asked["serviceTier"] = json!({"name": "stock"});
    let id = booking();
    ok(setup.ask(&id, asked).await);
    let receipt = setup.reserved(&id).await;
    assert_eq!(receipt["creation"]["stage"], "ready", "{receipt}");
    assert_eq!(worker.asked(), 1);
    mac.stop().await;
    setup.stop().await;
}

#[tokio::test]
async fn a_lost_worker_or_a_restarted_hub_ends_the_preparation() {
    let (mut setup, page, token) = hub("create-lost").await;
    let worker = Worker::held(pro());
    let mac = open(&setup, &page, &token, &worker).await;
    let id = booking();
    ok(setup.ask(&id, new_phone(true)).await);
    at(&setup, &id, "creating").await;
    mac.stop().await;
    let ended = setup
        .seen(&id, "ended", |receipt| receipt["code"] == "create_failed")
        .await;
    assert_eq!(ended["creation"]["reason"], "disconnected", "{ended}");
    worker.takes_it_away().await;

    let worker = Worker::held(pro());
    let mac = open(&setup, &page, &token, &worker).await;
    let id = booking();
    ok(setup.ask(&id, new_phone(true)).await);
    at(&setup, &id, "creating").await;
    setup.fleet.restart().await;
    // The hub that starts knows of no order, and the worker's connection is gone.
    worker.takes_it_away().await;
    let ended = setup
        .seen(&id, "interrupted", |receipt| {
            receipt["status"] == "interrupted"
        })
        .await;
    assert_eq!(ended["sessionId"], Value::Null, "{ended}");
    mac.stop().await;
    setup.stop().await;
}

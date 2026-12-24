//! A booking that lets a Mac install the system it asks for, through the real routes, the real
//! link and the real installer. Only the vendors' tools on each Mac are stand-ins.
use tether_components::Policy;
use tether_components::testing::StandIns;
use tether_hub_link::creation::{Entry, Loadable};
use tether_hub_link::{ComponentOptions, Connector};

use super::admission::{Setup, booking};
use super::choices::code;
use super::creating::{PHONES, Worker, connect, device, host_token, phone, pro};
use super::*;
use crate::support::Wire;

const MARK: &str = "AAAAAAAAAAAAAAAAAAAAAA";
const OTHER_MARK: &str = "BBBBBBBBBBBBBBBBBBBBBB";
const PIXELS: &str = r#"{"platform":"android","models":["*"],"os":["*"]}"#;

/// The Tether of a computer's owner, which installs systems and lends nothing.
struct Owner(&'static str);

#[async_trait]
impl HostActions for Owner {
    async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
        Err("no".into())
    }
    async fn devices(&self) -> Vec<DeviceSummary> {
        Vec::new()
    }
    fn machine(&self) -> Option<String> {
        Some(self.0.into())
    }
}

/// One computer: a worker that makes a device, and the Tether that installs systems.
struct Computer {
    worker: Arc<Worker>,
    tools: StandIns,
    slot: Connector,
    owner: Connector,
    folder: tempfile::TempDir,
    page: PageServer,
}

fn model() -> Loadable {
    Loadable {
        platform: "iOS".into(),
        model_key: "apple/iphone-17-pro".into(),
        name: "Test iphone-17-pro".into(),
        form: Some("phone".into()),
        abi: Some("arm64".into()),
        min_os: Some("26.0".into()),
        max_os: None,
    }
}

/// The page asks an administrator's overview of the components.
async fn overview(setup: &Setup) -> Value {
    ok(setup.fleet.get("/api/components", &setup.cookie).await)
}

impl Computer {
    async fn join(setup: &Setup, name: &str, mark: &'static str, policy: Policy) -> Self {
        let worker = Arc::new(Worker::on(mark, pro(), vec![model()]));
        Self::with(setup, name, mark, policy, worker, PHONES, None).await
    }

    async fn with(
        setup: &Setup,
        name: &str,
        mark: &'static str,
        policy: Policy,
        worker: Arc<Worker>,
        rules: &str,
        wire: Option<&Wire>,
    ) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let tools = StandIns::new(folder.path());
        // Nothing is there before the test says so.
        tools.mode("slow");
        let page = PageServer::start("mac").await;
        let owner = Self::owner(
            setup,
            name,
            mark,
            policy,
            &tools,
            folder.path(),
            &page,
            wire,
        )
        .await;
        let before = workers(setup).await;
        let token = host_token(setup, &format!("{name} slot")).await;
        let slot = connect(&setup.fleet, &token, &page, worker.clone(), Some(rules)).await;
        eventually("the Mac says what it could make", async || {
            workers(setup).await > before
        })
        .await;
        Self {
            worker,
            tools,
            slot,
            owner,
            folder,
            page,
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn owner(
        setup: &Setup,
        name: &str,
        mark: &'static str,
        policy: Policy,
        tools: &StandIns,
        folder: &std::path::Path,
        page: &PageServer,
        wire: Option<&Wire>,
    ) -> Connector {
        let token = host_token(setup, name).await;
        let link = setup
            .fleet
            .connect_configured(&token, page, Arc::new(Owner(mark)), |config| {
                config.reports_events = true;
                config.components = Some(ComponentOptions {
                    policy,
                    accept_android_licences: false,
                    tools: tools.tools(),
                    folder: folder.join("state"),
                });
                if let Some(wire) = wire {
                    config.hub = wire.address.clone();
                }
            })
            .await;
        eventually("the Mac says what it allows", async || {
            let hosts = overview(setup).await["hosts"].clone();
            let mut hosts = hosts.as_array().unwrap().iter();
            hosts.any(|host| host["name"] == name && host["installs"] == policy.as_str())
        })
        .await;
        link
    }

    async fn called(&self, words: &'static str) {
        let tools = self.tools.clone();
        tokio::task::spawn_blocking(move || tools.wait_for_call(words))
            .await
            .unwrap();
    }

    /// The installation ends, and the worker can make a device of the system.
    fn arrives(&self, entry: Entry) {
        self.worker.gets(entry);
        self.tools.go();
    }

    /// The calls that download.
    fn installs(&self) -> usize {
        let calls = self.tools.changes();
        let installer = |call: &&String| call.starts_with("xcodebuild");
        calls.iter().filter(installer).count()
    }

    async fn leave(self) {
        self.slot.stop().await;
        self.owner.stop().await;
        drop((self.folder, self.page));
    }
}

/// How many workers could make something.
async fn workers(setup: &Setup) -> u64 {
    let seen = ok(setup.call("GET", "/api/v1/catalog", Value::Null).await);
    let rows = seen["items"].as_array().unwrap();
    (rows.iter())
        .map(|row| row["workers"].as_u64().unwrap())
        .sum()
}

/// A hub that lets bookings install.
async fn allowing(name: &str) -> Setup {
    let setup = Setup::new(name, vec![]).await;
    setup.set(&[("component-installs", "bookings")]).await;
    setup
}

/// Starts the hub again. Like the command, it hands over what the settings file held.
async fn restart(setup: &mut Setup) {
    (setup.fleet)
        .restart_with(|config| config.settings.limits.component_installs = Policy::Bookings)
        .await;
}

fn new_phone(os: &str) -> Value {
    json!({"match": {"platform": "ios", "model": "apple/iphone-17-pro", "os": os,
        "create": true, "allowDownload": true}, "waitSeconds": 120})
}

/// The booking waits for an installation.
async fn installing(setup: &Setup, id: &str) -> Value {
    let receipt = setup
        .seen(id, "it waits for the installation", |receipt| {
            receipt["code"] == "component_installing"
        })
        .await;
    assert_eq!(receipt["status"], "pending", "{receipt}");
    receipt
}

async fn over(setup: &Setup, id: &str, status: &str, code: &str) -> Value {
    let receipt = setup
        .seen(id, status, |receipt| receipt["status"] == status)
        .await;
    assert_eq!(receipt["code"], code, "{receipt}");
    receipt
}

async fn events(setup: &Setup, event: &str, reason: &str) -> Vec<Value> {
    let path = format!("/api/operations/events?event={event}");
    let mut found = Vec::new();
    eventually(event, async || {
        let page = ok(setup.fleet.get(&path, &setup.cookie).await);
        found = page["entries"].as_array().unwrap().clone();
        found.retain(|entry| reason.is_empty() || entry["reason"] == reason);
        !found.is_empty()
    })
    .await;
    found
}

/// What `explain` says of a phone with iOS 26.2.
async fn explained(setup: &Setup, key: &str) -> Value {
    let path =
        "/api/v1/devices/explain?platform=ios&model=apple/iphone-17-pro&minOs=26.2&maxOs=26.2";
    ok(setup.guest(key, "GET", path, Value::Null).await)
}

async fn device_key(setup: &Setup, cookie: &str, name: &str) -> String {
    let body = json!({"action":"token","name":name,"host":false,"write":false,"devices":true});
    let made = ok(send(&setup.fleet, cookie, "POST", "/api/account", body).await);
    made["token"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn bookings_of_two_accounts_share_one_installation_that_outlives_the_first() {
    let setup = allowing("download-shared").await;
    let mac = Computer::join(&setup, "Studio", MARK, Policy::Bookings).await;
    let member = colleague(&setup.fleet, &setup.cookie, "developer").await;
    let other = device_key(&setup, &member, "Theirs").await;

    let ids = [booking(), booking(), booking()];
    ok(setup.ask(&ids[0], new_phone("26.2")).await);
    let receipt = installing(&setup, &ids[0]).await;
    let system = json!({"platform": "ios", "version": "26.2", "state": "installing"});
    assert_eq!(receipt["download"], system);
    assert!(!receipt.to_string().contains("Studio"), "{receipt}");
    mac.called("xcodebuild").await;
    ok(setup.ask(&ids[1], new_phone("26.2")).await);
    installing(&setup, &ids[1]).await;
    let mut theirs = new_phone("26.2");
    theirs["leaseSeconds"] = json!(60);
    let path = super::admission::path(&ids[2]);
    ok(setup.guest(&other, "POST", &path, theirs).await);
    eventually("another account's booking joins", async || {
        let seen = ok(setup.guest(&other, "GET", &path, Value::Null).await);
        seen["code"] == "component_installing"
    })
    .await;

    // Whoever gets a booking that waits learns what it waits for.
    let secret = setup.hand_over(&ids[1]).await;
    let own = super::admission::path(&ids[1]);
    let seen = ok(setup.guest(&secret, "GET", &own, Value::Null).await);
    assert_eq!(seen["download"], system, "{seen}");

    // The one that asked leaves, and the installation goes on.
    setup.cancel(&ids[0]).await;
    setup
        .seen(&ids[0], "it is over", |receipt| {
            receipt["status"] == "cancelled"
        })
        .await;
    mac.arrives(phone("iphone-17-pro", "26.2"));
    let receipt = setup.reserved(&ids[1]).await;
    assert_eq!(receipt["device"]["osVersion"], "26.2", "{receipt}");
    assert_eq!(receipt["download"]["state"], "installed", "{receipt}");
    // The only slot is taken, so the third one waits for its turn as ever.
    // This booking must go through the queue again, even if its first look at the
    // new system came too late to take the slot. It keeps the download on its receipt.
    eventually(
        "the waiting booking sees the installed system",
        async || {
            let seen = ok(setup.guest(&other, "GET", &path, Value::Null).await);
            assert_eq!(seen["status"], "pending", "{seen}");
            assert_eq!(seen["download"]["version"], "26.2", "{seen}");
            seen["code"] != "component_installing" && seen["download"]["state"] == "installed"
        },
    )
    .await;
    assert_eq!(mac.installs(), 1, "{:?}", mac.tools.calls());
    assert_eq!(mac.worker.asked(), 1);

    let asked = events(&setup, "component.requested", "booking").await;
    assert_eq!(asked.len(), 1, "{asked:?}");
    for private in ["actor", "booking", "label"] {
        assert_eq!(asked[0][private], Value::Null, "{private}: {asked:?}");
    }
    assert_eq!(asked[0]["device"], "ios-26.2");
    let waited = events(&setup, "booking.queued", "component_installing").await;
    assert_eq!(waited.len(), 3, "{waited:?}");
    let request = overview(&setup).await["requests"][0].clone();
    assert_eq!(request["origin"], "booking", "{request}");
    mac.leave().await;
    setup.stop().await;
}

#[tokio::test]
async fn nothing_is_installed_unless_the_hub_its_list_and_the_mac_allow_it() {
    let setup = Setup::new("download-switches", vec![]).await;
    let mut mac = Computer::join(&setup, "Studio", MARK, Policy::Administrators).await;
    let refused = async |missing: &str, says: &str| {
        let answer = setup.ask(&booking(), new_phone("26.2")).await;
        assert_eq!(code(&answer), (409, json!("installs_off")), "{missing}");
        let sentence = answer.json()["error"].as_str().unwrap().to_owned();
        assert!(sentence.contains(says), "{sentence}");
        let report = explained(&setup, &setup.key).await;
        let expected = json!({"platform": "ios", "version": "26.2", "macs": 1, "missing": missing});
        assert_eq!(report["downloadable"], expected, "{report}");
    };
    refused("hub", "component-installs=bookings").await;
    setup.set(&[("component-installs", "administrators")]).await;
    refused("hub", "component-installs=bookings").await;
    setup
        .set(&[("component-installs", "bookings"), ("component-ios", "18")])
        .await;
    refused("allowlist", "component-ios").await;
    setup.set(&[("component-ios", "26.2")]).await;
    refused("mac", "--component-installs bookings").await;

    mac.owner.stop().await;
    mac.owner = Computer::owner(
        &setup,
        "Desk",
        MARK,
        Policy::Bookings,
        &mac.tools,
        mac.folder.path(),
        &mac.page,
        None,
    )
    .await;
    let report = explained(&setup, &setup.key).await;
    assert_eq!(report["downloadable"]["missing"], Value::Null, "{report}");
    assert_eq!(report["downloadable"]["macs"], 1);
    let advice = report["advice"].as_str().unwrap();
    assert!(advice.contains("allowDownload"), "{advice}");
    assert!(!report.to_string().contains("Desk"), "{report}");

    // A booking that does not say so, or does not wait, starts nothing either.
    let mut silent = new_phone("26.2");
    silent["match"]["allowDownload"] = false.into();
    let answer = setup.ask(&booking(), silent).await;
    assert_eq!(code(&answer), (409, json!("system_not_installed")));
    let mut hasty = new_phone("26.2");
    hasty["waitSeconds"] = 0.into();
    let answer = setup.ask(&booking(), hasty).await;
    assert_eq!(code(&answer), (409, json!("system_not_installed")));
    // Nor does one for a system the model does not run, or that leaves the version open.
    for os in ["18.6", "26.5+"] {
        let answer = setup.ask(&booking(), new_phone(os)).await;
        assert_eq!(
            code(&answer),
            (409, json!("system_not_installed")),
            "{os}: {}",
            answer.text()
        );
    }
    for hostile in ["26.2; rm -rf /", "../26.2", "--help"] {
        let answer = setup.ask(&booking(), new_phone(hostile)).await;
        assert_eq!(answer.status, 400, "{hostile}: {}", answer.text());
    }
    assert_eq!(mac.installs(), 0, "{:?}", mac.tools.calls());
    mac.leave().await;
    setup.stop().await;
}

#[tokio::test]
async fn a_pool_can_forbid_it_and_a_token_of_another_pool_learns_of_no_mac() {
    let mut setup = allowing("download-pool").await;
    let other = device_key(&setup, &setup.cookie, "Other").await;
    let mac = Computer::join(&setup, "Studio", MARK, Policy::Bookings).await;
    let account = ok(setup.fleet.get("/api/account", &setup.cookie).await);
    let id = |name: &str| {
        let tokens = account["tokens"].as_array().unwrap();
        tokens.iter().find(|one| one["name"] == name).unwrap()["id"].clone()
    };
    std::fs::write(
        setup.fleet.state_dir.join("device-pools.json"),
        json!([{"mac": id("Studio slot"), "mode": "single_use", "tokens": [id("Device")],
            "downloads": false}])
        .to_string(),
    )
    .unwrap();
    restart(&mut setup).await;
    eventually("the Mac and the settings are back", async || {
        let seen = overview(&setup).await;
        seen["settings"]["installs"] == "bookings"
            && seen["hosts"].to_string().contains("\"bookings\"")
            && workers(&setup).await == 1
    })
    .await;
    let report = explained(&setup, &setup.key).await;
    assert_eq!(report["downloadable"]["missing"], "pool", "{report}");
    let answer = setup.ask(&booking(), new_phone("26.2")).await;
    assert_eq!(code(&answer), (409, json!("installs_off")));
    assert!(answer.text().contains("downloads"), "{}", answer.text());

    // The other token hears the same as on a hub without any Mac.
    let report = explained(&setup, &other).await;
    assert_eq!(report["downloadable"], Value::Null, "{report}");
    let mut body = new_phone("26.2");
    body["leaseSeconds"] = json!(60);
    let path = super::admission::path(&booking());
    let answer = setup.guest(&other, "POST", &path, body).await;
    assert_ne!(code(&answer).1, "installs_off", "{}", answer.text());
    assert!(!answer.text().contains("Studio"), "{}", answer.text());
    assert_eq!(mac.installs(), 0);
    mac.leave().await;
    setup.stop().await;
}

#[tokio::test]
async fn a_mac_whose_slot_is_taken_is_not_asked() {
    let setup = allowing("download-slot").await;
    let taken = Computer::join(&setup, "Studio", MARK, Policy::Bookings).await;
    let ids = [booking(), booking()];
    ok(setup.ask(&ids[0], new_phone("26.4")).await);
    setup.reserved(&ids[0]).await;
    ok(setup.ask(&ids[1], new_phone("26.2")).await);
    let receipt = setup
        .seen(&ids[1], "it waits for a slot", |receipt| {
            receipt["code"] == "held"
        })
        .await;
    assert_eq!(receipt["download"], Value::Null, "{receipt}");
    // One with a free slot is asked as soon as it is there.
    let free = Computer::join(&setup, "Desk", OTHER_MARK, Policy::Bookings).await;
    free.called("xcodebuild").await;
    free.arrives(phone("iphone-17-pro", "26.2"));
    setup.reserved(&ids[1]).await;
    assert_eq!((taken.installs(), free.installs()), (0, 1));
    taken.leave().await;
    free.leave().await;
    setup.stop().await;
}

#[tokio::test]
async fn a_device_on_another_mac_stops_both_bookings_waiting_for_the_download() {
    let setup = allowing("download-elsewhere").await;
    let mac = Computer::join(&setup, "Studio", MARK, Policy::Bookings).await;
    let ids = [booking(), booking()];
    for id in &ids {
        ok(setup.ask(id, new_phone("26.2")).await);
        installing(&setup, id).await;
    }
    mac.called("xcodebuild").await;

    // Another computer offers the device before the installer answers. One booking
    // takes it immediately and the other has to wait for it.
    let entry = phone("iphone-17-pro", "26.2");
    let there = device(&entry, "00000000-0000-0000-0000-00000000A0C8", "booted");
    let page = PageServer::start("mac").await;
    let token = host_token(&setup, "Shelf").await;
    let shelf = connect(
        &setup.fleet,
        &token,
        &page,
        Worker::keeps(vec![there]),
        None,
    )
    .await;
    let mut held = 0;
    eventually("one booking holds the other Mac's device", async || {
        for (i, id) in ids.iter().enumerate() {
            let path = super::admission::path(id);
            let receipt = ok(setup.call("GET", &path, Value::Null).await);
            if receipt["status"] == "reserved" {
                assert_eq!(receipt["download"], Value::Null, "{receipt}");
                held = i;
                return true;
            }
        }
        false
    })
    .await;
    let waiting = &ids[1 - held];
    let receipt = setup
        .seen(waiting, "queued for the device", |row| {
            row["queuePosition"] == 1
        })
        .await;
    assert_eq!(receipt["download"], Value::Null, "{receipt}");
    setup.cancel(&ids[held]).await;
    let receipt = setup.reserved(waiting).await;
    assert_eq!(receipt["download"], Value::Null, "{receipt}");
    mac.tools.go();
    shelf.stop().await;
    mac.leave().await;
    setup.stop().await;
}

#[tokio::test]
async fn nothing_is_installed_while_something_that_fits_is_only_busy() {
    let setup = allowing("download-busy").await;
    let mac = Computer::join(&setup, "Studio", MARK, Policy::Bookings).await;
    let there = phone("iphone-17-pro", "26.2");
    let there = device(&there, "00000000-0000-0000-0000-00000000A0C7", "booted");
    let page = PageServer::start("mac").await;
    let token = host_token(&setup, "Shelf").await;
    let shelf = Worker::keeps(vec![there]);
    let shelf = connect(&setup.fleet, &token, &page, shelf, None).await;
    eventually("the device is listed", async || {
        let list = ok(setup.call("GET", "/api/v1/devices", Value::Null).await);
        list["items"].as_array().unwrap().len() == 1
    })
    .await;
    let ids = [booking(), booking()];
    ok(setup.ask(&ids[0], new_phone("26.2")).await);
    setup.reserved(&ids[0]).await;
    ok(setup.ask(&ids[1], new_phone("26.2")).await);
    let receipt = setup
        .seen(&ids[1], "in line", |receipt| receipt["queuePosition"] == 1)
        .await;
    assert_eq!(receipt["download"], Value::Null, "{receipt}");
    setup.cancel(&ids[0]).await;
    setup.reserved(&ids[1]).await;
    assert_eq!(mac.installs(), 0, "{:?}", mac.tools.calls());
    shelf.stop().await;
    mac.leave().await;
    setup.stop().await;
}

#[tokio::test]
async fn each_failure_ends_the_booking_with_its_code_and_is_not_repeated_for_the_next() {
    let setup = allowing("download-failures").await;
    let mac = Computer::join(&setup, "Studio", MARK, Policy::Bookings).await;
    for (mode, os, code) in [
        ("fail", "26.1", "install_failed"),
        ("full", "26.2", "insufficient_disk"),
        ("unknown", "26.3", "component_unknown"),
    ] {
        mac.tools.mode(mode);
        let id = booking();
        ok(setup.ask(&id, new_phone(os)).await);
        let receipt = over(&setup, &id, "unavailable", code).await;
        assert_eq!(receipt["download"]["state"], "failed", "{receipt}");
        assert!(!receipt.to_string().contains("secret"), "{receipt}");
    }
    mac.tools.mode("");
    assert_eq!(mac.installs(), 3, "{:?}", mac.tools.calls());
    // It would fail again: the Mac is left alone for ten minutes, and the answer is the same.
    let id = booking();
    ok(setup.ask(&id, new_phone("26.1")).await);
    over(&setup, &id, "unavailable", "install_failed").await;
    assert_eq!(mac.installs(), 3, "{:?}", mac.tools.calls());
    mac.leave().await;
    setup.stop().await;
}

fn pixel_model() -> Loadable {
    Loadable {
        platform: "android".into(),
        model_key: "google/pixel-9".into(),
        name: "Pixel 9".into(),
        form: Some("phone".into()),
        abi: Some("arm64-v8a".into()),
        min_os: None,
        max_os: None,
    }
}

#[tokio::test]
async fn a_mac_without_any_images_can_explain_a_missing_system_without_installing_it() {
    let setup = allowing("download-empty").await;
    let page = PageServer::start("mac").await;
    let token = host_token(&setup, "Empty slot").await;
    let worker = Worker::on(MARK, vec![], vec![pixel_model()]);
    let mac = connect(&setup.fleet, &token, &page, worker, Some(PIXELS)).await;
    eventually("a worker that can make a Pixel", async || {
        let url = "/api/v1/devices/explain?platform=android&minOs=15&maxOs=15";
        let report = ok(setup.call("GET", url, Value::Null).await);
        report["downloadable"]["macs"] == 1
    })
    .await;
    let mut asked = json!({"match": {"device": "Pixel 9", "os": "api35", "create": true},
        "waitSeconds": 60});
    let refused = setup.ask(&booking(), asked.clone()).await;
    assert_eq!(code(&refused), (409, json!("system_not_installed")));
    let mut permitted = asked.clone();
    permitted["match"]["allowDownload"] = true.into();
    let off = setup.ask(&booking(), permitted).await;
    assert_eq!(code(&off), (409, json!("installs_off")));
    assert_eq!(workers(&setup).await, 0);

    // Unrelated iOS models must not turn a known Pixel into an unknown model.
    let other = Computer::join(&setup, "Desk", OTHER_MARK, Policy::Bookings).await;
    let refused = setup.ask(&booking(), asked.clone()).await;
    assert_eq!(code(&refused), (409, json!("system_not_installed")));
    asked["match"]["device"] = "No such model".into();
    let unknown = setup.ask(&booking(), asked).await;
    assert_eq!(code(&unknown), (409, json!("unknown_model")));
    assert_eq!(other.installs(), 0);
    other.leave().await;
    mac.stop().await;
    setup.stop().await;
}

#[tokio::test]
async fn an_android_image_whose_licence_nobody_accepted_ends_the_booking() {
    let setup = allowing("download-licence").await;
    let pixel = pixel_model();
    let installed = Entry {
        platform: "android".into(),
        model_key: "google/pixel-9".into(),
        name: "Pixel 9".into(),
        form: Some("phone".into()),
        os_version: "16".into(),
        abi: Some("arm64-v8a".into()),
        image: "android-36.google_apis.arm64-v8a".into(),
    };
    let worker = Arc::new(Worker::on(MARK, vec![installed], vec![pixel]));
    let policy = Policy::Bookings;
    let mac = Computer::with(&setup, "Studio", MARK, policy, worker, PIXELS, None).await;
    mac.tools.ask_licence("android-sdk-license");
    let id = booking();
    let asked = json!({"match": {"platform": "android", "device": "Pixel 9", "os": "api35",
        "create": true, "allowDownload": true}, "waitSeconds": 60});
    ok(setup.ask(&id, asked).await);
    let receipt = over(&setup, &id, "unavailable", "licence_not_accepted").await;
    assert_eq!(receipt["download"]["tag"], "google_apis", "{receipt}");
    mac.leave().await;
    setup.stop().await;
}

#[tokio::test]
async fn an_administrators_installation_is_joined_and_goes_on_after_a_wait_that_ends_first() {
    let setup = allowing("download-joined").await;
    let mac = Computer::join(&setup, "Studio", MARK, Policy::Bookings).await;
    let body = json!({"action": "install", "platform": "ios", "version": "26.2",
        "hosts": ["Studio"]});
    ok(send(&setup.fleet, &setup.cookie, "POST", "/api/components", body).await);
    mac.called("xcodebuild").await;
    let short = booking();
    let mut asked = new_phone("26.2");
    asked["waitSeconds"] = 2.into();
    ok(setup.ask(&short, asked).await);
    installing(&setup, &short).await;
    over(&setup, &short, "expired", "queue_expired").await;

    let id = booking();
    ok(setup.ask(&id, new_phone("26.2")).await);
    installing(&setup, &id).await;
    mac.arrives(phone("iphone-17-pro", "26.2"));
    setup.reserved(&id).await;
    assert_eq!(mac.installs(), 1, "{:?}", mac.tools.calls());
    let requests = overview(&setup).await["requests"].clone();
    assert_eq!(requests.as_array().unwrap().len(), 1, "{requests}");
    assert_eq!(requests[0]["origin"], "administrator");
    mac.leave().await;
    setup.stop().await;
}

#[tokio::test]
async fn one_mac_is_asked_after_the_other_and_each_only_once() {
    let setup = allowing("download-two").await;
    let first = Computer::join(&setup, "Studio", MARK, Policy::Bookings).await;
    let second = Computer::join(&setup, "Desk", OTHER_MARK, Policy::Bookings).await;
    eventually("both could make one", async || {
        explained(&setup, &setup.key).await["downloadable"]["macs"] == 2
    })
    .await;
    for mac in [&first, &second] {
        mac.tools.mode("fail");
    }
    let id = booking();
    ok(setup.ask(&id, new_phone("26.2")).await);
    over(&setup, &id, "unavailable", "install_failed").await;
    for mac in [&first, &second] {
        assert_eq!(mac.installs(), 1, "{:?}", mac.tools.calls());
    }
    first.leave().await;
    second.leave().await;
    setup.stop().await;
}

#[tokio::test]
async fn a_mac_that_goes_away_is_waited_for_whatever_it_says_when_it_is_back() {
    for (mode, status) in [("slow", "reserved"), ("slow-fail", "unavailable")] {
        let setup = allowing("download-away").await;
        let wire = Wire::to(&setup.fleet).await;
        let worker = Arc::new(Worker::on(MARK, pro(), vec![model()]));
        let policy = Policy::Bookings;
        let mac = Computer::with(&setup, "Studio", MARK, policy, worker, PHONES, Some(&wire)).await;
        mac.tools.mode(mode);
        let id = booking();
        ok(setup.ask(&id, new_phone("26.2")).await);
        installing(&setup, &id).await;
        mac.called("xcodebuild").await;
        // Another Mac that could do it as well is not asked meanwhile.
        let other = Computer::join(&setup, "Desk", OTHER_MARK, policy).await;
        other.tools.mode("fail");
        wire.cut().await;
        assert_eq!(other.installs(), 0, "{mode}");
        if mode == "slow-fail" {
            mac.tools.go();
        } else {
            mac.arrives(phone("iphone-17-pro", "26.2"));
        }
        setup
            .seen(&id, status, |receipt| receipt["status"] == status)
            .await;
        assert_eq!(mac.installs(), 1, "{:?}", mac.tools.calls());
        if status == "reserved" {
            assert_eq!(other.installs(), 0);
        }
        mac.leave().await;
        other.leave().await;
        setup.stop().await;
    }
}

#[tokio::test]
async fn a_restarted_hub_follows_what_the_mac_still_installs() {
    let mut setup = allowing("download-restart").await;
    let mac = Computer::join(&setup, "Studio", MARK, Policy::Bookings).await;
    ok(setup.ask(&booking(), new_phone("26.2")).await);
    mac.called("xcodebuild").await;
    restart(&mut setup).await;
    eventually("the Mac tells the new hub what runs", async || {
        let seen = overview(&setup).await;
        let runs = |host: &Value| host["running"][0]["component"] == "ios-26.2";
        seen["settings"]["installs"] == "bookings"
            && seen["hosts"].as_array().unwrap().iter().any(runs)
            && workers(&setup).await == 1
    })
    .await;
    let id = booking();
    ok(setup.ask(&id, new_phone("26.2")).await);
    installing(&setup, &id).await;
    mac.arrives(phone("iphone-17-pro", "26.2"));
    setup.reserved(&id).await;
    assert_eq!(mac.installs(), 1, "{:?}", mac.tools.calls());
    mac.leave().await;
    setup.stop().await;
}

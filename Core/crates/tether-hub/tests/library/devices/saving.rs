//! `save_baseline` through the real routes: who may ask, that a refusal leaves the hold alone,
//! that a save ends it, and what the receipt says until the pool reports the end, also across a
//! restart of the hub.
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;

use tether_hub_link::Connector;
use tether_hub_link::device_traits::DeviceTraits;
use tether_hub_link::protocol::{HostEvent, HostEventKind, More};

use super::admission::{Setup, booking, one, path};
use super::choices::{Hold, attach};
use super::*;

/// What a Mac that saves was asked.
#[derive(Default)]
pub(super) struct Asked {
    /// The name and the hub's id of each request.
    requests: Mutex<Vec<(String, String)>>,
    /// Refuses the next request with this sentence.
    refuse: Mutex<Option<&'static str>>,
}

impl Asked {
    pub(super) fn answer(&self, request: &Request) -> Reply {
        let text = |name: &str| request.arguments[name].as_str().unwrap().to_owned();
        assert_eq!(request.arguments.len(), 2, "a name and the hub's id");
        (self.requests.lock().unwrap()).push((text("name"), text("save")));
        match self.refuse.lock().unwrap().take() {
            Some(message) => Reply::Failed {
                message: message.into(),
            },
            None => Reply::Done {
                text: agent::SAVE_BEGAN.into(),
            },
        }
    }

    fn all(&self) -> Vec<(String, String)> {
        self.requests.lock().unwrap().clone()
    }
}

struct Lab {
    setup: Setup,
    mac: Connector,
    page: PageServer,
    token: String,
    worker: TestMac,
    asked: Arc<Asked>,
}

impl Lab {
    /// A hub with one disposable worker that saves, in a pool whose row has this `allow`.
    async fn new(name: &str, allow: Value, traits: Option<DeviceTraits>) -> Self {
        let mut setup = Setup::new(name, vec![]).await;
        let body =
            json!({"action":"token","name":"Studio","host":true,"devices":false,"write":false});
        let made = ok(send(&setup.fleet, &setup.cookie, "POST", "/api/account", body).await);
        let token = made["token"].as_str().unwrap().to_owned();
        let account = ok(setup.fleet.get("/api/account", &setup.cookie).await);
        let id = |name: &str| {
            let tokens = account["tokens"].as_array().unwrap();
            tokens.iter().find(|one| one["name"] == name).unwrap()["id"].clone()
        };
        let mut row = json!({"mac": id("Studio"), "mode": "single_use", "tokens": [id("Device")]});
        if !allow.is_null() {
            row["allow"] = allow;
        }
        std::fs::write(
            setup.fleet.state_dir.join("device-pools.json"),
            json!([row]).to_string(),
        )
        .unwrap();
        setup.fleet.restart().await;
        let asked = Arc::new(Asked::default());
        let worker = TestMac {
            disposable_android: true,
            saves: Some(asked.clone()),
            traits,
            ..Default::default()
        };
        let page = PageServer::start("mac").await;
        let mac = connect(&setup, &token, &page, &worker).await;
        Self {
            setup,
            mac,
            page,
            token,
            worker,
            asked,
        }
    }

    /// The one free device.
    async fn device(&self) -> Value {
        let list = async || {
            let path = "/api/v1/devices?platform=android";
            ok(self.setup.call("GET", path, Value::Null).await)["items"][0].clone()
        };
        eventually("the worker is free", async || list().await["busy"] == false).await;
        list().await
    }

    /// Books the device and holds it.
    async fn hold(&self, retention: Option<&str>) -> (String, Hold) {
        self.device().await;
        let id = booking();
        let mut body = json!({"match": {"platform": "android"}, "waitSeconds": 60});
        if let Some(retention) = retention {
            body["retention"] = retention.into();
        }
        ok(self.setup.ask(&id, body).await);
        let receipt = self.setup.reserved(&id).await;
        let route = attach(&id, &receipt);
        let hold = self.setup.connect(&route, &self.setup.key).await.unwrap();
        (id, hold)
    }

    fn ends(&self, name: &str, reason: &str) -> HostEvent {
        let (_, save) = self.asked.all().pop().unwrap();
        HostEvent {
            event: HostEventKind::BaselineSaveEnded,
            at: chrono::Utc::now().timestamp(),
            device: None,
            reason: Some(reason.into()),
            count: None,
            more: Some(Box::new(More {
                baseline: Some(name.into()),
                save: Some(save),
                digest: (reason == "saved").then(|| "ab".repeat(32)),
                ..Default::default()
            })),
        }
    }

    async fn receipt(&self, id: &str) -> Value {
        ok(self.setup.call("GET", &path(id), Value::Null).await)
    }

    async fn stop(self) {
        self.mac.stop().await;
        self.setup.stop().await;
    }
}

/// Connects the worker as the daemon of a disposable guest does.
async fn connect(setup: &Setup, token: &str, page: &PageServer, worker: &TestMac) -> Connector {
    setup
        .fleet
        .connect_configured(token, page, Arc::new(worker.clone()), |config| {
            config.sessions = true;
            config.reports_events = true;
        })
        .await
}

async fn ask(hold: &mut Hold, tool: &str, arguments: Value) -> Reply {
    let request = Request {
        tool: tool.into(),
        arguments: arguments.as_object().unwrap().clone(),
    };
    agent::send(hold, &request, MAX_REQUEST).await.unwrap();
    agent::receive(hold, MAX_REPLY).await.unwrap()
}

async fn save(hold: &mut Hold) -> Reply {
    ask(hold, agent::SAVE_BASELINE, json!({"name": "shop@3"})).await
}

/// The sentence a request was refused with, after which the hold still answers.
async fn refused(hold: &mut Hold, arguments: Value) -> String {
    let Reply::Failed { message } = ask(hold, agent::SAVE_BASELINE, arguments).await else {
        panic!("the save was taken");
    };
    assert!(message.starts_with(agent::SAVE_REFUSED), "{message}");
    let flow = ask(hold, "check_flow", json!({})).await;
    assert!(matches!(flow, Reply::Done { .. }), "the hold ended");
    message
}

#[tokio::test]
async fn a_save_ends_the_hold_and_the_receipt_says_how_it_ended() {
    let lab = Lab::new("save-ends", json!(["files", "baselines"]), None).await;
    eventually("the worker reports its baseline", async || {
        lab.device().await["baseline"]["version"] == 2
    })
    .await;
    let row = lab.device().await;
    assert_eq!(row["saveBaseline"], true);
    let id = booking();
    let pin = json!({"sessionId":row["sessionId"],"revision":row["revision"],
                     "filters":{"baseline":"shop@2"}});
    ok(lab.setup.ask(&id, pin.clone()).await);
    let got = lab.setup.reserved(&id).await;
    assert_eq!(got["device"]["baselineId"], "shop@2");
    let again = ok(lab.setup.ask(&id, pin).await);
    assert_eq!(again["device"]["baselineId"], "shop@2");
    let mut hold = lab
        .setup
        .connect(&attach(&id, &got), &lab.setup.key)
        .await
        .unwrap();
    assert_eq!(lab.receipt(&id).await.get("baseline"), None);

    // The Mac's own refusal reaches the caller, and leaves no trace.
    *lab.asked.refuse.lock().unwrap() = Some(agent::SAVE_NAME_TAKEN);
    let message = refused(&mut hold, json!({"name": "shop@3"})).await;
    assert_eq!(message, agent::SAVE_NAME_TAKEN);
    assert_eq!(lab.receipt(&id).await.get("baseline"), None);

    let Reply::Done { text } = save(&mut hold).await else {
        panic!("the save was refused");
    };
    assert_eq!(text, agent::SAVE_BEGAN);
    assert!(
        agent::receive::<Reply>(&mut hold, MAX_REPLY).await.is_err(),
        "the hub kept the hold"
    );
    let asked = lab.asked.all();
    assert_eq!(asked.len(), 2);
    assert_ne!(asked[0].1, asked[1].1, "each request has its own id");
    let receipt = lab.receipt(&id).await;
    assert_eq!(receipt["device"]["baselineId"], "shop@2");
    assert_eq!(
        receipt["baseline"],
        json!({"asked": "shop@3", "state": "saving"})
    );

    // The end of another version is not the end of this one.
    lab.mac.report_event(lab.ends("shop@4", "saved"));
    lab.mac.report_event(lab.ends("shop@3", "saved"));
    let done = lab
        .setup
        .seen(&id, "saved", |receipt| {
            receipt["baseline"]["state"] != "saving"
        })
        .await;
    assert_eq!(done["device"]["baselineId"], "shop@2");
    assert_eq!(
        done["baseline"],
        json!({"asked": "shop@3", "state": "saved", "digest": "ab".repeat(32)})
    );
    // The hub's own id is for the Mac.
    assert!(!done.to_string().contains(&asked[1].1));
    lab.stop().await;
}

#[tokio::test]
async fn a_save_outlives_a_restart_of_the_hub() {
    let mut lab = Lab::new("save-restart", json!(["baselines"]), None).await;
    let (id, mut hold) = lab.hold(None).await;
    assert!(matches!(save(&mut hold).await, Reply::Done { .. }));
    drop(hold);
    lab.setup.fleet.restart().await;
    let told = async |lab: &Lab| {
        let answer = lab.setup.call("GET", &path(&id), Value::Null).await;
        answer.json()["baseline"].clone()
    };
    assert_eq!(
        told(&lab).await,
        json!({"asked": "shop@3", "state": "saving"})
    );
    lab.mac.stop().await;
    lab.mac = connect(&lab.setup, &lab.token, &lab.page, &lab.worker).await;
    let failed = json!({"asked": "shop@3", "state": "failed", "reason": "not_quiet"});
    lab.mac.report_event(lab.ends("shop@3", "not_quiet"));
    eventually("the end reaches the restarted hub", async || {
        told(&lab).await == failed
    })
    .await;
    // The end is stored too. It is written after it is shown.
    let database = lab.setup.fleet.state_dir.join("hub.sqlite3");
    eventually("the end is stored", async || {
        let state: String = rusqlite::Connection::open(&database)
            .unwrap()
            .query_row("SELECT state FROM baseline_saves", [], |row| row.get(0))
            .unwrap();
        state == "failed"
    })
    .await;
    lab.setup.fleet.restart().await;
    assert_eq!(told(&lab).await, failed);
    lab.stop().await;
}

#[tokio::test]
async fn a_pool_has_to_name_saving_and_a_mac_has_to_offer_it() {
    for (name, allow) in [
        ("save-pool-silent", Value::Null),
        ("save-pool-other", json!(["files"])),
    ] {
        let lab = Lab::new(name, allow, None).await;
        assert_eq!(lab.device().await.get("saveBaseline"), None);
        let (id, mut hold) = lab.hold(None).await;
        let message = refused(&mut hold, json!({"name": "shop@3"})).await;
        assert_eq!(message, agent::SAVE_POOL);
        assert_eq!(lab.receipt(&id).await.get("baseline"), None);
        assert!(lab.asked.all().is_empty(), "the Mac was asked");
        lab.stop().await;
    }

    let mut lab = Lab::new("save-not-offered", json!(["baselines"]), None).await;
    lab.mac.stop().await;
    lab.worker.saves = None;
    lab.mac = connect(&lab.setup, &lab.token, &lab.page, &lab.worker).await;
    assert_eq!(lab.device().await.get("saveBaseline"), None);
    let (_, mut hold) = lab.hold(None).await;
    let message = refused(&mut hold, json!({"name": "shop@3"})).await;
    assert_eq!(message, agent::SAVE_NOT_OFFERED);
    lab.stop().await;
}

#[tokio::test]
async fn only_whoever_booked_the_device_can_save_it_and_names_nothing_but_the_version() {
    let lab = Lab::new("save-owner", json!(["baselines"]), None).await;
    let (_, mut hold) = lab.hold(None).await;
    for arguments in [
        json!({}),
        json!({"name": "shop"}),
        json!({"name": "../shop@3"}),
        json!({"name": 3}),
        json!({"name": "shop@3", "save": "an-id-of-my-own"}),
    ] {
        refused(&mut hold, arguments).await;
    }
    drop(hold);

    // Somebody the device was handed to.
    lab.device().await;
    let id = booking();
    let body = json!({"match": {"platform": "android"}, "waitSeconds": 60});
    ok(lab.setup.ask(&id, body).await);
    let receipt = lab.setup.reserved(&id).await;
    let secret = lab.setup.hand_over(&id).await;
    let route = attach(&id, &receipt);
    let mut hold = lab.setup.connect(&route, &secret).await.unwrap();
    refused(&mut hold, json!({"name": "shop@3"})).await;
    drop(hold);

    // A hold without a booking.
    let route = one(&lab.device().await);
    let mut hold = (lab.setup.connect(&route, &lab.setup.key).await).unwrap();
    refused(&mut hold, json!({"name": "shop@3"})).await;
    drop(hold);
    assert!(lab.asked.all().is_empty(), "the Mac was asked");
    lab.stop().await;
}

#[tokio::test]
async fn a_device_with_something_of_the_hub_or_a_promise_to_keep_nothing_is_not_saved() {
    let gone = DeviceTraits {
        retention: Some("discarded".into()),
        ..Default::default()
    };
    let lab = Lab::new("save-kept", json!(["baselines"]), Some(gone)).await;
    let (_, mut hold) = lab.hold(Some("none")).await;
    let reply = save(&mut hold).await;
    let Reply::Failed { message } = reply else {
        panic!("a device that keeps nothing was saved");
    };
    assert_eq!(message, agent::NOTHING_KEPT);
    drop(hold);

    // The hub's launch defaults, whether or not the app started.
    let file = lab.setup.fleet.state_dir.join("launch-defaults.json");
    let partial = lab.setup.fleet.state_dir.join("launch-defaults.json.new");
    let defaults = json!({"com.example.notes": {"arguments": {"mode": "demo"}}});
    std::fs::write(&partial, defaults.to_string()).unwrap();
    std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::rename(&partial, &file).unwrap();
    eventually("the hub follows the file", async || {
        let listed = lab
            .setup
            .call("GET", "/api/v1/launch-defaults", Value::Null)
            .await;
        ok(listed)["items"].as_array().unwrap().len() == 1
    })
    .await;
    let (_, mut hold) = lab.hold(None).await;
    let app = json!({"bundle_id": "com.example.notes"});
    let launched = ask(&mut hold, "launch_app", app).await;
    assert!(matches!(launched, Reply::Done { .. }));
    let message = refused(&mut hold, json!({"name": "shop@3"})).await;
    assert_eq!(message, agent::SAVE_LAUNCH_DEFAULTS);
    assert!(lab.asked.all().is_empty(), "the Mac was asked");
    drop(hold);
    lab.stop().await;
}

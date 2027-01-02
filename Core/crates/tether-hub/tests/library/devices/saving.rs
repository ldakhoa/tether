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

/// A pool can send a correction with the same event id, and an older
/// worker can report the save again under a different event id.
async fn check_save_journal(case: &str, result: &str) {
    let lab = Lab::new(case, json!(["baselines"]), None).await;
    let (id, mut hold) = lab.hold(None).await;
    assert!(matches!(save(&mut hold).await, Reply::Done { .. }));
    drop(hold);
    let event = |version: &str, reason: &str, origin: &str| {
        let mut answer = lab.ends(version, reason);
        answer.more.as_mut().unwrap().id = Some(origin.into());
        answer
    };
    lab.mac.report_event(event("shop@4", "saved", "original"));
    lab.mac.report_event(event("shop@3", result, "original"));
    lab.mac.report_event(event("shop@3", result, "original"));
    lab.mac.report_event(event("shop@3", "no_room", "late"));
    let mut different = event("shop@3", "saved", "other");
    different.more.as_mut().unwrap().digest = Some("cd".repeat(32));
    lab.mac.report_event(different);

    // Once this later event reaches the journal, every earlier answer has passed through it.
    lab.mac.report_event(HostEvent::new(
        HostEventKind::Recovered,
        chrono::Utc::now().timestamp(),
    ));
    let mut rows = Vec::new();
    eventually("the worker's events reached the journal", async || {
        let page = ok(lab
            .setup
            .fleet
            .get("/api/operations/events?lines=512", &lab.setup.cookie)
            .await);
        rows = page["entries"].as_array().unwrap().clone();
        rows.iter().any(|row| row["event"] == "device.recovered")
    })
    .await;
    let done = lab.receipt(&id).await;
    let baseline = &done["baseline"];
    assert_eq!(baseline["asked"], "shop@3");
    if result == "saved" {
        assert_eq!(baseline["state"], "saved");
        assert_eq!(baseline["digest"], "ab".repeat(32));
    } else {
        assert_eq!(baseline["state"], "failed");
        assert_eq!(baseline["reason"], result);
    }
    rows.retain(|row| row["event"] == "baseline.save_ended");
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["baseline"], "shop@3");
    assert_eq!(rows[0]["reason"], result);
    lab.stop().await;
}

#[tokio::test]
async fn save_journal_keeps_the_confirmed_version() {
    check_save_journal("save-journal", "saved").await;
}

#[tokio::test]
async fn save_journal_keeps_the_first_failure() {
    check_save_journal("save-journal-failed", "not_quiet").await;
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

/// The key stored for a booking survives the loss of its full receipt.
fn saved_request(token: &str, id: &str) -> String {
    use tether_hub::secrets::hash;
    hash(&format!("booking:{}:{id}", hash(token)))
}

#[tokio::test]
async fn save_status_after_booking_expiry_is_read_only_and_scoped_to_one_token() {
    let mut setup = Setup::new("save-status", vec![]).await;
    let other = super::refusals::token(&setup.fleet, &setup.cookie, true).await;
    let account = ok(setup.fleet.get("/api/account", &setup.cookie).await);
    let page = |id: &str, name: &str| {
        let tokens = account["tokens"].as_array().unwrap();
        let token = tokens.iter().find(|t| t["name"] == name).unwrap();
        let token_id = token["id"].as_str().unwrap();
        format!("/api/account/bookings/{id}?tokenId={token_id}")
    };

    // The default booking window is one hour. The save began much later
    // than the booking, after a long wait or a long lease.
    setup.fleet.stop().await;
    let now = chrono::Utc::now().timestamp();
    let created = now - 7200;
    let id = format!("{created}-{}", uuid::Uuid::new_v4());
    let request = saved_request(&setup.key, &id);
    let database = setup.fleet.state_dir.join("hub.sqlite3");
    {
        let db = rusqlite::Connection::open(&database).unwrap();
        db.execute(
            "INSERT INTO booking_requests(request_hash,selection_hash,created)
             VALUES(?1,'selection',?2)",
            rusqlite::params![request, created],
        )
        .unwrap();
        db.execute(
            "INSERT INTO baseline_saves(save,request,name,asked,state)
             VALUES('first',?1,'shop@3',?2,'saving')",
            rusqlite::params![request, now],
        )
        .unwrap();
    }
    setup.fleet.restart().await;
    let route = path(&id);
    let mut expected = json!({"status":"interrupted","code":"interrupted",
                              "baseline":{"asked":"shop@3","state":"saving"}});
    assert_eq!(ok(setup.call("GET", &route, Value::Null).await), expected);
    assert_eq!(
        ok(setup.fleet.get(&page(&id, "Device"), &setup.cookie).await),
        expected
    );
    let wrong = setup.guest(&other, "GET", &route, Value::Null).await;
    assert_eq!(wrong.status, StatusCode::NOT_FOUND);
    assert_eq!(
        setup
            .fleet
            .get(&page(&id, "Devices"), &setup.cookie)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    for (method, action) in [("GET", "attach"), ("POST", "cancel"), ("POST", "renew")] {
        let body = match action {
            "renew" => json!({"leaseSeconds":60}),
            _ => Value::Null,
        };
        let refused = setup.call(method, &format!("{route}/{action}"), body).await;
        assert_eq!(refused.status, StatusCode::NOT_FOUND, "{action}");
        assert_eq!(refused.json()["code"], "no_such_booking");
    }

    // The result outlasts even the database row used for booking retries.
    setup.fleet.stop().await;
    let digest = "ab".repeat(32);
    {
        let db = rusqlite::Connection::open(&database).unwrap();
        db.execute(
            "DELETE FROM booking_requests WHERE request_hash=?1",
            [&request],
        )
        .unwrap();
        db.execute(
            "UPDATE baseline_saves SET state='saved',digest=?1 WHERE save='first'",
            [&digest],
        )
        .unwrap();
    }
    setup.fleet.restart().await;
    expected["baseline"]["state"] = json!("saved");
    expected["baseline"]["digest"] = json!(digest);
    let reply = setup
        .call("GET", &format!("{route}?wait=1"), Value::Null)
        .await;
    assert_eq!(ok(reply), expected);
    let refused = setup
        .ask(&id, json!({"match":{"platform":"android"}}))
        .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(refused.json()["code"], "stale_id");
    assert_eq!(ok(setup.call("GET", &route, Value::Null).await), expected);
    setup.stop().await;
}

#[tokio::test]
async fn save_status_after_booking_expiry_requires_one_recent_result() {
    let mut setup = Setup::new("save-limits", vec![]).await;
    setup.fleet.stop().await;
    let now = chrono::Utc::now().timestamp();
    let older = || format!("{}-{}", now - 90_000, uuid::Uuid::new_v4());
    let (ordinary, expired, ambiguous) = (older(), older(), older());
    rusqlite::Connection::open(setup.fleet.state_dir.join("hub.sqlite3"))
        .unwrap()
        .execute(
            "INSERT INTO baseline_saves(save,request,name,asked,state) VALUES
             ('old',?1,'shop@1',?3-86401,'failed'),
             ('first',?2,'shop@2',?3,'saving'),
             ('second',?2,'shop@3',?3,'saving')",
            rusqlite::params![
                saved_request(&setup.key, &expired),
                saved_request(&setup.key, &ambiguous),
                now
            ],
        )
        .unwrap();
    setup.fleet.restart().await;
    for id in [ordinary, expired, ambiguous] {
        let reply = setup.call("GET", &path(&id), Value::Null).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND);
        assert_eq!(reply.json()["code"], "no_such_booking");
    }
    setup.stop().await;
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

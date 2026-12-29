//! Bookings with retention `none`, through the real routes: only a device its Mac deletes
//! afterwards is booked, no route stores anything of it, and the receipt says whether the Mac
//! confirmed the deletion.
use tether_hub_link::Connector;
use tether_hub_link::device_traits::DeviceTraits;
use tether_hub_link::protocol::{HostEvent, HostEventKind};

use super::admission::{Setup, booking, path};
use super::choices::{attach, code};
use super::*;

const DEVICE: &str = "test-emulator";

fn worker(retention: &str) -> TestMac {
    TestMac {
        disposable_android: true,
        traits: Some(DeviceTraits {
            retention: Some(retention.into()),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// Connects a worker that reports events, as the daemon of a disposable guest does.
async fn connect(setup: &Setup, name: &str, page: &PageServer, worker: TestMac) -> Connector {
    let body = json!({"action":"token","name":name,"host":true,"devices":false,"write":false});
    let token = ok(send(&setup.fleet, &setup.cookie, "POST", "/api/account", body).await);
    let token = token["token"].as_str().unwrap().to_owned();
    setup
        .fleet
        .connect_configured(&token, page, Arc::new(worker), |config| {
            config.sessions = true;
            config.reports_events = true;
        })
        .await
}

/// The Android devices in the list, once there are `count`.
async fn listed(setup: &Setup, count: usize) -> Vec<Value> {
    let list = async || {
        let path = "/api/v1/devices?platform=android";
        ok(setup.call("GET", path, Value::Null).await)["items"]
            .as_array()
            .unwrap()
            .clone()
    };
    eventually("the workers are listed", async || {
        list().await.len() == count
    })
    .await;
    list().await
}

fn asked() -> Value {
    json!({"match": {"platform": "android"}, "retention": "none", "label": "Private words",
        "runId": booking(), "waitSeconds": 60})
}

fn says(event: HostEventKind) -> HostEvent {
    HostEvent {
        event,
        at: chrono::Utc::now().timestamp(),
        device: Some(DEVICE.into()),
        reason: None,
        count: None,
        more: None,
    }
}

#[tokio::test]
async fn only_a_device_its_mac_deletes_is_booked_with_retention_none() {
    let setup = Setup::new("retention-match", vec![]).await;
    let page = PageServer::start("mac").await;
    let kept = connect(&setup, "Kept", &page, worker("kept")).await;
    let row = listed(&setup, 1).await.remove(0);
    let named = json!({"sessionId": row["sessionId"], "revision": row["revision"],
        "retention": "none"});
    assert_eq!(
        code(&setup.ask(&booking(), named).await),
        (409, json!("requirements"))
    );

    let gone = connect(&setup, "Gone", &page, worker("discarded")).await;
    let rows = listed(&setup, 2).await;
    let fits = rows.iter().find(|row| row["host"] == "Gone").unwrap();
    assert_eq!(fits["keepsNothing"], true, "{fits}");
    let id = booking();
    ok(setup.ask(&id, asked()).await);
    let receipt = setup.reserved(&id).await;
    assert_eq!(receipt["sessionId"], fits["sessionId"], "{receipt}");
    assert_eq!(receipt["retention"], "none");
    assert_eq!(receipt["deviceDeleted"], Value::Null);
    setup.cancel(&id).await;

    let mut other = asked();
    other["retention"] = "kept".into();
    assert_eq!(setup.ask(&booking(), other).await.status, 400);
    kept.stop().await;
    gone.stop().await;
    setup.stop().await;
}

#[tokio::test]
async fn nothing_of_a_device_with_retention_none_is_stored_and_its_deletion_is_confirmed() {
    let setup = Setup::new("retention-routes", vec![]).await;
    let page = PageServer::start("mac").await;
    let mac = connect(&setup, "Gone", &page, worker("discarded")).await;
    let row = listed(&setup, 1).await.remove(0);
    let session = row["sessionId"].as_str().unwrap().to_owned();
    let made = ok(send(
        &setup.fleet,
        &setup.cookie,
        "POST",
        "/api/account",
        json!({"action":"token","name":"Reporter","host":false,"write":true}),
    )
    .await);
    let writer = made["token"].as_str().unwrap().to_owned();
    let bearer = format!("Bearer {writer}");
    let post = async |route: &str, input: Value| {
        let headers = [
            ("authorization", bearer.as_str()),
            ("content-type", "application/json"),
        ];
        let fleet = &setup.fleet;
        fleet.send("POST", route, &headers, input.to_string()).await
    };

    let id = booking();
    let body = asked();
    let job = body["runId"].as_str().unwrap().to_owned();
    ok(setup.ask(&id, body).await);
    let receipt = setup.reserved(&id).await;
    // The secret for somebody else's program opens the same booking, with the same retention.
    let secret = setup.hand_over(&id).await;
    let mut hold = setup
        .connect(&attach(&id, &receipt), &secret)
        .await
        .unwrap();
    let seen = ok(setup.guest(&secret, "GET", &path(&id), Value::Null).await);
    assert_eq!(seen["retention"], "none");

    // The live view of the hold, one of a run, and one that names no run.
    for tool in [agent::SHARE, agent::ACTIVITY] {
        let request = Request {
            tool: tool.into(),
            arguments: Default::default(),
        };
        agent::send(&mut hold, &request, MAX_REQUEST).await.unwrap();
        let reply = agent::receive(&mut hold, MAX_REPLY).await.unwrap();
        let Reply::Failed { message } = reply else {
            panic!("{tool} was taken");
        };
        assert_eq!(message, agent::NOTHING_KEPT);
    }
    let run = ok(post(
        "/api/v1/runs",
        json!({"client":"test","heartbeat":true,"flows":[{"name":"Pay"}]}),
    )
    .await);
    let run = format!("/api/v1/runs/{}", run["id"].as_str().unwrap());
    let dialer = Dialer::new(HubAddress::parse(&setup.fleet.origin()).unwrap()).unwrap();
    let live = format!("{run}/watch/0");
    for route in ["/api/v1/watch", live.as_str()] {
        let refused = dialer.open(route, &writer).await;
        assert!(refused.is_err(), "{route} was opened");
    }

    // Everything of a run that could hold something of the device.
    let device = json!({"deviceId": session, "sessionId": "s"});
    let mut failed = device.clone();
    failed["errorMessage"] = "A label of the screen.".into();
    let mut result = failed.clone();
    result["status"] = "failed".into();
    result["durationMs"] = 5.into();
    for (route, body) in [
        ("device", device.clone()),
        ("flows/0/start", device),
        ("flows/0", result),
        ("flows/0/screenshot", json!({})),
        ("flows/0/video/open", json!({})),
        ("finish", failed),
    ] {
        let answer = post(&format!("{run}/{route}"), body).await;
        assert_eq!(code(&answer), (409, json!("nothing_kept")), "{route}");
    }
    ok(post(&format!("{run}/heartbeat"), json!({})).await);

    // A result sent with a list of flows, which names the device or no device at all.
    let named = json!({"status":"failed","durationMs":5,"steps":[],"deviceId":session,
        "failureMessage":"A label of the screen."});
    let mut unnamed = named.clone();
    unnamed.as_object_mut().unwrap().remove("deviceId");
    let runs = ok(setup.fleet.get("/api/v1/runs", &setup.cookie).await);
    for result in [&named, &unnamed] {
        let flows = json!([{"name":"Open"},{"name":"Pay","result":result}]);
        let answer = post("/api/v1/runs", json!({"client":"test","flows":flows})).await;
        assert_eq!(code(&answer), (409, json!("nothing_kept")));
    }
    let after = ok(setup.fleet.get("/api/v1/runs", &setup.cookie).await);
    assert_eq!(after, runs);
    let external =
        json!({"client":"test","deferredCases":true,"flows":[{"name":"External command"}]});
    let suite = ok(post("/api/v1/runs", external).await);
    let suite = format!("/api/v1/runs/{}", suite["id"].as_str().unwrap());
    let other = json!({"deviceId":"another","sessionId":"s"});
    ok(post(&format!("{suite}/flows/0/start"), other).await);
    let waiting = ok(setup.fleet.get(&suite, &setup.cookie).await);
    let flows = json!([{"name":"Open","result":unnamed},{"name":"Pay","result":named}]);
    let answer = post(&format!("{suite}/cases"), json!({"flows":flows})).await;
    assert_eq!(code(&answer), (409, json!("nothing_kept")));
    assert_eq!(
        ok(setup.fleet.get(&suite, &setup.cookie).await),
        waiting,
        "a refused list changed the run"
    );
    let kept = ok(setup.fleet.get(&run, &setup.cookie).await).to_string();
    assert!(!kept.contains(&session) && !kept.contains("A label of the screen."));

    // The release is the deletion, so it waits for the Mac's word.
    drop(hold);
    let pending = setup
        .seen(&id, "released", |receipt| !receipt["release"].is_null())
        .await;
    assert_eq!(pending["release"]["state"], "pending", "{pending}");
    assert_eq!(pending["deviceDeleted"], Value::Null);
    mac.report_event(says(HostEventKind::Retired));
    let done = setup
        .seen(&id, "deleted", |receipt| {
            !receipt["deviceDeleted"].is_null()
        })
        .await;
    assert_eq!(done["deviceDeleted"], "yes", "{done}");
    assert_eq!(done["release"]["state"], "done", "{done}");

    // What was tried after the hold is refused as well.
    let late = json!({"deviceId": session, "sessionId": "s"});
    let answer = post(&format!("{run}/device"), late).await;
    assert_eq!(code(&answer), (409, json!("nothing_kept")));

    // The history counts the booking without its label and its run.
    let database = setup.fleet.state_dir.join("hub.sqlite3");
    eventually("the booking is counted", async || {
        let database = rusqlite::Connection::open(&database).unwrap();
        database
            .query_row("SELECT count(*) FROM usage_grants", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
            == 1
    })
    .await;
    mac.stop().await;
    let folder = setup.fleet.state_dir.clone();
    for name in ["hub.sqlite3", "hub.sqlite3-wal"] {
        let bytes = std::fs::read(folder.join(name)).unwrap_or_default();
        for secret in ["Private words", job.as_str()] {
            let found = bytes.windows(secret.len()).any(|w| w == secret.as_bytes());
            assert!(!found, "{name} holds {secret}");
        }
    }
    setup.stop().await;
}

#[tokio::test]
async fn nothing_of_a_device_with_retention_none_is_stored_in_worker_usage() {
    use tether_hub_link::protocol::{More, WorkerBackend, WorkerPreparation};

    for warm in [true, false] {
        let setup = Setup::new("retention-usage", vec![]).await;
        let page = PageServer::start("mac").await;
        let generation = uuid::Uuid::new_v4().to_string();
        let probe = Arc::new(Inspection::default());
        let mut actions = worker("discarded");
        let mut rows = actions.devices().await;
        rows[0].state = if warm { "booted" } else { "shutdown" }.into();
        actions.rack = Some(Arc::new(std::sync::Mutex::new(rows)));
        actions.inspection = Some(probe.clone());
        actions.preparation = Some(WorkerPreparation {
            device: DEVICE.into(),
            generation: generation.clone(),
            backend: WorkerBackend::Avd,
            prestarted: warm,
        });
        let mac = connect(&setup, "Disposable", &page, actions).await;
        listed(&setup, 1).await;
        let id = booking();
        let body = asked();
        let run = body["runId"].as_str().unwrap().to_owned();
        ok(setup.ask(&id, body).await);
        let receipt = setup.reserved(&id).await;
        let mut hold = setup
            .connect(&attach(&id, &receipt), &setup.key)
            .await
            .unwrap();
        if !warm {
            let boot = Request {
                tool: "boot_device".into(),
                arguments: Default::default(),
            };
            agent::send(&mut hold, &boot, MAX_REQUEST).await.unwrap();
            assert!(matches!(
                agent::receive(&mut hold, MAX_REPLY).await.unwrap(),
                Reply::Done { .. }
            ));
        }
        drop(hold);
        setup
            .seen(&id, "waiting for deletion", |row| {
                row["release"]["state"] == "pending"
            })
            .await;

        let usage = async || {
            ok(setup
                .fleet
                .get("/api/operations/usage?by=outcome", &setup.cookie)
                .await)
        };
        let retired = |reported| HostEvent {
            more: Some(Box::new(More {
                id: Some(reported),
                counts: [("worker_claimed".into(), 1)].into(),
                ..Default::default()
            })),
            ..says(HostEventKind::Retired)
        };
        if !warm {
            // The cold worker replays a retirement from a previous generation
            // of this device. Wait for the journal to see it before continuing.
            mac.report_event(retired(uuid::Uuid::new_v4().to_string()));
            eventually("an earlier retirement", async || {
                usage().await["total"]["idle"]["retirements"] == 1
            })
            .await;
            let pending = ok(setup.call("GET", &path(&id), Value::Null).await);
            assert_eq!(pending["deviceDeleted"], Value::Null);
            assert_eq!(pending["release"]["state"], "pending");
            assert_eq!(usage().await["total"]["cleanup_pending"], 1);
        }
        let event = retired(generation.clone());
        mac.report_event(event.clone());
        mac.report_event(event);
        setup
            .seen(&id, "deletion notice", |row| row["deviceDeleted"] == "yes")
            .await;
        eventually(
            "one retirement per generation and one completed grant",
            async || {
                let figures = usage().await;
                let total = &figures["total"];
                total["bookings"] == 1
                    && total["idle"]["retirements"] == 1 + u64::from(!warm)
                    && total["cleanup_pending"] == 0
            },
        )
        .await;
        let figures = usage().await;
        let total = &figures["total"];
        assert_eq!(total["warm_avd_hits"], u64::from(warm));
        assert_eq!(total["cold_grants"], u64::from(!warm));
        assert_eq!(total["cold_starts"], u64::from(!warm));
        assert_eq!(total["unknown_worker_starts"], 0);
        assert_eq!(total["cleanup_confirmed"], 1);
        assert_eq!(total["cleanup_ms"]["samples"], 1);
        assert_eq!(total["release_observed"], 0);
        assert_eq!(total["idle"]["unclassified"], u64::from(!warm));
        assert!(total["idle"]["unused_ms"].is_null());
        let stats = ok(setup
            .call("GET", "/api/v1/bookings/stats?since=7d", Value::Null)
            .await);
        assert_eq!(stats["warmAvdHits"], total["warm_avd_hits"]);
        assert_eq!(stats["coldStarts"], total["cold_starts"]);
        assert_eq!(stats["cleanupMs"], total["cleanup_ms"]);
        assert_eq!(probe.claims.load(Ordering::SeqCst), 1);
        assert_eq!(probe.boots.load(Ordering::SeqCst), usize::from(!warm));
        for secret in ["Private words", run.as_str(), generation.as_str(), DEVICE] {
            assert!(!figures.to_string().contains(secret));
            assert!(!stats.to_string().contains(secret));
        }
        mac.stop().await;
        setup.stop().await;
    }
}

#[tokio::test]
async fn a_deletion_the_mac_could_not_confirm_is_said() {
    let setup = Setup::new("retention-unconfirmed", vec![]).await;
    let page = PageServer::start("mac").await;
    let mac = connect(&setup, "Gone", &page, worker("discarded")).await;
    listed(&setup, 1).await;
    let id = booking();
    ok(setup.ask(&id, asked()).await);
    let receipt = setup.reserved(&id).await;
    let hold = (setup.connect(&attach(&id, &receipt), &setup.key).await).unwrap();
    drop(hold);
    mac.report_event(says(HostEventKind::CleanupUnconfirmed));
    let done = setup
        .seen(&id, "ended", |receipt| !receipt["deviceDeleted"].is_null())
        .await;
    assert_eq!(done["deviceDeleted"], "unconfirmed", "{done}");
    assert_eq!(done["release"]["state"], "unconfirmed", "{done}");
    mac.stop().await;
    setup.stop().await;
}

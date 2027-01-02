//! The booking identifies the approved build and the private route. Neither is used on its own.
use super::admission::{Setup, booking, path};
use super::choices::attach;
use super::*;

fn pin(row: &Value, build: i64) -> Value {
    json!({"sessionId":row["sessionId"],"revision":row["revision"],"preloadBuildId":build})
}

async fn install(hold: &mut super::choices::Hold, build: i64) -> Reply {
    let request = Request {
        tool: "install_app".into(),
        arguments: Map::from_iter([("buildId".into(), build.into())]),
    };
    agent::send(hold, &request, MAX_REQUEST).await.unwrap();
    agent::receive(hold, MAX_REPLY).await.unwrap()
}

#[tokio::test]
async fn a_preload_is_checked_before_booking_and_again_after_waiting() {
    let actions = TestMac::default();
    let setup = Setup::new("preload", vec![actions.clone()]).await;
    let phone = setup.devices(1).await.remove(0);
    let android = ok(setup
        .call("GET", "/api/v1/devices?platform=android", Value::Null)
        .await)["items"][0]
        .clone();
    assert_eq!(android["metro"]["preparation"], "unavailable");
    assert_eq!(add(&setup.fleet, &setup.cookie).await["id"], 1);
    let physical = ok(super::super::upload(
        &setup.fleet,
        &setup.cookie,
        "/api/v1/builds",
        super::super::multipart("Notes.ipa", &super::super::device_ipa(), &[]),
    )
    .await);
    assert_eq!(physical["id"], 2);
    // Wrong platform, right platform but wrong target, and unknown library ID.
    for bad in [pin(&phone, 1), pin(&phone, 2), pin(&android, 999)] {
        let answer = setup.ask(&booking(), bad).await;
        assert_eq!(answer.status, StatusCode::CONFLICT);
        assert_eq!(answer.json()["code"], "requirements");
    }
    for bad in [
        pin(&android, 0),
        json!({"match":{"platform":"android"},"preloadBuildId":1}),
        json!({"sessionId":android["sessionId"],"revision":android["revision"],"preloadBuildId":null}),
        json!({"sessionId":android["sessionId"],"revision":android["revision"],"installUrl":"unapproved"}),
    ] {
        assert_eq!(
            setup.ask(&booking(), bad).await.status,
            StatusCode::BAD_REQUEST
        );
    }
    let mut stale = pin(&android, 1);
    stale["revision"] = json!("x".repeat(43));
    assert_eq!(
        setup.ask(&booking(), stale).await.status,
        StatusCode::NOT_FOUND
    );
    let active = ok(setup
        .call("GET", "/api/v1/bookings/active", Value::Null)
        .await);
    assert_eq!(active["items"], json!([]));
    assert!(!actions.held.load(Ordering::SeqCst));

    let first = booking();
    let plan = pin(&android, 1);
    let made = ok(setup.ask(&first, plan.clone()).await);
    assert_eq!(made["preloadBuildId"], 1);
    let ready = setup.reserved(&first).await;
    let secret = setup.hand_over(&first).await;
    let guest = ok(setup
        .guest(&secret, "GET", &path(&first), Value::Null)
        .await);
    assert!(guest.get("preloadBuildId").is_none());
    let retry = ok(setup.ask(&first, plan.clone()).await);
    assert_eq!(retry["preloadBuildId"], 1);
    assert_eq!(retry["attachBy"], ready["attachBy"]);
    let changed = setup.ask(&first, pin(&android, 2)).await;
    assert_eq!(changed.status, StatusCode::CONFLICT);
    assert_eq!(changed.json()["code"], "changed");
    let mut hold = setup
        .connect(&attach(&first, &ready), &setup.key)
        .await
        .unwrap();
    assert_eq!(actions.install_calls.load(Ordering::SeqCst), 0);
    // Only this explicit request asks the Mac to install the checked build.
    assert!(matches!(install(&mut hold, 1).await, Reply::Done { text } if text == "Installed"));
    assert_eq!(actions.install_calls.load(Ordering::SeqCst), 1);

    let waiting = booking();
    let mut ask = plan.clone();
    ask["waitSeconds"] = 60.into();
    ok(setup.ask(&waiting, ask).await);
    setup
        .seen(&waiting, "queued", |r| r["queuePosition"] == 1)
        .await;
    ok(send(
        &setup.fleet,
        &setup.cookie,
        "PATCH",
        "/api/v1/builds/1",
        json!({"status_label":"Done"}),
    )
    .await);
    // A lost receipt still recovers the original hold. The waiting one no longer qualifies.
    assert_eq!(ok(setup.ask(&first, plan).await)["preloadBuildId"], 1);
    drop(hold);
    let refused = setup
        .seen(&waiting, "build closed", |r| r["status"] == "unavailable")
        .await;
    assert_eq!(refused["code"], "requirements");
    assert_eq!(refused["preloadBuildId"], 1);
    assert_eq!(refused["device"], Value::Null);
    assert_eq!(actions.install_calls.load(Ordering::SeqCst), 1);
    setup.stop().await;
}

/// Ask the hub over the actual attach circuit. The general ports right survives a restriction.
async fn check_grant(hold: &mut super::choices::Hold, metro: bool) {
    let request = Request {
        tool: tether_hub_link::lease::TOOL.into(),
        arguments: Map::new(),
    };
    agent::send(hold, &request, MAX_REQUEST).await.unwrap();
    let Reply::Done { text } = agent::receive(hold, MAX_REPLY).await.unwrap() else {
        panic!("the hold did not get a private grant")
    };
    let grant: tether_hub_link::lease::Grant = serde_json::from_str(&text).unwrap();
    assert!(grant.allow.contains(&Feature::Ports));
    assert_eq!(grant.metro, metro);
}

#[tokio::test]
async fn metro_follows_the_granted_private_route_and_never_claims_a_listener() {
    use tether_hub_link::lease::port_list::PortList;

    let folder = tempfile::tempdir().unwrap();
    let host = |name: &str, metro: bool, list: Option<&str>| TestMac {
        lease_folder: Some(folder.path().join(name)),
        lease_ports: true,
        metro,
        port_list: list.map(|text| PortList::parse(text).unwrap()),
        ..Default::default()
    };
    let setup = Setup::new(
        "metro",
        vec![
            host("allowed", true, Some("8080-8081")),
            host("old", false, None),
            host("restricted", true, Some("3000")),
        ],
    )
    .await;
    let rows = setup.devices(3).await;
    for other in rows.iter().filter(|one| one["host"] != "Studio 0") {
        assert!(
            other["capabilities"]
                .as_array()
                .unwrap()
                .contains(&json!("ports"))
        );
        assert_eq!(other["metro"]["mechanism"], Value::Null);
        assert_eq!(other["metro"]["preparation"], "unavailable");
        let mut hold = setup
            .connect(&super::admission::one(other), &setup.key)
            .await
            .unwrap();
        check_grant(&mut hold, false).await;
    }
    let row = rows.iter().find(|one| one["host"] == "Studio 0").unwrap();
    let route = &row["metro"];
    assert_eq!(route["mechanism"], "reverse");
    assert_eq!(route["preparation"], "unprepared");
    assert_eq!(route["devicePort"], 8081);
    let explain = format!(
        "/api/v1/devices/explain?sessionId={}",
        row["sessionId"].as_str().unwrap()
    );
    assert_eq!(
        &ok(setup.call("GET", &explain, Value::Null).await)["items"][0]["metro"],
        route
    );
    let id = booking();
    let pin = json!({"sessionId":row["sessionId"],"revision":row["revision"]});
    let old = format!("{explain}&revision={}", "x".repeat(43));
    let stale = ok(setup.call("GET", &old, Value::Null).await);
    assert_eq!(stale["items"][0]["reason"], "stale_revision");
    assert_eq!(stale["items"][0]["metro"]["mechanism"], Value::Null);
    assert_eq!(stale["items"][0]["metro"]["preparation"], "unavailable");
    ok(setup.ask(&id, pin.clone()).await);
    let ready = setup.reserved(&id).await;
    assert_eq!(&ready["device"]["metro"], route);
    let retry = ok(setup.ask(&id, pin.clone()).await);
    assert_eq!(&retry["device"]["metro"], route);
    let secret = setup.hand_over(&id).await;
    let guest = ok(setup.guest(&secret, "GET", &path(&id), Value::Null).await);
    assert_eq!(guest["device"]["metro"]["preparation"], "unavailable");
    let mut hold = setup
        .connect(&attach(&id, &ready), &setup.key)
        .await
        .unwrap();
    let attached = setup
        .seen(&id, "attached", |r| r["status"] == "attached")
        .await;
    assert_eq!(attached["device"]["metro"]["preparation"], "check_client");
    check_grant(&mut hold, true).await;

    // The waiter must get the narrower route after the pool changes, even at the same revision.
    let waiting = booking();
    let mut ask = pin.clone();
    ask["waitSeconds"] = 60.into();
    ok(setup.ask(&waiting, ask).await);
    setup
        .seen(&waiting, "queued", |r| r["queuePosition"] == 1)
        .await;
    let tokens = ok(setup.fleet.get("/api/account", &setup.cookie).await);
    let token = |name: &str| {
        tokens["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap()["id"]
            .clone()
    };
    let policy = json!([{"mac":token("Studio 0"),"mode":"shared","tokens":[token("Device")],"limits":{"ports":[3000]}}]);
    std::fs::write(
        setup.fleet.state_dir.join("device-pools.json"),
        policy.to_string(),
    )
    .unwrap();
    eventually("the pool restricts the route", async || {
        ok(setup.call("GET", &explain, Value::Null).await)["items"][0]["metro"]["preparation"]
            == "unavailable"
    })
    .await;
    setup.cancel(&id).await;
    drop(hold);
    let cancelled = setup
        .seen(&id, "cancelled", |r| r["status"] == "cancelled")
        .await;
    assert_eq!(cancelled["device"]["metro"]["preparation"], "ended");
    let restricted = setup.reserved(&waiting).await;
    assert_eq!(restricted["revision"], row["revision"]);
    assert_eq!(restricted["device"]["metro"]["mechanism"], Value::Null);
    assert_eq!(restricted["device"]["metro"]["preparation"], "unavailable");
    let mut hold = setup
        .connect(&attach(&waiting, &restricted), &setup.key)
        .await
        .unwrap();
    check_grant(&mut hold, false).await;
    setup.cancel(&waiting).await;
    drop(hold);
    setup.stop().await;
}

/// Both Macs offer the same booted emulator. Count action attempts on either one.
async fn queued_preload(limit: &str, field: &str) {
    let rack = TestMac::default().devices().await;
    let probe = Arc::new(Inspection::default());
    let installs = Arc::new(AtomicUsize::new(0));
    let deny = Arc::new(AtomicBool::new(true));
    let mac = || TestMac {
        rack: Some(Arc::new(std::sync::Mutex::new(rack.clone()))),
        inspection: Some(probe.clone()),
        install_calls: installs.clone(),
        deny_install: deny.clone(),
        ..TestMac::default()
    };
    let setup = Setup::new(limit, vec![mac(), mac()]).await;
    tether_hub::settings::update(&setup.fleet.state, |file| {
        file.insert(limit.to_owned(), "1".to_owned());
        Ok(())
    })
    .unwrap();
    eventually("the token has one place", async || {
        ok(setup.call("GET", "/api/v1/token", Value::Null).await)["limits"][field] == 1
    })
    .await;
    // TestMac declines build 2 and accepts build 1. Close build 3 in the queue.
    for id in 1..=3 {
        assert_eq!(add(&setup.fleet, &setup.cookie).await["id"], id);
    }
    setup.devices(2).await;
    let rows = ok(setup
        .call("GET", "/api/v1/devices?platform=android", Value::Null)
        .await);
    let [first, target] = rows["items"].as_array().unwrap().as_slice() else {
        panic!("expected two emulators: {rows}");
    };
    assert_ne!(first["host"], target["host"]);
    let blocker = booking();
    ok(setup.ask(&blocker, pin(first, 2)).await);
    setup.reserved(&blocker).await;

    // The other Mac is free. Only the account limit keeps these requests in line.
    let queue = async |id: &str, row: &Value, build| {
        let mut plan = pin(row, build);
        plan["waitSeconds"] = 60.into();
        ok(setup.ask(id, plan).await);
        setup
            .seen(id, "waiting for the account", |r| {
                r["status"] == "pending"
                    && r["code"] == "account_full"
                    && r["queuePosition"].is_u64()
            })
            .await;
    };
    let stale = booking();
    let next = booking();
    queue(&stale, target, 3).await;
    queue(&next, target, 2).await;
    ok(send(
        &setup.fleet,
        &setup.cookie,
        "PATCH",
        "/api/v1/builds/3",
        json!({"status_label":"Done"}),
    )
    .await);
    setup.cancel(&blocker).await;
    let refused = setup
        .seen(&stale, "closed build", |r| r["status"] == "unavailable")
        .await;
    assert_eq!(refused["code"], "requirements");
    assert_eq!(refused["preloadBuildId"], 3);
    assert_eq!(refused["device"], Value::Null);
    assert_eq!(refused["attachBy"], Value::Null);
    let ready = setup.reserved(&next).await;
    assert_eq!(ready["preloadBuildId"], 2);
    assert_eq!(ready["sessionId"], target["sessionId"]);
    assert_eq!(ready["revision"], target["revision"]);
    assert_eq!(ready["device"]["host"], target["host"]);
    assert_eq!(probe.claims.load(Ordering::SeqCst), 0);
    assert_eq!(installs.load(Ordering::SeqCst), 0);

    // Cancelling a finished request cannot give away its successor's place.
    let route = attach(&next, &ready);
    let mut hold = setup.connect(&route, &setup.key).await.unwrap();
    setup.cancel(&stale).await;
    let last = booking();
    queue(&last, first, 1).await;
    assert_eq!(probe.claims.load(Ordering::SeqCst), 1);
    assert_eq!(installs.load(Ordering::SeqCst), 0);
    assert!(
        matches!(install(&mut hold, 2).await, Reply::Failed { message } if message == "Declined")
    );
    assert_eq!(installs.load(Ordering::SeqCst), 1);
    let waiting = ok(setup.call("GET", &path(&last), Value::Null).await);
    assert_eq!(waiting["status"], "pending");
    assert_eq!(waiting["code"], "account_full");

    // A failed preload drops its one attachment. It cannot try the install again.
    drop(hold);
    let ready = setup.reserved(&last).await;
    assert_eq!(ready["preloadBuildId"], 1);
    assert_eq!(ready["sessionId"], first["sessionId"]);
    assert_eq!(ready["revision"], first["revision"]);
    assert_eq!(ready["device"]["host"], first["host"]);
    assert!(setup.connect(&route, &setup.key).await.is_err());
    deny.store(false, Ordering::SeqCst);
    let route = attach(&last, &ready);
    let mut hold = setup.connect(&route, &setup.key).await.unwrap();
    assert!(setup.connect(&route, &setup.key).await.is_err());
    assert_eq!(installs.load(Ordering::SeqCst), 1);
    assert!(matches!(install(&mut hold, 1).await, Reply::Done { text } if text == "Installed"));

    // Even a late cancellation of the failed booking cannot free the new hold.
    setup.cancel(&next).await;
    let spare = booking();
    queue(&spare, target, 1).await;
    drop(hold);
    assert_eq!(
        setup.reserved(&spare).await["sessionId"],
        target["sessionId"]
    );
    setup.cancel(&spare).await;
    assert_eq!(probe.claims.load(Ordering::SeqCst), 2);
    assert_eq!(installs.load(Ordering::SeqCst), 2);
    setup.stop().await;
}

#[tokio::test]
async fn a_closed_preload_releases_the_account_place_to_the_next_pin() {
    queued_preload("devices-per-account", "devicesPerAccount").await;
}

#[tokio::test]
async fn a_closed_preload_releases_the_android_place_to_the_next_pin() {
    queued_preload("android-devices-per-account", "androidDevicesPerAccount").await;
}

//! What a client hears when a Mac or a platform is away, and what a token is told about itself.
use super::refusals::{Client, booking, id, limits, refused, token};
use super::*;
use tether_hub_link::refusal::Code;

const EXPLAIN: &str = "/api/v1/devices/explain";
const STATUS: &str = "/api/v1/status";
const TOKEN: &str = "/api/v1/token";

fn pinned(row: &Value) -> String {
    format!(
        "{EXPLAIN}?sessionId={}&revision={}",
        row["sessionId"].as_str().unwrap(),
        row["revision"].as_str().unwrap()
    )
}

fn select(row: &Value, wait: u64) -> Value {
    json!({"sessionId": row["sessionId"], "revision": row["revision"], "leaseSeconds": 60, "waitSeconds": wait})
}

#[tokio::test]
async fn a_mac_that_left_is_away_and_a_booking_can_wait_for_it() {
    let mut fleet = Fleet::start("away-mac").await;
    let admin = admin(&fleet).await;
    let key = token(&fleet, &admin, true).await;
    let client = Client {
        fleet: &fleet,
        bearer: format!("Bearer {key}"),
    };
    let page = PageServer::start("mac").await;
    let host = fleet.add_mac("Agents");
    let connect = async |actions: TestMac| {
        let load = crate::support::SteadyLoad::new(20, 20);
        fleet
            .connect_actions_with_load(&host, &page, Arc::new(actions), true, Some(load))
            .await
    };
    let mac = connect(TestMac::default()).await;
    let row = client.row("simulator").await;
    let mut ready = Value::Null;
    eventually("the Mac said how busy it is", async || {
        ready = ok(client.get(&pinned(&row)).await);
        ready["items"][0]["blockers"] == json!([])
    })
    .await;
    assert_eq!(ready["hosts"][0]["state"], "online");
    let counts = ok(client.get(STATUS).await);
    assert_eq!(
        counts["devices"],
        json!({"total": 2, "free": 2, "busy": 0, "unknown": 0})
    );
    mac.stop().await;

    let mut gone = Value::Null;
    eventually("the Mac is away", async || {
        gone = ok(client.get(&pinned(&row)).await);
        gone["items"][0]["reason"] == "host_offline"
    })
    .await;
    let item = &gone["items"][0];
    assert_eq!(gone["status"], "unknown");
    assert_eq!(item["blockers"][0]["code"], "host_offline");
    assert_eq!(item["blockers"][0]["retryable"], false);
    assert_eq!(item["host"], "Agents");
    let away = &gone["hosts"][0];
    assert_eq!(
        (&away["host"], &away["state"]),
        (&json!("Agents"), &json!("offline"))
    );
    assert!(away["seenAt"].is_i64());
    assert_eq!(away["capacity"], "unknown");
    let counts = ok(client.get(STATUS).await);
    assert_eq!(
        counts["hosts"],
        json!({"online": 0, "paused": 0, "offline": 1})
    );

    // Without a wait the booking is refused, and says when to look again.
    let answer = client.post(&booking(&id(0, 1)), select(&row, 0)).await;
    let sentence = "The device's Mac is not connected. Nothing was reserved.";
    refused(&answer, 503, Code::HostOffline, sentence);
    assert_eq!(answer.header("retry-after").as_deref(), Some("30"));
    assert_eq!(answer.json()["retryAfterSeconds"], 30);
    // A device the hub never listed is no more away than before.
    let unknown =
        json!({"sessionId": "A".repeat(43), "revision": row["revision"], "leaseSeconds": 60});
    let answer = client.post(&booking(&id(0, 2)), unknown).await;
    refused(
        &answer,
        404,
        Code::StaleRevision,
        "No such device revision.",
    );

    // With one it stays, and takes the same device under its new revision.
    let waits = id(0, 3);
    ok(client.post(&booking(&waits), select(&row, 300)).await);
    let receipt = client.until(&waits, "pending").await;
    assert_eq!(receipt["code"], "host_offline");
    let overview = ok(fleet.get("/api/operations/bookings", &admin).await);
    assert_eq!(overview["waiting"]["items"][0]["code"], "host_offline");
    let mac = connect(TestMac::default()).await;
    let receipt = client.until(&waits, "reserved").await;
    assert_eq!(receipt["revision"], row["revision"]);
    assert_ne!(client.row("simulator").await["revision"], row["revision"]);
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let attach = format!(
        "{}/attach?sessionId={}&revision={}",
        booking(&waits),
        row["sessionId"].as_str().unwrap(),
        row["revision"].as_str().unwrap()
    );
    let mut hold = WsByteStream::new(dial.open(&attach, &key).await.unwrap());
    assert!(matches!(
        agent::receive(&mut hold, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    assert_eq!(
        client.until(&waits, "attached").await["release"],
        Value::Null
    );
    mac.stop().await;

    // The Mac is gone with the hold, so nobody can say what became of the device. The hub hears
    // first that the hold's own connection closed, or that the Mac left.
    let mut receipt = Value::Null;
    eventually("the booking is over", async || {
        receipt = ok(client.get(&booking(&waits)).await);
        receipt["release"].is_object()
    })
    .await;
    assert!(
        matches!(
            (receipt["status"].as_str(), receipt["code"].as_str()),
            (Some("ended"), Some("hold_ended")) | (Some("unavailable"), Some("host_offline"))
        ),
        "{receipt}"
    );
    eventually("the release is unconfirmed", async || {
        ok(client.get(&booking(&waits)).await)["release"]["state"] == "unconfirmed"
    })
    .await;

    // Another device in its place is not the one the client chose.
    let other = id(0, 4);
    let row = json!({"sessionId": row["sessionId"], "revision": ok(client.get(&format!(
        "{EXPLAIN}?sessionId={}", row["sessionId"].as_str().unwrap()
    )).await)["items"][0]["revision"]});
    ok(client.post(&booking(&other), select(&row, 300)).await);
    client.until(&other, "pending").await;
    let mac = connect(TestMac {
        replaced: Arc::new(AtomicBool::new(true)),
        ..Default::default()
    })
    .await;
    assert_eq!(
        client.until(&other, "unavailable").await["code"],
        "stale_revision"
    );
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn a_named_booking_rechecks_agents_only_when_the_same_mac_returns() {
    let mut fleet = Fleet::start("away-mode").await;
    let admin = admin(&fleet).await;
    let key = token(&fleet, &admin, true).await;
    let client = Client {
        fleet: &fleet,
        bearer: format!("Bearer {key}"),
    };
    let page = PageServer::start("mac").await;
    let host = fleet.add_mac("Agents");
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let connect = async |dedicated: bool, probe: Arc<Inspection>| {
        let actions = TestMac {
            dedicated,
            inspection: Some(probe),
            ..Default::default()
        };
        fleet
            .connect_configured(&host, &page, Arc::new(actions), |config| {
                config.sessions = true
            })
            .await
    };
    let agents_only = |row: &Value| {
        row["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("agents_only"))
    };
    let mut mac = connect(true, Arc::default()).await;
    for (number, dedicated) in [(1, true), (2, false)] {
        let row = client.row("simulator").await;
        assert!(agents_only(&row));
        mac.stop().await;
        eventually("the selected Mac is away", async || {
            ok(client.get(&pinned(&row)).await)["items"][0]["reason"] == "host_offline"
        })
        .await;
        let request = id(0, number);
        let mut body = select(&row, 60);
        body["filters"] = json!({"capabilities":"agents_only"});
        ok(client.post(&booking(&request), body).await);
        assert_eq!(
            client.until(&request, "pending").await["code"],
            "host_offline"
        );

        // The same token and device return. This hub permits both modes.
        let probe = Arc::new(Inspection::default());
        probe.skip_next_open.store(!dedicated, Ordering::SeqCst);
        mac = connect(dedicated, probe.clone()).await;
        let current = client.row("simulator").await;
        assert_eq!(current["sessionId"], row["sessionId"]);
        assert_ne!(current["revision"], row["revision"]);
        assert_eq!(agents_only(&current), dedicated);
        let attach = super::choices::attach(&request, &row);
        if dedicated {
            let receipt = client.until(&request, "reserved").await;
            assert_eq!(receipt["revision"], row["revision"]);
            let mut hold = WsByteStream::new(dial.open(&attach, &key).await.unwrap());
            assert!(matches!(
                agent::receive(&mut hold, MAX_REPLY).await.unwrap(),
                Reply::Ready
            ));
            assert_eq!(probe.claims.load(Ordering::SeqCst), 1);
            ok(client
                .post(&format!("{}/cancel", booking(&request)), json!({}))
                .await);
            client.until(&request, "cancelled").await;
        } else {
            let receipt = client.until(&request, "unavailable").await;
            assert_eq!(receipt["code"], Code::Requirements.word());
            assert!(dial.open(&attach, &key).await.is_err());
            // Even an open that never reached claim would have consumed this flag.
            assert!(probe.skip_next_open.load(Ordering::SeqCst));
            assert_eq!(probe.claims.load(Ordering::SeqCst), 0);
        }
    }
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn a_platform_the_mac_lost_is_named_with_what_is_there_instead() {
    let mut fleet = Fleet::start("away-platform").await;
    let admin = admin(&fleet).await;
    let client = Client {
        fleet: &fleet,
        bearer: format!("Bearer {}", token(&fleet, &admin, true).await),
    };
    let page = PageServer::start("mac").await;
    let lost = Arc::new(AtomicBool::new(false));
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Agents"),
            &page,
            Arc::new(TestMac {
                no_android: Some(lost.clone()),
                ..Default::default()
            }),
            true,
        )
        .await;
    let row = client.row("emulator").await;
    let android = async || {
        let report = ok(client.get(&format!("{EXPLAIN}?platform=android")).await);
        let platforms = report["hosts"][0]["platforms"].as_array().unwrap();
        let mine = platforms.iter().find(|one| one["platform"] == "android");
        (mine.cloned().unwrap_or_default(), report)
    };
    eventually("Android is there", async || {
        android().await.0["available"] == true
    })
    .await;
    lost.store(true, Ordering::SeqCst);
    // The Mac reports its runtimes once a minute, and at once when it is asked to look again.
    let scan = send(
        &fleet,
        &admin,
        "POST",
        "/api/hosts/agents/rescan",
        json!({}),
    )
    .await;
    assert_eq!(scan.status, StatusCode::ACCEPTED);
    eventually("Android is gone", async || {
        android().await.0["available"] == false
    })
    .await;
    let (platform, report) = android().await;
    assert_eq!(platform["reason"], "platform_unavailable");
    assert_eq!(report["missingRuntime"], true);
    let kinds = report["available"].as_array().unwrap();
    assert!(kinds.iter().any(|kind| kind["platform"] == "iOS"));
    assert!(kinds.iter().all(|kind| kind["platform"] != "Android"));
    eventually("the emulator is away", async || {
        ok(client.get(&pinned(&row)).await)["items"][0]["reason"] == "platform_unavailable"
    })
    .await;
    let answer = client.post(&booking(&id(0, 1)), select(&row, 0)).await;
    let sentence = "The device's Mac cannot run this platform now. Nothing was reserved.";
    refused(&answer, 503, Code::PlatformUnavailable, sentence);
    // A system nobody has, on a platform the Mac runs.
    let report = ok(client
        .get(&format!("{EXPLAIN}?platform=ios&minOs=98"))
        .await);
    assert_eq!(report["missingRuntime"], true);
    lost.store(false, Ordering::SeqCst);
    let waits = id(0, 2);
    ok(client.post(&booking(&waits), select(&row, 60)).await);
    client.until(&waits, "reserved").await;
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn a_pool_hides_other_macs_and_a_revoked_token_learns_nothing() {
    let mut fleet = Fleet::start("away-pools").await;
    let admin = admin(&fleet).await;
    let key = token(&fleet, &admin, true).await;
    let add = async |name: &str| {
        let fields =
            json!({"action":"token","name":name,"host":true,"devices":false,"write":false});
        let made = ok(send(&fleet, &admin, "POST", "/api/account", fields).await);
        made["token"].as_str().unwrap().to_owned()
    };
    let (mine, other) = (add("Mine").await, add("Private Mac").await);
    let page = PageServer::start("mac").await;
    let actions = || Arc::new(TestMac::default());
    let first = fleet.connect_actions(&mine, &page, actions(), true).await;
    let second = fleet.connect_actions(&other, &page, actions(), true).await;
    let ids = async |name: &str| {
        let account = ok(fleet.get("/api/account", &admin).await);
        let tokens = account["tokens"].as_array().unwrap();
        tokens.iter().find(|token| token["name"] == name).unwrap()["id"].clone()
    };
    let device_id = ids("Devices").await;
    let pools = json!([{"mac": ids("Mine").await, "mode": "shared", "tokens": [device_id]}]);
    let path = fleet.state_dir.join("device-pools.json");
    std::fs::write(&path, pools.to_string()).unwrap();
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    fleet.restart().await;
    let client = Client {
        fleet: &fleet,
        bearer: format!("Bearer {key}"),
    };
    let row = client.row("simulator").await;
    assert_eq!(row["host"], "Mine");
    let own = ok(client.get(TOKEN).await);
    assert_eq!(own["kind"], "device");
    assert_eq!(own["label"], "Devices");
    assert_eq!(own["pools"][0]["host"], "Mine");
    assert_eq!(own["hub"]["version"], env!("CARGO_PKG_VERSION"));
    let nothing_private = async || {
        for path in [EXPLAIN, STATUS, TOKEN] {
            let said = client.get(path).await;
            assert!(said.status.is_success());
            assert!(
                !said.text().contains("Private Mac"),
                "{path}: {}",
                said.text()
            );
        }
        ok(client.get(STATUS).await)["hosts"].clone()
    };
    assert_eq!(
        nothing_private().await,
        json!({"online": 1, "paused": 0, "offline": 0})
    );
    second.stop().await;
    eventually("the other Mac is gone", async || {
        let hosts = ok(fleet.get("/api/fleet", &admin).await)["hosts"].clone();
        let hosts = hosts.as_array().unwrap().clone();
        hosts
            .iter()
            .any(|host| host["name"] == "Private Mac" && host["connected"] == false)
    })
    .await;
    assert_eq!(nothing_private().await["offline"], 0);

    // A token without device control may read about itself, and only that.
    let reports = Client {
        fleet: &fleet,
        bearer: format!("Bearer {}", token(&fleet, &admin, false).await),
    };
    let own = ok(reports.get(TOKEN).await);
    assert_eq!(
        (&own["kind"], &own["scope"]),
        (&json!("library"), &json!("library"))
    );
    let denied = "Device control is not allowed.";
    refused(&reports.get(STATUS).await, 403, Code::WrongScope, denied);

    let body = json!({"action": "revoke", "id": device_id});
    ok(send(&fleet, &admin, "POST", "/api/account", body).await);
    for path in [
        TOKEN.to_owned(),
        STATUS.to_owned(),
        EXPLAIN.to_owned(),
        pinned(&row),
    ] {
        refused(&client.get(&path).await, 403, Code::TokenRevoked, denied);
    }
    first.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn a_platform_limit_follows_the_account_across_tokens_and_shows_the_wait() {
    let mut fleet = Fleet::start("platform-slots").await;
    let admin = admin(&fleet).await;
    let key = token(&fleet, &admin, true).await;
    let fields =
        json!({"action":"token","name":"Nightly","host":false,"write":false,"devices":true});
    let second = ok(send(&fleet, &admin, "POST", "/api/account", fields).await);
    let client = Client {
        fleet: &fleet,
        bearer: format!("Bearer {key}"),
    };
    let sibling = Client {
        fleet: &fleet,
        bearer: format!("Bearer {}", second["token"].as_str().unwrap()),
    };
    let page = PageServer::start("mac").await;
    let first = fleet
        .connect_actions(
            &fleet.add_mac("First"),
            &page,
            Arc::new(TestMac::default()),
            true,
        )
        .await;
    let other = fleet
        .connect_actions(
            &fleet.add_mac("Other"),
            &page,
            Arc::new(TestMac::default()),
            true,
        )
        .await;
    let before = ok(client.get(TOKEN).await);
    for key in ["iosDevicesPerAccount", "androidDevicesPerAccount"] {
        assert_eq!(before["limits"].get(key), Some(&Value::Null));
    }
    limits(
        &fleet,
        &client,
        200,
        json!({
            "ios-devices-per-account": "1", "android-devices-per-account": "2"
        }),
    )
    .await;
    let after = ok(sibling.get(TOKEN).await);
    assert_eq!(after["limits"]["iosDevicesPerAccount"], 1);
    assert_eq!(after["limits"]["androidDevicesPerAccount"], 2);
    assert_eq!(after["limits"]["devicesPerAccount"], Value::Null);
    let row = client.row("simulator").await;
    let mut rows = Value::Null;
    eventually("both workers are ready", async || {
        rows = ok(sibling.get("/api/v1/devices").await);
        rows["items"].as_array().unwrap().len() == 4
    })
    .await;
    let target = |kind: &str| {
        rows["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["host"] != row["host"] && item["kind"] == kind)
            .unwrap()
    };
    let mut body = select(target("simulator"), 300);
    body["label"] = "Another account".into();
    let waiting = id(0, 1);
    let path = booking(&waiting);
    let nobody = Client {
        fleet: &fleet,
        bearer: format!("Bearer thub_api_{}", "A".repeat(43)),
    };
    refused(
        &nobody.post(&path, body.clone()).await,
        403,
        Code::TokenRevoked,
        "Device control is not allowed.",
    );
    refused(
        &fleet
            .send(
                "POST",
                &path,
                &[("content-type", "application/json")],
                body.to_string(),
            )
            .await,
        401,
        Code::NotSignedIn,
        "Use a device control token.",
    );
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let direct = format!("/api/v1/devices/{}", row["sessionId"].as_str().unwrap());
    let mut hold = WsByteStream::new(dial.open(&direct, &key).await.unwrap());
    assert!(matches!(
        agent::receive(&mut hold, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    ok(sibling.post(&path, body).await);
    eventually("the other token sees its limit and place", async || {
        let receipt = ok(sibling.get(&path).await);
        receipt["status"] == "pending"
            && receipt["code"] == "account_full"
            && receipt["queuePosition"] == 1
    })
    .await;
    assert_eq!(
        ok(sibling.get(&pinned(target("simulator"))).await)["items"][0]["reason"],
        "account_full"
    );
    let android = id(0, 2);
    ok(sibling
        .post(&booking(&android), select(target("emulator"), 60))
        .await);
    sibling.until(&android, "reserved").await;
    assert_eq!(ok(sibling.get(&path).await)["status"], "pending");
    ok(sibling
        .post(&format!("{}/cancel", booking(&android)), json!({}))
        .await);
    sibling.until(&android, "cancelled").await;
    drop(hold);
    let receipt = sibling.until(&waiting, "reserved").await;
    assert_eq!(receipt["sessionId"], target("simulator")["sessionId"]);
    ok(sibling.post(&format!("{path}/cancel"), json!({})).await);
    eventually("both account places are free", async || {
        let slots = &ok(client.get(STATUS).await)["slots"]["account"];
        slots["held"] == 0 && slots["waiting"] == 0
    })
    .await;
    first.stop().await;
    other.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn slots_count_what_a_token_holds_and_waits_for() {
    let mut fleet = Fleet::start("away-slots").await;
    let admin = admin(&fleet).await;
    let key = token(&fleet, &admin, true).await;
    let client = Client {
        fleet: &fleet,
        bearer: format!("Bearer {key}"),
    };
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Agents"),
            &page,
            Arc::new(TestMac::default()),
            true,
        )
        .await;
    limits(&fleet, &client, 200, json!({"devices-per-account": "3"})).await;
    let slots = async || ok(client.get(STATUS).await)["slots"].clone();
    let before = slots().await;
    assert_eq!(before["token"], json!({"held": 0, "waiting": 0, "left": 3}));
    assert_eq!(before["account"]["limit"], 3);
    let row = client.row("simulator").await;
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let path = format!("/api/v1/devices/{}", row["sessionId"].as_str().unwrap());
    let mut hold = WsByteStream::new(dial.open(&path, &key).await.unwrap());
    assert!(matches!(
        agent::receive(&mut hold, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    ok(client.post(&booking(&id(0, 1)), select(&row, 300)).await);
    eventually("one held and one waited for", async || {
        let now = slots().await;
        now["token"] == json!({"held": 1, "waiting": 1, "left": 2})
            && now["account"]["held"] == 1
            && now["account"]["waiting"] == 1
    })
    .await;
    drop(hold);
    eventually("the wait became a hold", async || {
        slots().await["token"] == json!({"held": 1, "waiting": 0, "left": 2})
    })
    .await;
    mac.stop().await;
    fleet.stop().await;
}

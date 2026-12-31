//! Behavior the device and booking routes already had, with the success and the refusal shown
//! through the real routes: what a viewer leaving does, what a hub restart does to a watch, how a
//! booking is bounded, how device filtering works and when a held read must stop.
use super::*;

async fn device_token(fleet: &Fleet, cookie: &str, name: &str) -> String {
    ok(send(
        fleet,
        cookie,
        "POST",
        "/api/account",
        json!({"action":"token","name":name,"host":false,"write":false,"devices":true}),
    )
    .await)["token"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn empty(tool: &str) -> Request {
    Request {
        tool: tool.into(),
        arguments: Default::default(),
    }
}

#[tokio::test]
async fn revoking_device_access_withholds_pending_logs_crashes_pictures_and_video() {
    let mut fleet = Fleet::start("revoked-reads").await;
    let cookie = admin(&fleet).await;
    let page = PageServer::start("mac").await;
    let probe = Arc::new(Inspection::default());
    let actions = Arc::new(TestMac {
        inspection: Some(probe.clone()),
        ..Default::default()
    });
    let mac = fleet
        .connect_actions(&fleet.add_mac("Inspector"), &page, actions.clone(), true)
        .await;
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    for (tool, arguments) in [
        ("read_logs", json!({})),
        ("list_crash_reports", json!({})),
        ("read_crash_report", json!({"latest":true})),
        ("screenshot", json!({"format":"jpeg"})),
        (agent::VIDEO_READ, json!({"seq":0})),
    ] {
        let key = device_token(&fleet, &cookie, tool).await;
        let auth = format!("Bearer {key}");
        let list = async || {
            ok(fleet
                .send(
                    "GET",
                    "/api/v1/devices?platform=ios",
                    &[("authorization", &auth)],
                    "",
                )
                .await)
        };
        eventually("device available", async || {
            list().await["items"][0]["busy"] == false
        })
        .await;
        let route = format!(
            "/api/v1/devices/{}",
            list().await["items"][0]["sessionId"].as_str().unwrap()
        );
        let mut stream = WsByteStream::new(dial.open(&route, &key).await.unwrap());
        assert!(matches!(
            agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
            Reply::Ready
        ));
        let request = Request {
            tool: tool.into(),
            arguments: arguments.as_object().unwrap().clone(),
        };

        // The same read must succeed on the same hold before revocation.
        agent::send(&mut stream, &request, MAX_REQUEST)
            .await
            .unwrap();
        let reply = agent::receive(&mut stream, MAX_REPLY).await.unwrap();
        assert!(
            match reply {
                Reply::Image { mime, data } =>
                    tool == "screenshot" && mime == "image/jpeg" && !data.is_empty(),
                Reply::VideoChunk { data } =>
                    tool == agent::VIDEO_READ && data == STANDARD.encode(b"private clip"),
                Reply::Done { text } => text == format!("private {tool}"),
                _ => false,
            },
            "{tool}"
        );

        probe.reading.store(false, Ordering::SeqCst);
        probe.stall.store(true, Ordering::SeqCst);
        agent::send(&mut stream, &request, MAX_REQUEST)
            .await
            .unwrap();
        eventually("waiting for the held read", async || {
            probe.reading.load(Ordering::SeqCst)
        })
        .await;
        let account = ok(fleet.get("/api/account", &cookie).await);
        let id = &account["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == tool)
            .unwrap()["id"];
        ok(send(
            &fleet,
            &cookie,
            "POST",
            "/api/account",
            json!({"action":"revoke","id":id}),
        )
        .await);
        probe.stall.store(false, Ordering::SeqCst);
        probe.resume_read.notify_waiters();
        let late = timeout(
            Duration::from_secs(4),
            agent::receive::<Reply>(&mut stream, MAX_REPLY),
        )
        .await
        .unwrap();
        assert!(late.is_err(), "received a late reply for {tool}");
        assert!(dial.open(&route, &key).await.is_err());
        eventually("device released", async || {
            !actions.held.load(Ordering::SeqCst)
        })
        .await;
    }
    mac.stop().await;
    fleet.stop().await;
}

/// Closes a viewer and waits for the hub's own close, so the hub has seen it leave.
async fn leave(mut viewer: tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>) {
    use futures_util::StreamExt;
    viewer.close(None).await.unwrap();
    timeout(Duration::from_secs(5), async {
        while let Some(Ok(_)) = viewer.next().await {}
    })
    .await
    .unwrap();
}

/// Reads until the viewer is told the watch ended or the hub closes the socket.
async fn until_ended(
    viewer: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
) -> &'static str {
    use futures_util::StreamExt;
    timeout(Duration::from_secs(5), async {
        loop {
            match viewer.next().await {
                Some(Ok(Message::Text(text))) if text.as_str() == r#"{"state":"ended"}"# => {
                    return "ended";
                }
                Some(Ok(Message::Text(text))) => {
                    assert!(
                        !text.contains("\"step\""),
                        "an old timeline step arrived after the end: {text}"
                    );
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return "closed",
                Some(Ok(_)) => {}
            }
        }
    })
    .await
    .unwrap()
}

/// A watch only reads a hub feed. A viewer that leaves, even before the first frame, neither
/// boots, claims nor releases the device, and a device that was already running before the agent
/// connected is watched without any boot request.
#[tokio::test]
async fn a_viewer_leaving_never_touches_a_device_that_was_already_running() {
    let mut fleet = Fleet::start("viewer-leaves").await;
    let cookie = admin(&fleet).await;
    let key = device_token(&fleet, &cookie, "Control").await;
    let auth = format!("Bearer {key}");
    let page = PageServer::start("mac").await;
    let probe = Arc::new(Inspection::default());
    let actions = Arc::new(TestMac {
        inspection: Some(probe.clone()),
        ..Default::default()
    });
    let mac = fleet
        .connect_actions(&fleet.add_mac("Agents"), &page, actions.clone(), true)
        .await;
    let list = async || {
        ok(fleet
            .send(
                "GET",
                "/api/v1/devices?platform=ios",
                &[("authorization", &auth)],
                "",
            )
            .await)
    };
    eventually("a running device is listed", async || {
        list().await["items"][0]["sessionId"].is_string()
    })
    .await;
    let device = list().await["items"][0].clone();
    // It was running before any agent asked, and nothing below starts it.
    assert_eq!(device["state"], "booted");
    assert_eq!(device["busy"], false);
    assert_eq!(probe.claims.load(Ordering::SeqCst), 0);
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let route = format!("/api/v1/devices/{}", device["sessionId"].as_str().unwrap());
    let mut stream = WsByteStream::new(dial.open(&route, &key).await.unwrap());
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    agent::send(&mut stream, &empty(agent::SHARE), MAX_REQUEST)
        .await
        .unwrap();
    let Reply::Watching { id, origin: None } =
        agent::receive(&mut stream, MAX_REPLY).await.unwrap()
    else {
        panic!("expected a new private watch")
    };
    let path = format!("/api/watch/{id}");
    // The first viewer leaves as soon as the hub says the watch is live.
    let mut leaving = fleet.socket(&path, Some(&cookie), None).await.unwrap();
    assert_eq!(
        watch_message(&mut leaving).await,
        Message::text(r#"{"state":"live"}"#)
    );
    leave(leaving).await;
    // The hold goes on: the agent still reads the device, and nothing released or started it.
    agent::send(&mut stream, &empty("query_ui_tree"), MAX_REQUEST)
        .await
        .unwrap();
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Done { text } if text.contains("Example")
    ));
    assert!(actions.held.load(Ordering::SeqCst));
    assert_eq!(list().await["items"][0]["busy"], true);
    // A later viewer joins the same live watch.
    let mut later = fleet.socket(&path, Some(&cookie), None).await.unwrap();
    assert_eq!(
        watch_message(&mut later).await,
        Message::text(r#"{"state":"live"}"#)
    );
    // Someone who is not signed in never reaches the live feed.
    assert!(fleet.socket(&path, None, None).await.is_err());
    // Only the agent ends the hold, and then every viewer is told.
    agent::send(&mut stream, &empty("disconnect_device"), MAX_REQUEST)
        .await
        .unwrap();
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Released
    ));
    assert_eq!(until_ended(&mut later).await, "ended");
    eventually("released by the agent alone", async || {
        !actions.held.load(Ordering::SeqCst)
    })
    .await;
    assert_eq!(probe.boots.load(Ordering::SeqCst), 0);
    assert_eq!(probe.claims.load(Ordering::SeqCst), 1);
    mac.stop().await;
    fleet.stop().await;
}

/// A watch and its timeline live in the hub's memory. After a restart the old link says it ended
/// and no earlier step comes back.
#[tokio::test]
async fn a_hub_restart_ends_the_watch_and_does_not_bring_back_its_timeline() {
    let mut fleet = Fleet::start("watch-restart").await;
    let cookie = admin(&fleet).await;
    let key = device_token(&fleet, &cookie, "Control").await;
    let auth = format!("Bearer {key}");
    let page = PageServer::start("mac").await;
    let actions = Arc::new(TestMac::default());
    let host = fleet.add_mac("Agents");
    let mac = fleet
        .connect_actions(&host, &page, actions.clone(), true)
        .await;
    eventually("agent ready", async || {
        ok(fleet
            .send("GET", "/api/v1/devices", &[("authorization", &auth)], "")
            .await)["items"][0]["sessionId"]
            .is_string()
    })
    .await;
    let session = ok(fleet
        .send("GET", "/api/v1/devices", &[("authorization", &auth)], "")
        .await)["items"][0]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let mut stream = WsByteStream::new(
        dial.open(&format!("/api/v1/devices/{session}"), &key)
            .await
            .unwrap(),
    );
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    let mut start = empty(agent::SHARE);
    start.arguments.insert("dashboard".into(), json!(true));
    agent::send(&mut stream, &start, MAX_REQUEST).await.unwrap();
    let Reply::Watching { id, .. } = agent::receive(&mut stream, MAX_REPLY).await.unwrap() else {
        panic!("expected a new watch")
    };
    let path = format!("/api/watch/{id}");
    let mut viewer = fleet.socket(&path, Some(&cookie), None).await.unwrap();
    assert_eq!(
        watch_message(&mut viewer).await,
        Message::text(r#"{"state":"live"}"#)
    );
    let event = json!({"direct":true,"flow":1,"step":1,"action":"tap","status":"passed"});
    agent::send(
        &mut stream,
        &json!({"tool":agent::ACTIVITY,"arguments":event}),
        MAX_REQUEST,
    )
    .await
    .unwrap();
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Done { .. }
    ));
    let update = loop {
        let message = watch_message(&mut viewer).await;
        if message.is_text() && message.to_text().unwrap().contains("\"step\"") {
            break message;
        }
    };
    assert_eq!(
        serde_json::from_str::<Value>(update.to_text().unwrap()).unwrap(),
        event
    );
    assert_eq!(
        ok(fleet.get("/api/account/live", &cookie).await)["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    fleet.restart().await;
    // The open viewer is closed or told the watch ended, never fed the old step again.
    until_ended(&mut viewer).await;
    let mut late = fleet.socket(&path, Some(&cookie), None).await.unwrap();
    assert_eq!(
        watch_message(&mut late).await,
        Message::text(r#"{"state":"ended"}"#)
    );
    assert_eq!(
        ok(fleet.get("/api/account/live", &cookie).await)["items"],
        json!([])
    );
    mac.stop().await;
    fleet.stop().await;
}

/// A booking's lease is bounded by the pool the Mac belongs to, and its wait by five minutes. A
/// create without a wait is answered at once, whether the device is free or busy.
#[tokio::test]
async fn booking_leases_are_bounded_by_the_pool_and_a_create_without_a_wait_answers_at_once() {
    let mut fleet = Fleet::start("booking-bounds").await;
    let cookie = admin(&fleet).await;
    let worker = ok(send(
        &fleet,
        &cookie,
        "POST",
        "/api/account",
        json!({"action":"token","name":"Mac","host":true,"devices":false,"write":false}),
    )
    .await)["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let allowed = device_token(&fleet, &cookie, "Allowed").await;
    let settings = ok(fleet.get("/api/account", &cookie).await);
    let id = |name: &str| {
        settings["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap()["id"]
            .clone()
    };
    std::fs::write(
        fleet.state_dir.join("device-pools.json"),
        json!([{"mac":id("Mac"),"mode":"shared","tokens":[id("Allowed")],"max_lease_seconds":30}])
            .to_string(),
    )
    .unwrap();
    fleet.restart().await;
    let page = PageServer::start("mac").await;
    let probe = Arc::new(Inspection::default());
    let mac = fleet
        .connect_actions_with_load(
            &worker,
            &page,
            Arc::new(TestMac {
                inspection: Some(probe.clone()),
                ..Default::default()
            }),
            true,
            Some(super::super::support::SteadyLoad::new(20, 20)),
        )
        .await;
    let bearer = format!("Bearer {allowed}");
    let headers = [("authorization", bearer.as_str())];
    let get = async |path: &str| fleet.send("GET", path, &headers, "").await;
    let post =
        async |path: &str, body: Value| fleet.send("POST", path, &headers, body.to_string()).await;
    let fresh = || {
        format!(
            "/api/v1/bookings/{}-{}",
            chrono::Utc::now().timestamp(),
            uuid::Uuid::new_v4()
        )
    };
    let row = async || ok(get("/api/v1/devices?platform=ios").await)["items"][0].clone();
    eventually("a device with the pool's limit", async || {
        row().await["maxLeaseSeconds"] == 30 && row().await["hostLoad"] != "unknown"
    })
    .await;
    let device = row().await;
    let session = device["sessionId"].as_str().unwrap();
    let revision = device["revision"].as_str().unwrap();
    let data = |lease: u64| json!({"sessionId":session,"revision":revision,"leaseSeconds":lease});

    // A wait is at most five minutes, and a refused request creates no booking.
    let mut long_wait = data(30);
    long_wait["waitSeconds"] = json!(301);
    let key = fresh();
    assert_eq!(
        post(&key, long_wait).await.status,
        StatusCode::BAD_REQUEST,
        "{key}"
    );
    assert_eq!(get(&key).await.status, StatusCode::NOT_FOUND);
    // A malformed id is refused.
    assert_eq!(
        post("/api/v1/bookings/not-a-booking/cancel", json!({}))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(probe.claims.load(Ordering::SeqCst), 0);

    // A free device with no wait: the reply is immediate and the booking is reserved at once.
    let first = fresh();
    let created = timeout(Duration::from_secs(10), post(&first, data(60)))
        .await
        .expect("a create without a wait must answer at once");
    let created = ok(created);
    // The request asked for a minute; the pool's thirty seconds is the ceiling the receipt names.
    assert_eq!(created["maxLeaseSeconds"], 30);
    assert_eq!(created["queuePosition"], Value::Null);
    eventually("reserved without queueing", async || {
        ok(get(&first).await)["status"] == "reserved"
    })
    .await;
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let attach = format!("{first}/attach?sessionId={session}&revision={revision}");
    let mut hold = WsByteStream::new(dial.open(&attach, &allowed).await.unwrap());
    assert!(matches!(
        agent::receive(&mut hold, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    let attached = ok(get(&first).await);
    assert_eq!(attached["status"], "attached");
    assert_eq!(attached["leaseSeconds"], 30);
    // Renewal cannot go past the pool's ceiling, whatever the request asked for.
    let renew = format!("{first}/renew");
    assert_eq!(
        post(&renew, json!({"leaseSeconds":31})).await.status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        ok(post(&renew, json!({"leaseSeconds":30})).await)["leaseSeconds"],
        30
    );

    // The device is held. A create without a wait is answered at once and ends as busy: it never
    // takes a place in a queue.
    let second = fresh();
    let waiting = ok(timeout(Duration::from_secs(10), post(&second, data(5)))
        .await
        .expect("a create on a busy device must still answer at once"));
    assert_eq!(waiting["queuePosition"], Value::Null);
    eventually("refused as busy", async || {
        ok(get(&second).await)["status"] == "busy"
    })
    .await;
    assert_eq!(ok(get(&second).await)["queuePosition"], Value::Null);
    assert_eq!(probe.claims.load(Ordering::SeqCst), 1);
    // Cancelling the holder frees the device for the next immediate booking.
    ok(post(&format!("{first}/cancel"), json!({})).await);
    eventually("device free", async || row().await["busy"] == false).await;
    let third = fresh();
    ok(post(&third, data(5)).await);
    eventually("reserved after the holder left", async || {
        ok(get(&third).await)["status"] == "reserved"
    })
    .await;
    ok(post(&format!("{third}/cancel"), json!({})).await);
    drop(hold);
    mac.stop().await;
    fleet.stop().await;
}

/// The device list and explain answer for what a script asks for. A catalog is the list: one row
/// per device with its model, OS version, state, load and revision, filtered by platform, kind,
/// model, exact or ranged OS and capabilities. A declared label, such as Play services, is
/// reported with its source, and nothing claims a device by an OS the way a claim names it.
#[tokio::test]
async fn the_device_list_and_explain_filter_by_os_platform_and_a_declared_label() {
    let mut fleet = Fleet::start("catalog-filters").await;
    let cookie = admin(&fleet).await;
    let worker = ok(send(
        &fleet,
        &cookie,
        "POST",
        "/api/account",
        json!({"action":"token","name":"Mac","host":true,"devices":false,"write":false}),
    )
    .await)["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let allowed = device_token(&fleet, &cookie, "Allowed").await;
    let other = device_token(&fleet, &cookie, "Other").await;
    let settings = ok(fleet.get("/api/account", &cookie).await);
    let id = |name: &str| {
        settings["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap()["id"]
            .clone()
    };
    let policy = fleet.state_dir.join("device-pools.json");
    let write = |profiles: Value| {
        std::fs::write(
            &policy,
            json!([{"mac":id("Mac"),"mode":"shared","tokens":[id("Allowed")],"profiles":profiles}])
                .to_string(),
        )
        .unwrap()
    };
    write(json!([]));
    fleet.restart().await;
    let page = PageServer::start("mac").await;
    let actions = Arc::new(TestMac::default());
    let mac = fleet
        .connect_actions_with_load(
            &worker,
            &page,
            actions.clone(),
            true,
            Some(super::super::support::SteadyLoad::new(20, 20)),
        )
        .await;
    let call = async |token: &str, path: &str| {
        fleet
            .send(
                "GET",
                path,
                &[("authorization", &format!("Bearer {token}"))],
                "",
            )
            .await
    };
    eventually("both devices", async || {
        let rows = ok(call(&allowed, "/api/v1/devices").await);
        rows["items"].as_array().unwrap().len() == 2 && rows["items"][0]["hostLoad"] != "unknown"
    })
    .await;
    let all = ok(call(&allowed, "/api/v1/devices").await);
    let rows = all["items"].as_array().unwrap();
    let ios = rows.iter().find(|row| row["platform"] == "iOS").unwrap();
    let android = rows
        .iter()
        .find(|row| row["platform"] == "Android")
        .unwrap();
    // One row per device, with exactly these fields and no private ones.
    let mut keys: Vec<&str> = ios
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "busy",
            "capabilities",
            "connectMs",
            "displayName",
            "favorite",
            "hidden",
            "host",
            "hostLoad",
            "hostOverLimit",
            "hostStarting",
            "kind",
            "metro",
            "model",
            "name",
            "osVersion",
            "platform",
            "revision",
            "serviceExcept",
            "serviceTier",
            "sessionId",
            "state"
        ]
    );
    // This host advertises no private Metro port. The explanation is public,
    // with no address, listener state or details of a different hold.
    for row in [ios, android] {
        assert_eq!(
            row["metro"],
            json!({
                "mechanism": null, "devicePort": 8081, "preparation": "unavailable",
                "prerequisites": ["Private reverse port 8081"],
                "next": "Choose a simulator or emulator whose hold allows reverse port 8081."
            })
        );
    }
    assert_eq!(ios["osVersion"], "26.0");
    assert_eq!(ios["state"], "booted");
    assert!(!all.to_string().contains("private-tag"));
    let names = |value: Value| -> Vec<String> {
        value["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["platform"].as_str().unwrap().to_owned())
            .collect()
    };
    let list = async |query: &str| ok(call(&allowed, &format!("/api/v1/devices?{query}")).await);
    assert_eq!(names(list("platform=android").await), ["Android"]);
    assert_eq!(names(list("kind=emulator").await), ["Android"]);
    // An exact OS version is the same number as both ends.
    assert_eq!(names(list("platform=ios&minOs=26&maxOs=26").await), ["iOS"]);
    assert_eq!(
        list("platform=ios&minOs=26.1&maxOs=26.1").await["items"],
        json!([])
    );
    assert_eq!(
        names(list("model=Phone+%2B+Pro&capabilities=ui_tree").await),
        ["iOS"]
    );
    assert_eq!(
        list("platform=ios&capabilities=foldable").await["items"],
        json!([])
    );
    // Another token's pool sees none of it.
    assert_eq!(
        ok(call(&other, "/api/v1/devices").await)["items"],
        json!([])
    );

    // Fleet never picks an OS when a device is claimed. The claim names a device and its
    // revision, and a version in the query is refused before anything is dispatched.
    let session = ios["sessionId"].as_str().unwrap().to_owned();
    let revision = ios["revision"].as_str().unwrap().to_owned();
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    for query in [
        format!("revision={revision}&minOs=99"),
        format!("revision={revision}&osVersion=26.0"),
    ] {
        assert!(
            dial.open(&format!("/api/v1/devices/{session}?{query}"), &allowed)
                .await
                .is_err(),
            "{query}"
        );
    }
    assert!(!actions.held.load(Ordering::SeqCst));
    // The same claim without a version is accepted, so the version is what was refused.
    let mut claim = WsByteStream::new(
        dial.open(
            &format!("/api/v1/devices/{session}?revision={revision}"),
            &allowed,
        )
        .await
        .unwrap(),
    );
    assert!(matches!(
        agent::receive(&mut claim, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    agent::send(&mut claim, &empty("disconnect_device"), MAX_REQUEST)
        .await
        .unwrap();
    assert!(matches!(
        agent::receive(&mut claim, MAX_REPLY).await.unwrap(),
        Reply::Released
    ));
    eventually("released", async || !actions.held.load(Ordering::SeqCst)).await;

    // An operator's declaration is the only source for a label such as Play services, and the
    // reply names it. A device with no declaration is unknown, not a match.
    let android_session = android["sessionId"].as_str().unwrap().to_owned();
    write(
        json!([{"session_id":session,"model":"Phone + Pro","os_version":"26.0",
        "traits":"form=phone,play_services=yes"}]),
    );
    mac.stop().await;
    fleet.restart().await;
    let mac = fleet
        .connect_actions_with_load(
            &worker,
            &page,
            actions.clone(),
            true,
            Some(super::super::support::SteadyLoad::new(20, 20)),
        )
        .await;
    let call = async |token: &str, path: &str| {
        fleet
            .send(
                "GET",
                path,
                &[("authorization", &format!("Bearer {token}"))],
                "",
            )
            .await
    };
    let explain = async |token: &str, query: &str| {
        ok(call(token, &format!("/api/v1/devices/explain?{query}")).await)
    };
    eventually("declared label on a device with a known load", async || {
        explain(
            &allowed,
            &format!("sessionId={session}&require=play_services=yes"),
        )
        .await["status"]
            == "ready"
    })
    .await;
    let ready = explain(
        &allowed,
        &format!("sessionId={session}&require=play_services=yes"),
    )
    .await;
    assert_eq!(ready["status"], "ready");
    assert_eq!(
        ready["items"][0]["requirements"]["play_services"],
        json!({"actual":"yes","source":"operator"})
    );
    assert_eq!(ready["items"][0]["sessionId"], session);
    // The Mac reconnected, so the device has a new revision: an old one is stale, not equal.
    assert_ne!(ready["items"][0]["revision"], revision);
    let wrong = explain(
        &allowed,
        &format!("sessionId={session}&require=play_services=no"),
    )
    .await;
    assert_eq!(wrong["status"], "incompatible");
    assert_eq!(wrong["items"][0]["missing"], json!(["play_services"]));
    let undeclared = explain(
        &allowed,
        &format!("sessionId={android_session}&require=play_services=yes"),
    )
    .await;
    assert_eq!(undeclared["status"], "unknown");
    assert_eq!(undeclared["items"][0]["unknown"], json!(["play_services"]));
    assert_eq!(
        explain(
            &other,
            &format!("sessionId={session}&require=play_services=yes")
        )
        .await["items"],
        json!([])
    );
    mac.stop().await;
    fleet.stop().await;
}

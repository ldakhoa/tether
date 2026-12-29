//! A connector with the same credential and device ID gets a new revision.
//! Replace it at specific provider barriers, without relying on network sleeps.
use super::*;

async fn fixture(name: &str) -> (Fleet, String) {
    let fleet = Fleet::start(name).await;
    let cookie = admin(&fleet).await;
    let device = ok(send(
        &fleet,
        &cookie,
        "POST",
        "/api/account",
        json!({"action":"token","name":"Control","host":false,"write":false,"devices":true}),
    )
    .await);
    (fleet, device["token"].as_str().unwrap().to_owned())
}

#[tokio::test]
async fn replacing_the_mac_during_capture_rejects_the_old_screenshot() {
    replace_inspector("screenshot", false).await;
}

#[tokio::test]
async fn replacing_the_mac_during_inspection_rejects_the_old_tree() {
    replace_inspector("ui-tree", false).await;
}

#[tokio::test]
async fn replacing_the_mac_during_release_rejects_the_buffered_screenshot() {
    replace_inspector("screenshot", true).await;
}

async fn replace_inspector(operation: &str, releasing: bool) {
    let (mut fleet, control) = fixture(&format!("replace-inspector-{operation}-{releasing}")).await;
    let bearer = format!("Bearer {control}");
    let headers = [("authorization", bearer.as_str())];
    let get = async |path: &str| fleet.send("GET", path, &headers, "").await;
    let row = async || ok(get("/api/v1/devices?platform=ios").await)["items"][0].clone();
    let page = PageServer::start("mac").await;
    let token = fleet.add_mac("Inspector");
    let probe = Arc::new(Inspection::default());
    let actions = Arc::new(TestMac {
        inspection: Some(probe.clone()),
        ..Default::default()
    });
    probe.stall.store(!releasing, Ordering::SeqCst);
    actions.retire_on_release.store(releasing, Ordering::SeqCst);
    let first = fleet
        .connect_actions(&token, &page, actions.clone(), true)
        .await;
    eventually("initial simulator", async || row().await["busy"] == false).await;
    let original = row().await;
    let route = format!(
        "/api/v1/sessions/{}/{operation}",
        original["sessionId"].as_str().unwrap()
    );
    let successor = Arc::new(Inspection::default());
    let replace = async {
        eventually("blocked inspection", async || {
            if releasing {
                actions.retired.load(Ordering::SeqCst)
            } else {
                probe.reading.load(Ordering::SeqCst)
            }
        })
        .await;
        assert!(actions.held.load(Ordering::SeqCst));
        let second = fleet
            .connect_actions(
                &token,
                &page,
                Arc::new(TestMac {
                    inspection: Some(successor.clone()),
                    ..Default::default()
                }),
                true,
            )
            .await;
        // The same account, host and local device ID must not make an old
        // reply valid. Allow the retired operation to finish only now.
        probe.resume_read.notify_one();
        actions.resume_release.notify_one();
        second
    };
    let (old, second) = tokio::join!(get(&route), replace);
    assert_eq!(old.status, StatusCode::BAD_GATEWAY);
    assert!(old.text().contains("The device connection ended."));
    assert!(!old.body.starts_with(b"\x89PNG"));
    assert_eq!(probe.claims.load(Ordering::SeqCst), 1);
    assert_eq!(successor.claims.load(Ordering::SeqCst), 0);
    first.stop().await;
    eventually("independent new simulator revision", async || {
        let current = row().await;
        current["sessionId"] == original["sessionId"]
            && current["revision"].is_string()
            && current["revision"] != original["revision"]
            && current["busy"] == false
    })
    .await;
    let fresh = get(&route).await;
    assert_eq!(fresh.status, StatusCode::OK);
    if operation == "screenshot" {
        assert_eq!(fresh.body, crate::png());
    } else {
        assert_eq!(fresh.json()["elements"][0]["label"], "Example");
    }
    assert_eq!(successor.claims.load(Ordering::SeqCst), 1);
    second.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn replacing_the_mac_during_boot_does_not_replay_or_interrupt_the_successor() {
    let (mut fleet, control) = fixture("replaced-boot").await;
    let bearer = format!("Bearer {control}");
    let row = async || {
        ok(fleet
            .send(
                "GET",
                "/api/v1/devices?platform=android",
                &[("authorization", &bearer)],
                "",
            )
            .await)["items"][0]
            .clone()
    };
    let page = PageServer::start("mac").await;
    let token = fleet.add_mac("Boot Mac");
    let connect = async |probe: Arc<Inspection>| {
        probe.stall.store(true, Ordering::SeqCst);
        let mac = Arc::new(TestMac {
            inspection: Some(probe),
            ..Default::default()
        });
        fleet.connect_actions(&token, &page, mac, true).await
    };
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let boot = async |path: &str| {
        let mut stream = WsByteStream::new(dial.open(path, &control).await.unwrap());
        assert!(matches!(
            agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
            Reply::Ready
        ));
        agent::send(
            &mut stream,
            &json!({"tool":"boot_device","arguments":{}}),
            MAX_REQUEST,
        )
        .await
        .unwrap();
        stream
    };
    let first = Arc::new(Inspection::default());
    let old_mac = connect(first.clone()).await;
    eventually("cold device", async || row().await["state"] == "shutdown").await;
    let old = row().await;
    let id = old["sessionId"].as_str().unwrap();
    let path = |row: &Value| {
        format!(
            "/api/v1/devices/{id}?revision={}",
            row["revision"].as_str().unwrap()
        )
    };
    let mut pending = boot(&path(&old)).await;
    eventually("original boot dispatched", async || {
        first.reading.load(Ordering::SeqCst)
    })
    .await;
    let second = Arc::new(Inspection::default());
    let new_mac = connect(second.clone()).await;
    eventually("new Mac registration", async || {
        let fresh = row().await;
        fresh["sessionId"] == id && fresh["revision"] != old["revision"] && fresh["busy"] == false
    })
    .await;
    assert!(dial.open(&path(&old), &control).await.is_err());
    assert_eq!(second.claims.load(Ordering::SeqCst), 0);
    let mut current = boot(&path(&row().await)).await;
    eventually("explicit new boot", async || {
        second.reading.load(Ordering::SeqCst)
    })
    .await;
    first.resume_read.notify_one();
    let interrupted = timeout(
        Duration::from_secs(3),
        agent::receive::<Reply>(&mut pending, MAX_REPLY),
    )
    .await
    .expect("the old connection must close before the provider boot deadline");
    assert!(interrupted.is_err());
    old_mac.stop().await;
    assert_eq!(row().await["busy"], true);
    second.resume_read.notify_one();
    assert!(matches!(
        agent::receive(&mut current, MAX_REPLY).await.unwrap(),
        Reply::Done { text } if text == "Started"
    ));
    agent::send(
        &mut current,
        &json!({"tool":"disconnect_device","arguments":{}}),
        MAX_REQUEST,
    )
    .await
    .unwrap();
    assert!(matches!(
        agent::receive(&mut current, MAX_REPLY).await.unwrap(),
        Reply::Released
    ));
    eventually("released successor", async || row().await["busy"] == false).await;
    assert_eq!(first.boots.load(Ordering::SeqCst), 1);
    assert_eq!(second.boots.load(Ordering::SeqCst), 1);
    new_mac.stop().await;
    fleet.stop().await;
}

/// A booking that holds a device when the hub stops leaves its usage row behind.
#[tokio::test]
async fn a_booking_held_as_the_hub_stops_is_in_the_usage_after_the_restart() {
    let (mut fleet, control) = fixture("booking-at-stop").await;
    let bearer = format!("Bearer {control}");
    let headers = [("authorization", bearer.as_str())];
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Worker"),
            &page,
            Arc::new(TestMac {
                inspection: Some(Arc::new(Inspection::default())),
                ..Default::default()
            }),
            true,
        )
        .await;
    let devices = async || {
        ok(fleet
            .send("GET", "/api/v1/devices?platform=ios", &headers, "")
            .await)["items"][0]
            .clone()
    };
    eventually("available device", async || {
        devices().await["busy"] == false
    })
    .await;
    let device = devices().await;
    let path = format!(
        "/api/v1/bookings/{}-{}",
        chrono::Utc::now().timestamp(),
        uuid::Uuid::new_v4()
    );
    let body = json!({"sessionId": device["sessionId"], "revision": device["revision"],
                      "leaseSeconds": 30});
    ok(fleet.send("POST", &path, &headers, body.to_string()).await);
    eventually("reserved", async || {
        ok(fleet.send("GET", &path, &headers, "").await)["status"] == "reserved"
    })
    .await;
    fleet.restart().await;
    let stats = ok(fleet
        .send("GET", "/api/v1/bookings/stats?since=24h", &headers, "")
        .await);
    assert_eq!(stats["grants"], 1, "{stats}");
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn lost_booking_reply_keeps_one_deadline_and_only_one_attach() {
    let (mut fleet, control) = fixture("recover-booking").await;
    let bearer = format!("Bearer {control}");
    let headers = [("authorization", bearer.as_str())];
    let page = PageServer::start("mac").await;
    let probe = Arc::new(Inspection::default());
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Worker"),
            &page,
            Arc::new(TestMac {
                inspection: Some(probe.clone()),
                ..Default::default()
            }),
            true,
        )
        .await;
    let get = async |path: &str| fleet.send("GET", path, &headers, "").await;
    let row = async || ok(get("/api/v1/devices?platform=ios").await)["items"][0].clone();
    eventually("available device", async || row().await["busy"] == false).await;
    let device = row().await;
    let id = device["sessionId"].as_str().unwrap();
    let rev = device["revision"].as_str().unwrap();
    let key = format!(
        "{}-{}",
        chrono::Utc::now().timestamp(),
        uuid::Uuid::new_v4()
    );
    let path = format!("/api/v1/bookings/{key}");
    let data = json!({"sessionId":id,"revision":rev,"leaseSeconds":30,"maxLeaseSeconds":60});
    let post =
        async |path: &str, body: Value| fleet.send("POST", path, &headers, body.to_string()).await;
    let duplicate =
        format!(r#"{{"sessionId":"{id}","revision":"{rev}","leaseSeconds":1,"leaseSeconds":30}}"#);
    assert_eq!(
        fleet.send("POST", &path, &headers, duplicate).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(get(&path).await.status, StatusCode::NOT_FOUND);
    // Keep the connection open until a second one sees the change, then drop it unread.
    let unread = async |route: &str, data: &Value| {
        let mut socket = tokio::net::TcpStream::connect(fleet.address).await.unwrap();
        let body = data.to_string();
        let request = format!(
            "POST {route} HTTP/1.1\r\nHost: {}\r\nAuthorization: {bearer}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            fleet.host(),
            body.len()
        );
        socket.write_all(request.as_bytes()).await.unwrap();
        socket
    };
    // The second connection knows only the request ID.
    let sent = chrono::Utc::now().timestamp();
    let lost = unread(&path, &data).await;
    eventually("creation accepted", async || {
        get(&path).await.status == StatusCode::OK
    })
    .await;
    drop(lost);
    eventually("reserved", async || {
        ok(get(&path).await)["status"] == "reserved"
    })
    .await;
    let saved = ok(get(&path).await);
    let reserved_by = chrono::Utc::now().timestamp();
    let deadline = saved["attachBy"].as_i64().unwrap();
    assert!((sent + 15..=reserved_by + 15).contains(&deadline));
    let repeat = ok(post(&path, data.clone()).await);
    assert_eq!(repeat["sessionId"], id);
    assert_eq!(repeat["revision"], rev);
    assert_eq!(repeat["attachBy"], saved["attachBy"]);
    assert!(repeat["queueMs"].is_number());
    let other = format!(
        "/api/v1/bookings/{}-{}",
        chrono::Utc::now().timestamp(),
        uuid::Uuid::new_v4()
    );
    let mut pending = data.clone();
    pending["waitSeconds"] = json!(1);
    ok(post(&other, pending).await);
    eventually("first waiting ticket", async || {
        ok(get(&other).await)["queuePosition"] == 1
    })
    .await;
    // Waiting for a receipt must never extend the owner's attachment
    // deadline, create another queue ticket or dispatch to the Mac.
    for bad in [
        "wait=0",
        "wait=6",
        "wait=1&wait=2",
        "wait=-1",
        "wait=01",
        "wait",
    ] {
        assert_eq!(
            get(&format!("{other}?{bad}")).await.status,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        post(&format!("{other}?wait=1"), data.clone()).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        ok(get(&format!("{other}?wait=4")).await)["status"],
        "expired"
    );
    assert_eq!(
        ok(get(&format!("{path}?wait=5")).await)["attachBy"],
        saved["attachBy"]
    );
    eventually("queue expired", async || {
        ok(get(&other).await)["status"] == "expired"
    })
    .await;
    // A retry in a later second cannot buy back the time spent waiting.
    let later = ok(post(&path, data.clone()).await);
    assert_eq!(later["status"], "reserved");
    assert_eq!(later["attachBy"], saved["attachBy"]);
    assert_eq!(probe.claims.load(Ordering::SeqCst), 0);
    let queued = format!(
        "/api/v1/bookings/{}-{}",
        chrono::Utc::now().timestamp(),
        uuid::Uuid::new_v4()
    );
    let mut another = data.clone();
    another["waitSeconds"] = json!(10);
    ok(post(&queued, another.clone()).await);
    let wait = format!("{queued}?wait=5");
    {
        let first = get(&wait);
        let second = get(&wait);
        tokio::pin!(first, second);
        let (refused, remaining) = tokio::select! {
            reply = &mut first => (reply, second),
            reply = &mut second => (reply, first),
        };
        assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(ok(get(&queued).await)["queuePosition"], 1);
        assert_eq!(ok(post(&queued, another).await)["queuePosition"], 1);
        ok(post(&format!("{queued}/cancel"), json!({})).await);
        assert_eq!(ok(remaining.await)["status"], "cancelled");
    }
    assert_eq!(probe.claims.load(Ordering::SeqCst), 0);
    let mut changed = data.clone();
    changed["leaseSeconds"] = json!(60);
    assert_eq!(post(&path, changed).await.status, StatusCode::CONFLICT);
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let attach = format!("{path}/attach?sessionId={id}&revision={rev}");
    let mut stream = WsByteStream::new(dial.open(&attach, &control).await.unwrap());
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    assert!(dial.open(&attach, &control).await.is_err());
    let connected = ok(get(&path).await);
    assert!(connected["attachMs"].is_number());
    eprintln!(
        "synthetic booking queueMs={} attachMs={}",
        connected["queueMs"], connected["attachMs"]
    );
    assert_eq!(probe.claims.load(Ordering::SeqCst), 1);
    let renew = format!("{path}/renew");
    let total = json!({"leaseSeconds":60});
    let lost = unread(&renew, &total).await;
    eventually("renewal recorded", async || {
        ok(get(&path).await)["leaseSeconds"] == 60
    })
    .await;
    drop(lost);
    let renewed = ok(get(&path).await);
    assert_eq!(
        ok(post(&renew, total).await)["expiresAt"],
        renewed["expiresAt"]
    );
    let cancel = format!("{path}/cancel");
    let lost = unread(&cancel, &json!({})).await;
    eventually("released", async || {
        ok(get(&path).await)["status"] == "cancelled" && row().await["busy"] == false
    })
    .await;
    drop(lost);
    assert_eq!(ok(post(&cancel, json!({})).await)["status"], "cancelled");
    assert_eq!(ok(post(&path, data.clone()).await)["status"], "cancelled");
    assert_eq!(probe.claims.load(Ordering::SeqCst), 1);

    let short = format!(
        "/api/v1/bookings/{}-{}",
        chrono::Utc::now().timestamp(),
        uuid::Uuid::new_v4()
    );
    let mut limited = data;
    limited["leaseSeconds"] = json!(1);
    limited["maxLeaseSeconds"] = json!(3);
    let renew = format!("{short}/renew");
    ok(post(&short, limited.clone()).await);
    eventually("short lease reserved", async || {
        ok(get(&short).await)["status"] == "reserved"
    })
    .await;
    assert_eq!(
        post(&renew, json!({"leaseSeconds":3})).await.status,
        StatusCode::CONFLICT
    );
    let attach = format!("{short}/attach?sessionId={id}&revision={rev}");
    let mut active = WsByteStream::new(dial.open(&attach, &control).await.unwrap());
    assert!(matches!(
        agent::receive(&mut active, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    for seconds in [0, 4] {
        assert!(
            !post(&renew, json!({"leaseSeconds":seconds}))
                .await
                .status
                .is_success()
        );
    }
    let extended = ok(post(&renew, json!({"leaseSeconds":3})).await);
    assert_eq!(extended["leaseSeconds"], 3);
    let expires = extended["expiresAt"].as_i64().unwrap();
    sleep(Duration::from_millis(1200)).await;
    assert_eq!(ok(get(&short).await)["status"], "attached");
    assert_eq!(
        ok(post(&renew, json!({"leaseSeconds":3})).await)["expiresAt"],
        expires
    );
    assert_eq!(
        post(&renew, json!({"leaseSeconds":2})).await.status,
        StatusCode::CONFLICT
    );
    eventually("active lease expired", async || {
        ok(get(&short).await)["status"] == "expired"
    })
    .await;
    assert_eq!(ok(post(&short, limited).await)["status"], "expired");
    assert_eq!(
        post(&renew, json!({"leaseSeconds":3})).await.status,
        StatusCode::CONFLICT
    );
    assert!(dial.open(&attach, &control).await.is_err());
    eventually("expired lease released", async || {
        row().await["busy"] == false
    })
    .await;
    assert_eq!(probe.claims.load(Ordering::SeqCst), 2);
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn booking_survives_restart_as_an_interruption_without_reacquiring() {
    let (mut fleet, control) = fixture("restart-booking").await;
    let bearer = format!("Bearer {control}");
    let headers = [("authorization", bearer.as_str())];
    let page = PageServer::start("mac").await;
    let probe = Arc::new(Inspection::default());
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Worker"),
            &page,
            Arc::new(TestMac {
                inspection: Some(probe.clone()),
                ..Default::default()
            }),
            true,
        )
        .await;
    let get = async |path: &str| fleet.send("GET", path, &headers, "").await;
    let row = async || ok(get("/api/v1/devices?platform=ios").await)["items"][0].clone();
    eventually("available device", async || row().await["busy"] == false).await;
    let device = row().await;
    let id = device["sessionId"].as_str().unwrap();
    let rev = device["revision"].as_str().unwrap();
    let key = format!(
        "{}-{}",
        chrono::Utc::now().timestamp(),
        uuid::Uuid::new_v4()
    );
    let path = format!("/api/v1/bookings/{key}");
    let data = json!({"sessionId":id,"revision":rev,"leaseSeconds":30});
    {
        let db = rusqlite::Connection::open(fleet.state_dir.join("hub.sqlite3")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER fail_booking BEFORE INSERT ON booking_requests
            BEGIN SELECT RAISE(ABORT, 'simulated write failure'); END;",
        )
        .unwrap();
        assert_eq!(
            fleet
                .send("POST", &path, &headers, data.to_string())
                .await
                .status,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(get(&path).await.status, StatusCode::NOT_FOUND);
        assert_eq!(row().await["busy"], false);
        db.execute_batch("DROP TRIGGER fail_booking").unwrap();
    }
    ok(fleet.send("POST", &path, &headers, data.to_string()).await);
    eventually("reserved", async || {
        ok(get(&path).await)["status"] == "reserved"
    })
    .await;
    fleet.restart().await;
    for (method, body) in [("GET", String::new()), ("POST", data.to_string())] {
        let interrupted = ok(fleet.send(method, &path, &headers, body).await);
        assert_eq!(
            interrupted,
            json!({"status":"interrupted","code":"interrupted"})
        );
    }
    let mut changed = data;
    changed["leaseSeconds"] = json!(60);
    assert_eq!(
        fleet
            .send("POST", &path, &headers, changed.to_string())
            .await
            .status,
        StatusCode::CONFLICT
    );
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    assert!(
        dial.open(
            &format!("{path}/attach?sessionId={id}&revision={rev}"),
            &control
        )
        .await
        .is_err()
    );
    assert_eq!(probe.claims.load(Ordering::SeqCst), 0);
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn unclaimed_booking_expires_without_contacting_the_mac_or_accepting_a_sibling_token() {
    let mut fleet = Fleet::start("unclaimed").await;
    let cookie = admin(&fleet).await;
    let issue = async |name: &str| {
        let token = ok(send(
            &fleet,
            &cookie,
            "POST",
            "/api/account",
            json!({
                "action":"token","name":name,"host":false,"write":false,"devices":true
            }),
        )
        .await);
        format!("Bearer {}", token["token"].as_str().unwrap())
    };
    let bearer = issue("CI").await;
    let other = issue("Other").await;
    let headers = [("authorization", bearer.as_str())];
    let page = PageServer::start("mac").await;
    let probe = Arc::new(Inspection::default());
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Worker"),
            &page,
            Arc::new(TestMac {
                inspection: Some(probe.clone()),
                ..Default::default()
            }),
            true,
        )
        .await;
    let get = async |path: &str| fleet.send("GET", path, &headers, "").await;
    let row = async || ok(get("/api/v1/devices?platform=ios").await)["items"][0].clone();
    eventually("inventory", async || row().await["busy"] == false).await;
    let device = row().await;
    let path = format!(
        "/api/v1/bookings/{}-{}",
        chrono::Utc::now().timestamp(),
        uuid::Uuid::new_v4()
    );
    let data =
        json!({"sessionId":device["sessionId"],"revision":device["revision"],"leaseSeconds":30})
            .to_string();
    ok(fleet.send("POST", &path, &headers, data.clone()).await);
    eventually("reserved", async || row().await["busy"] == true).await;
    for (method, route) in [("GET", path.clone()), ("POST", format!("{path}/cancel"))] {
        assert_eq!(
            fleet
                .send(method, &route, &[("authorization", &other)], "")
                .await
                .status,
            StatusCode::NOT_FOUND
        );
    }
    sleep(Duration::from_secs(15)).await;
    eventually("reservation released", async || {
        row().await["busy"] == false
    })
    .await;
    assert_eq!(
        ok(fleet.send("POST", &path, &headers, data).await)["status"],
        "expired"
    );
    assert_eq!(probe.claims.load(Ordering::SeqCst), 0);
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn explicit_pool_can_reach_a_fifth_host_without_disturbing_the_four_holds() {
    let (mut fleet, control) = fixture("wide-pool").await;
    let page = PageServer::start("mac").await;
    let mut macs = Vec::new();
    for i in 0..5 {
        macs.push(
            fleet
                .connect_actions(
                    &fleet.add_mac(&format!("Worker {i}")),
                    &page,
                    Arc::new(TestMac::default()),
                    true,
                )
                .await,
        );
    }
    let bearer = format!("Bearer {control}");
    let headers = [("authorization", bearer.as_str())];
    let list = async || {
        ok(fleet
            .send("GET", "/api/v1/devices?platform=ios", &headers, "")
            .await)
    };
    eventually("five workers", async || {
        list().await["items"].as_array().unwrap().len() == 5
    })
    .await;
    let devices = list().await;
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let mut path = String::from("/api/v1/devices/pool?wait=5");
    let mut holds = Vec::new();
    for (index, row) in devices["items"].as_array().unwrap().iter().enumerate() {
        let id = row["sessionId"].as_str().unwrap();
        let rev = row["revision"].as_str().unwrap();
        path.push_str(&format!("&candidate={id}.{rev}"));
        if index < 4 {
            let mut stream = WsByteStream::new(
                dial.open(&format!("/api/v1/devices/{id}?revision={rev}"), &control)
                    .await
                    .unwrap(),
            );
            assert!(matches!(
                agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
                Reply::Ready
            ));
            holds.push(stream);
        }
    }
    assert!(
        dial.open(
            &format!("{path}&candidate={}.{}", "s".repeat(43), "v".repeat(43)),
            &control
        )
        .await
        .is_err()
    );
    let mut winner = WsByteStream::new(dial.open(&path, &control).await.unwrap());
    let reply = agent::receive(&mut winner, MAX_REPLY).await.unwrap();
    assert!(
        matches!(reply,Reply::Selected{session,revision,..} if devices["items"][4]["sessionId"]==session && devices["items"][4]["revision"]==revision)
    );
    assert!(
        list().await["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["busy"] == true)
    );
    drop(holds);
    drop(winner);
    for mac in macs {
        mac.stop().await;
    }
    fleet.stop().await;
}

#[tokio::test]
async fn closing_a_ci_run_stops_only_its_own_bookings_and_blocks_late_arrivals() {
    let mut fleet = Fleet::start("close-run").await;
    let cookie = admin(&fleet).await;
    let issue = async |name: &str| {
        let token = ok(send(
            &fleet,
            &cookie,
            "POST",
            "/api/account",
            json!({
                "action":"token","name":name,"host":false,"write":false,"devices":true
            }),
        )
        .await);
        format!("Bearer {}", token["token"].as_str().unwrap())
    };
    let bearer = issue("CI").await;
    let other = issue("Other").await;
    let headers = [("authorization", bearer.as_str())];
    let page = PageServer::start("mac").await;
    let probe = Arc::new(Inspection::default());
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Worker"),
            &page,
            Arc::new(TestMac {
                inspection: Some(probe.clone()),
                ..Default::default()
            }),
            true,
        )
        .await;
    let get = async |path: &str| fleet.send("GET", path, &headers, "").await;
    let row = async || ok(get("/api/v1/devices?platform=ios").await)["items"][0].clone();
    eventually("inventory", async || row().await["busy"] == false).await;
    let device = row().await;

    let nonce = || {
        format!(
            "{}-{}",
            chrono::Utc::now().timestamp(),
            uuid::Uuid::new_v4()
        )
    };
    let fresh = || format!("/api/v1/bookings/{}", nonce());
    let run = nonce();
    let close = format!("/api/v1/bookings/{run}/close-run");
    let post =
        async |path: &str, body: Value| fleet.send("POST", path, &headers, body.to_string()).await;
    let path = fresh();
    let data = json!({"sessionId":device["sessionId"],"revision":device["revision"],"leaseSeconds":60,"runId":run,"waitSeconds":30});
    let mut changed = data.clone();
    changed["runId"] = json!("plain-ci-name");
    assert_eq!(
        post(&path, changed.clone()).await.status,
        StatusCode::BAD_REQUEST
    );
    changed["runId"] = json!(nonce());
    ok(post(&path, data.clone()).await);
    eventually("reserved", async || {
        ok(get(&path).await)["status"] == "reserved"
    })
    .await;
    assert_eq!(
        post(&path, changed.clone()).await.status,
        StatusCode::CONFLICT
    );
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let attach = format!(
        "{path}/attach?sessionId={}&revision={}",
        device["sessionId"].as_str().unwrap(),
        device["revision"].as_str().unwrap()
    );
    let mut stream = WsByteStream::new(
        dial.open(&attach, bearer.strip_prefix("Bearer ").unwrap())
            .await
            .unwrap(),
    );
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    let pending = fresh();
    let unrelated = fresh();
    ok(post(&pending, data.clone()).await);
    let other_close = format!(
        "/api/v1/bookings/{}/close-run",
        changed["runId"].as_str().unwrap()
    );
    ok(post(&unrelated, changed).await);
    eventually("wait", async || {
        ok(get(&pending).await)["queuePosition"].is_number()
    })
    .await;
    let active = "/api/v1/bookings/active";
    let run_list = format!("{active}?runId={run}");
    let all = ok(get(active).await);
    assert_eq!(all["items"].as_array().unwrap().len(), 3);
    let subset = ok(get(&run_list).await);
    let jobs = subset["items"].as_array().unwrap();
    assert_eq!(jobs.len(), 2);
    assert!(jobs.iter().all(|item| item["runId"] == run));
    for (url, state) in [(&path, "attached"), (&pending, "pending")] {
        let request = url.rsplit('/').next().unwrap();
        assert!(
            jobs.iter()
                .any(|job| job["requestId"] == request && job["status"] == state)
        );
    }
    assert_eq!(
        ok(fleet
            .send("GET", &run_list, &[("authorization", &other)], "")
            .await)["items"],
        json!([])
    );
    for query in [
        "?token=x",
        "?runId=bad",
        &format!("?runId={run}&runId={run}"),
    ] {
        assert_eq!(
            get(&format!("{active}{query}")).await.status,
            StatusCode::BAD_REQUEST
        );
    }
    let stats = "/api/v1/bookings/stats";
    assert_eq!(
        get("/api/v1/bookings/stats?token=x").await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        ok(fleet
            .send("GET", stats, &[("authorization", &other)], "")
            .await)["items"],
        json!([])
    );
    let group = ok(get(stats).await);
    assert_eq!(group["items"][0]["statuses"]["pending"], 2);
    assert_eq!(group["items"][0]["statuses"]["attached"], 1);
    assert!(!group.to_string().contains(&run));
    let sibling = ok(fleet
        .send("POST", &close, &[("authorization", &other)], "")
        .await);
    assert_eq!(sibling, json!({"status":"closed","matched":0}));
    assert_eq!(ok(get(&path).await)["status"], "attached");
    assert_eq!(ok(post(&close, json!({})).await)["matched"], 2);
    eventually("cancelled", async || {
        ok(get(&pending).await)["status"] == "cancelled"
            && ok(get(&path).await)["status"] == "cancelled"
    })
    .await;
    eventually("unrelated", async || {
        ok(get(&unrelated).await)["status"] == "reserved"
    })
    .await;
    assert_eq!(ok(get(&run_list).await)["items"], json!([]));
    assert_eq!(ok(get(active).await)["items"].as_array().unwrap().len(), 1);
    assert_eq!(ok(post(&close, json!({})).await)["matched"], 2);
    assert_eq!(ok(get(&unrelated).await)["status"], "reserved");
    assert_eq!(
        post(&fresh(), data.clone()).await.status,
        StatusCode::CONFLICT
    );
    assert_eq!(ok(post(&path, data.clone()).await)["status"], "cancelled");
    assert_eq!(probe.claims.load(Ordering::SeqCst), 1);
    // A storage failure must still stop current work, without promising
    // to reject later creates until the marker has actually been recorded.
    let db = rusqlite::Connection::open(fleet.state_dir.join("hub.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_close BEFORE INSERT ON booking_requests
        BEGIN SELECT RAISE(ABORT, 'simulated close failure'); END;",
    )
    .unwrap();
    assert_eq!(
        post(&other_close, json!({})).await.status,
        StatusCode::SERVICE_UNAVAILABLE
    );
    eventually("cancelled despite failure", async || {
        ok(get(&unrelated).await)["status"] == "cancelled"
    })
    .await;
    db.execute_batch("DROP TRIGGER fail_close").unwrap();
    drop(db);
    assert_eq!(ok(post(&other_close, json!({})).await)["matched"], 1);
    mac.stop().await;
    fleet.restart().await;
    assert_eq!(
        fleet
            .send("POST", &fresh(), &headers, data.to_string())
            .await
            .status,
        StatusCode::CONFLICT
    );
    fleet.stop().await;
}

#[tokio::test]
async fn booking_reports_only_observed_grants_and_complete_boot_replies() {
    let (mut fleet, control) = fixture("booking-measurements").await;
    let bearer = format!("Bearer {control}");
    let headers = [("authorization", bearer.as_str())];
    let page = PageServer::start("mac").await;
    let probe = Arc::new(Inspection::default());
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Worker"),
            &page,
            Arc::new(TestMac {
                inspection: Some(probe.clone()),
                ..Default::default()
            }),
            true,
        )
        .await;
    let get = async |path: &str| fleet.send("GET", path, &headers, "").await;
    let row = async || ok(get("/api/v1/devices?platform=android").await)["items"][0].clone();
    eventually("available device", async || row().await["busy"] == false).await;
    let device = row().await;
    let id = device["sessionId"].as_str().unwrap();
    let rev = device["revision"].as_str().unwrap();
    let data = json!({"sessionId":id,"revision":rev,"leaseSeconds":30});
    let post =
        async |path: &str, body: Value| fleet.send("POST", path, &headers, body.to_string()).await;

    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let mut granted_ms = 0;
    for (attempt, refused) in [true, false, false].into_iter().enumerate() {
        let path = format!(
            "/api/v1/bookings/{}-{}",
            chrono::Utc::now().timestamp(),
            uuid::Uuid::new_v4()
        );
        probe.deny.store(refused, Ordering::SeqCst);
        ok(post(&path, data.clone()).await);
        eventually("reserved", async || {
            ok(get(&path).await)["status"] == "reserved"
        })
        .await;
        let attach = format!("{path}/attach?sessionId={id}&revision={rev}");
        let mut stream = WsByteStream::new(dial.open(&attach, &control).await.unwrap());
        let hello = agent::receive::<Reply>(&mut stream, MAX_REPLY)
            .await
            .unwrap();
        if refused {
            assert!(matches!(hello, Reply::Failed { .. }));
            eventually("refusal", async || {
                ok(get(&path).await)["status"] == "ended"
            })
            .await;
            let receipt = ok(get(&path).await);
            assert_eq!(receipt["grant"], "refused");
            assert!(receipt["grantedMs"].is_null() && receipt["firstFrameMs"].is_null());
            assert!(receipt["readyMs"].is_null() && receipt["bootReplyMs"].is_null());
            assert!(!receipt.to_string().contains("private reason"));
            continue;
        }
        assert!(matches!(hello, Reply::Ready));
        let receipt = ok(get(&path).await);
        assert_eq!(receipt["grant"], "ready");
        assert!(receipt["grantedMs"].is_null());
        let pending = ok(get("/api/v1/bookings/stats").await);
        assert_eq!(pending["items"][0]["grantedMs"]["samples"], attempt - 1);
        if attempt == 1 {
            assert!(pending["items"][0]["totalGrantedMs"].is_null());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert!(receipt["readyMs"].is_number() && receipt["bootReplyMs"].is_null());
        assert!(receipt["firstReplyMs"].is_null());
        let boot = json!({"tool":"boot_device","arguments":{}});
        probe.stall.store(attempt == 2, Ordering::SeqCst);
        agent::send(&mut stream, &boot, MAX_REQUEST).await.unwrap();
        if attempt == 2 {
            eventually("boot started", async || {
                probe.reading.load(Ordering::SeqCst)
            })
            .await;
            ok(post(&format!("{path}/cancel"), json!({})).await);
            probe.resume_read.notify_one();
            assert!(
                timeout(
                    Duration::from_secs(3),
                    agent::receive::<Reply>(&mut stream, MAX_REPLY)
                )
                .await
                .unwrap()
                .is_err()
            );
            eventually("cancelled", async || {
                ok(get(&path).await)["status"] == "cancelled"
            })
            .await;
            let receipt = ok(get(&path).await);
            assert!(receipt["bootReplyMs"].is_null() && receipt["firstReplyMs"].is_null());
        } else {
            assert!(matches!(
                agent::receive::<Reply>(&mut stream, MAX_REPLY)
                    .await
                    .unwrap(),
                Reply::Done { .. }
            ));
            let receipt = ok(get(&path).await);
            assert!(receipt["firstReplyMs"].is_number() && receipt["bootReplyMs"].is_number());
            assert!(receipt["firstReplyMs"].as_u64() >= receipt["readyMs"].as_u64());
            eprintln!(
                "simulated Android grant={}ms, first response={}ms, boot exchange={}ms",
                receipt["readyMs"], receipt["firstReplyMs"], receipt["bootReplyMs"]
            );
            drop(stream);
            eventually("ended", async || ok(get(&path).await)["status"] == "ended").await;
            assert_eq!(
                ok(get(&path).await)["firstReplyMs"],
                receipt["firstReplyMs"]
            );
        }
        let terminal = ok(get(&path).await);
        assert!(terminal["firstFrameMs"].is_null());
        let ms = terminal["grantedMs"].as_u64().unwrap();
        assert!((10..30_000).contains(&ms));
        assert_eq!(ok(get(&path).await)["grantedMs"], ms);
        granted_ms += ms;
    }
    let summary = ok(get("/api/v1/bookings/stats").await);
    let item = &summary["items"][0];
    assert_eq!(item["sessionId"], id);
    assert_eq!(item["revision"], rev);
    assert_eq!(item["attempts"], 3);
    assert_eq!(item["grantedMs"]["samples"], 2);
    assert_eq!(item["totalGrantedMs"], granted_ms);
    assert_eq!(item["firstFrameMs"]["samples"], 0);
    assert!(item["firstFrameMs"]["last"].is_null());
    assert_eq!(item["grants"]["ready"], 2);
    assert_eq!(item["grants"]["refused"], 1);
    assert_eq!(item["readyMs"]["samples"], 2);
    assert!(item["readyMs"]["last"].is_number() && item["readyMs"]["p50"].is_null());
    assert_eq!(item["bootReplyMs"]["samples"], 1);
    assert!(item["grantPercent"].is_null());
    assert!(!summary.to_string().contains("private reason"));
    assert_eq!(probe.claims.load(Ordering::SeqCst), 3);
    assert_eq!(probe.boots.load(Ordering::SeqCst), 2);
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn booking_usage_separates_a_failed_reply_a_later_success_and_acknowledged_cleanup() {
    let (mut fleet, control) = fixture("booking-results").await;
    let bearer = format!("Bearer {control}");
    let headers = [("authorization", bearer.as_str())];
    let page = PageServer::start("mac").await;
    let probe = Arc::new(Inspection::default());
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Worker"),
            &page,
            Arc::new(TestMac {
                inspection: Some(probe.clone()),
                ..Default::default()
            }),
            true,
        )
        .await;
    let get = async |path: &str| ok(fleet.send("GET", path, &headers, "").await);
    let row = async || get("/api/v1/devices?platform=android").await["items"][0].clone();
    eventually("available device", async || row().await["busy"] == false).await;
    let device = row().await;
    let id = device["sessionId"].as_str().unwrap();
    let rev = device["revision"].as_str().unwrap();
    let path = format!(
        "/api/v1/bookings/{}-{}",
        chrono::Utc::now().timestamp(),
        uuid::Uuid::new_v4()
    );
    let body = json!({"sessionId":id,"revision":rev,"leaseSeconds":30});
    ok(fleet.send("POST", &path, &headers, body.to_string()).await);
    eventually("reserved", async || {
        get(&path).await["status"] == "reserved"
    })
    .await;
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let attach = format!("{path}/attach?sessionId={id}&revision={rev}");
    let mut stream = WsByteStream::new(dial.open(&attach, &control).await.unwrap());
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    let mut call = async |tool: &str, arguments: Value| -> Reply {
        agent::send(
            &mut stream,
            &json!({"tool":tool,"arguments":arguments}),
            MAX_REQUEST,
        )
        .await
        .unwrap();
        agent::receive(&mut stream, MAX_REPLY).await.unwrap()
    };
    let legacy = json!({"reach":[{"label":"Legacy"}]});
    assert!(matches!(
        call("query_ui_tree", legacy).await,
        Reply::Failed { .. }
    ));
    eventually("recorded first reply", async || {
        get(&path).await["firstReplyMs"].is_number()
    })
    .await;
    let first = get(&path).await["firstReplyMs"].clone();
    assert!(matches!(
        call("query_ui_tree", json!({})).await,
        Reply::Done { .. }
    ));
    assert!(matches!(
        call("disconnect_device", json!({})).await,
        Reply::Released
    ));
    let history = async || get("/api/v1/bookings/stats?since=24h").await;
    eventually("saved booking", async || history().await["grants"] == 1).await;
    let stats = history().await;
    assert_eq!(get(&path).await["firstReplyMs"], first);
    assert_eq!(stats["failedFirstReplies"], 1);
    assert_eq!(stats["unknownFirstReplies"], 0);
    assert_eq!(stats["cleanupConfirmed"], 1);
    assert_eq!(stats["releaseObserved"], 0);
    assert_eq!(stats["cleanupPending"], 0);
    for key in [
        "firstReplyMs",
        "requestReplyMs",
        "requestSuccessMs",
        "cleanupMs",
    ] {
        assert_eq!(stats[key], json!({"samples":1,"p50":null,"p90":null}));
    }
    assert!(!stats.to_string().contains("Unsupported"));
    assert_eq!(probe.claims.load(Ordering::SeqCst), 1);
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn prefer_warm_requires_an_explicit_pool_and_keeps_order_by_default() {
    let (mut fleet, control) = fixture("warm-routing").await;
    let page = PageServer::start("mac").await;
    let mut macs = Vec::new();
    for cold in [true, false] {
        macs.push(
            fleet
                .connect_actions(
                    &fleet.add_mac(if cold { "Cold" } else { "Warm" }),
                    &page,
                    Arc::new(TestMac {
                        inspection: cold.then(Default::default),
                        ..Default::default()
                    }),
                    true,
                )
                .await,
        );
    }
    let bearer = format!("Bearer {control}");
    let headers = [("authorization", bearer.as_str())];
    let list = async || {
        ok(fleet
            .send("GET", "/api/v1/devices?platform=android", &headers, "")
            .await)
    };
    eventually("two workers", async || {
        list().await["items"].as_array().unwrap().len() == 2
    })
    .await;
    let devices = list().await;
    let mut rows = devices["items"].as_array().unwrap().clone();
    rows.sort_by_key(|r| r["state"] != "shutdown");
    assert_eq!(rows[0]["state"], "shutdown");
    assert_eq!(rows[1]["state"], "booted");
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let path = "/api/v1/devices/pool?wait=5";
    let pair = |i: usize| {
        format!(
            "&candidate={}.{}",
            rows[i]["sessionId"].as_str().unwrap(),
            rows[i]["revision"].as_str().unwrap()
        )
    };
    let both = format!("{}{}", pair(0), pair(1));
    for bad in [
        format!("{path}&routing=warm{}", pair(0)),
        format!("{path}&routing=warm&routing=warm{both}"),
        format!("{path}&routing=random{both}"),
        format!("/api/v1/devices/any?wait=5&routing=warm{both}"),
        format!(
            "{path}&routing=warm{both}&candidate={}.{}",
            "s".repeat(43),
            "r".repeat(43)
        ),
    ] {
        assert!(dial.open(&bad, &control).await.is_err());
    }
    for (policy, expected) in [("&routing=warm", 1), ("", 0)] {
        let mut stream = WsByteStream::new(
            dial.open(&format!("{path}{policy}{both}"), &control)
                .await
                .unwrap(),
        );
        let reply = agent::receive(&mut stream, MAX_REPLY).await.unwrap();
        assert!(
            matches!(reply, Reply::Selected{session,revision,cold,..} if rows[expected]["sessionId"]==session && rows[expected]["revision"]==revision && cold==(expected==0))
        );
        drop(stream);
        eventually("winner released", async || {
            list().await["items"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["busy"] == false)
        })
        .await;
    }
    for mac in macs {
        mac.stop().await;
    }
    fleet.stop().await;
}

#[tokio::test]
async fn draining_an_agent_host_preserves_the_owner_and_blocks_new_grants_across_reconnect() {
    let (mut fleet, control) = fixture("agent-drain").await;
    let page = PageServer::start("mac").await;
    let key = fleet.add_mac("Worker");
    let connect = async || {
        fleet
            .connect_actions(&key, &page, Arc::new(TestMac::default()), true)
            .await
    };
    let first = connect().await;
    let bearer = format!("Bearer {control}");
    let headers = [("authorization", bearer.as_str())];
    let get = async |path: &str| fleet.send("GET", path, &headers, "").await;
    let list = async || ok(get("/api/v1/devices?platform=ios").await)["items"][0].clone();
    let explain =
        async || ok(get("/api/v1/devices/explain?platform=ios").await)["items"][0].clone();
    eventually("worker listed", async || {
        list().await["revision"].is_string()
    })
    .await;
    let row = list().await;
    let id = row["sessionId"].as_str().unwrap();
    let path = |item: &Value| {
        format!(
            "/api/v1/devices/{id}?revision={}",
            item["revision"].as_str().unwrap()
        )
    };
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let mut owner = WsByteStream::new(dial.open(&path(&row), &control).await.unwrap());
    assert!(matches!(
        agent::receive(&mut owner, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    let command = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_tether-hub"))
            .arg("--state-dir")
            .arg(fleet.state.path())
            .arg("host")
            .args(args)
            .output()
            .unwrap()
    };
    assert!(!command(&["drain-agents", "Missing"]).status.success());
    for _ in 0..2 {
        assert!(command(&["drain-agents", "Worker"]).status.success());
    }
    assert!(
        String::from_utf8(command(&["list"]).stdout)
            .unwrap()
            .contains("draining")
    );
    eventually("admission paused", async || {
        explain().await["reason"] == "agent_drain"
    })
    .await;
    assert_eq!(list().await["agentHeld"], true);
    let slots = async || {
        let local = tether_hub::status::ask(fleet.state.path()).await.unwrap();
        assert_eq!(local["hosts"][0]["agent_draining"], true);
        local["hosts"][0]["agent_slots"].clone()
    };
    assert_eq!(slots().await, 1);
    agent::send(
        &mut owner,
        &json!({"tool":"disconnect_device","arguments":{}}),
        MAX_REQUEST,
    )
    .await
    .unwrap();
    assert!(matches!(
        agent::receive(&mut owner, MAX_REPLY).await.unwrap(),
        Reply::Released
    ));
    eventually("owner released during drain", async || {
        slots().await == 0 && list().await["agentHeld"] == false
    })
    .await;
    let refused = async |row: &Value| {
        let mut denied = WsByteStream::new(dial.open(&path(row), &control).await.unwrap());
        assert!(
            matches!(agent::receive::<Reply>(&mut denied,MAX_REPLY).await, Ok(Reply::Failed {message}) if message==agent::RESERVED)
        );
        assert_eq!(slots().await, 0);
    };
    refused(&row).await;
    let second = connect().await;
    eventually("replacement still paused", async || {
        let fresh = list().await;
        fresh["revision"].is_string()
            && fresh["revision"] != row["revision"]
            && fresh["agentDraining"] == true
    })
    .await;
    first.stop().await;
    let next = list().await;
    refused(&next).await;
    assert_eq!(
        get(&format!("/api/v1/sessions/{id}/screenshot"))
            .await
            .status,
        StatusCode::CONFLICT
    );
    assert!(command(&["resume-agents", "worker"]).status.success());
    eventually("resumed", async || list().await["busy"] == false).await;
    assert!(dial.open(&path(&row), &control).await.is_err());
    let mut again = WsByteStream::new(dial.open(&path(&next), &control).await.unwrap());
    assert!(matches!(
        agent::receive(&mut again, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    drop(again);
    second.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn lowering_the_longest_booking_never_ends_one_that_runs_and_a_renewal_keeps_its_own_cap() {
    let mut fleet = Fleet::start_with_page("lower-lease-max", |config| {
        config.settings = tether_hub::settings::Applied {
            limits: tether_hub::settings::Limits {
                lease_max: 7200,
                lease_idle: 90,
                ..Default::default()
            },
            ..Default::default()
        };
    })
    .await;
    let cookie = admin(&fleet).await;
    let control = ok(send(
        &fleet,
        &cookie,
        "POST",
        "/api/account",
        json!({"action":"token","name":"Control","host":false,"write":false,"devices":true}),
    )
    .await)["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let bearer = format!("Bearer {control}");
    let headers = [("authorization", bearer.as_str())];
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Worker"),
            &page,
            Arc::new(TestMac::default()),
            true,
        )
        .await;
    let get = async |path: &str| fleet.send("GET", path, &headers, "").await;
    let post =
        async |path: &str, body: Value| fleet.send("POST", path, &headers, body.to_string()).await;
    let row = async || ok(get("/api/v1/devices?platform=ios").await)["items"][0].clone();
    eventually("inventory", async || row().await["busy"] == false).await;
    let device = row().await;
    // Discovery and `status` say what the hub applies.
    assert_eq!(device["maxLeaseSeconds"], 7200);
    assert_eq!(device["idleTimeoutSeconds"], 90);
    let settings = tether_hub::command::Settings::for_folder(fleet.state_dir.clone());
    let shown = async || {
        let mut out = Vec::new();
        tether_hub::command::run(
            &tether_hub::command::Command::Status { json: true },
            &settings,
            "tether-hub",
            &mut out,
        )
        .await
        .unwrap();
        serde_json::from_slice::<Value>(&out).unwrap()["hub"]["settings"].clone()
    };
    assert_eq!(
        shown().await,
        json!({"lease-max": "2h", "lease-idle": "90s"})
    );
    let (id, rev) = (
        device["sessionId"].as_str().unwrap(),
        device["revision"].as_str().unwrap(),
    );
    let fresh = || {
        format!(
            "/api/v1/bookings/{}-{}",
            chrono::Utc::now().timestamp(),
            uuid::Uuid::new_v4()
        )
    };
    let running = fresh();
    let long = json!({"sessionId":id,"revision":rev,"leaseSeconds":60,"maxLeaseSeconds":7200});
    ok(post(&running, long.clone()).await);
    eventually("reserved", async || {
        ok(get(&running).await)["status"] == "reserved"
    })
    .await;
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let mut stream = WsByteStream::new(
        dial.open(
            &format!("{running}/attach?sessionId={id}&revision={rev}"),
            &control,
        )
        .await
        .unwrap(),
    );
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    // The operator lowers the ceiling to an hour while it runs.
    tether_hub::settings::update(&fleet.state, |values| {
        values.insert("lease-max".into(), "1h".into());
        values.insert("queue-per-mac".into(), "8".into());
        Ok(())
    })
    .unwrap();
    eventually("the hub follows the file", async || {
        let probe = json!({"sessionId":id,"revision":rev,"leaseSeconds":3601});
        post(&fresh(), probe).await.status == StatusCode::BAD_REQUEST
    })
    .await;
    assert_eq!(ok(get(&running).await)["status"], "attached");
    assert_eq!(shown().await, json!({"queue-per-mac": "8"}));
    assert!(row().await.get("idleTimeoutSeconds").is_none());
    // The same request sent again still gets its receipt, though a new one like it is refused.
    assert_eq!(
        ok(post(&running, long.clone()).await)["maxLeaseSeconds"],
        7200
    );
    assert_eq!(post(&fresh(), long).await.status, StatusCode::BAD_REQUEST);
    // The renewal is held to the booking's own cap, which its receipt promised.
    let renewed = ok(post(&format!("{running}/renew"), json!({"leaseSeconds":7200})).await);
    assert_eq!(renewed["leaseSeconds"], 7200);
    assert_eq!(ok(get(&running).await)["status"], "attached");
    mac.stop().await;
    fleet.stop().await;
    // With no hub running, `status` reads them from the file.
    assert_eq!(shown().await, json!({"queue-per-mac": "8"}));
}

#[tokio::test]
async fn a_run_older_than_an_hour_is_usable_and_closable_while_a_booking_may_last_that_long() {
    let mut fleet = Fleet::start_with_page("long-run", |config| {
        config.settings = tether_hub::settings::Applied {
            limits: tether_hub::settings::Limits {
                lease_max: 7200,
                ..Default::default()
            },
            ..Default::default()
        };
    })
    .await;
    let cookie = admin(&fleet).await;
    let control = ok(send(
        &fleet,
        &cookie,
        "POST",
        "/api/account",
        json!({"action":"token","name":"Control","host":false,"write":false,"devices":true}),
    )
    .await)["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let bearer = format!("Bearer {control}");
    let headers = [("authorization", bearer.as_str())];
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Worker"),
            &page,
            Arc::new(TestMac::default()),
            true,
        )
        .await;
    let get = async |path: &str| fleet.send("GET", path, &headers, "").await;
    let post =
        async |path: &str, body: Value| fleet.send("POST", path, &headers, body.to_string()).await;
    let row = async || ok(get("/api/v1/devices?platform=ios").await)["items"][0].clone();
    eventually("inventory", async || row().await["busy"] == false).await;
    let device = row().await;
    let stamp = |ago: i64| {
        format!(
            "{}-{}",
            chrono::Utc::now().timestamp() - ago,
            uuid::Uuid::new_v4()
        )
    };
    // A job started 90 minutes ago, with a ceiling of two hours, still has a run to close.
    let run = stamp(5400);
    let closed = ok(post(&format!("/api/v1/bookings/{run}/close-run"), json!({})).await);
    assert_eq!(closed["status"], "closed");
    let late = post(
        &format!("/api/v1/bookings/{}", stamp(0)),
        json!({"sessionId":device["sessionId"],"revision":device["revision"],"leaseSeconds":60,"runId":run}),
    )
    .await;
    assert_eq!(late.status, StatusCode::CONFLICT, "{}", late.text());
    assert!(late.text().contains("Run closed."));
    // A run past the ceiling can no longer start a booking.
    let old = stamp(7300);
    assert_eq!(
        ok(post(&format!("/api/v1/bookings/{old}/close-run"), json!({})).await)["status"],
        "closed"
    );
    let stale = post(
        &format!("/api/v1/bookings/{}", stamp(0)),
        json!({"sessionId":device["sessionId"],"revision":device["revision"],"leaseSeconds":60,"runId":old}),
    )
    .await;
    assert_eq!(stale.status, StatusCode::BAD_REQUEST);
    // It stays closed when the operator raises the ceiling and its age would do again.
    tether_hub::settings::update(&fleet.state, |values| {
        values.insert("lease-max".into(), "3h".into());
        Ok(())
    })
    .unwrap();
    let again = async || {
        post(
            &format!("/api/v1/bookings/{}", stamp(0)),
            json!({"sessionId":device["sessionId"],"revision":device["revision"],"leaseSeconds":60,"runId":old}),
        )
        .await
    };
    eventually("the hub follows the file", async || {
        again().await.status != StatusCode::BAD_REQUEST
    })
    .await;
    let reopened = again().await;
    assert_eq!(reopened.status, StatusCode::CONFLICT, "{}", reopened.text());
    mac.stop().await;
    fleet.stop().await;
}

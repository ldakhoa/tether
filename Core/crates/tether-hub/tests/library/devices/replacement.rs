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

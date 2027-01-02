//! What the `queue-wait`, `queue-wait-max` and `min-free-disk` settings make of a request over
//! the real routes.
use super::admission::{Setup, one};
use super::*;
use crate::{multipart, upload};

#[tokio::test]
async fn a_request_that_names_no_wait_queues_for_the_hubs_and_a_longer_one_is_refused() {
    let mut fleet = Fleet::start_with_page("queue-wait", |config| {
        config.settings = tether_hub::settings::Applied {
            limits: tether_hub::settings::Limits {
                queue_wait: Some(60),
                queue_wait_max: 120,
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
    assert_eq!(device["queueWaitSeconds"], 60);
    let (id, rev) = (
        device["sessionId"].as_str().unwrap().to_owned(),
        device["revision"].as_str().unwrap().to_owned(),
    );
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let path = format!("/api/v1/devices/{id}?revision={rev}");
    let reply = async |stream: &mut WsByteStream<tether_hub_link::dial::HubStream>| {
        timeout(
            Duration::from_secs(60),
            agent::receive::<Reply>(stream, MAX_REPLY),
        )
        .await
        .expect("a reply within a minute")
        .unwrap()
    };
    let mut holder = WsByteStream::new(dial.open(&path, &control).await.unwrap());
    assert!(matches!(reply(&mut holder).await, Reply::Ready));

    // A client that says it wants no wait gets none.
    let at_once = dial.clone().without_wait();
    let mut refused = WsByteStream::new(at_once.open(&path, &control).await.unwrap());
    assert!(matches!(
        reply(&mut refused).await,
        Reply::Failed { message } if message == agent::RESERVED
    ));
    assert!(
        dial.open(&format!("{path}&wait=121"), &control)
            .await
            .is_err()
    );
    let fresh = || {
        format!(
            "/api/v1/bookings/{}-{}",
            chrono::Utc::now().timestamp(),
            uuid::Uuid::new_v4()
        )
    };
    let selection = json!({"sessionId":id,"revision":rev,"leaseSeconds":60});
    let mut long = selection.clone();
    long["waitSeconds"] = json!(121);
    let answer = post(&fresh(), long).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.text());
    assert_eq!(answer.json()["code"], "wait_too_long");
    assert_eq!(
        answer.json()["error"],
        "This hub lets a request wait 2m at most. Ask for a shorter wait."
    );

    // A client from before this setting knows nothing of the wait. It gives up after a time of its
    // own and closes the connection, and its place in the queue ends then, not a minute later.
    let early = WsByteStream::new(dial.open(&path, &control).await.unwrap());
    eventually("the older client waits", async || {
        row().await["queue"]["waiting"] == 1
    })
    .await;
    drop(early);
    eventually("its place ends with its connection", async || {
        row().await["queue"]["waiting"] != 1
    })
    .await;

    // One that names no wait queues, and the limits change while it does.
    let mut waiter = WsByteStream::new(dial.open(&path, &control).await.unwrap());
    eventually("the claim waits", async || {
        row().await["queue"]["waiting"] == 1
    })
    .await;
    tether_hub::settings::update(&fleet.state, |values| {
        values.insert("queue-wait".into(), "1s".into());
        values.insert("queue-wait-max".into(), "30s".into());
        Ok(())
    })
    .unwrap();
    eventually("the hub follows the file", async || {
        row().await["queueWaitSeconds"] == 1
    })
    .await;
    // A booking made now takes the new wait, says so, and runs out of it.
    let booking = fresh();
    let receipt = ok(post(&booking, selection.clone()).await);
    assert_eq!(receipt["waitSeconds"], 1, "{receipt}");
    eventually("the booking gives up", async || {
        ok(get(&booking).await)["code"] == "queue_expired"
    })
    .await;
    // The same request sent again is still the same booking.
    assert_eq!(ok(post(&booking, selection).await)["waitSeconds"], 1);
    // The claim that already waited keeps the wait it started with.
    drop(holder);
    assert!(matches!(reply(&mut waiter).await, Reply::Ready));
    drop(waiter);
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn a_filtered_claim_needs_a_revision_and_tells_admission_what_must_still_match() {
    let probe = Arc::new(Inspection::default());
    let mac = TestMac {
        tags: vec!["ci".into()],
        traits: Some(tether_hub_link::device_traits::DeviceTraits {
            form: Some("phone".into()),
            ..Default::default()
        }),
        inspection: Some(probe.clone()),
        ..Default::default()
    };
    let setup = Setup::new("direct-filter", vec![mac]).await;
    setup.with_program().await;
    let device = setup.devices(1).await.remove(0);
    let pin = one(&device);
    let bare = pin.split_once('?').unwrap().0;
    for wrong in [
        format!("{bare}?filters=1&tag=ci"),
        format!("{pin}&filters=1&tag=ci&tag=ci"),
        format!("{pin}&filters=1&platform=ios"),
        format!("{pin}&filters=1&tag=ci&form=tablet"),
        format!("{pin}&filters=1&pool=mobile"),
        format!("{pin}&filters=1&imageTag=google_apis"),
    ] {
        assert!(
            setup.dialer().open(&wrong, &setup.key).await.is_err(),
            "{wrong}"
        );
    }
    assert!(setup.inputs().is_empty());
    assert_eq!(probe.claims.load(Ordering::SeqCst), 0);

    let filtered = format!("{pin}&filters=1&tag=ci&form=phone");
    let held = setup.connect(&filtered, &setup.key).await.unwrap();
    assert_eq!(
        setup.inputs()[0]["requirements"]["filters"],
        json!({"tag":"ci", "form":"phone"})
    );
    drop(held);
    setup.devices(1).await;
    // A caller without filters can still claim a device without naming its revision.
    drop(setup.connect(bare, &setup.key).await.unwrap());
    assert!(setup.inputs()[1]["requirements"].get("filters").is_none());
    assert_eq!(probe.claims.load(Ordering::SeqCst), 2);
    setup.stop().await;
}

async fn queue_reply(stream: &mut super::choices::Hold) -> std::io::Result<Reply> {
    timeout(Duration::from_secs(15), agent::receive(stream, MAX_REPLY))
        .await
        .expect("a queue reply or a closed connection")
}

#[tokio::test]
async fn a_filtered_queue_loses_the_device_when_the_hub_or_the_mac_removes_a_tag() {
    let probe = Arc::new(Inspection::default());
    let mac = TestMac {
        tags: vec!["ci".into()],
        inspection: Some(probe.clone()),
        ..Default::default()
    };
    let setup = Setup::new("direct-retag", vec![mac.clone()]).await;
    let device = setup.devices(1).await.remove(0);
    let id = device["sessionId"].as_str().unwrap();
    let revision = device["revision"].as_str().unwrap();
    let row = async || {
        ok(setup
            .call("GET", "/api/v1/devices?platform=ios", Value::Null)
            .await)["items"][0]
            .clone()
    };
    let give = async |tags: &[&str]| {
        let path = format!("/api/v1/admin/devices/{id}/tags");
        ok(send(
            &setup.fleet,
            &setup.cookie,
            "PUT",
            &path,
            json!({"tags":tags}),
        )
        .await);
    };
    let holder = setup.connect(&one(&device), &setup.key).await.unwrap();
    let dial = setup.dialer();
    give(&["nightly"]).await;
    let any =
        format!("/api/v1/devices/any?wait=60&candidate={id}.{revision}&filters=1&tag=nightly");
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut automatic = WsByteStream::new(
        dial.open_automatic_queue(&any, &setup.key, deadline)
            .await
            .unwrap(),
    );
    eventually("the automatic claim waits", async || {
        row().await["queue"]["waiting"] == 1
    })
    .await;
    give(&[]).await;
    // The hub knows this change immediately, while the first hold is still active.
    assert!(matches!(
        queue_reply(&mut automatic).await.unwrap(),
        Reply::QueueInvalidated
    ));
    assert!(mac.held.load(Ordering::SeqCst));

    let pin = format!("{}&wait=60&filters=1&tag=ci", one(&device));
    let mut waiting = WsByteStream::new(dial.open(&pin, &setup.key).await.unwrap());
    eventually("the pinned claim waits", async || {
        row().await["queue"]["waiting"] == 1
    })
    .await;
    mac.untagged.store(true, Ordering::SeqCst);
    eventually("the Mac withdrew its tag", async || {
        let now = row().await;
        now["revision"] == revision && now.get("tags").is_none()
    })
    .await;
    drop(holder);
    // A Mac's own change need not notify the hub's tag watcher. Check at dispatch too.
    assert!(queue_reply(&mut waiting).await.is_err());
    setup.devices(1).await;
    assert_eq!(probe.claims.load(Ordering::SeqCst), 1);
    drop(setup.connect(&one(&device), &setup.key).await.unwrap());
    assert_eq!(probe.claims.load(Ordering::SeqCst), 2);
    setup.stop().await;
}

#[tokio::test]
async fn a_withdrawn_ready_device_does_not_cost_the_queue_its_other_place() {
    let probe = Arc::new(Inspection::default());
    let first = TestMac {
        inspection: Some(probe.clone()),
        ..Default::default()
    };
    let other = TestMac {
        tags: vec!["ci".into()],
        ..Default::default()
    };
    let setup = Setup::new("withdraw-ready", vec![first, other]).await;
    let mut rows = setup.devices(2).await;
    rows.sort_by_key(|row| row["host"].as_str().unwrap().to_owned());
    let id = rows[0]["sessionId"].as_str().unwrap();
    let revision = rows[0]["revision"].as_str().unwrap();
    let other_id = rows[1]["sessionId"].as_str().unwrap();
    let other_revision = rows[1]["revision"].as_str().unwrap();
    let give = async |tags: &[&str]| {
        ok(send(
            &setup.fleet,
            &setup.cookie,
            "PUT",
            &format!("/api/v1/admin/devices/{id}/tags"),
            json!({"tags":tags}),
        )
        .await);
    };
    give(&["ci"]).await;
    let first_hold = setup.connect(&one(&rows[0]), &setup.key).await.unwrap();
    let second_hold = setup.connect(&one(&rows[1]), &setup.key).await.unwrap();
    let dial = setup.dialer();
    let queue = format!(
        "/api/v1/devices/any?wait=60&candidate={id}.{revision}&candidate={other_id}.{other_revision}&filters=1&tag=ci"
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut both = WsByteStream::new(
        dial.open_refreshable_queue(&queue, &setup.key, deadline)
            .await
            .unwrap(),
    );
    let waiting = async |count: u64| {
        let list = ok(setup
            .call("GET", "/api/v1/devices?platform=ios", Value::Null)
            .await);
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["sessionId"] == other_id && row["queue"]["waiting"] == count)
    };
    eventually("the first request waits on B", async || waiting(1).await).await;
    let pin = format!("{}&wait=60", one(&rows[1]));
    let mut follower = WsByteStream::new(dial.open(&pin, &setup.key).await.unwrap());
    eventually("another request follows it on B", async || waiting(2).await).await;

    // During this exchange the hub cannot poll either the queue or the tag watcher. Make both
    // ready before replying. An ordinary listing still says busy while A has a queue ticket.
    assert!(matches!(
        queue_reply(&mut both).await.unwrap(),
        Reply::QueueRefresh
    ));
    drop(first_hold);
    give(&[]).await;
    eventually("A has no hold", async || {
        let list = ok(setup.fleet.get("/api/v1/admin/hosts", &setup.cookie).await);
        list["hosts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|host| host["name"] == rows[0]["host"] && host["agent_slots"] == 0)
    })
    .await;
    agent::send(&mut both, &None::<(String, String)>, 256)
        .await
        .unwrap();
    drop(second_hold);

    // Dropping and rejoining B's queue would put the follower first.
    match queue_reply(&mut both).await.unwrap() {
        Reply::Selected {
            session, revision, ..
        } => {
            assert_eq!(session, other_id);
            assert_eq!(revision, other_revision);
        }
        Reply::QueueInvalidated => panic!("withdrawing A also invalidated B's ticket"),
        _ => panic!("the first request should hold B"),
    }
    assert_eq!(probe.claims.load(Ordering::SeqCst), 1);
    drop(both);
    assert!(matches!(
        queue_reply(&mut follower).await.unwrap(),
        Reply::Ready
    ));
    drop(follower);
    setup.devices(2).await;
    setup.stop().await;
}

#[tokio::test]
async fn a_filtered_queue_checks_each_addition_and_keeps_the_surviving_positions() {
    let rejected = Arc::new(Inspection::default());
    let fits = || TestMac {
        tags: vec!["ci".into()],
        ..Default::default()
    };
    let other = TestMac {
        inspection: Some(rejected.clone()),
        ..Default::default()
    };
    let setup = Setup::new("refresh-filter", vec![fits(), other, fits()]).await;
    let mut devices = setup.devices(3).await;
    devices.sort_by_key(|row| row["host"].as_str().unwrap().to_owned());
    let holder = setup.connect(&one(&devices[0]), &setup.key).await.unwrap();
    let pair = |index: usize| {
        let row = &devices[index];
        (
            row["sessionId"].as_str().unwrap(),
            row["revision"].as_str().unwrap(),
        )
    };
    let (id, revision) = pair(0);
    let absent = "x".repeat(43);
    let queue = format!(
        "/api/v1/devices/any?wait=60&candidate={absent}.{revision}&candidate={id}.{revision}&filters=1&tag=ci"
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut stream = WsByteStream::new(
        setup
            .dialer()
            .open_refreshable_queue(&queue, &setup.key, deadline)
            .await
            .unwrap(),
    );
    // The first addition is free but lacks the tag. Only the second may receive a claim.
    for index in [1, 2] {
        assert!(matches!(
            queue_reply(&mut stream).await.unwrap(),
            Reply::QueueRefresh
        ));
        agent::send(&mut stream, &pair(index), 256).await.unwrap();
    }
    let reply = queue_reply(&mut stream).await.unwrap();
    assert!(
        matches!(reply, Reply::Selected { session, revision, .. } if (session.as_str(), revision.as_str()) == pair(2))
    );
    assert_eq!(rejected.claims.load(Ordering::SeqCst), 0);
    drop(stream);
    drop(holder);
    setup.devices(3).await;
    setup.stop().await;
}

#[tokio::test]
async fn an_upload_that_would_eat_into_the_reserve_is_refused_and_leaves_nothing_behind() {
    let mut fleet = Fleet::start_with_page("disk-reserve", |config| {
        config.settings = tether_hub::settings::Applied {
            // More than any disk has free.
            limits: tether_hub::settings::Limits {
                min_free_disk: u64::MAX,
                ..Default::default()
            },
            ..Default::default()
        };
    })
    .await;
    let cookie = admin(&fleet).await;
    let answer = upload(
        &fleet,
        &cookie,
        "/api/v1/builds",
        multipart("sample.apk", &apk(), &[("label", "Review me")]),
    )
    .await;
    assert_eq!(
        answer.status,
        StatusCode::INSUFFICIENT_STORAGE,
        "{}",
        answer.text()
    );
    assert_eq!(answer.json()["code"], "disk_reserve");
    assert_eq!(answer.json()["retryable"], false);
    let kept =
        std::fs::read_dir(fleet.state_dir.join("library")).map_or(0, |entries| entries.count());
    assert_eq!(kept, 0);
    fleet.stop().await;
}

#[tokio::test]
async fn an_upload_that_unpacks_past_the_limit_is_refused_until_the_limit_is_raised() {
    let mut fleet = Fleet::start_with_page("unpacked-max", |config| {
        config.settings = tether_hub::settings::Applied {
            limits: tether_hub::settings::Limits {
                build_unpacked_max: Some(16),
                ..Default::default()
            },
            ..Default::default()
        };
    })
    .await;
    let cookie = admin(&fleet).await;
    let send = async || {
        upload(
            &fleet,
            &cookie,
            "/api/v1/builds",
            multipart("sample.apk", &apk(), &[("label", "Review me")]),
        )
        .await
    };
    let answer = send().await;
    assert!(answer.status.is_client_error(), "{}", answer.text());
    assert!(
        answer
            .text()
            .contains("The archive unpacks beyond the build size limit."),
        "{}",
        answer.text()
    );
    let kept =
        std::fs::read_dir(fleet.state_dir.join("library")).map_or(0, |entries| entries.count());
    assert_eq!(kept, 0);
    tether_hub::settings::update(&fleet.state, |values| {
        values.insert("build-unpacked-max".into(), "64MiB".into());
        Ok(())
    })
    .unwrap();
    eventually("the hub follows the file", async || {
        send().await.status.is_success()
    })
    .await;
    fleet.stop().await;
}

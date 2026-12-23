//! What the `queue-wait`, `queue-wait-max` and `min-free-disk` settings make of a request over
//! the real routes.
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

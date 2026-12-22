//! What a Mac says of its devices, through the real routes: its tags choose a device in the list,
//! in `explain` and in a booking, a tier it does not take is visible before anything is asked of
//! it, and live views it turned off are refused.
use tether_hub_link::mac::Tiers;

use super::*;

fn booking() -> String {
    format!(
        "/api/v1/bookings/{}-{}",
        chrono::Utc::now().timestamp(),
        uuid::Uuid::new_v4()
    )
}

#[tokio::test]
async fn tags_tiers_and_watching_travel_from_a_mac_to_every_answer() {
    let mut fleet = Fleet::start("mac-statement").await;
    let cookie = admin(&fleet).await;
    let key = ok(send(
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
    let auth = format!("Bearer {key}");
    let headers = [("authorization", auth.as_str())];
    let page = PageServer::start("mac").await;
    let probe = Arc::new(Inspection::default());
    let host = fleet.add_mac("Studio");
    let mac = fleet
        .connect_configured(
            &host,
            &page,
            Arc::new(TestMac {
                inspection: Some(probe.clone()),
                tags: vec!["ci".into(), "fast".into()],
                ..Default::default()
            }),
            |config| {
                config.sessions = true;
                config.load_source = Some(super::super::support::SteadyLoad::new(20, 20));
                config.tiers = Tiers::parse("stock,lean", "--service-tiers").unwrap();
                config.watching = false;
            },
        )
        .await;
    let get = async |path: &str| fleet.send("GET", path, &headers, "").await;
    let list = async |query: &str| {
        ok(get(&format!("/api/v1/devices{query}")).await)["items"]
            .as_array()
            .unwrap()
            .clone()
    };
    eventually("a ready simulator", async || {
        list("?platform=ios")
            .await
            .first()
            .is_some_and(|row| row["hostLoad"] == "calm")
    })
    .await;

    // The list: tags of the device that has them, tiers only where a tier means something.
    let row = list("?platform=ios").await[0].clone();
    assert_eq!(row["tags"], json!(["ci", "fast"]));
    assert_eq!(row["serviceTiers"], json!(["stock", "lean"]));
    assert_eq!(row["watching"], false);
    let emulator = list("?platform=android").await[0].clone();
    assert!(emulator.get("tags").is_none() && emulator.get("serviceTiers").is_none());
    assert_eq!(list("?tag=ci,fast").await.len(), 1);
    assert!(list("?tag=ci,other").await.is_empty());
    assert_eq!(list("?platform=ios&serviceTier=lean").await.len(), 1);
    assert!(list("?platform=ios&serviceTier=slim").await.is_empty());
    assert_eq!(list("?platform=android&serviceTier=slim").await.len(), 1);
    assert_eq!(
        get("/api/v1/devices?tag=Not").await.status,
        StatusCode::BAD_REQUEST
    );

    // Explain says why. A tag is what the Mac says, never what the operator declared.
    let session = row["sessionId"].as_str().unwrap();
    let explain = async |query: &str| {
        ok(get(&format!(
            "/api/v1/devices/explain?sessionId={session}&{query}"
        ))
        .await)
    };
    let met = explain("require=tag=ci,tag=fast").await;
    assert_eq!(met["status"], "ready");
    assert_eq!(
        met["items"][0]["requirements"]["tag"],
        json!({"actual":["ci","fast"],"source":"connector"})
    );
    let unmet = explain("require=tag=ci,tag=nightly&tag=nightly").await;
    assert_eq!(unmet["status"], "incompatible");
    assert_eq!(unmet["items"][0]["missing"], json!(["tag"]));
    let tier = explain("serviceTier=slim").await;
    assert_eq!(tier["status"], "incompatible");
    assert_eq!(tier["items"][0]["missing"], json!(["serviceTier"]));

    // A booking checks the same words, once.
    let revision = row["revision"].as_str().unwrap();
    let book = async |path: &str, require: Value| {
        let mut body = json!({"sessionId":session,"revision":revision,"leaseSeconds":60});
        if !require.is_null() {
            body["require"] = require;
        }
        fleet.send("POST", path, &headers, body.to_string()).await
    };
    for (require, status) in [
        (json!("tag=nightly"), StatusCode::CONFLICT),
        // Nobody declared an ABI: unknown is not met.
        (json!("abi=arm64"), StatusCode::CONFLICT),
        (json!("tag=Not a tag"), StatusCode::BAD_REQUEST),
        (json!(""), StatusCode::BAD_REQUEST),
        (json!(["tag=ci"]), StatusCode::BAD_REQUEST),
    ] {
        let path = booking();
        assert_eq!(
            book(&path, require.clone()).await.status,
            status,
            "{require}"
        );
        assert_eq!(get(&path).await.status, StatusCode::NOT_FOUND);
    }
    assert_eq!(probe.claims.load(Ordering::SeqCst), 0);
    let path = booking();
    ok(book(&path, json!("tag=ci")).await);
    // Sent again it is the same booking; with other words, or none, it is another request.
    ok(book(&path, json!("tag=ci")).await);
    assert_eq!(
        book(&path, json!("tag=fast")).await.status,
        StatusCode::CONFLICT
    );
    assert_eq!(book(&path, Value::Null).await.status, StatusCode::CONFLICT);
    eventually("the booked device", async || {
        ok(get(&path).await)["status"] == "reserved"
    })
    .await;

    // The holder cannot open a live view, and still controls the device.
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let attach = format!("{path}/attach?sessionId={session}&revision={revision}");
    let mut stream = WsByteStream::new(dial.open(&attach, &key).await.unwrap());
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    for arguments in [json!({}), json!({"dashboard":true})] {
        agent::send(
            &mut stream,
            &json!({"tool":agent::SHARE,"arguments":arguments}),
            MAX_REQUEST,
        )
        .await
        .unwrap();
        assert!(matches!(
            agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
            Reply::Failed { message } if message == agent::WATCHING_OFF
        ));
    }
    agent::send(
        &mut stream,
        &json!({"tool":"query_ui_tree","arguments":{}}),
        MAX_REQUEST,
    )
    .await
    .unwrap();
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Done { .. }
    ));
    assert_eq!(
        ok(fleet.get("/api/account/live", &cookie).await)["items"],
        json!([])
    );
    drop(stream);
    mac.stop().await;

    // The same Mac with a version from before: no tags, no tiers, every tier and live view open.
    let mac = fleet
        .connect_actions(&host, &page, Arc::new(TestMac::default()), true)
        .await;
    eventually("the older Mac", async || {
        list("?platform=ios")
            .await
            .first()
            .is_some_and(|row| row.get("tags").is_none())
    })
    .await;
    let old = list("?platform=ios&serviceTier=slim").await[0].clone();
    assert!(old.get("serviceTiers").is_none() && old.get("watching").is_none());
    assert!(list("?tag=ci").await.is_empty());
    mac.stop().await;
    fleet.stop().await;
}

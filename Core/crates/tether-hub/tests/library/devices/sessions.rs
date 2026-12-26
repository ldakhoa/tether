//! The list of device sessions and the standing link that says when a device is shared.
use super::*;

pub(super) async fn device_token(fleet: &Fleet, cookie: &str) -> String {
    let token = json!({
        "action":"token","name":"Private agent name","host":false,"write":false,"devices":true
    });
    ok(send(fleet, cookie, "POST", "/api/account", token).await)["token"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Takes the first virtual device of the Mac without a booking.
async fn hold(fleet: &Fleet, key: &str) -> WsByteStream<tether_hub_link::dial::HubStream> {
    let bearer = format!("Bearer {key}");
    let list = async || {
        ok(fleet
            .send("GET", "/api/v1/devices", &[("authorization", &bearer)], "")
            .await)["items"][0]
            .clone()
    };
    eventually("a free device", async || {
        let device = list().await;
        device["sessionId"].is_string() && device["busy"] == false
    })
    .await;
    let path = format!(
        "/api/v1/devices/{}",
        list().await["sessionId"].as_str().unwrap()
    );
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let mut stream = WsByteStream::new(dial.open(&path, key).await.unwrap());
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    stream
}

async fn share(
    stream: &mut (impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin),
    team: bool,
) -> String {
    let mut request = Request {
        tool: agent::SHARE.into(),
        arguments: Default::default(),
    };
    if team {
        request.arguments.insert("dashboard".into(), json!(true));
    }
    agent::send(stream, &request, MAX_REQUEST).await.unwrap();
    match agent::receive(stream, MAX_REPLY).await.unwrap() {
        Reply::Watching { id, .. } => id,
        _ => panic!("expected a new watch"),
    }
}

fn state(message: Message) -> Value {
    serde_json::from_str(message.to_text().unwrap()).unwrap()
}

/// A person who loses the connection has the grace period of the fleet; an agent has none, whichever
/// side goes. The guide has both in "A lost connection and the two graces".
#[tokio::test]
async fn the_hold_of_an_agent_ends_with_its_connection_and_with_the_link_of_its_mac() {
    let mut fleet = Fleet::start_with_grace("hold-link", Duration::from_secs(3600)).await;
    let admin = admin(&fleet).await;
    let key = device_token(&fleet, &admin).await;
    let page = PageServer::start("mac").await;
    let token = fleet.add_mac("Agents");
    let actions = Arc::new(TestMac::default());
    let mac = fleet
        .connect_actions(&token, &page, actions.clone(), true)
        .await;
    let count = async |state: &str| {
        let path = format!("/api/account/sessions?state={state}");
        ok(fleet.get(&path, &admin).await)["items"]
            .as_array()
            .unwrap()
            .len()
    };

    // The agent goes without a word: the device is free for the next one, an hour of grace or not.
    let stream = hold(&fleet, &key).await;
    eventually("the first hold", async || count("live").await == 1).await;
    drop(stream);
    let mut stream = hold(&fleet, &key).await;
    eventually("the first hold is over", async || {
        count("live").await == 1 && count("ended").await == 1
    })
    .await;

    // The link of the Mac goes: the agent is let go at once.
    mac.stop().await;
    let let_go = async {
        while agent::receive::<Reply>(&mut stream, MAX_REPLY)
            .await
            .is_ok()
        {}
    };
    assert!(timeout(Duration::from_secs(20), let_go).await.is_ok());
    eventually("the second hold is over", async || {
        count("live").await == 0 && count("ended").await == 2
    })
    .await;

    // Back again, the Mac has a free device and not the hold of before.
    let mac = fleet.connect_actions(&token, &page, actions, true).await;
    let _third = hold(&fleet, &key).await;
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn sessions_show_a_member_their_own_and_an_administrator_everyones() {
    let mut fleet = Fleet::start("device-sessions").await;
    let admin = admin(&fleet).await;
    let qa = colleague(&fleet, &admin, "qa").await;
    let developer = colleague(&fleet, &admin, "developer").await;
    let viewer = colleague(&fleet, &admin, "viewer").await;
    let key = device_token(&fleet, &developer).await;
    let actions = Arc::new(TestMac::default());
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(&fleet.add_mac("Agents"), &page, actions.clone(), true)
        .await;
    let list = async |who: &str, query: &str| {
        ok(fleet
            .get(&format!("/api/account/sessions{query}"), who)
            .await)
    };
    let count =
        async |who: &str, query: &str| list(who, query).await["items"].as_array().unwrap().len();

    let mut stream = hold(&fleet, &key).await;
    let person = ok(fleet.get("/api/account", &qa).await)["member_id"]
        .as_str()
        .unwrap()
        .to_owned();
    *actions.person.lock().unwrap() = Some(person);
    eventually("both sessions", async || count(&admin, "").await == 2).await;

    let mine = list(&developer, "?state=live").await;
    let item = &mine["items"][0];
    assert_eq!(mine["items"].as_array().unwrap().len(), 1);
    assert_eq!(item["kind"], "agent");
    assert_eq!(item["host"], "Agents");
    assert_eq!(item["device"], "Virtual");
    assert!(item.get("owner").is_none());
    let his = list(&qa, "").await;
    assert_eq!(his["items"].as_array().unwrap().len(), 1);
    assert_eq!(his["items"][0]["kind"], "person");
    assert_eq!(his["items"][0]["started"], 1_000);
    assert_eq!(count(&viewer, "").await, 0);
    let all = list(&admin, "").await;
    let owners: Vec<_> = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["owner"].as_str().unwrap())
        .collect();
    assert_eq!(owners, ["developer", "qa"]);
    assert!(!all.to_string().contains("Private agent name"));
    // Pages of one, then nothing after the last.
    let first = list(&admin, "?limit=1").await;
    let cursor = first["next_cursor"].as_str().unwrap();
    let second = list(&admin, &format!("?limit=1&cursor={cursor}")).await;
    assert_eq!(second["items"][0]["owner"], "qa");
    assert_eq!(second["next_cursor"], Value::Null);

    // Both end, and are listed as ended once the hub has saved them.
    let release = Request {
        tool: "disconnect_device".into(),
        arguments: Default::default(),
    };
    agent::send(&mut stream, &release, MAX_REQUEST)
        .await
        .unwrap();
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Released
    ));
    *actions.person.lock().unwrap() = None;
    eventually("both ended", async || {
        count(&admin, "?state=ended").await == 2 && count(&admin, "").await == 0
    })
    .await;
    let past = list(&qa, "?state=ended").await;
    assert_eq!(past["items"].as_array().unwrap().len(), 1);
    assert_eq!(past["items"][0]["kind"], "person");
    assert_eq!(past["items"][0]["reason"], "ended");
    assert_eq!(past["items"][0]["device_id"], "test-emulator");
    let past = list(&developer, "?state=ended").await;
    assert_eq!(past["items"].as_array().unwrap().len(), 1);
    assert_eq!(past["items"][0]["kind"], "agent");
    assert_eq!(count(&viewer, "?state=ended").await, 0);
    let first = list(&admin, "?state=ended&limit=1").await;
    let cursor = first["next_cursor"].as_str().unwrap();
    let second = list(&admin, &format!("?state=ended&limit=1&cursor={cursor}")).await;
    assert_eq!(second["next_cursor"], Value::Null);
    assert_ne!(first["items"][0]["id"], second["items"][0]["id"]);
    // Neither was a booking, so the usage figures do not count them.
    let usage = ok(fleet.get("/api/operations/usage", &admin).await);
    assert_eq!(usage["total"]["bookings"], 0);

    let team = ok(fleet.get("/api/account", &admin).await);
    let gone = team["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["name"] == "developer")
        .unwrap()["id"]
        .clone();
    ok(send(
        &fleet,
        &admin,
        "POST",
        "/api/account",
        json!({"action":"remove","id":gone}),
    )
    .await);
    let past = list(&admin, "?state=ended").await;
    let mut owners: Vec<_> = past["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["owner"].clone())
        .collect();
    owners.sort_by_key(|owner| owner.is_null());
    assert_eq!(owners, [json!("qa"), Value::Null]);

    for query in [
        "?state=now",
        "?limit=0",
        "?limit=101",
        "?cursor=x",
        "?who=me",
    ] {
        let answer = fleet
            .get(&format!("/api/account/sessions{query}"), &admin)
            .await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{query}");
    }
    let nobody = fleet.get("/api/account/sessions", "").await;
    assert_eq!(nobody.status, StatusCode::UNAUTHORIZED);
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn a_standing_link_names_only_a_device_shared_with_the_team() {
    let mut fleet = Fleet::start("standing-link").await;
    let admin = admin(&fleet).await;
    let qa = colleague(&fleet, &admin, "qa").await;
    let viewer = colleague(&fleet, &admin, "viewer").await;
    let key = device_token(&fleet, &admin).await;
    let actions = Arc::new(TestMac::default());
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(&fleet.add_mac("Agents"), &page, actions.clone(), true)
        .await;
    let host = ok(fleet.get("/api/fleet", &admin).await)["hosts"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let device = StandIn::new("Virtual").devices[0].id.clone();
    let link = format!("/api/watch/device/{host}/{device}");
    assert!(fleet.socket(&link, None, None).await.is_err());
    let elsewhere = Some("https://elsewhere.example.com");
    assert!(fleet.socket(&link, Some(&qa), elsewhere).await.is_err());
    let unknown = format!("/api/watch/device/none/{device}");
    assert!(fleet.socket(&unknown, Some(&qa), None).await.is_err());

    let mut standing = fleet.socket(&link, Some(&viewer), None).await.unwrap();
    assert_eq!(
        state(watch_message(&mut standing).await),
        json!({"state":"waiting"})
    );
    // A private watch is not announced, nor a person's session.
    let mut stream = hold(&fleet, &key).await;
    let private = share(&mut stream, false).await;
    // A link opened now says what holds at this moment.
    let mut during = fleet.socket(&link, Some(&qa), None).await.unwrap();
    assert_eq!(
        state(watch_message(&mut during).await),
        json!({"state":"waiting"})
    );
    drop(during);
    drop(stream);
    let mut stream = hold(&fleet, &key).await;
    share(&mut stream, true).await;
    let live = state(watch_message(&mut standing).await);
    assert_eq!(live["state"], "live");
    let grid = live["grid"].as_str().unwrap().to_owned();
    assert_ne!(grid, private);
    let card = &ok(fleet.get("/api/account/live", &viewer).await)["items"][0];
    assert_eq!(card["id"], live["grid"]);

    // The first viewer takes the only picture the Mac sends while its screen stands still. The
    // next one gets that picture too.
    let path = format!("/api/grid/{grid}");
    let mut first = fleet.socket(&path, Some(&viewer), None).await.unwrap();
    assert_eq!(state(watch_message(&mut first).await)["owner"], "Admin");
    assert_eq!(
        watch_message(&mut first).await,
        Message::Binary(crate::png().into())
    );
    let mut second = fleet.socket(&path, Some(&qa), None).await.unwrap();
    assert_eq!(state(watch_message(&mut second).await)["state"], "live");
    assert_eq!(
        watch_message(&mut second).await,
        Message::Binary(crate::png().into())
    );
    // Another size arrives on the same feed.
    let turned = sized(2, 1);
    *actions.picture.lock().unwrap() = Some(turned.clone());
    for socket in [&mut first, &mut second] {
        assert_eq!(
            watch_message(socket).await,
            Message::Binary(turned.clone().into())
        );
    }
    // Whatever a viewer sends ends their view and reaches no device: `TestMac` panics on a tool
    // it does not know.
    use futures_util::{SinkExt, StreamExt};
    let tap = r#"{"tool":"tap","arguments":{"x":1,"y":1}}"#;
    for message in [Message::text(tap), Message::Binary(tap.as_bytes().into())] {
        for path in [&path, &link] {
            let mut socket = fleet.socket(path, Some(&admin), None).await.unwrap();
            socket.send(message.clone()).await.unwrap();
            timeout(Duration::from_secs(5), async {
                while let Some(Ok(_)) = socket.next().await {}
            })
            .await
            .expect("the hub closes a viewer that sends something");
        }
    }

    drop(stream);
    assert_eq!(
        state(watch_message(&mut standing).await),
        json!({"state":"waiting"})
    );
    // Two at once for one person.
    let _more = fleet.socket(&link, Some(&viewer), None).await.unwrap();
    let mut third = fleet.socket(&link, Some(&viewer), None).await.unwrap();
    assert_eq!(
        state(watch_message(&mut third).await),
        json!({"state":"full"})
    );
    // A person's session is not watchable, on a link or in the grid.
    *actions.person.lock().unwrap() = Some("m_someone".into());
    eventually("the hub to know", async || {
        let hosts = ok(fleet.get("/api/fleet", &admin).await)["hosts"].clone();
        let devices = hosts[0]["devices"].as_array().unwrap();
        devices
            .iter()
            .any(|device| device["id"] == "test-emulator" && device["session"].is_object())
    })
    .await;
    let link = format!("/api/watch/device/{host}/test-emulator");
    let mut standing = fleet.socket(&link, Some(&admin), None).await.unwrap();
    assert_eq!(
        state(watch_message(&mut standing).await),
        json!({"state":"waiting"})
    );
    let cards = ok(fleet.get("/api/account/live", &admin).await);
    assert_eq!(cards["items"], json!([]));
    mac.stop().await;
    fleet.stop().await;
}

/// A picture of the smallest kind the hub takes: a signature, a size and the end.
fn sized(width: u32, height: u32) -> Vec<u8> {
    let mut png = crate::png();
    png[16..20].copy_from_slice(&width.to_be_bytes());
    png[20..24].copy_from_slice(&height.to_be_bytes());
    png
}

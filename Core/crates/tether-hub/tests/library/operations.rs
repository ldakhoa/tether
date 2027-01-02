//! The operational history routes: who may read them, and what they answer.
use super::*;
use crate::support::{Listener, PageServer, StandIn};

#[path = "operations/save_receipts.rs"]
mod save_receipts;

const ROUTES: [&str; 5] = [
    "/api/operations/events",
    "/api/operations/events?format=csv",
    "/api/operations/bookings",
    "/api/operations/usage?since=24h&by=token",
    "/api/operations/bookings?format=csv",
];
/// The events as they happen. The answer has no end, so it is not among the others.
const STREAM: &str = "/api/operations/events/stream";

async fn bearer(fleet: &Fleet, token: &str, path: &str) -> Answer {
    let header = format!("Bearer {token}");
    fleet
        .send("GET", path, &[("authorization", &header)], "")
        .await
}

async fn token(fleet: &Fleet, cookie: &str, scope: Value) -> Answer {
    let mut fields =
        json!({"action":"token","name":"Ops","host":false,"write":false,"devices":false});
    for (name, value) in scope.as_object().unwrap() {
        fields[name] = value.clone();
    }
    send(fleet, cookie, "POST", "/api/account", fields).await
}

/// Waits for the writer, which runs once a second, to save the hub's first events.
async fn written(fleet: &Fleet, admin: &str) {
    for _ in 0..100 {
        let page = fleet
            .get("/api/operations/events?event=hub.started", admin)
            .await;
        if page.status == StatusCode::OK && !page.json()["entries"].as_array().unwrap().is_empty() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("hub.started was never written");
}

fn secret(answer: Answer) -> String {
    ok(answer)["token"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn only_administrators_and_operations_tokens_read_the_operational_history() {
    let fleet = Fleet::start("operations-access").await;
    let admin = admin(&fleet).await;
    written(&fleet, &admin).await;
    for path in ROUTES {
        let answer = fleet.get(path, &admin).await;
        assert_eq!(answer.status, StatusCode::OK, "{path}: {}", answer.text());
    }
    let csv = fleet.get(ROUTES[1], &admin).await;
    assert!(
        csv.text().starts_with("sequence,time,event,"),
        "{}",
        csv.text()
    );
    assert!(csv.text().contains("hub.started"), "{}", csv.text());
    let table = fleet.get(ROUTES[4], &admin).await.text();
    assert!(table.starts_with("list,booking,status,"), "{table}");
    let usage = ok(fleet.get(ROUTES[3], &admin).await);
    assert_eq!(usage["by"], "token");
    assert_eq!(usage["minimumSamples"], 5);

    // Members who are not administrators, and every other kind of token, are refused.
    let developer = colleague(&fleet, &admin, "developer").await;
    let viewer = colleague(&fleet, &admin, "viewer").await;
    for cookie in [&developer, &viewer] {
        for path in ROUTES.into_iter().chain([STREAM]) {
            assert_eq!(fleet.get(path, cookie).await.status, StatusCode::FORBIDDEN);
        }
    }
    let others = [
        secret(token(&fleet, &admin, json!({})).await),
        secret(token(&fleet, &admin, json!({"write":true})).await),
        secret(token(&fleet, &admin, json!({"devices":true})).await),
    ];
    for other in &others {
        for path in ROUTES.into_iter().chain([STREAM]) {
            assert_eq!(
                bearer(&fleet, other, path).await.status,
                StatusCode::FORBIDDEN
            );
        }
    }
    assert_eq!(
        bearer(&fleet, "thub_api_nothing", ROUTES[0]).await.status,
        StatusCode::FORBIDDEN
    );
    for path in [ROUTES[0], STREAM] {
        assert_eq!(
            fleet.get(path, "").await.status,
            StatusCode::UNAUTHORIZED,
            "{path}"
        );
    }

    // Only an administrator can make an operations token, and it carries no other scope.
    assert_eq!(
        token(&fleet, &developer, json!({"operations":true}))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    for scope in [
        json!({"operations":true,"write":true}),
        json!({"operations":true,"devices":true}),
        json!({"operations":true,"host":true}),
    ] {
        assert!(!token(&fleet, &admin, scope).await.status.is_success());
    }
    let operations = secret(token(&fleet, &admin, json!({"operations":true})).await);
    for path in ROUTES {
        let answer = bearer(&fleet, &operations, path).await;
        assert_eq!(answer.status, StatusCode::OK, "{path}: {}", answer.text());
    }
    // It reads nothing else.
    assert_eq!(
        bearer(&fleet, &operations, "/api/v1/builds").await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_ne!(
        bearer(&fleet, &operations, "/api/v1/devices").await.status,
        StatusCode::OK
    );
    let listed = ok(fleet.get("/api/account", &admin).await);
    let listed = listed["tokens"]
        .as_array()
        .unwrap()
        .iter()
        .find(|token| token["operations"] == true)
        .unwrap()
        .clone();

    // Revoking it ends access at once.
    ok(send(
        &fleet,
        &admin,
        "POST",
        "/api/account",
        json!({"action":"revoke","id":listed["id"]}),
    )
    .await);
    assert_eq!(
        bearer(&fleet, &operations, ROUTES[0]).await.status,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn an_operations_token_ends_when_its_owner_stops_being_an_administrator() {
    let fleet = Fleet::start("operations-demoted").await;
    let admin = admin(&fleet).await;
    let colleague = colleague(&fleet, &admin, "developer").await;
    let members = ok(fleet.get("/api/account", &admin).await);
    let id = members["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|member| member["email"] == "developer@example.com")
        .unwrap()["id"]
        .clone();
    let role = |role: &str| json!({"action":"role","id":id,"role":role});
    ok(send(&fleet, &admin, "POST", "/api/account", role("admin")).await);
    let operations = secret(token(&fleet, &colleague, json!({"operations":true})).await);
    assert_eq!(
        bearer(&fleet, &operations, ROUTES[0]).await.status,
        StatusCode::OK
    );
    // It is gone for good: making them an administrator again does not bring it back.
    for later in ["developer", "admin"] {
        ok(send(&fleet, &admin, "POST", "/api/account", role(later)).await);
        assert_eq!(
            bearer(&fleet, &operations, ROUTES[0]).await.status,
            StatusCode::FORBIDDEN,
            "{later}"
        );
    }
}

async fn listen(fleet: &Fleet, token: &str, query: &str, last: Option<&str>) -> Listener {
    let bearer = format!("Bearer {token}");
    let mut headers = vec![("authorization", bearer.as_str())];
    headers.extend(last.map(|id| ("last-event-id", id)));
    fleet.listen(&format!("{STREAM}{query}"), &headers).await
}

/// The places of the events a listener was sent, in the history.
fn places(listener: &Listener) -> Vec<i64> {
    (listener.whole().lines())
        .filter_map(|line| line.strip_prefix("data: "))
        .map(|data| {
            let entry: Value = serde_json::from_str(data).unwrap();
            entry["sequence"].as_i64().unwrap()
        })
        .collect()
}

#[tokio::test]
async fn a_listener_hears_of_an_event_as_it_happens_and_goes_on_after_a_restart() {
    let mut fleet = Fleet::start("operations-stream").await;
    let admin = admin(&fleet).await;
    let key = secret(token(&fleet, &admin, json!({"operations":true})).await);
    let mut everything = listen(&fleet, &key, "", None).await;
    assert_eq!(everything.status, StatusCode::OK);
    assert_eq!(everything.headers["content-type"], "text/event-stream");
    everything.until("\"hub.started\"").await;
    let mut chosen = listen(&fleet, &key, "?event=worker.connected&format=text", None).await;
    assert_eq!(chosen.status, StatusCode::OK);

    // Both are told of a Mac that comes, without asking again.
    let page = PageServer::start("studio").await;
    let mac = fleet.add_mac("Studio Mac");
    let connector = fleet
        .connect(&mac, &page, StandIn::new("Test iPhone"))
        .await;
    everything.until("\"worker.connected\"").await;
    chosen.until("\"worker.connected\"").await;
    assert_eq!(places(&chosen).len(), 1, "{}", chosen.text);
    assert!(chosen.text.contains("\"text\":\""), "{}", chosen.text);
    connector.stop().await;
    everything.until("\"worker.disconnected\"").await;
    let last = everything.last_event();
    let heard = places(&everything);
    assert!(heard.is_sorted_by(|a, b| a < b), "{heard:?}");

    fleet.restart().await;
    everything.ended().await;
    let mut again = listen(&fleet, &key, "", Some(&last)).await;
    assert_eq!(again.status, StatusCode::OK);
    again.until("\"hub.started\"").await;
    let since = places(&again);
    let newest = heard.iter().max();
    assert!(
        since.iter().min() > newest,
        "{since:?} after {newest:?}: {}",
        again.text
    );
    // Nothing between the two connections is missing.
    let list = ok(bearer(&fleet, &key, &format!("{}?after={last}", ROUTES[0])).await);
    let kept: Vec<i64> = (list["entries"].as_array().unwrap().iter())
        .map(|entry| entry["sequence"].as_i64().unwrap())
        .collect();
    assert!(kept.starts_with(&since), "{since:?} of {kept:?}");

    for (query, last, status) in [
        ("?lines=0", None, StatusCode::BAD_REQUEST),
        ("?format=csv", None, StatusCode::BAD_REQUEST),
        ("", Some("yesterday"), StatusCode::BAD_REQUEST),
        ("", Some("0000000000000000:1"), StatusCode::GONE),
    ] {
        let refused = listen(&fleet, &key, query, last).await;
        assert_eq!(refused.status, status, "{query} {last:?}");
    }
    fleet.stop().await;
}

#[tokio::test]
async fn one_person_has_a_few_listeners_and_whoever_leaves_makes_room() {
    let mut fleet = Fleet::start("operations-listeners").await;
    let admin = admin(&fleet).await;
    let key = secret(token(&fleet, &admin, json!({"operations":true})).await);
    let cookie = [("cookie", admin.as_str())];
    // A token listens for its owner, so the two of them share the places.
    let mut listening = Vec::new();
    for _ in 0..2 {
        listening.push(fleet.listen(STREAM, &cookie).await);
        listening.push(listen(&fleet, &key, "", None).await);
    }
    assert!(listening.iter().all(|one| one.status == StatusCode::OK));
    assert_eq!(
        fleet.listen(STREAM, &cookie).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        listen(&fleet, &key, "", None).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
    // The list itself has no such limit.
    ok(fleet.get(ROUTES[0], &admin).await);
    drop(listening.pop());
    crate::support::eventually("there is room again", async || {
        fleet.listen(STREAM, &cookie).await.status == StatusCode::OK
    })
    .await;
    fleet.stop().await;
}

#[tokio::test]
async fn a_stream_closes_with_the_token_the_session_and_the_role_behind_it() {
    let mut fleet = Fleet::start("operations-stream-ends").await;
    let admin = admin(&fleet).await;
    let second = colleague(&fleet, &admin, "qa").await;
    let person = ok(fleet.get("/api/account", &second).await)["profile"]["id"].clone();
    let role = async |role: &str| {
        let change = json!({"action":"role","id":person,"role":role});
        ok(send(&fleet, &admin, "POST", "/api/account", change).await);
    };
    let sign_in = async || {
        let fields = json!({"action":"sign_in","email":"qa@example.com",
            "password":"correct horse passing"});
        session(send(&fleet, "", "POST", "/api/account", fields).await)
    };
    let follow = async |cookie: &str| {
        let listener = fleet.listen(STREAM, &[("cookie", cookie)]).await;
        assert_eq!(listener.status, StatusCode::OK);
        listener
    };
    role("admin").await;
    let second = sign_in().await;

    let mut open = follow(&second).await;
    ok(send(&fleet, &second, "POST", "/api/leave", json!({})).await);
    open.ended().await;

    let second = sign_in().await;
    let key = secret(token(&fleet, &second, json!({"operations":true})).await);
    let mut by_cookie = follow(&second).await;
    let mut by_token = listen(&fleet, &key, "", None).await;
    assert_eq!(by_token.status, StatusCode::OK);
    role("viewer").await;
    by_cookie.ended().await;
    by_token.ended().await;

    let made = ok(token(&fleet, &admin, json!({"operations":true})).await);
    let mut own = listen(&fleet, made["token"].as_str().unwrap(), "", None).await;
    let mut other = follow(&admin).await;
    let listed = ok(fleet.get("/api/account", &admin).await);
    let listed = (listed["tokens"].as_array().unwrap().iter())
        .find(|token| token["operations"] == true)
        .unwrap()["id"]
        .clone();
    let revoke = json!({"action":"revoke","id":listed});
    ok(send(&fleet, &admin, "POST", "/api/account", revoke).await);
    own.ended().await;
    // The one of the session that made the token goes on.
    let page = PageServer::start("studio").await;
    let mac = fleet.add_mac("Studio Mac");
    let connector = fleet
        .connect(&mac, &page, StandIn::new("Test iPhone"))
        .await;
    other.until("\"worker.connected\"").await;
    connector.stop().await;
    fleet.stop().await;
}

/// The lookup of the hub before the operational history, which knew no `operations` field and
/// would have taken such a token for a read-only library token.
fn older_hub_accepts(hub_json: &Value, secret: &str) -> bool {
    let hash = tether_hub::secrets::hash(secret);
    hub_json["team"]["people"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|person| person["tokens"].as_array().unwrap())
        .any(|token| token["host"].is_null() && token["hash"] == hash.as_str())
}

#[tokio::test]
async fn an_older_hub_refuses_an_operations_token_and_keeps_its_scope() {
    let fleet = Fleet::start("operations-older-hub").await;
    let admin = admin(&fleet).await;
    let operations = secret(token(&fleet, &admin, json!({"operations":true})).await);
    let library = secret(token(&fleet, &admin, json!({})).await);
    let file = fleet.state_dir.join("hub.json");
    let stored: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert!(older_hub_accepts(&stored, &library));
    assert!(!older_hub_accepts(&stored, &operations));
    // The scope lives in the stored hash, so a hub that drops fields it does not know keeps it.
    let text = serde_json::to_string(&stored).unwrap();
    assert!(!text.contains("\"operations\""), "{text}");
    assert!(text.contains("\"operations:"), "{text}");
}

#[tokio::test]
async fn event_queries_are_checked() {
    let fleet = Fleet::start("operations-queries").await;
    let admin = admin(&fleet).await;
    written(&fleet, &admin).await;
    let page = ok(fleet.get("/api/operations/events?lines=1", &admin).await);
    assert_eq!(page["entries"].as_array().unwrap().len(), 1);
    let cursor = page["cursor"].as_str().unwrap().to_owned();
    let next = ok(fleet
        .get(&format!("/api/operations/events?after={cursor}"), &admin)
        .await);
    assert!(next["entries"].is_array());
    let foreign = fleet
        .get("/api/operations/events?after=0000000000000000:1", &admin)
        .await;
    assert_eq!(foreign.status, StatusCode::GONE, "{}", foreign.text());
    for bad in [
        "/api/operations/events?lines=0",
        "/api/operations/events?event=no.such",
        "/api/operations/events?format=xml",
        "/api/operations/events?lines=1&lines=2",
        "/api/operations/events?password=x",
        "/api/operations/usage?since=1w",
        "/api/operations/usage?by=email",
    ] {
        assert_eq!(
            fleet.get(bad, &admin).await.status,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
    let started = ok(fleet
        .get("/api/operations/events?event=hub.started", &admin)
        .await);
    assert_eq!(started["entries"][0]["event"], "hub.started");
}

#[tokio::test]
async fn a_removed_mac_is_recorded_with_its_name_and_why_it_left() {
    let mut fleet = Fleet::start("operations-removed").await;
    let admin = admin(&fleet).await;
    let page = crate::support::PageServer::start("studio").await;
    let token = fleet.add_mac("Studio Mac");
    let connector = fleet
        .connect(&token, &page, crate::support::StandIn::new("Test iPhone"))
        .await;
    tether_hub::admin::remove_host(&fleet.state, "studio-mac").unwrap();
    let mut found = Value::Null;
    for _ in 0..100 {
        let page = ok(fleet
            .get("/api/operations/events?host=studio-mac", &admin)
            .await);
        let entries = page["entries"].as_array().unwrap().clone();
        if entries.iter().any(|e| e["event"] == "worker.disconnected") {
            found = Value::Array(entries);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let entries = found.as_array().expect("worker.disconnected was recorded");
    let event = |name: &str| {
        entries
            .iter()
            .find(|entry| entry["event"] == name)
            .unwrap_or_else(|| panic!("{name} in {entries:?}"))
            .clone()
    };
    let connected = event("worker.connected");
    assert_eq!(connected["label"], "Studio Mac");
    let removed = event("worker.removed");
    assert_eq!(removed["label"], "Studio Mac");
    let disconnected = event("worker.disconnected");
    assert_eq!(disconnected["label"], "Studio Mac");
    assert_eq!(disconnected["reason"], "removed");
    connector.stop().await;
    fleet.stop().await;
}

/// A Mac that speaks the link protocol by hand: it says hello with `features` and returns the
/// socket and the features the hub's welcome listed.
async fn hand_mac(
    fleet: &Fleet,
    token: &str,
    features: &[&str],
) -> (
    tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
    Value,
) {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let stream = tokio::net::TcpStream::connect(fleet.address).await.unwrap();
    let mut request = format!(
        "ws://{}{}",
        fleet.host(),
        tether_hub_link::protocol::CONTROL_PATH
    )
    .into_client_request()
    .unwrap();
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    let (mut control, _) = tokio_tungstenite::client_async(request, stream)
        .await
        .unwrap();
    let hello = json!({"type": "hello", "protocol": tether_hub_link::protocol::PROTOCOL_VERSION,
                       "tether_version": "0.6.0", "features": features});
    control
        .send(Message::text(hello.to_string()))
        .await
        .unwrap();
    loop {
        let message = tokio::time::timeout(std::time::Duration::from_secs(10), control.next())
            .await
            .unwrap();
        if let Some(Ok(Message::Text(text))) = message {
            let welcome: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(welcome["type"], "welcome");
            return (control, welcome["features"].clone());
        }
    }
}

/// The rows saved for `event` from the Mac named `label`, once there are at least `count`.
async fn saved(fleet: &Fleet, admin: &str, event: &str, label: &str, count: usize) -> Vec<Value> {
    let path = format!(
        "/api/operations/events?lines=512&event={event}&host={}",
        label.replace(' ', "%20")
    );
    for _ in 0..100 {
        let page = ok(fleet.get(&path, admin).await);
        let entries = page["entries"].as_array().unwrap().clone();
        if entries.len() >= count {
            return entries;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("fewer than {count} {event} rows for {label}");
}

fn device(n: usize) -> String {
    format!("00000000-0000-0000-0000-{n:012X}")
}

#[tokio::test]
async fn a_mac_reports_events_that_are_limited_and_stamped_with_its_own_name() {
    let fleet = Fleet::start("operations-mac-events").await;
    let admin = admin(&fleet).await;
    let studio = fleet.add_mac("Studio Mac");
    let other = fleet.add_mac("Other Mac");
    let (mut control, features) = hand_mac(&fleet, &studio, &["events_v1"]).await;
    assert!(
        features.as_array().unwrap().contains(&json!("events_v1")),
        "{features}"
    );
    let (_other, _) = hand_mac(&fleet, &other, &["events_v1"]).await;

    // 130 events in one minute: the hub takes 120. Each claims to come from the other Mac, and
    // one carries a reason that is not a short code; neither is kept.
    let events: Vec<Value> = (0..130)
        .map(|n| {
            json!({"event": "warmed", "at": 1_700_000_000, "device": device(n),
                   "reason": if n == 0 { "not a code" } else { "pool" },
                   "host_id": "Other Mac", "mac": "Other Mac"})
        })
        .collect();
    let message = json!({"type": "events", "events": events, "dropped": 3});
    control
        .send(Message::text(message.to_string()))
        .await
        .unwrap();
    // An event kind from a later version is skipped, and the link stays up.
    let later = json!({"type": "events", "events": [{"event": "teleported", "at": 1}]});
    control
        .send(Message::text(later.to_string()))
        .await
        .unwrap();

    let ready = saved(&fleet, &admin, "device.ready", "Studio Mac", 120).await;
    assert_eq!(ready.len(), 120);
    let mac = ready[0]["mac"].clone();
    for row in &ready {
        assert_eq!(row["label"], "Studio Mac", "{row}");
        assert_eq!(row["mac"], mac, "{row}");
    }
    assert!(ready.iter().any(|row| row["reason"].is_null()));
    assert!(ready.iter().filter(|row| row["reason"] == "pool").count() == 119);
    let dropped = saved(&fleet, &admin, "worker.events-dropped", "Studio Mac", 1).await;
    assert_eq!(dropped[0]["number"], 3);
    let page = ok(fleet
        .get("/api/operations/events?lines=512&host=Other%20Mac", &admin)
        .await);
    assert!(
        page["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["event"] != "device.ready"),
        "{page}"
    );
}

#[tokio::test]
async fn save_events_ignore_incomplete_success_before_recording_the_id() {
    let mut fleet = Fleet::start("operations-save-events").await;
    let admin = admin(&fleet).await;
    let token = fleet.add_mac("Studio Mac");
    let (mut control, _) = hand_mac(&fleet, &token, &["events_v1"]).await;
    let at = chrono::Utc::now().timestamp();
    let end = |id: &str, version: &str, reason: &str, digest: Option<&str>| {
        json!({"event": "baseline_save_ended", "at": at, "reason": reason,
               "more": {"id": id, "baseline": version, "save": format!("save-{id}"), "digest": digest}})
    };
    let digest = "AB".repeat(32);
    let mut no_save = end("third", "shop@3", "saved", Some(&digest));
    no_save["more"]["save"] = Value::Null;
    let first = json!({"type": "events", "events": [
        end("first", "shop@1", "saved", None),
        end("second", "shop@2", "saved", Some(&"g".repeat(64))),
        no_save,
        end("fourth", "shop", "saved", Some(&digest)),
        end("fifth", "shop@5", "saved", Some("ab")),
        {"event": "warmed", "at": at, "device": device(1)}
    ]});
    control
        .send(Message::text(first.to_string()))
        .await
        .unwrap();
    // The next event is already on disk, so every earlier row would be there too.
    let ready = saved(&fleet, &admin, "device.ready", "Studio Mac", 1).await;
    assert_eq!(ready[0]["device"], device(1));
    let event = "baseline.save_ended";
    let rows = saved(&fleet, &admin, event, "Studio Mac", 0).await;
    assert!(rows.is_empty(), "{rows:?}");

    let success = end("first", "shop@1", "saved", Some(&digest));
    let failure = end("second", "shop@2", "not_quiet", None);
    let retry = json!({"type": "events", "events": [success, failure, success, failure]});
    control
        .send(Message::text(retry.to_string()))
        .await
        .unwrap();
    drop(control);
    saved(&fleet, &admin, "worker.disconnected", "Studio Mac", 1).await;
    let rows = saved(&fleet, &admin, event, "Studio Mac", 2).await;
    assert_eq!(rows.len(), 2, "{rows:?}");
    for (version, reason) in [("shop@1", "saved"), ("shop@2", "not_quiet")] {
        assert!(
            rows.iter()
                .any(|row| row["baseline"] == version && row["reason"] == reason)
        );
    }
    assert!(
        rows.iter()
            .all(|row| row.get("digest").is_none() && row.get("save").is_none())
    );
    fleet.stop().await;
}

#[tokio::test]
async fn a_mac_from_before_event_reports_gets_no_offer_and_its_events_are_ignored() {
    let fleet = Fleet::start("operations-old-mac").await;
    let admin = admin(&fleet).await;
    written(&fleet, &admin).await;
    let token = fleet.add_mac("Old Mac");
    let (mut control, features) = hand_mac(&fleet, &token, &[]).await;
    assert!(
        !features
            .as_array()
            .is_some_and(|list| list.contains(&json!("events_v1")))
    );
    let message =
        json!({"type": "events", "events": [{"event": "warmed", "at": 1, "device": device(1)}]});
    control
        .send(Message::text(message.to_string()))
        .await
        .unwrap();
    // Devices sent afterwards still arrive: the link stayed up.
    let devices = json!({"type": "devices", "devices": [{"id": device(1), "name": "Test iPhone",
                         "kind": "simulator", "platform": "iOS", "state": "booted"}]});
    control
        .send(Message::text(devices.to_string()))
        .await
        .unwrap();
    let mut state = Value::Null;
    for _ in 0..100 {
        state =
            ok(fleet.get("/api/fleet", &admin).await)["hosts"][0]["devices"][0]["state"].clone();
        if state == "booted" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(state, "booted");
    // Events are written in the order they are queued, so once the disconnect is saved, a row for
    // the event sent before it would be saved too.
    drop(control);
    saved(&fleet, &admin, "worker.disconnected", "Old Mac", 1).await;
    let page = ok(fleet
        .get(
            "/api/operations/events?lines=512&event=device.ready",
            &admin,
        )
        .await);
    assert_eq!(page["entries"], json!([]), "{page}");
}

#[tokio::test]
async fn an_expired_mac_token_is_refused_by_name_and_an_unknown_one_anonymously() {
    let mut fleet = Fleet::start("operations-expired-mac").await;
    let admin = admin(&fleet).await;
    written(&fleet, &admin).await;
    let mut fields = json!({"host": true, "days": 1});
    fields["name"] = json!("Lab Mac");
    let mac = secret(token(&fleet, &admin, fields).await);
    // A day later, as far as the hub can tell: the token's end moves into the past.
    let file = fleet.state_dir.join("hub.json");
    let mut stored: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let hash = tether_hub::secrets::hash(&mac);
    for person in stored["team"]["people"].as_array_mut().unwrap() {
        for token in person["tokens"].as_array_mut().unwrap() {
            if token["hash"]
                .as_str()
                .is_some_and(|stored| stored.ends_with(hash.as_str()))
            {
                token["expires"] = json!(1_000_000_000);
            }
        }
    }
    std::fs::write(&file, serde_json::to_vec_pretty(&stored).unwrap()).unwrap();
    let knock = async |token: &str| {
        let header = format!("Bearer {token}");
        let path = tether_hub_link::protocol::CONTROL_PATH;
        fleet
            .send("GET", path, &[("authorization", &header)], "")
            .await
    };
    let mut named = Vec::new();
    for _ in 0..100 {
        knock(&mac).await;
        let page = ok(fleet
            .get(
                "/api/operations/events?lines=512&event=worker.refused",
                &admin,
            )
            .await);
        named = page["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["label"] == "Lab Mac")
            .cloned()
            .collect();
        if !named.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(
        named.first().map(|row| row["reason"].clone()),
        Some(json!("token-expired")),
        "{named:?}"
    );
    assert!(named[0]["mac"].is_string());

    knock("thub_host_not-a-real-token").await;
    let mut unknown = None;
    for _ in 0..100 {
        let page = ok(fleet
            .get(
                "/api/operations/events?lines=512&event=worker.refused",
                &admin,
            )
            .await);
        unknown = page["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["reason"] == "unknown-token")
            .cloned();
        if unknown.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let row = unknown.expect("the unknown token's refusal was never recorded");
    assert!(row["mac"].is_null() && row["label"].is_null(), "{row}");
    fleet.stop().await;
}

#[tokio::test]
async fn a_device_that_leaves_its_macs_list_while_held_is_recorded_as_lost() {
    let mut fleet = Fleet::start("operations-device-lost").await;
    let admin = admin(&fleet).await;
    let token = fleet.add_mac("Studio Mac");
    let (mut control, _) = hand_mac(&fleet, &token, &["sessions"]).await;
    let row = |n: usize, held: bool| {
        let mut row = json!({"id": device(n), "name": "Test iPhone", "kind": "simulator",
                             "platform": "iOS", "os_version": "26.0", "state": "booted"});
        if held {
            row["session"] = json!({"state": "held", "holder": "local", "since": 1_700_000_000});
        }
        row
    };
    let devices = |rows: Vec<Value>| json!({"type": "devices", "devices": rows}).to_string();
    control
        .send(Message::text(devices(vec![row(1, true), row(2, false)])))
        .await
        .unwrap();
    for _ in 0..100 {
        let hosts = ok(fleet.get("/api/fleet", &admin).await)["hosts"].clone();
        if hosts[0]["devices"]
            .as_array()
            .is_some_and(|rows| rows.len() == 2)
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    // Both leave: only the held one was lost.
    control
        .send(Message::text(devices(Vec::new())))
        .await
        .unwrap();
    let lost = saved(&fleet, &admin, "device.absence-detected", "Studio Mac", 1).await;
    // Both losses would be queued before the disconnect, and events are written in order.
    drop(control);
    saved(&fleet, &admin, "worker.disconnected", "Studio Mac", 1).await;
    let lost_again = saved(&fleet, &admin, "device.absence-detected", "Studio Mac", 1).await;
    assert_eq!(lost_again.len(), 1, "{lost:?}");
    assert_eq!(lost_again[0]["device"], device(1));
    fleet.stop().await;
}

/// A Mac that can say why a held device was lost says so first. The device leaves its list later,
/// which is the same loss: one event, with the Mac's reason, also after a new connection.
#[tokio::test]
async fn a_loss_the_mac_reported_is_not_recorded_again_when_the_device_leaves_its_list() {
    let mut fleet = Fleet::start("operations-loss-told").await;
    let admin = admin(&fleet).await;
    let token = fleet.add_mac("Studio Mac");
    let features = ["sessions", tether_hub_link::protocol::FEATURE_EVENTS];
    let held = || {
        json!({"type": "devices", "devices": [
            {"id": device(1), "name": "Test iPhone", "kind": "simulator", "platform": "iOS",
             "os_version": "26.0", "state": "booted",
             "session": {"state": "held", "holder": "local", "since": 1_700_000_000}}]})
        .to_string()
    };
    let listed = async |wanted: usize| {
        for _ in 0..1200 {
            let hosts = ok(fleet.get("/api/fleet", &admin).await)["hosts"].clone();
            if hosts[0]["devices"]
                .as_array()
                .is_some_and(|rows| rows.len() == wanted)
            {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("the list never had {wanted} devices");
    };
    let (mut control, _) = hand_mac(&fleet, &token, &features).await;
    control.send(Message::text(held())).await.unwrap();
    listed(1).await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let lost = json!({"type": "events", "events": [
        {"event": "lost", "at": now, "device": device(1), "reason": "process_ended"},
        {"event": "a_later_word", "at": now, "device": device(1)}]});
    control.send(Message::text(lost.to_string())).await.unwrap();
    let told = saved(&fleet, &admin, "device.absence-detected", "Studio Mac", 1).await;
    assert_eq!(told[0]["reason"], "process_ended", "{told:?}");
    assert_eq!(told[0]["device"], device(1));
    // The link breaks and comes back before the device leaves the list.
    drop(control);
    let (mut control, _) = hand_mac(&fleet, &token, &features).await;
    control.send(Message::text(held())).await.unwrap();
    listed(1).await;
    let empty = json!({"type": "devices", "devices": []}).to_string();
    control.send(Message::text(empty)).await.unwrap();
    listed(0).await;
    // Events are written in the order they are queued, so once this later one is saved, a second
    // loss would be saved too.
    let warmed = json!({"type": "events", "events": [
        {"event": "warmed", "at": now, "device": device(1)}]});
    control
        .send(Message::text(warmed.to_string()))
        .await
        .unwrap();
    saved(&fleet, &admin, "device.ready", "Studio Mac", 1).await;
    let all = saved(&fleet, &admin, "device.absence-detected", "Studio Mac", 1).await;
    assert_eq!(all.len(), 1, "{all:?}");
    fleet.stop().await;
}

/// A disposable worker lists nothing once its one hold has ended: that is its ordinary end, not a
/// lost device, so the hub records nothing (and so raises no `device.lost` alert).
#[tokio::test]
async fn a_disposable_worker_that_ends_its_one_hold_has_lost_nothing() {
    use tether_hub_link::protocol::{
        FEATURE_ADMISSION, FEATURE_AGENTS_ONLY, FEATURE_DEVICE_AGENT, FEATURE_SESSIONS,
        FEATURE_SINGLE_USE,
    };
    let mut fleet = Fleet::start("operations-worker-ends").await;
    let admin = admin(&fleet).await;
    let token = fleet.add_mac("Worker Mac");
    let features = [
        FEATURE_SESSIONS,
        FEATURE_ADMISSION,
        FEATURE_DEVICE_AGENT,
        FEATURE_AGENTS_ONLY,
        FEATURE_SINGLE_USE,
    ];
    let (mut control, _) = hand_mac(&fleet, &token, &features).await;
    let connected = saved(&fleet, &admin, "worker.connected", "Worker Mac", 1).await;
    assert_eq!(connected[0]["reason"], "single-use", "{connected:?}");
    let held = json!({"id": device(1), "name": "Test iPhone", "kind": "simulator",
                      "platform": "iOS", "os_version": "26.0", "state": "booted",
                      "session": {"state": "held", "holder": "local", "since": 1_700_000_000}});
    let devices = |rows: Vec<Value>| json!({"type": "devices", "devices": rows}).to_string();
    control
        .send(Message::text(devices(vec![held])))
        .await
        .unwrap();
    for _ in 0..100 {
        let hosts = ok(fleet.get("/api/fleet", &admin).await)["hosts"].clone();
        if hosts[0]["devices"]
            .as_array()
            .is_some_and(|rows| rows.len() == 1)
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    // The hold ended and the worker retires: it lists nothing.
    control
        .send(Message::text(devices(Vec::new())))
        .await
        .unwrap();
    let mut empty = false;
    for _ in 0..100 {
        let hosts = ok(fleet.get("/api/fleet", &admin).await)["hosts"].clone();
        empty = hosts[0]["devices"].as_array().is_some_and(Vec::is_empty);
        if empty {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(empty, "the list never became empty");
    // A loss would be queued before the disconnect, and events are written in order.
    drop(control);
    saved(&fleet, &admin, "worker.disconnected", "Worker Mac", 1).await;
    let page = ok(fleet
        .get(
            "/api/operations/events?lines=512&event=device.absence-detected",
            &admin,
        )
        .await);
    assert_eq!(page["entries"], json!([]), "{page}");
    fleet.stop().await;
}

/// A disposable worker's life through the real link: what it reports before its link reaches the
/// hub (replenishing, provisioned, warmed) arrives in order, and what it reports as it retires
/// arrives before the link closes when the worker waits for the queue to drain, as the daemon does.
#[tokio::test]
async fn a_workers_first_and_last_events_reach_the_hub() {
    use tether_hub_link::protocol::{HostEvent, HostEventKind};
    let mut fleet = Fleet::start("operations-worker-life").await;
    let admin = admin(&fleet).await;
    let token = fleet.add_mac("Worker Mac");
    let page = crate::support::PageServer::start("worker").await;
    let mut config = tether_hub_link::ConnectorConfig::new(fleet.origin(), &token, page.address);
    config.reports_events = true;
    let event = |kind, n: usize| HostEvent {
        event: kind,
        at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64,
        device: Some(device(n)),
        reason: None,
        count: None,
        more: None,
    };
    let connector =
        tether_hub_link::Connector::start(config, crate::support::StandIn::new("Test iPhone"))
            .unwrap();
    // Reported at once, before the link is up.
    connector.report_event(event(HostEventKind::Replenishing, 1));
    connector.report_event(event(HostEventKind::Provisioned, 1));
    connector.report_event(event(HostEventKind::Warmed, 1));
    let first = saved(&fleet, &admin, "device.ready", "Worker Mac", 1).await;
    assert_eq!(first[0]["device"], device(1));
    let page_of = ok(fleet
        .get("/api/operations/events?lines=512&host=Worker%20Mac", &admin)
        .await);
    let mut rows: Vec<(u64, String)> = page_of["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["device"] == device(1))
        .map(|row| {
            (
                row["sequence"].as_u64().unwrap(),
                row["event"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    rows.sort();
    let order: Vec<&str> = rows.iter().map(|(_, event)| event.as_str()).collect();
    assert_eq!(
        order,
        [
            "warm-pool.replenishing",
            "device.provisioned",
            "device.ready"
        ]
    );

    // Retirement: report, wait for the queue, then stop.
    connector.report_event(event(HostEventKind::Retired, 1));
    assert!(
        connector
            .event_outbox()
            .drained(std::time::Duration::from_secs(3))
            .await
    );
    connector.stop().await;
    let last = saved(&fleet, &admin, "device.deleted", "Worker Mac", 1).await;
    assert_eq!(last[0]["device"], device(1));
    fleet.stop().await;
}

/// What a Mac says of a slow start, its cleanup, its drivers and an idle device is kept as typed
/// events, each at the Mac's own time as far as its last connection allows, without other text.
#[tokio::test]
async fn slow_starts_cleanup_drivers_and_idle_use_are_typed_events() {
    use tether_hub_link::protocol::{HostEvent, HostEventKind};
    let mut fleet = Fleet::start("operations-device-events").await;
    let admin = admin(&fleet).await;
    let token = fleet.add_mac("Lab Mac");
    let page = crate::support::PageServer::start("lab").await;
    let mut config = tether_hub_link::ConnectorConfig::new(fleet.origin(), &token, page.address);
    config.reports_events = true;
    let connector =
        tether_hub_link::Connector::start(config, crate::support::StandIn::new("Test iPhone"))
            .unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let sent = [
        (
            HostEventKind::BootStalled,
            "device.boot_stalled",
            Some("bootstatus"),
            None,
        ),
        (HostEventKind::Recovered, "device.recovered", None, None),
        (
            HostEventKind::BaselineSaveEnded,
            "baseline.save_ended",
            Some("not_quiet"),
            None,
        ),
        (
            HostEventKind::RecoveryFailed,
            "device.recovery_failed",
            None,
            None,
        ),
        (HostEventKind::Purged, "device.purged", None, None),
        (
            HostEventKind::PurgeFailed,
            "device.purge_failed",
            None,
            None,
        ),
        (
            HostEventKind::DriverStarted,
            "driver.started",
            Some("xctest"),
            None,
        ),
        (
            HostEventKind::IdleCpu,
            "device.idle_cpu",
            Some("slim"),
            Some(7),
        ),
        (
            HostEventKind::CleanupStalled,
            "cleanup.stalled",
            Some("shutdown"),
            None,
        ),
        (
            HostEventKind::CreationStalled,
            "device.creation_stalled",
            Some("clone"),
            None,
        ),
    ];
    for (kind, _, reason, count) in sent {
        connector.report_event(HostEvent {
            event: kind,
            at: now,
            device: Some(device(1)),
            reason: reason.map(str::to_owned),
            count,
            more: None,
        });
    }
    // A sentence or a path in place of a code is left out.
    connector.report_event(HostEvent {
        event: HostEventKind::BootStalled,
        at: now,
        device: Some(device(2)),
        reason: Some("/Users/someone/Devices".into()),
        count: None,
        more: None,
    });
    for (_, name, reason, count) in sent {
        let wanted = if name == "device.boot_stalled" { 2 } else { 1 };
        let rows = saved(&fleet, &admin, name, "Lab Mac", wanted).await;
        let row = rows
            .iter()
            .find(|row| row["device"] == device(1))
            .unwrap_or_else(|| panic!("{name}: {rows:?}"));
        assert_eq!(row["reason"].as_str(), reason, "{name}");
        assert_eq!(row["number"].as_u64(), count.map(u64::from), "{name}");
        for row in rows.iter().filter(|row| row["device"] == device(2)) {
            assert!(row.get("reason").is_none(), "{row}");
        }
    }
    connector.stop().await;
    fleet.stop().await;
}

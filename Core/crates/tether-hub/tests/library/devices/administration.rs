//! Ending holds as an administrator, from the hub's own computer and from another one, and what
//! an administrator token reaches.
use super::refusals::{Client, booking, id, token};
use super::*;
use crate::support::Answer;
use tether_hub::administration::command;
use tether_hub_link::baseline::removal::{self, Answer as Removal};
use tether_hub_link::dial::HubStream;
use tether_hub_link::protocol::{HostEvent, HostEventKind, More};

type Hold = WsByteStream<HubStream>;

const HOLDS: &str = "/api/v1/admin/holds";
const RELEASE: &str = "/api/v1/admin/holds/release";
const TOKENS: &str = "/api/v1/admin/tokens";
const TOLD: &str = "An administrator ended this hold: Needed for a demonstration.";
const REASON: &str = "Needed for a demonstration.";

async fn open(fleet: &Fleet, key: &str, path: &str) -> Hold {
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    WsByteStream::new(dial.open(path, key).await.unwrap())
}

async fn ready(fleet: &Fleet, key: &str, path: &str) -> Hold {
    let mut stream = open(fleet, key, path).await;
    let reply = agent::receive(&mut stream, MAX_REPLY).await.unwrap();
    assert!(matches!(reply, Reply::Ready));
    stream
}

/// The sentence a client is told last.
async fn told(stream: &mut Hold) -> String {
    timeout(Duration::from_secs(20), async {
        loop {
            if let Reply::Failed { message } = agent::receive(stream, MAX_REPLY).await.unwrap() {
                return message;
            }
        }
    })
    .await
    .expect("the client is told that its hold is over")
}

/// A Mac whose cleanup after an agent waits for the returned signal.
fn slow_mac() -> (TestMac, Arc<tokio::sync::Notify>) {
    let cleanup = Arc::<tokio::sync::Notify>::default();
    let mac = TestMac {
        cleanup: Some(cleanup.clone()),
        ..TestMac::default()
    };
    (mac, cleanup)
}

/// The id of the run called `name`, the same whenever this process asks.
fn run(name: &str) -> String {
    static BEGUN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let begun = BEGUN.get_or_init(|| id(0, 0));
    let stamp = begun.split_once('-').unwrap().0;
    let number: u32 = name.bytes().map(u32::from).sum();
    format!("{stamp}-00000000-0000-4000-8000-{number:012}")
}

fn select(row: &Value, name: &str) -> Value {
    json!({"sessionId": row["sessionId"], "revision": row["revision"], "leaseSeconds": 600,
        "waitSeconds": 300, "runId": run(name)})
}

fn attach(id: &str, row: &Value) -> String {
    format!(
        "{}/attach?sessionId={}&revision={}",
        booking(id),
        row["sessionId"].as_str().unwrap(),
        row["revision"].as_str().unwrap()
    )
}

fn direct(row: &Value, wait: &str) -> String {
    format!(
        "/api/v1/devices/{}?revision={}{wait}",
        row["sessionId"].as_str().unwrap(),
        row["revision"].as_str().unwrap()
    )
}

async fn holds(fleet: &Fleet, admin: &str) -> Vec<Value> {
    ok(fleet.get(HOLDS, admin).await)["holds"]
        .as_array()
        .unwrap()
        .clone()
}

/// Waits until this many holds and waiting requests are listed, and returns them.
async fn until_held(fleet: &Fleet, admin: &str, count: usize) -> Vec<Value> {
    let mut found = Vec::new();
    eventually("the holds are listed", async || {
        found = holds(fleet, admin).await;
        found.len() == count
    })
    .await;
    found
}

/// Waits until the Mac lists the hold it has. The hub learns that a device is free from a list
/// without the hold, so it has to have seen one with it.
async fn until_the_mac_lists_it(fleet: &Fleet, admin: &str) {
    eventually("the Mac lists the hold", async || {
        let listed = ok(fleet.get("/api/fleet", admin).await);
        let devices = listed["hosts"][0]["devices"].as_array().unwrap();
        devices.iter().any(|device| !device["session"].is_null())
    })
    .await;
}

async fn release(fleet: &Fleet, admin: &str, body: Value) -> Value {
    let answer = send(fleet, admin, "POST", RELEASE, body).await;
    assert_eq!(answer.status, StatusCode::ACCEPTED, "{}", answer.text());
    answer.json()
}

async fn progress(fleet: &Fleet, admin: &str, job: &Value) -> Value {
    let id = job["id"].as_str().unwrap();
    ok(fleet
        .get(&format!("/api/v1/admin/releases/{id}"), admin)
        .await)
}

/// The words a release ends with, once the hub knows how each device came out.
async fn results(fleet: &Fleet, admin: &str, job: &Value) -> Vec<String> {
    let mut last = Value::Null;
    eventually("the release is settled", async || {
        last = progress(fleet, admin, job).await;
        last["settled"] == true
    })
    .await;
    let items = last["items"].as_array().unwrap().iter();
    items
        .map(|item| item["result"].as_str().unwrap().to_owned())
        .collect()
}

async fn events(fleet: &Fleet, admin: &str, event: &str, count: usize) -> Vec<Value> {
    let mut found = Vec::new();
    let path = format!("/api/operations/events?event={event}");
    eventually(event, async || {
        found = ok(fleet.get(&path, admin).await)["entries"]
            .as_array()
            .unwrap()
            .clone();
        found.len() >= count
    })
    .await;
    assert_eq!(found.len(), count, "{found:?}");
    found
}

fn allow_tokens(fleet: &Fleet, on: bool) {
    let value = if on { "on" } else { "off" };
    tether_hub::settings::update(&fleet.state, |file| {
        file.insert("admin-tokens".into(), value.into());
        Ok(())
    })
    .unwrap();
}

/// Turns administrator tokens on and makes one for whoever `cookie` belongs to.
async fn admin_token(fleet: &Fleet, cookie: &str) -> (String, String) {
    allow_tokens(fleet, true);
    let mut made = Value::Null;
    eventually("administrator tokens can be made", async || {
        let body = json!({"name": "Night shift", "days": 30});
        let answer = send(fleet, cookie, "POST", TOKENS, body).await;
        made = answer.json();
        answer.status == StatusCode::OK
    })
    .await;
    let text = |name: &str| made[name].as_str().unwrap().to_owned();
    (text("id"), text("token"))
}

/// Lets token `id` end now, as its last day does.
fn end_token(fleet: &Fleet, id: &str) {
    let path = fleet.state_dir.join("hub.json");
    let mut stored: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let people = stored["team"]["people"].as_array_mut().unwrap();
    let token = (people.iter_mut())
        .flat_map(|person| person["tokens"].as_array_mut().unwrap())
        .find(|token| token["id"] == id)
        .unwrap();
    token["expires"] = json!(1);
    let partial = fleet.state_dir.join("hub.json.new");
    std::fs::write(&partial, stored.to_string()).unwrap();
    let private = std::os::unix::fs::PermissionsExt::from_mode(0o600);
    std::fs::set_permissions(&partial, private).unwrap();
    std::fs::rename(&partial, &path).unwrap();
}

async fn with(fleet: &Fleet, key: &str, path: &str, more: &[(&str, &str)]) -> Answer {
    let bearer = format!("Bearer {key}");
    let mut headers = vec![("authorization", bearer.as_str())];
    headers.extend(more);
    fleet.send("GET", path, &headers, "").await
}

fn tags_path(device: &str) -> String {
    format!("/api/v1/admin/devices/{device}/tags")
}

/// Gives a device these tags from the hub.
async fn give(fleet: &Fleet, admin: &str, device: &Value, tags: &[&str]) -> Value {
    let path = tags_path(device.as_str().unwrap());
    ok(send(fleet, admin, "PUT", &path, json!({"tags": tags})).await)
}

/// Runs `tether hub <words>` and returns what it prints.
async fn near(fleet: &Fleet, words: &[&str], json: bool) -> Result<String, command::Failure> {
    let settings = tether_hub::command::Settings::for_folder(&fleet.state_dir);
    let command = command::parse(words).unwrap();
    let mut out = Vec::new();
    command::run(&command, &settings, json, &mut out).await?;
    Ok(String::from_utf8(out).unwrap())
}

#[tokio::test]
async fn a_released_booking_ends_with_the_reason_and_is_released_only_once_the_mac_is_done() {
    let mut fleet = Fleet::start("release-one").await;
    let admin = admin(&fleet).await;
    let key = token(&fleet, &admin, true).await;
    let client = Client {
        fleet: &fleet,
        bearer: format!("Bearer {key}"),
    };
    let page = PageServer::start("mac").await;
    let (actions, cleanup) = slow_mac();
    let mac = fleet
        .connect_actions(&fleet.add_mac("Agents"), &page, Arc::new(actions), true)
        .await;
    let row = client.row("simulator").await;
    let (first, second) = (id(0, 1), id(0, 2));
    ok(client.post(&booking(&first), select(&row, "nightly")).await);
    client.until(&first, "reserved").await;
    let mut stream = ready(&fleet, &key, &attach(&first, &row)).await;
    client.until(&first, "attached").await;
    until_the_mac_lists_it(&fleet, &admin).await;
    let mut other = select(&row, "other");
    other["label"] = json!("Checkout smoke");
    ok(client.post(&booking(&second), other).await);

    let listed = until_held(&fleet, &admin, 2).await;
    let of = |name: &str| {
        let run = run(name);
        listed.iter().find(|hold| hold["run"] == *run).unwrap()
    };
    let held = of("nightly");
    for (name, value) in [
        ("kind", "booking"),
        ("state", "held"),
        ("host_name", "Agents"),
        ("device_name", "Virtual"),
        ("holder", "Devices"),
        ("booking", first.as_str()),
    ] {
        assert_eq!(held[name], value, "{held}");
    }
    assert!(held["until"].as_i64().unwrap() > held["since"].as_i64().unwrap());
    assert_eq!(of("other")["state"], "waiting");
    assert_eq!(of("other")["label"], "Checkout smoke");
    assert_eq!(held["label"], Value::Null);
    assert!(!json!(listed).to_string().contains(&key));

    // One hold needs no question. Until the Mac has cleaned up nobody says it is released, and
    // nobody else gets the device.
    let job = release(
        &fleet,
        &admin,
        json!({"holds": [held["id"]], "reason": REASON}),
    )
    .await;
    assert_eq!(job["items"].as_array().unwrap().len(), 1);
    eventually("the holder is told", async || {
        ok(client.get(&booking(&first)).await)["code"] == "ended_by_operator"
    })
    .await;
    let receipt = ok(client.get(&booking(&first)).await);
    assert_eq!(receipt["reason"], REASON);
    assert_eq!(receipt["release"]["state"], "pending");
    let slots = ok(client.get("/api/v1/status").await)["slots"].clone();
    assert_eq!(slots["account"]["held"], 1, "{slots}");
    sleep(Duration::from_millis(500)).await;
    let now = progress(&fleet, &admin, &job).await;
    assert_eq!(now["items"][0]["result"], "cleaning", "{now}");
    assert_eq!(now["settled"], false);
    assert_eq!(ok(client.get(&booking(&second)).await)["status"], "pending");
    let closed = agent::receive::<Reply>(&mut stream, MAX_REPLY);
    assert!(
        timeout(Duration::from_secs(5), closed)
            .await
            .unwrap()
            .is_err()
    );

    cleanup.notify_one();
    assert_eq!(results(&fleet, &admin, &job).await, ["released"]);
    let receipt = ok(client.get(&booking(&first)).await);
    assert_eq!(receipt["release"]["state"], "done");
    client.until(&second, "reserved").await;

    // The device was never opened for this one, so nothing has to be cleaned.
    let job = release(&fleet, &admin, json!({"run": run("other")})).await;
    assert_eq!(results(&fleet, &admin, &job).await, ["released"]);
    let receipt = ok(client.get(&booking(&second)).await);
    assert_eq!(receipt["code"], "ended_by_operator");
    assert_eq!(receipt["reason"], Value::Null);
    until_held(&fleet, &admin, 0).await;

    let entries = json!(events(&fleet, &admin, "admin.hold-released", 2).await).to_string();
    for part in [REASON, first.as_str(), second.as_str()] {
        assert!(entries.contains(part), "{part}: {entries}");
    }
    assert!(!entries.contains(&key));
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn more_than_one_hold_ends_only_with_yes_and_each_only_once() {
    let mut fleet = Fleet::start("release-many").await;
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
    let row = client.row("simulator").await;
    let (first, second, third) = (id(0, 1), id(0, 2), id(0, 3));
    ok(client.post(&booking(&first), select(&row, "nightly")).await);
    client.until(&first, "reserved").await;
    ok(client
        .post(&booking(&second), select(&row, "nightly"))
        .await);
    let listed = until_held(&fleet, &admin, 2).await;
    let tokens = &listed[0]["token"];

    for choice in [
        json!({"all": true}),
        json!({"run": run("nightly")}),
        json!({"host": "Agents"}),
        json!({"token": tokens}),
        json!({"holds": [listed[0]["id"], listed[1]["id"]], "yes": false}),
    ] {
        let answer = send(&fleet, &admin, "POST", RELEASE, choice.clone()).await;
        assert_eq!(answer.status, StatusCode::CONFLICT, "{choice}");
        let said = answer.json();
        assert_eq!(said["code"], "confirmation_needed");
        assert_eq!(said["matches"].as_array().unwrap().len(), 2, "{said}");
        assert!(
            said["error"]
                .as_str()
                .unwrap()
                .starts_with("2 holds match.")
        );
    }
    let refused = near(&fleet, &["release", "--all"], false)
        .await
        .unwrap_err();
    assert!(refused.usage, "{refused:?}");
    assert!(refused.message.contains("Virtual on Agents"), "{refused:?}");
    for unknown in [
        json!({"host": "none", "yes": true}),
        json!({"holds": [listed[0]["id"], "none"], "yes": true}),
    ] {
        let answer = send(&fleet, &admin, "POST", RELEASE, unknown).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND);
    }
    assert_eq!(client.until(&first, "reserved").await["code"], Value::Null);
    assert_eq!(
        client.until(&second, "pending").await["reason"],
        Value::Null
    );
    let none = release(&fleet, &admin, json!({"run": run("unheard-of")})).await;
    assert_eq!(
        (&none["settled"], &none["items"]),
        (&json!(true), &json!([]))
    );

    // Two administrators at once end each hold once, and both hear how it came out.
    let all = json!({"all": true, "yes": true, "reason": REASON});
    let (one, other) = tokio::join!(
        send(&fleet, &admin, "POST", RELEASE, all.clone()),
        send(&fleet, &admin, "POST", RELEASE, all),
    );
    for answer in [one, other] {
        assert_eq!(answer.status, StatusCode::ACCEPTED, "{}", answer.text());
        for result in results(&fleet, &admin, &answer.json()).await {
            assert_eq!(result, "released");
        }
    }
    for id in [&first, &second] {
        let receipt = ok(client.get(&booking(id)).await);
        assert_eq!(receipt["code"], "ended_by_operator", "{receipt}");
        assert_eq!(receipt["reason"], REASON);
    }
    events(&fleet, &admin, "admin.hold-released", 2).await;
    for row in events(&fleet, &admin, "booking.released", 2).await {
        assert_eq!(row["reason"], "ended-by-administrator", "{row}");
    }

    // The journal tells one that its own client ended from those.
    let own = id(0, 4);
    ok(client.post(&booking(&own), select(&row, "own")).await);
    client.until(&own, "reserved").await;
    ok(client
        .post(&format!("{}/cancel", booking(&own)), json!({}))
        .await);
    until_held(&fleet, &admin, 0).await;
    let ended = events(&fleet, &admin, "booking.released", 3).await;
    let mine = ended.iter().find(|row| row["booking"] == own.as_str());
    assert_eq!(mine.unwrap()["reason"], "cancelled", "{ended:?}");

    // A hold its own client ends at the same moment is over either way.
    ok(client.post(&booking(&third), select(&row, "last")).await);
    client.until(&third, "reserved").await;
    let hold = until_held(&fleet, &admin, 1).await[0]["id"].clone();
    let cancel = format!("{}/cancel", booking(&third));
    let (cancelled, released) = tokio::join!(
        client.post(&cancel, json!({})),
        send(&fleet, &admin, "POST", RELEASE, json!({"holds": [hold]})),
    );
    assert!(!cancelled.status.is_server_error(), "{}", cancelled.text());
    match released.status {
        StatusCode::ACCEPTED => {
            let job = released.json();
            assert_eq!(results(&fleet, &admin, &job).await, ["released"]);
        }
        status => assert_eq!(status, StatusCode::NOT_FOUND, "{}", released.text()),
    }
    until_held(&fleet, &admin, 0).await;
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn a_direct_hold_and_the_request_that_waits_for_it_are_told_why_they_end() {
    let mut fleet = Fleet::start("release-direct").await;
    let admin = admin(&fleet).await;
    let developer = colleague(&fleet, &admin, "developer").await;
    let key = token(&fleet, &admin, true).await;
    let other = token(&fleet, &developer, true).await;
    let client = Client {
        fleet: &fleet,
        bearer: format!("Bearer {key}"),
    };
    let page = PageServer::start("mac").await;
    let (actions, cleanup) = slow_mac();
    let held = actions.held.clone();
    let mac = fleet
        .connect_actions(&fleet.add_mac("Agents"), &page, Arc::new(actions), true)
        .await;
    let row = client.row("simulator").await;
    let mut first = ready(&fleet, &key, &direct(&row, "")).await;
    until_the_mac_lists_it(&fleet, &admin).await;
    let mut second = open(&fleet, &other, &direct(&row, "&wait=20")).await;
    let listed = until_held(&fleet, &admin, 2).await;
    let mut states: Vec<_> = (listed.iter())
        .map(|hold| {
            (
                hold["kind"].as_str().unwrap(),
                hold["state"].as_str().unwrap(),
            )
        })
        .collect();
    states.sort_unstable();
    assert_eq!(states, [("token", "held"), ("token", "waiting")]);

    let body = json!({"all": true, "yes": true, "reason": REASON});
    let job = release(&fleet, &admin, body).await;
    assert_eq!(told(&mut first).await, TOLD);
    assert_eq!(told(&mut second).await, TOLD);
    assert!(held.load(Ordering::SeqCst), "the Mac still cleans up");
    let slots = async || ok(client.get("/api/v1/status").await)["slots"].clone();
    eventually("the direct connection ended", async || {
        slots().await["token"]["held"] == 0
    })
    .await;
    assert_eq!(slots().await["account"]["held"], 1);
    assert_eq!(progress(&fleet, &admin, &job).await["settled"], false);
    cleanup.notify_one();
    assert_eq!(
        results(&fleet, &admin, &job).await,
        ["released", "released"]
    );
    assert!(!held.load(Ordering::SeqCst));
    assert_eq!(slots().await["account"]["held"], 0);
    until_held(&fleet, &admin, 0).await;
    eventually("the session says who ended it", async || {
        let past = ok(fleet.get("/api/account/sessions?state=ended", &admin).await);
        past["items"][0]["reason"] == "ended-by-administrator"
    })
    .await;
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn a_hold_whose_mac_was_asked_and_has_not_answered_is_not_released() {
    let mut fleet = Fleet::start("release-opening").await;
    let admin = admin(&fleet).await;
    let key = token(&fleet, &admin, true).await;
    let client = Client {
        fleet: &fleet,
        bearer: format!("Bearer {key}"),
    };
    let page = PageServer::start("mac").await;
    let probe = Arc::new(Inspection::default());
    probe.skip_next_open.store(true, Ordering::SeqCst);
    let actions = TestMac {
        inspection: Some(probe.clone()),
        ..TestMac::default()
    };
    let mac = fleet
        .connect_actions(&fleet.add_mac("Agents"), &page, Arc::new(actions), true)
        .await;
    let row = client.row("simulator").await;
    let mut stream = open(&fleet, &key, &direct(&row, "")).await;
    // The hub names the Mac as soon as it asked it, long before it gives the answer up.
    eventually("the Mac was asked", async || {
        let listed = holds(&fleet, &admin).await;
        listed.len() == 1 && listed[0]["state"] == "held" && listed[0]["host"].is_string()
    })
    .await;
    let body = json!({"all": true, "reason": REASON});
    let job = release(&fleet, &admin, body).await;
    assert_eq!(told(&mut stream).await, TOLD);
    drop(stream);
    until_held(&fleet, &admin, 0).await;
    // The Mac may still have the request, so nobody can say that the device is free.
    mac.stop().await;
    assert_eq!(results(&fleet, &admin, &job).await, ["unreachable"]);
    assert_eq!(probe.claims.load(Ordering::SeqCst), 0);
    fleet.stop().await;
}

#[tokio::test]
async fn a_mac_that_leaves_while_it_cleans_up_is_unreachable_and_not_released() {
    let mut fleet = Fleet::start("release-lost").await;
    let admin = admin(&fleet).await;
    let key = token(&fleet, &admin, true).await;
    let client = Client {
        fleet: &fleet,
        bearer: format!("Bearer {key}"),
    };
    let page = PageServer::start("mac").await;
    let (actions, cleanup) = slow_mac();
    let mac = fleet
        .connect_actions(&fleet.add_mac("Agents"), &page, Arc::new(actions), true)
        .await;
    let row = client.row("simulator").await;
    let first = id(0, 1);
    ok(client.post(&booking(&first), select(&row, "nightly")).await);
    client.until(&first, "reserved").await;
    let _stream = ready(&fleet, &key, &attach(&first, &row)).await;
    let hold = until_held(&fleet, &admin, 1).await.remove(0);
    let job = release(&fleet, &admin, json!({"holds": [hold["id"]]})).await;
    eventually("the booking is over", async || {
        ok(client.get(&booking(&first)).await)["code"] == "ended_by_operator"
    })
    .await;
    let gone = tokio::spawn(mac.stop());
    assert_eq!(results(&fleet, &admin, &job).await, ["unreachable"]);
    let receipt = ok(client.get(&booking(&first)).await);
    assert_eq!(receipt["release"]["state"], "unconfirmed");
    cleanup.notify_one();
    gone.await.unwrap();
    fleet.stop().await;
}

#[tokio::test]
async fn a_persons_session_ends_only_where_the_mac_ends_it() {
    let mut fleet = Fleet::start("release-person").await;
    let admin = admin(&fleet).await;
    let qa = colleague(&fleet, &admin, "qa").await;
    let member = ok(fleet.get("/api/account", &qa).await)["member_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let page = PageServer::start("mac").await;
    let desk = TestMac::default();
    let lab = TestMac {
        keeps_person: true,
        ..TestMac::default()
    };
    let desk_mac = fleet
        .connect_actions(
            &fleet.add_mac("Desk Mac"),
            &page,
            Arc::new(desk.clone()),
            true,
        )
        .await;
    let lab_mac = fleet
        .connect_actions(
            &fleet.add_mac("Lab Mac"),
            &page,
            Arc::new(lab.clone()),
            true,
        )
        .await;
    for mac in [&desk, &lab] {
        *mac.person.lock().unwrap() = Some(member.clone());
    }
    for hold in until_held(&fleet, &admin, 2).await {
        assert_eq!(
            (&hold["kind"], &hold["holder"]),
            (&json!("person"), &json!("qa"))
        );
        assert_eq!(hold["until"], Value::Null);
    }
    let body = json!({"host": "desk-mac", "reason": REASON});
    let job = release(&fleet, &admin, body).await;
    assert_eq!(results(&fleet, &admin, &job).await, ["released"]);
    assert!(desk.person.lock().unwrap().is_none());

    let job = release(&fleet, &admin, json!({"host": "Lab Mac"})).await;
    assert_eq!(results(&fleet, &admin, &job).await, ["refused"]);
    assert!(progress(&fleet, &admin, &job).await["items"][0]["message"].is_string());
    assert_eq!(holds(&fleet, &admin).await.len(), 1, "the session goes on");

    // A Mac that is away keeps the session closed by its own rules, and it stays listed.
    *desk.person.lock().unwrap() = Some(member);
    until_held(&fleet, &admin, 2).await;
    desk_mac.stop().await;
    eventually("the Mac is away", async || {
        let hosts = ok(fleet.get("/api/v1/admin/hosts", &admin).await);
        let mut hosts = hosts["hosts"].as_array().unwrap().iter();
        hosts.any(|host| host["id"] == "desk-mac" && host["connected"] == false)
    })
    .await;
    let failed = near(&fleet, &["release", "--host", "desk-mac"], false).await;
    assert!(!failed.unwrap_err().usage);
    let job = release(&fleet, &admin, json!({"host": "desk-mac"})).await;
    assert_eq!(results(&fleet, &admin, &job).await, ["unreachable"]);
    assert_eq!(holds(&fleet, &admin).await.len(), 2);
    assert!(desk.person.lock().unwrap().is_some());
    lab_mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn an_administrator_token_works_only_while_everything_behind_it_stands() {
    let mut fleet = Fleet::start("admin-token").await;
    let admin = admin(&fleet).await;
    let viewer = colleague(&fleet, &admin, "viewer").await;
    // A second administrator, who can lose the role again.
    let second = colleague(&fleet, &admin, "qa").await;
    let person = ok(fleet.get("/api/account", &second).await)["profile"]["id"].clone();
    let role = async |role: &str| {
        let change = json!({"action": "role", "id": person, "role": role});
        ok(send(&fleet, &admin, "POST", "/api/account", change).await);
    };
    role("admin").await;
    // Another role can end the sign-ins of before.
    let sign_in = json!({"action": "sign_in", "email": "qa@example.com",
        "password": "correct horse passing"});
    let second = super::super::session(send(&fleet, "", "POST", "/api/account", sign_in).await);
    let status = "/api/v1/admin/status";

    // Off until the operator turns it on.
    let body = json!({"name": "Night shift", "days": 30});
    let refused = send(&fleet, &admin, "POST", TOKENS, body.clone()).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.text());
    let (id, key) = admin_token(&fleet, &admin).await;
    let (_, seconds) = admin_token(&fleet, &second).await;
    let refused = send(&fleet, &viewer, "POST", TOKENS, body).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);

    let code =
        async |key: &str, more: &[(&str, &str)]| with(&fleet, key, status, more).await.status;
    assert_eq!(code(&key, &[]).await, StatusCode::OK);
    let devices = token(&fleet, &admin, true).await;
    assert_eq!(code(&devices, &[]).await, StatusCode::UNAUTHORIZED);
    let nobody = fleet.send("GET", status, &[], "").await;
    assert_eq!(nobody.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        fleet.get(status, &viewer).await.status,
        StatusCode::FORBIDDEN
    );

    // With a token in the request the cookie beside it neither helps nor hurts.
    assert_eq!(
        code(&devices, &[("cookie", &admin)]).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(code(&key, &[("cookie", &viewer)]).await, StatusCode::OK);
    let bearer = format!("Bearer {key}");
    let origin = fleet.origin();
    let both = [
        ("authorization", bearer.as_str()),
        ("cookie", admin.as_str()),
        ("origin", origin.as_str()),
        ("content-type", "application/json"),
    ];
    let another = json!({"name": "Another", "days": 1}).to_string();
    let refused = fleet.send("POST", TOKENS, &both, another).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.text());

    // It is taken from another computer over HTTPS only, and never from another site's page.
    for more in [
        ("x-forwarded-for", "192.0.2.4"),
        ("via", "1.1 proxy.example.com"),
        ("origin", "https://another.example.com"),
    ] {
        assert_eq!(code(&key, &[more]).await, StatusCode::FORBIDDEN, "{more:?}");
    }

    // Everything the hub answers besides stays closed to it. Of the account it hears what a
    // stranger hears.
    let stranger = ok(fleet.send("GET", "/api/account", &[], "").await);
    let told = ok(with(&fleet, &key, "/api/account", &[]).await);
    assert_eq!(told, stranger);
    for (method, path) in [
        ("POST", "/api/account"),
        ("GET", "/api/account/sessions"),
        ("GET", "/api/fleet"),
        ("GET", "/api/v1/fleet"),
        ("GET", "/api/v1/devices"),
        ("GET", "/api/v1/builds"),
        ("GET", "/api/v1/runs"),
        ("GET", "/api/v1/token"),
        ("GET", "/api/v1/people/pictures"),
        ("DELETE", "/api/v1/profile/picture"),
        ("GET", "/api/operations/bookings"),
        ("POST", "/api/hosts/desk-mac/remove"),
        ("POST", "/api/hosts/desk-mac/rescan"),
        ("POST", "/api/hosts/desk-mac/pairing"),
        ("POST", "/api/hosts/desk-mac/capture"),
        ("POST", "/api/hosts/desk-mac/end-session"),
        ("POST", "/api/hosts/desk-mac/take-over"),
        ("GET", "/h/desk-mac/config.json"),
        ("GET", "/hub/v1/control"),
    ] {
        let headers = [
            ("authorization", bearer.as_str()),
            ("content-type", "application/json"),
        ];
        let answer = fleet.send(method, path, &headers, "{}").await;
        let status = answer.status;
        assert!(
            !status.is_success() && !status.is_server_error(),
            "{method} {path}: {status}"
        );
        assert!(!answer.text().contains(&key), "{method} {path}");
    }

    // Its uses are in the history by its id, and its secret is nowhere the hub answers.
    let mut entries = String::new();
    eventually("the use is recorded", async || {
        let page = fleet
            .get("/api/operations/events?event=admin.token-used", &admin)
            .await;
        entries = page.text();
        entries.contains(&id)
    })
    .await;
    let list = fleet.get(TOKENS, &admin).await.text();
    let settings = with(&fleet, &key, "/api/v1/admin/settings", &[])
        .await
        .text();
    let secret = key.strip_prefix("thub_admin_").unwrap();
    for said in [&entries, &list, &settings] {
        assert!(!said.contains(secret));
    }

    // The setting, the owner's role and the token's own end each stop it.
    allow_tokens(&fleet, false);
    eventually("the setting stops it", async || {
        code(&key, &[]).await == StatusCode::UNAUTHORIZED
    })
    .await;
    allow_tokens(&fleet, true);
    eventually("the setting allows it", async || {
        code(&key, &[]).await == StatusCode::OK
    })
    .await;
    assert_eq!(code(&seconds, &[]).await, StatusCode::OK);
    role("viewer").await;
    assert_eq!(code(&seconds, &[]).await, StatusCode::UNAUTHORIZED);
    assert_eq!(code(&key, &[]).await, StatusCode::OK);

    ok(send(
        &fleet,
        &admin,
        "POST",
        "/api/account",
        json!({"action":"revoke","id":id}),
    )
    .await);
    assert_eq!(code(&key, &[]).await, StatusCode::UNAUTHORIZED);
    let (id, key) = admin_token(&fleet, &admin).await;
    assert_eq!(code(&key, &[]).await, StatusCode::OK);
    end_token(&fleet, &id);
    eventually("it ends by itself", async || {
        code(&key, &[]).await == StatusCode::UNAUTHORIZED
    })
    .await;
    fleet.stop().await;
}

#[tokio::test]
async fn an_administrator_token_follows_the_events_while_it_works() {
    let mut fleet = Fleet::start("admin-stream").await;
    let admin = admin(&fleet).await;
    let stream = "/api/v1/admin/events/stream";
    let (id, key) = admin_token(&fleet, &admin).await;
    let bearer = format!("Bearer {key}");
    let headers = [("authorization", bearer.as_str())];
    let mut open = fleet.listen(stream, &headers).await;
    assert_eq!(open.status, StatusCode::OK);
    open.until("\"hub.started\"").await;
    // The history says that it was read with this token, and the listener hears of that too.
    open.until(&format!("\"actor\":\"{id}\"")).await;
    assert!(!open.text.contains(&key));

    let devices = format!("Bearer {}", token(&fleet, &admin, true).await);
    for (refused, status) in [
        (vec![], StatusCode::UNAUTHORIZED),
        (
            vec![("authorization", devices.as_str())],
            StatusCode::UNAUTHORIZED,
        ),
        (
            vec![headers[0], ("x-forwarded-for", "192.0.2.4")],
            StatusCode::FORBIDDEN,
        ),
    ] {
        let answer = fleet.listen(stream, &refused).await;
        assert_eq!(answer.status, status, "{:?}", answer.headers);
    }
    // The page's own routes take no administrator token for it.
    let answer = fleet.listen("/api/operations/events/stream", &headers);
    assert_eq!(answer.await.status, StatusCode::FORBIDDEN);

    allow_tokens(&fleet, false);
    open.ended().await;
    allow_tokens(&fleet, true);
    let mut again = None;
    eventually("the setting allows it", async || {
        let answer = fleet.listen(stream, &headers).await;
        let allowed = answer.status == StatusCode::OK;
        again = Some(answer);
        allowed
    })
    .await;
    end_token(&fleet, &id);
    again.unwrap().ended().await;
    fleet.stop().await;
}

#[tokio::test]
async fn the_hubs_log_is_read_with_an_administrator_token_and_without_its_private_lines() {
    let mut fleet = Fleet::start("admin-logs").await;
    let admin = admin(&fleet).await;
    let logs = "/api/v1/admin/logs";
    let (_, key) = admin_token(&fleet, &admin).await;
    tether_hub::log_error("could not read /Users/someone/zebra.json for 192.0.2.4");
    let mut read = Value::Null;
    // Turning the tokens on is such a line.
    eventually("the setting that changed is logged", async || {
        read = ok(with(&fleet, &key, &format!("{logs}?limit=1000&format=text"), &[]).await);
        read["text"].as_str().unwrap().contains("admin-tokens")
    })
    .await;
    assert!(read["keptHere"].as_u64().unwrap() >= 1, "{read}");
    for line in read["lines"].as_array().unwrap() {
        let text = line["text"].as_str().unwrap();
        for private in ["zebra", "/", "@", "192.0.2.4", "127.0.0.1", key.as_str()] {
            assert!(!text.contains(private), "{text}");
        }
    }
    assert!(!read["text"].as_str().unwrap().contains("zebra"));
    let failures = ok(with(&fleet, &key, &format!("{logs}?level=error"), &[]).await);
    for line in failures["lines"].as_array().unwrap() {
        assert_eq!(line["level"], "error", "{line}");
    }

    // Whoever is signed in on the page does not get it, and no other token does.
    assert_eq!(fleet.get(logs, &admin).await.status, StatusCode::FORBIDDEN);
    assert_eq!(fleet.get(logs, "").await.status, StatusCode::UNAUTHORIZED);
    let fields = json!({"action":"token","name":"Ops","operations":true,"host":false,
        "write":false,"devices":false});
    let operations = ok(send(&fleet, &admin, "POST", "/api/account", fields).await);
    for other in [
        token(&fleet, &admin, true).await,
        operations["token"].as_str().unwrap().to_owned(),
    ] {
        let answer = with(&fleet, &other, logs, &[]).await;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    }
    for bad in [
        "level=loud",
        "limit=0",
        "limit=1001",
        "since=yesterday",
        "path=x",
    ] {
        let answer = with(&fleet, &key, &format!("{logs}?{bad}"), &[]).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    fleet.stop().await;
}

#[tokio::test]
async fn a_new_password_ends_the_administrator_tokens_of_its_owner_only() {
    let mut fleet = Fleet::start("admin-token-password").await;
    let first = admin(&fleet).await;
    let second = colleague(&fleet, &first, "qa").await;
    let person = ok(fleet.get("/api/account", &second).await)["profile"]["id"].clone();
    let change = json!({"action": "role", "id": person, "role": "admin"});
    ok(send(&fleet, &first, "POST", "/api/account", change).await);
    let password = "correct horse passing";
    let sign_in = json!({"action": "sign_in", "email": "qa@example.com", "password": password});
    let second = super::super::session(send(&fleet, "", "POST", "/api/account", sign_in).await);

    let (one, key) = admin_token(&fleet, &second).await;
    let (two, another) = admin_token(&fleet, &second).await;
    let (_, of_the_first) = admin_token(&fleet, &first).await;
    let devices = token(&fleet, &second, true).await;
    // A token that has run out is not one that keeps working, so the answer leaves it out.
    token(&fleet, &second, false).await;
    let listed = async || ok(fleet.get("/api/account", &second).await)["tokens"].clone();
    let named = |tokens: &Value, name: &str| {
        let mut tokens = tokens.as_array().unwrap().iter();
        tokens.find(|entry| entry["name"] == name).unwrap().clone()
    };
    let reports = named(&listed().await, "Reports")["id"].clone();
    end_token(&fleet, reports.as_str().unwrap());
    eventually("the hub sees that the token ran out", async || {
        named(&listed().await, "Reports")["expired"] == true
    })
    .await;
    let code = async |key: &str, path: &str| with(&fleet, key, path, &[]).await.status;
    let status = "/api/v1/admin/status";
    for key in [&key, &another, &of_the_first] {
        assert_eq!(code(key, status).await, StatusCode::OK);
    }

    let change = |current: &str, new: &str| json!({"action": "password", "current": current, "password": new});
    // A wrong password changes nothing.
    let refused = change("another password", "a new test password");
    let refused = send(&fleet, &second, "POST", "/api/account", refused).await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
    assert_eq!(code(&key, status).await, StatusCode::OK);

    let new = change(password, "a new test password");
    let changed = send(&fleet, &second, "POST", "/api/account", new).await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.text());
    // The token for devices is the one that still works, and the answer says so: whoever knew
    // the old password could have made it.
    assert_eq!(
        changed.json(),
        json!({"admin_tokens_ended": 2, "tokens_kept": 1})
    );
    let second = super::super::session(changed);
    for key in [&key, &another] {
        assert_eq!(code(key, status).await, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(code(&of_the_first, status).await, StatusCode::OK);
    assert_eq!(code(&devices, "/api/v1/devices").await, StatusCode::OK);

    let known = ok(fleet.get("/api/account", &second).await)["member_id"].clone();
    let ended = events(&fleet, &first, "admin.token-revoked", 2).await;
    for id in [&one, &two] {
        assert!(ended.iter().any(|entry| entry["label"] == **id), "{id}");
    }
    assert!(ended.iter().all(|entry| entry["actor"] == known));

    // The next change finds none to end.
    let back = change("a new test password", password);
    let changed = send(&fleet, &second, "POST", "/api/account", back).await;
    assert_eq!(
        ok(changed),
        json!({"admin_tokens_ended": 0, "tokens_kept": 1})
    );
    fleet.stop().await;
}

#[tokio::test]
async fn the_near_and_the_far_command_print_the_same() {
    let mut fleet = Fleet::start("near-and-far").await;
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
    let row = client.row("simulator").await;
    let first = id(0, 1);
    ok(client.post(&booking(&first), select(&row, "nightly")).await);
    client.until(&first, "reserved").await;
    let hold = until_held(&fleet, &admin, 1).await[0]["id"].clone();
    let simulator = row["sessionId"].as_str().unwrap();
    let tags = tags_path(simulator);
    let words = ["device", "tag", simulator, "--set", "nightly"];
    let set = near(&fleet, &words, false).await.unwrap();
    let body = json!({"tags": ["nightly"]});
    let there = ok(send(&fleet, &admin, "PUT", &format!("{tags}?format=text"), body).await);
    assert_eq!(there["text"], set.as_str());

    for (words, path) in [
        (&["holds"][..], HOLDS),
        (&["settings"][..], "/api/v1/admin/settings"),
        (&["token", "list"][..], TOKENS),
        (&["device", "list"][..], "/api/v1/admin/devices"),
        (
            &[
                "device",
                "tag",
                "Agents/00000000-0000-0000-0000-00000000A001",
            ][..],
            tags.as_str(),
        ),
    ] {
        // Both say how long ago something was, so they are asked until it is the same moment.
        eventually("both print the same", async || {
            let here = near(&fleet, words, false).await.unwrap();
            let there = ok(fleet.get(&format!("{path}?format=text"), &admin).await);
            !here.is_empty() && there["text"] == here
        })
        .await;
        eventually("both have the same fields", async || {
            let here: Value =
                serde_json::from_str(&near(&fleet, words, true).await.unwrap()).unwrap();
            here == ok(fleet.get(path, &admin).await)
        })
        .await;
    }
    let words = ["release", hold.as_str().unwrap(), "--reason", REASON];
    let printed = near(&fleet, &words, false).await.unwrap();
    assert_eq!(printed, "Virtual on Agents: released.\n");
    assert_eq!(ok(client.get(&booking(&first)).await)["reason"], REASON);
    let empty = near(&fleet, &["holds"], false).await.unwrap();
    assert_eq!(empty, "Nobody holds a device or waits for one.\n");
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn a_tag_from_the_hub_is_asked_for_like_a_tag_of_the_mac() {
    let mut fleet = Fleet::start("hub-tags").await;
    let admin = admin(&fleet).await;
    let key = token(&fleet, &admin, true).await;
    let client = Client {
        fleet: &fleet,
        bearer: format!("Bearer {key}"),
    };
    let page = PageServer::start("mac").await;
    let host = fleet.add_mac("Agents");
    let actions = || {
        Arc::new(TestMac {
            tags: vec!["ci".into()],
            ..TestMac::default()
        })
    };
    let mac = fleet.connect_actions(&host, &page, actions(), true).await;
    let row = client.row("simulator").await;
    assert_eq!(row["tags"], json!(["ci"]));
    assert!(row.get("tagSources").is_none(), "{row}");
    let device = &row["sessionId"];
    let path = tags_path(device.as_str().unwrap());

    // An administrator token may set tags, a device token and anyone else may not.
    let (_, night) = admin_token(&fleet, &admin).await;
    let put = async |key: &str, body: Value| {
        let bearer = format!("Bearer {key}");
        let headers = [
            ("authorization", bearer.as_str()),
            ("content-type", "application/json"),
        ];
        fleet.send("PUT", &path, &headers, body.to_string()).await
    };
    let body = json!({"tags": ["nightly", "ci"]});
    assert_eq!(
        put(&key, body.clone()).await.status,
        StatusCode::UNAUTHORIZED
    );
    let told = ok(put(&night, body).await);
    assert_eq!(told["mac_tags"], json!(["ci"]), "{told}");
    assert_eq!(told["hub_tags"], json!(["ci", "nightly"]));

    let sources = json!({"ci": ["mac", "hub"], "nightly": ["hub"]});
    let listed = async |query: &str| {
        ok(client.get(&format!("/api/v1/devices?{query}")).await)["items"]
            .as_array()
            .unwrap()
            .clone()
    };
    let found = listed("tag=ci,nightly").await;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["tags"], json!(["ci", "nightly"]));
    assert_eq!(found[0]["tagSources"], sources);
    assert_eq!(found[0]["revision"], row["revision"], "the same device");
    assert!(listed("tag=nightly,other").await.is_empty());

    let explained = async |tag: &str| {
        let query = format!("sessionId={}&require=tag={tag}", device.as_str().unwrap());
        ok(client
            .get(&format!("/api/v1/devices/explain?{query}"))
            .await)["items"][0]["requirements"]["tag"]
            .clone()
    };
    let nightly = explained("nightly").await;
    assert_eq!(nightly["source"], "operator", "{nightly}");
    assert_eq!(nightly["sources"], sources);
    assert_eq!(explained("ci").await["source"], "connector");

    // The history says which device, who, how many tags it has and which of them are new.
    let entries = events(&fleet, &admin, "admin.device-tagged", 1).await;
    assert_eq!(entries[0]["number"], 2, "{entries:?}");
    assert!(entries[0]["actor"].is_string());
    assert_eq!(entries[0]["added"], json!(["ci", "nightly"]), "{entries:?}");

    // They outlive the hub's process and a Mac that comes back.
    mac.stop().await;
    fleet.restart().await;
    let mac = fleet.connect_actions(&host, &page, actions(), true).await;
    let client = Client {
        fleet: &fleet,
        bearer: format!("Bearer {key}"),
    };
    let row = client.row("simulator").await;
    assert_eq!(row["tagSources"], sources);

    let told = give(&fleet, &admin, device, &[]).await;
    assert_eq!(told["hub_tags"], json!([]));
    let row = client.row("simulator").await;
    assert_eq!(row["tags"], json!(["ci"]));
    assert!(row.get("tagSources").is_none(), "{row}");
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn other_tags_end_what_waits_for_them_at_once_and_leave_a_hold_alone() {
    let mut fleet = Fleet::start("hub-tags-wait").await;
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
    let row = client.row("simulator").await;
    let device = &row["sessionId"];
    let asking = |run: &str| {
        let mut body = select(&row, run);
        body["require"] = json!("tag=nightly");
        body
    };
    let [held, waiting, plain] = [id(0, 1), id(0, 2), id(0, 3)];
    let refused = client.post(&booking(&held), asking("first")).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.text());

    give(&fleet, &admin, device, &["nightly"]).await;
    ok(client.post(&booking(&held), asking("first")).await);
    client.until(&held, "reserved").await;
    let mut stream = ready(&fleet, &key, &attach(&held, &row)).await;
    client.until(&held, "attached").await;
    ok(client.post(&booking(&waiting), asking("second")).await);
    ok(client.post(&booking(&plain), select(&row, "third")).await);
    until_held(&fleet, &admin, 3).await;

    // A change that leaves the tag asked for ends nothing.
    give(&fleet, &admin, device, &["nightly", "slow"]).await;
    sleep(Duration::from_millis(500)).await;
    until_held(&fleet, &admin, 3).await;

    // The device is still held, so only the change can have ended the wait.
    give(&fleet, &admin, device, &["slow"]).await;
    let mut receipt = Value::Null;
    eventually("the wait ends", async || {
        receipt = ok(client.get(&booking(&waiting)).await);
        receipt["code"] == "requirements"
    })
    .await;
    assert_eq!(receipt["status"], "unavailable", "{receipt}");
    until_held(&fleet, &admin, 2).await;
    assert_eq!(ok(client.get(&booking(&held)).await)["status"], "attached");
    assert_eq!(ok(client.get(&booking(&plain)).await)["status"], "pending");

    // The tag that comes back does not bring back the request, and who asked for none is next.
    give(&fleet, &admin, device, &["nightly"]).await;
    let closed = agent::receive::<Reply>(&mut stream, MAX_REPLY);
    assert!(
        timeout(Duration::from_millis(500), closed).await.is_err(),
        "the hold goes on"
    );
    ok(client
        .post(&format!("{}/cancel", booking(&held)), json!({}))
        .await);
    client.until(&plain, "reserved").await;
    let receipt = ok(client.get(&booking(&waiting)).await);
    assert_eq!(receipt["code"], "requirements", "{receipt}");
    mac.stop().await;
    fleet.stop().await;
}

/// Does what the supervisor of the worker's pool does with one request, and returns the hub's
/// word for it.
async fn supervise(pool: &std::path::Path, answer: Removal) -> String {
    let order = timeout(Duration::from_secs(20), async {
        loop {
            if let Some(order) = removal::take(pool) {
                return order;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the request reaches the pool");
    assert_eq!(order.baseline, "shop@2");
    removal::answer(pool, &order, answer);
    json!(order)["asked"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn a_version_is_removed_from_afar_only_where_the_workers_file_allows_it() {
    let mut fleet = Fleet::start("hub-baselines").await;
    let admin = admin(&fleet).await;
    let key = token(&fleet, &admin, true).await;
    let page = PageServer::start("mac").await;
    let folder = tempfile::tempdir().unwrap();
    removal::open(folder.path()).unwrap();
    let mut macs = Vec::new();
    for removals in [Some(folder.path().to_owned()), None] {
        let name = if removals.is_some() { "Open" } else { "Closed" };
        let host = fleet.add_mac(name);
        let worker = Arc::new(TestMac {
            disposable_android: true,
            removals,
            ..TestMac::default()
        });
        macs.push(
            fleet
                .connect_configured(&host, &page, worker, |config| {
                    config.sessions = true;
                    config.reports_events = true;
                })
                .await,
        );
    }
    let (night_id, night) = admin_token(&fleet, &admin).await;
    let bearer = format!("Bearer {night}");
    let ask = async |key: &str, mac: &str, body: Value| {
        let bearer = format!("Bearer {key}");
        let headers = [
            ("authorization", bearer.as_str()),
            ("content-type", "application/json"),
        ];
        let path = format!("/api/v1/admin/hosts/{mac}/baselines/remove");
        fleet.send("POST", &path, &headers, body.to_string()).await
    };
    let list = async || {
        let headers = [("authorization", bearer.as_str())];
        ok(fleet
            .send("GET", "/api/v1/admin/baselines", &headers, "")
            .await)
    };
    eventually("both Macs name what they have", async || {
        (list().await["items"][0]["hosts"].as_array()).is_some_and(|hosts| hosts.len() == 2)
    })
    .await;
    let listed = list().await;
    assert_eq!(listed["items"].as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed["items"][0]["workers"], 2);
    for mac in listed["items"][0]["hosts"].as_array().unwrap() {
        assert_eq!(mac["removes"], mac["host_name"] == "Open", "{listed}");
    }

    // A device token removes nothing, and without `apply` the Mac hears nothing.
    let apply = json!({"baseline": "shop@2", "apply": true});
    let refused = ask(&key, "Open", apply.clone()).await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
    let told = ok(ask(&night, "Open", json!({"baseline": "shop@2"})).await);
    assert_eq!(told["result"], "removable", "{told}");
    let told = ok(ask(&night, "Closed", apply.clone()).await);
    assert_eq!(told["result"], "not_allowed", "{told}");
    assert!(!removal::waiting(folder.path()));

    let (told, _) = tokio::join!(
        ask(&night, "Open", apply.clone()),
        supervise(folder.path(), Removal::InUse)
    );
    assert_eq!(ok(told)["result"], "in_use");
    let (told, asked) = tokio::join!(
        ask(&night, "Open", apply),
        supervise(folder.path(), Removal::Removed)
    );
    assert_eq!(ok(told)["result"], "removed");

    // The Mac's event carries the hub's word, and the history has the token instead.
    macs[0].report_event(HostEvent {
        reason: Some("shop@2".into()),
        more: Some(Box::new(More {
            asked: Some(asked.clone()),
            ..More::default()
        })),
        ..HostEvent::new(
            HostEventKind::BaselineRemoved,
            chrono::Utc::now().timestamp(),
        )
    });
    let entries = events(&fleet, &admin, "baseline.removed", 1).await;
    assert_eq!(entries[0]["actor"], night_id, "{entries:?}");
    assert_eq!(entries[0]["reason"], "shop@2");
    assert!(!json!(entries).to_string().contains(&asked));
    for mac in macs {
        mac.stop().await;
    }
    fleet.stop().await;
}

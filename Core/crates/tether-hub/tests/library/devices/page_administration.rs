//! What an administrator does on the fleet page that once took the hub's own computer: who is
//! refused, and that the running hub, the page and `tether hub` agree on every change.
use std::collections::BTreeMap;

use super::refusals::{Client, booking, id, refused};
use super::*;
use crate::support::Answer;
use tether_hub::administration::command;
use tether_hub_link::device_traits::DeviceTraits;
use tether_hub_link::dial::HubStream;
use tether_hub_link::refusal::Code;

const SETTINGS: &str = "/api/v1/admin/settings";
const POOLS: &str = "/api/v1/admin/device-pools";
const LAUNCHES: &str = "/api/v1/admin/launch-defaults";
const APP: &str = "com.example.notes";

/// Who asks, with which headers, and the answer to a read and to a change.
type Caller<'a> = (&'a str, &'a [(&'a str, &'a str)], u16, u16);

/// Every route that only an administrator who is signed in on the page may use. None of the
/// bodies is asked for: a refusal comes first.
const ROUTES: &[(&str, &str)] = &[
    ("PATCH", SETTINGS),
    ("POST", "/api/v1/admin/hosts"),
    ("POST", "/api/v1/admin/hosts/update"),
    ("GET", "/api/v1/admin/hosts/updates/latest"),
    ("GET", "/api/v1/admin/invites"),
    ("POST", "/api/v1/admin/invites"),
    ("DELETE", "/api/v1/admin/invites/Guests"),
    ("GET", "/api/v1/admin/alerts"),
    ("PUT", "/api/v1/admin/alerts/night"),
    ("DELETE", "/api/v1/admin/alerts/night"),
    ("POST", "/api/v1/admin/alerts/night/test"),
    ("GET", LAUNCHES),
    ("PUT", "/api/v1/admin/launch-defaults/com.example.notes"),
    ("DELETE", "/api/v1/admin/launch-defaults/com.example.notes"),
    ("GET", POOLS),
    ("PUT", POOLS),
    ("GET", "/api/v1/admin/sign-in-links"),
    ("POST", "/api/v1/admin/sign-in-links"),
    ("DELETE", "/api/v1/admin/sign-in-links"),
    ("GET", "/api/v1/admin/access"),
];

/// Everything below the state folder that these routes write, except what the hub itself notes
/// in the fleet's file about a request, such as when a token was used.
fn files(fleet: &Fleet) -> BTreeMap<&'static str, Option<Vec<u8>>> {
    let mut files: BTreeMap<_, _> = [
        "settings.json",
        "alerts.json",
        "launch-defaults.json",
        "device-pools.json",
    ]
    .into_iter()
    .map(|file| (file, std::fs::read(fleet.state_dir.join(file)).ok()))
    .collect();
    let stored = stored(fleet);
    let kept = json!([stored["hosts"], stored["invites"]]).to_string();
    files.insert("hub.json", Some(kept.into_bytes()));
    files
}

fn stored(fleet: &Fleet) -> Value {
    serde_json::from_slice(&std::fs::read(fleet.state_dir.join("hub.json")).unwrap()).unwrap()
}

fn set(fleet: &Fleet, key: &str, value: &str) {
    tether_hub::settings::update(&fleet.state, |file| {
        file.insert(key.to_owned(), value.into());
        Ok(())
    })
    .unwrap();
}

/// Makes a token of whoever `cookie` belongs to. Returns it with its id.
async fn token(fleet: &Fleet, cookie: &str, name: &str, host: bool) -> (String, String) {
    let fields = json!({"action":"token","name":name,"host":host,"write":false,"devices":!host});
    let made = ok(send(fleet, cookie, "POST", "/api/account", fields).await);
    let account = ok(fleet.get("/api/account", cookie).await);
    let tokens = account["tokens"].as_array().unwrap();
    let entry = tokens.iter().find(|entry| entry["name"] == name).unwrap();
    let text = |value: &Value| value.as_str().unwrap().to_owned();
    (text(&made["token"]), text(&entry["id"]))
}

/// Runs `tether hub <words> --json`.
async fn near(fleet: &Fleet, words: &[&str]) -> Value {
    let settings = tether_hub::command::Settings::for_folder(&fleet.state_dir);
    let command = command::parse(words).unwrap();
    let mut out = Vec::new();
    let Ok(()) = command::run(&command, &settings, true, &mut out).await else {
        panic!("the hub's own computer was refused");
    };
    serde_json::from_slice(&out).unwrap()
}

/// Changes what `path` shows, with the version it shows now.
async fn change(fleet: &Fleet, admin: &str, method: &str, path: &str, mut body: Value) -> Answer {
    let shown = path.split("/admin/").nth(1).unwrap();
    let shown = format!("/api/v1/admin/{}", shown.split('/').next().unwrap());
    body["version"] = ok(fleet.get(&shown, admin).await)["version"].clone();
    send(fleet, admin, method, path, body).await
}

fn client<'a>(fleet: &'a Fleet, key: &str) -> Client<'a> {
    Client {
        fleet,
        bearer: format!("Bearer {key}"),
    }
}

/// A booking of `row` for ten minutes that may be renewed to twenty.
fn select(row: &Value) -> Value {
    json!({"sessionId": row["sessionId"], "revision": row["revision"], "leaseSeconds": 600,
        "maxLeaseSeconds": 1200, "waitSeconds": 300})
}

async fn attach(fleet: &Fleet, key: &str, id: &str, row: &Value) -> WsByteStream<HubStream> {
    let path = format!(
        "{}/attach?sessionId={}&revision={}",
        booking(id),
        row["sessionId"].as_str().unwrap(),
        row["revision"].as_str().unwrap()
    );
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let mut stream = WsByteStream::new(dial.open(&path, key).await.unwrap());
    let reply = agent::receive(&mut stream, MAX_REPLY).await.unwrap();
    assert!(matches!(reply, Reply::Ready));
    stream
}

/// Another administrator, signed in.
async fn second_admin(fleet: &Fleet, admin: &str) -> String {
    let invite = json!({"action": "invite", "role": "admin", "email": "second@example.com"});
    let link = ok(send(fleet, admin, "POST", "/api/account", invite).await);
    let secret = link["link"].as_str().unwrap().split_once('#').unwrap().1;
    let accept = json!({"action": "accept", "name": "Second", "secret": secret,
        "password": "correct horse passing"});
    let answer = send(fleet, "", "POST", "/api/account", accept).await;
    assert!(answer.status.is_success(), "{}", answer.text());
    let cookie = answer.header("set-cookie").unwrap();
    cookie.split(';').next().unwrap().to_owned()
}

async fn events(fleet: &Fleet, admin: &str, reason: &str) -> Vec<Value> {
    let mut found = Vec::new();
    eventually(reason, async || {
        let path = "/api/operations/events?event=admin.changed";
        let listed = ok(fleet.get(path, admin).await)["entries"].clone();
        found = listed.as_array().unwrap().clone();
        found.retain(|entry| entry.to_string().contains(reason));
        !found.is_empty()
    })
    .await;
    found
}

#[tokio::test]
async fn nobody_but_an_administrator_at_the_page_gets_past_these_routes() {
    let mut fleet = Fleet::start("page-refusals").await;
    let admin = admin(&fleet).await;
    let developer = colleague(&fleet, &admin, "developer").await;
    let qa = colleague(&fleet, &admin, "qa").await;
    let viewer = colleague(&fleet, &admin, "viewer").await;
    let (device, _) = token(&fleet, &admin, "Devices", false).await;
    let (mac, _) = token(&fleet, &admin, "Worker", true).await;
    set(&fleet, "admin-tokens", "on");
    let mut night = Value::Null;
    eventually("an administrator token", async || {
        let body = json!({"name": "Night shift", "days": 30});
        night = send(&fleet, &admin, "POST", "/api/v1/admin/tokens", body)
            .await
            .json();
        night["token"].is_string()
    })
    .await;
    let before = files(&fleet);

    let bearer = |key: &str| format!("Bearer {key}");
    let origin = fleet.origin();
    let (device, mac) = (bearer(&device), bearer(&mac));
    let night = bearer(night["token"].as_str().unwrap());
    let own = ("origin", origin.as_str());
    let callers: &[Caller] = &[
        ("nobody", &[own], 401, 401),
        ("a developer", &[own, ("cookie", &developer)], 403, 403),
        ("a tester", &[own, ("cookie", &qa)], 403, 403),
        ("a viewer", &[own, ("cookie", &viewer)], 403, 403),
        ("a device token", &[("authorization", &device)], 401, 401),
        ("a Mac's token", &[("authorization", &mac)], 401, 401),
        (
            "an administrator token",
            &[("authorization", &night)],
            403,
            403,
        ),
        // A session beside a token counts for nothing.
        (
            "an administrator token with a session",
            &[own, ("cookie", &admin), ("authorization", &night)],
            403,
            403,
        ),
        ("a page without an origin", &[("cookie", &admin)], 0, 403),
        (
            "a page of another site",
            &[("cookie", &admin), ("origin", "https://other.example.com")],
            0,
            403,
        ),
    ];
    for (method, path) in ROUTES {
        for (who, headers, read, change) in callers {
            let status = if *method == "GET" { *read } else { *change };
            if status == 0 {
                // Reading needs no origin, and no page of another site is given the answer.
                continue;
            }
            let mut headers = headers.to_vec();
            headers.push(("content-type", "application/json"));
            let answer = fleet.send(method, path, &headers, "{}").await;
            assert_eq!(
                answer.status,
                status,
                "{who}: {method} {path}: {}",
                answer.text()
            );
        }
    }
    assert_eq!(before, files(&fleet));

    // Reading the settings is what administrator tokens could do before, and still can.
    let answer = fleet
        .send("GET", SETTINGS, &[("authorization", &night)], "")
        .await;
    assert_eq!(answer.status, StatusCode::OK);
    fleet.stop().await;
}

#[tokio::test]
async fn an_administrator_who_lost_the_role_or_the_setting_changes_nothing_more() {
    let mut fleet = Fleet::start("page-off").await;
    let admin = admin(&fleet).await;
    let second = second_admin(&fleet, &admin).await;
    let longest = |time: &str| json!({"set": {"lease-max": time}});
    ok(change(&fleet, &second, "PATCH", SETTINGS, longest("40m")).await);
    assert_eq!(events(&fleet, &admin, "\"settings\"").await.len(), 1);

    let before = files(&fleet);
    let version = ok(fleet.get(SETTINGS, &second).await)["version"].clone();
    let account = ok(fleet.get("/api/account", &admin).await);
    let people = account["members"].as_array().unwrap();
    let person = (people.iter())
        .find(|person| person["email"] == "second@example.com")
        .unwrap();
    let body = json!({"action": "role", "id": person["id"], "role": "developer"});
    ok(send(&fleet, &admin, "POST", "/api/account", body).await);
    let mut body = longest("50m");
    body["version"] = version;
    let answer = send(&fleet, &second, "PATCH", SETTINGS, body).await;
    assert!(
        matches!(answer.status.as_u16(), 401 | 403),
        "{}",
        answer.text()
    );
    assert_eq!(before, files(&fleet));

    // Off for the whole hub: the page still shows everything and changes nothing.
    set(&fleet, "web-administration", "off");
    eventually("the hub follows the setting", async || {
        let body = longest("60m");
        let answer = change(&fleet, &admin, "PATCH", SETTINGS, body).await;
        answer.json()["code"] == Code::WebAdministrationOff.word()
    })
    .await;
    let before = files(&fleet);
    for (method, path) in ROUTES {
        let answer = send(&fleet, &admin, method, path, json!({})).await;
        if *method == "GET" {
            assert_ne!(answer.status, StatusCode::FORBIDDEN, "{path}");
        } else {
            assert_eq!(answer.status, StatusCode::FORBIDDEN, "{method} {path}");
            assert_eq!(answer.json()["code"], Code::WebAdministrationOff.word());
        }
    }
    assert_eq!(before, files(&fleet));
    fleet.stop().await;
}

#[tokio::test]
async fn a_change_on_the_page_holds_at_once_and_the_terminal_sees_the_same() {
    let mut fleet = Fleet::start("page-changes").await;
    let admin = admin(&fleet).await;
    let (key, _) = token(&fleet, &admin, "Devices", false).await;
    let agent = client(&fleet, &key);

    // A setting: the booking after it is held to it.
    let shorter = json!({"set": {"lease-max": "5m", "lease-default": "4m"}});
    let saved = ok(change(&fleet, &admin, "PATCH", SETTINGS, shorter).await);
    assert_eq!(near(&fleet, &["settings"]).await, saved);
    let page = PageServer::start("mac").await;
    let actions = Arc::new(TestMac::default());

    // A Mac: its token works at once, and is shown this once.
    let body = json!({"name": "Desk", "confirm": "Desk"});
    let added = ok(send(&fleet, &admin, "POST", "/api/v1/admin/hosts", body).await);
    // The same link joins a Mac or, with the other program, a Linux machine.
    let command = added["join"]["command"].as_str().unwrap();
    let link = command.strip_prefix("tether join ").unwrap();
    let linux = added["join"]["linux_command"].as_str().unwrap();
    assert_eq!(linux, format!("tether-fleet join {link}"));
    let mac_token = added["token"].as_str().unwrap().to_owned();
    let mac = fleet
        .connect_actions(&mac_token, &page, actions.clone(), true)
        .await;
    assert!(!stored(&fleet).to_string().contains(&mac_token));
    let row = agent.row("simulator").await;
    let answer = agent.post(&booking(&id(0, 1)), select(&row)).await;
    assert_eq!(answer.json()["code"], Code::LeaseTooLong.word());

    // The terminal changes the same file; what the page had read before counts no more.
    let version = ok(fleet.get(SETTINGS, &admin).await)["version"].clone();
    set(&fleet, "lease-max", "30m");
    let body = json!({"version": version, "set": {"lease-max": "10m"}});
    let answer = send(&fleet, &admin, "PATCH", SETTINGS, body).await;
    let said = answer.json();
    assert_eq!(answer.status, StatusCode::CONFLICT, "{said}");
    assert_eq!(said["code"], Code::ChangedMeanwhile.word());
    assert_eq!(said["current"], near(&fleet, &["settings"]).await);
    let folder = fleet.state_dir.join("settings.json");
    assert!(std::fs::read_to_string(folder).unwrap().contains("30m"));

    // What each launch of an app gets.
    let body = json!({"arguments": {"mode": "demo"}, "variables": {"APP_SERVER": "made-up"}});
    let path = format!("{LAUNCHES}/{APP}");
    let shown = change(&fleet, &admin, "PUT", &path, body).await;
    assert!(!shown.text().contains("made-up"));
    ok(shown);
    let names = ok(agent.get("/api/v1/launch-defaults").await);
    assert_eq!(names["items"][0]["app"], APP);
    assert_eq!(names["items"][0]["environment"], json!(["APP_SERVER"]));
    let removed = change(&fleet, &admin, "DELETE", &path, json!({})).await;
    ok(removed);
    let names = ok(agent.get("/api/v1/launch-defaults").await);
    assert_eq!(names, json!({"items": []}));

    for reason in ["\"settings\"", "host-add", "launch-defaults-set"] {
        let told = json!(events(&fleet, &admin, reason).await).to_string();
        for secret in ["made-up", mac_token.as_str(), key.as_str()] {
            assert!(!told.contains(secret), "{reason}: {told}");
        }
    }
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn new_pools_hold_for_what_comes_next_and_leave_a_hold_what_it_was_granted() {
    let mut fleet = Fleet::start("page-pools").await;
    let admin = admin(&fleet).await;
    let (first_key, first) = token(&fleet, &admin, "First", false).await;
    let (second_key, second) = token(&fleet, &admin, "Second", false).await;
    let (worker, worker_id) = token(&fleet, &admin, "Worker", true).await;
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(&worker, &page, Arc::new(TestMac::default()), true)
        .await;
    let (holder, waiter) = (client(&fleet, &first_key), client(&fleet, &second_key));
    let pools = |tokens: &[&String], more: Value| {
        let mut row = json!({"mac": worker_id, "mode": "shared", "tokens": tokens});
        row.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        json!({"pools": [row], "yes": true})
    };

    // Two bookings of one simulator: one holds it, the other waits.
    let row = holder.row("simulator").await;
    let (held, waiting) = (id(0, 1), id(0, 2));
    ok(holder.post(&booking(&held), select(&row)).await);
    holder.until(&held, "reserved").await;
    let stream = attach(&fleet, &first_key, &held, &row).await;
    holder.until(&held, "attached").await;
    ok(waiter.post(&booking(&waiting), select(&row)).await);
    waiter.until(&waiting, "pending").await;
    let renew = format!("{}/renew", booking(&held));
    ok(holder.post(&renew, json!({"leaseSeconds": 700})).await);

    // Tried first: it says in names who would lose the Mac, and nothing happens.
    let mut dry = pools(&[&first], json!({"max_lease_seconds": 650}));
    dry["dry_run"] = true.into();
    let tried = ok(change(&fleet, &admin, "PUT", POOLS, dry).await);
    let change_of = &tried["changes"][0];
    assert_eq!(change_of["name"], "Worker", "{tried}");
    assert_eq!(change_of["lost"][0]["name"], "Second", "{tried}");
    assert!(!fleet.state_dir.join("device-pools.json").exists());
    assert_eq!(waiter.until(&waiting, "pending").await["status"], "pending");

    // Without yes it is not saved.
    let mut unsure = pools(&[&first], json!({"max_lease_seconds": 650}));
    unsure["yes"] = false.into();
    let answer = change(&fleet, &admin, "PUT", POOLS, unsure).await;
    assert_eq!(answer.json()["code"], Code::ConfirmationNeeded.word());
    assert!(!fleet.state_dir.join("device-pools.json").exists());

    let saved = pools(&[&first], json!({"max_lease_seconds": 650}));
    let shown = ok(change(&fleet, &admin, "PUT", POOLS, saved).await);
    assert_eq!(shown["pools"][0]["tokens"], json!([first]));
    // The one that waited is asked again at once, without a restart.
    eventually("the waiting booking is over", async || {
        ok(waiter.get(&booking(&waiting)).await)["code"] == Code::PoolRefused.word()
    })
    .await;
    assert_eq!(ok(waiter.get("/api/v1/devices").await)["items"], json!([]));
    // The hold stays, and is renewed up to what the pool allows now.
    assert_eq!(ok(holder.get(&booking(&held)).await)["status"], "attached");
    refused(
        &holder.post(&renew, json!({"leaseSeconds": 800})).await,
        409,
        Code::LeaseTooLong,
        "Booking cannot be renewed.",
    );

    // A file the hub cannot use leaves these rules in force, and the page says so.
    let path = fleet.state_dir.join("device-pools.json");
    let good = std::fs::read(&path).unwrap();
    std::fs::write(&path, "[{}]").unwrap();
    eventually("the page says that the file is refused", async || {
        ok(fleet.get(POOLS, &admin).await)["refused"].is_string()
    })
    .await;
    assert_eq!(ok(waiter.get("/api/v1/devices").await)["items"], json!([]));
    let list = ok(fleet.get(SETTINGS, &admin).await);
    let rows = list["settings"].as_array().unwrap();
    let row = rows.iter().find(|row| row["key"] == "device-pools.json");
    assert!(row.unwrap()["refused"].is_string(), "{list}");
    std::fs::write(&path, good).unwrap();
    eventually("the file is good again", async || {
        ok(fleet.get(POOLS, &admin).await)["refused"].is_null()
    })
    .await;

    // Nobody at all: the hold still runs, and its token finds nothing new.
    ok(change(&fleet, &admin, "PUT", POOLS, pools(&[], json!({}))).await);
    assert_eq!(ok(holder.get(&booking(&held)).await)["status"], "attached");
    assert_eq!(ok(holder.get("/api/v1/devices").await)["items"], json!([]));
    let told = json!(events(&fleet, &admin, "device-pools-set").await).to_string();
    assert!(!told.contains(&second), "{told}");
    drop(stream);
    mac.stop().await;
    fleet.stop().await;
}

const OWN: &str = "/api/account/bookings";

#[tokio::test]
async fn reserving_on_the_page_uses_only_the_members_current_device_token() {
    let mut fleet = Fleet::start("page-reservation").await;
    let admin = admin(&fleet).await;
    let developer = colleague(&fleet, &admin, "developer").await;
    let viewer = colleague(&fleet, &admin, "viewer").await;
    let (key, mine) = token(&fleet, &developer, "Workbench", false).await;
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Desk"),
            &page,
            Arc::new(TestMac::default()),
            true,
        )
        .await;
    let holder = client(&fleet, &key);
    let row = holder.row("simulator").await;
    let request = id(0, 26);
    let path = format!("{OWN}/{request}");
    let stats = format!("/api/account/booking-stats?tokenId={mine}");
    let body = json!({"tokenId": mine, "device": row["model"], "platform": "ios",
        "create": true, "allowDownload": false, "leaseSeconds": 600, "maxLeaseSeconds": 1200, "waitSeconds": 120});
    for other in [&admin, &viewer] {
        assert_eq!(
            send(&fleet, other, "POST", &path, body.clone())
                .await
                .status,
            StatusCode::NOT_FOUND
        );
        assert_eq!(fleet.get(&stats, other).await.status, StatusCode::NOT_FOUND);
    }
    let headers = [
        ("cookie", developer.as_str()),
        ("content-type", "application/json"),
    ];
    let answer = fleet.send("POST", &path, &headers, body.to_string()).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    let mut invalid = body.clone();
    invalid["kind"] = json!("device");
    let answer = send(&fleet, &developer, "POST", &path, invalid).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    for (field, value) in [
        ("device", Value::Null),
        ("baseline", json!("shop@2")), // Cannot also allow creation.
        ("serviceTier", json!({"name":"stock", "keep":["push"]})),
        ("retention", json!("forever")),
        ("capabilities", json!("touch,touch")),
        ("require", json!("invalid")),
        ("imageTag", json!("../image")),
    ] {
        let mut invalid = body.clone();
        invalid[field] = value;
        let answer = send(&fleet, &developer, "POST", &path, invalid).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{field}");
    }
    assert_eq!(ok(fleet.get(OWN, &developer).await)["items"], json!([]));

    for _ in 0..2 {
        let receipt = ok(send(&fleet, &developer, "POST", &path, body.clone()).await);
        assert!(!receipt.to_string().contains(&key));
    }
    holder.until(&request, "reserved").await;
    let stream = attach(&fleet, &key, &request, &row).await;
    holder.until(&request, "attached").await;
    let receipt = format!("{path}?tokenId={mine}");
    assert_eq!(
        fleet.get(&receipt, &admin).await.status,
        StatusCode::NOT_FOUND
    );
    let longer = json!({"tokenId": mine, "leaseSeconds": 900});
    ok(send(&fleet, &developer, "POST", &format!("{path}/renew"), longer).await);
    assert_eq!(
        ok(fleet.get(&receipt, &developer).await)["leaseSeconds"],
        900
    );
    let figures = ok(fleet.get(&stats, &developer).await);
    assert_eq!(figures["items"][0]["attempts"], 1, "{figures}");
    assert_eq!(figures, ok(holder.get("/api/v1/bookings/stats").await));
    let answer = send(
        &fleet,
        &developer,
        "POST",
        &format!("{path}/cancel"),
        json!({"tokenId":mine}),
    )
    .await;
    ok(answer);
    holder.until(&request, "cancelled").await;
    assert_eq!(
        ok(fleet.get(&receipt, &developer).await)["status"],
        "cancelled"
    );
    // A retry with a different requirement cannot silently reuse the earlier booking.
    for (field, value) in [
        ("serviceTier", json!({"name":"lean", "except":["push"]})),
        ("retention", json!("none")),
        ("capabilities", json!("touch,keyboard")),
        ("require", json!("tag=nightly")),
    ] {
        let mut changed = body.clone();
        changed[field] = value;
        let answer = send(&fleet, &developer, "POST", &path, changed).await;
        assert_eq!(answer.status, StatusCode::CONFLICT, "{field}");
    }
    let mut saved = body;
    saved.as_object_mut().unwrap().remove("device");
    saved["create"] = json!(false);
    saved["baseline"] = json!("shop@2");
    let answer = send(&fleet, &developer, "POST", &path, saved).await;
    assert_eq!(answer.status, StatusCode::CONFLICT);
    drop(stream);
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn reserving_on_the_page_matches_a_saved_version_and_requires_deletion() {
    let mut fleet = Fleet::start("page-saved").await;
    let admin = admin(&fleet).await;
    let developer = colleague(&fleet, &admin, "developer").await;
    let (key, mine) = token(&fleet, &developer, "Workbench", false).await;
    let worker = TestMac {
        disposable_android: true,
        traits: Some(DeviceTraits {
            form: Some("phone".into()),
            retention: Some("discarded".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let page = PageServer::start("mac").await;
    let host = fleet.add_mac("Desk");
    let mac = fleet
        .connect_configured(&host, &page, Arc::new(worker), |config| {
            config.sessions = true;
            config.reports_events = true;
        })
        .await;
    let holder = client(&fleet, &key);
    eventually("the saved device is listed", async || {
        holder.row("emulator").await["baseline"]["version"] == 2
    })
    .await;
    let row = holder.row("emulator").await;
    assert_eq!(row["keepsNothing"], true, "{row}");
    let request = id(0, 27);
    let path = format!("{OWN}/{request}");
    let body = json!({"tokenId": mine, "platform": "android", "baseline": "shop@2",
        "imageTag": "google_apis", "require": "form=phone", "retention": "none",
        "create": false, "allowDownload": false, "leaseSeconds": 60, "waitSeconds": 30});
    ok(send(&fleet, &developer, "POST", &path, body.clone()).await);
    holder.until(&request, "reserved").await;
    let receipt = ok(fleet
        .get(&format!("{path}?tokenId={mine}"), &developer)
        .await);
    assert_eq!(receipt["sessionId"], row["sessionId"], "{receipt}");
    assert_eq!(receipt["retention"], "none");
    assert_eq!(receipt["deviceDeleted"], Value::Null);
    for (field, value) in [
        ("baseline", "shop@1"),
        ("imageTag", "default"),
        ("require", "form=tablet"),
    ] {
        let mut changed = body.clone();
        changed[field] = json!(value);
        let answer = send(&fleet, &developer, "POST", &path, changed).await;
        assert_eq!(answer.status, StatusCode::CONFLICT, "{field}");
    }
    let cancel = format!("{path}/cancel");
    ok(send(
        &fleet,
        &developer,
        "POST",
        &cancel,
        json!({"tokenId": mine}),
    )
    .await);
    holder.until(&request, "cancelled").await;
    mac.stop().await;
    fleet.stop().await;
}

async fn requires_page_session(client: &Client<'_>, cookie: &str, path: &str, body: &Value) {
    let fleet = client.fleet;
    let mut headers = vec![("cookie", cookie), ("content-type", "application/json")];
    let answer = fleet.send("POST", path, &headers, body.to_string()).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN, "no origin");
    assert!(!client.post(path, body.clone()).await.status.is_success());
    let origin = fleet.origin();
    headers.push(("origin", &origin));
    headers.push(("authorization", &client.bearer));
    let answer = fleet.send("POST", path, &headers, body.to_string()).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert!(answer.text().contains("Authorization header"));
}

#[tokio::test]
async fn closing_a_run_on_the_page_needs_an_active_booking_of_the_selected_token_and_run() {
    let mut fleet = Fleet::start("page-close-run").await;
    let admin = admin(&fleet).await;
    let developer = colleague(&fleet, &admin, "developer").await;
    let viewer = colleague(&fleet, &admin, "viewer").await;
    let (key, mine) = token(&fleet, &developer, "Work", false).await;
    let (other_key, _) = token(&fleet, &developer, "Other", false).await;
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Desk"),
            &page,
            Arc::new(TestMac::default()),
            true,
        )
        .await;
    let (holder, waiter) = (client(&fleet, &other_key), client(&fleet, &key));
    let row = holder.row("simulator").await;
    let run = id(0, 30);
    let mut data = select(&row);
    data["runId"] = json!(run);
    let first = id(0, 31);
    let second = id(0, 32);
    ok(holder.post(&booking(&first), data.clone()).await);
    holder.until(&first, "reserved").await;
    let stream = attach(&fleet, &other_key, &first, &row).await;
    holder.until(&first, "attached").await;
    for request in [&first, &second] {
        ok(waiter.post(&booking(request), data.clone()).await);
        waiter.until(request, "pending").await;
    }
    let path = format!("{OWN}/{first}/close-run");
    let body = json!({"tokenId":mine, "confirmRunId":run});
    requires_page_session(&waiter, &developer, &path, &body).await;
    for (who, request, status) in [
        (&admin, body.clone(), StatusCode::NOT_FOUND),
        (&viewer, body.clone(), StatusCode::NOT_FOUND),
        (
            &developer,
            json!({"tokenId":mine, "confirmRunId":id(-3600,35)}),
            StatusCode::BAD_REQUEST,
        ),
        (&developer, json!({"tokenId":mine}), StatusCode::BAD_REQUEST),
        (
            &developer,
            json!({"confirmRunId":run}),
            StatusCode::BAD_REQUEST,
        ),
        (
            &developer,
            json!({"tokenId":mine,"confirmRunId":id(0,33)}),
            StatusCode::NOT_FOUND,
        ),
    ] {
        assert_eq!(
            send(&fleet, who, "POST", &path, request).await.status,
            status
        );
    }
    let result = ok(send(&fleet, &developer, "POST", &path, body.clone()).await);
    assert_eq!(result, json!({"status":"closed","matched":2}));
    waiter.until(&first, "cancelled").await;
    waiter.until(&second, "cancelled").await;
    assert_eq!(
        send(&fleet, &developer, "POST", &path, body).await.status,
        StatusCode::NOT_FOUND
    );
    let late = waiter.post(&booking(&id(0, 34)), data).await;
    assert_eq!(late.status, StatusCode::CONFLICT);
    holder.until(&first, "attached").await;

    // A partial close cancels the selected work but must not promise a durable marker.
    let third = id(0, 36);
    let another = id(0, 37);
    let mut data = select(&row);
    data["runId"] = json!(another);
    ok(waiter.post(&booking(&third), data).await);
    waiter.until(&third, "pending").await;
    let db = rusqlite::Connection::open(fleet.state_dir.join("hub.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_close BEFORE INSERT ON booking_requests
         BEGIN SELECT RAISE(ABORT, 'simulated close failure'); END;",
    )
    .unwrap();
    let partial = send(
        &fleet,
        &developer,
        "POST",
        &format!("{OWN}/{third}/close-run"),
        json!({"tokenId":mine, "confirmRunId":another}),
    )
    .await;
    db.execute_batch("DROP TRIGGER fail_close").unwrap();
    drop(db);
    assert_eq!(partial.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(partial.text().contains("Cancellation requested"));
    waiter.until(&third, "cancelled").await;
    let retry = format!("{}/close-run", booking(&another));
    assert_eq!(ok(waiter.post(&retry, json!({})).await)["status"], "closed");
    drop(stream);
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn revoking_a_connected_handover_on_the_page_ends_the_booking() {
    let mut fleet = Fleet::start("page-end-handover").await;
    let owner = admin(&fleet).await;
    let (key, mine) = token(&fleet, &owner, "Work", false).await;
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Desk"),
            &page,
            Arc::new(TestMac::default()),
            true,
        )
        .await;
    let holder = client(&fleet, &key);
    let row = holder.row("simulator").await;
    let request = id(0, 1);
    ok(holder.post(&booking(&request), select(&row)).await);
    holder.until(&request, "reserved").await;
    let path = format!("{OWN}/{request}/handover");
    let body = json!({"tokenId":mine});
    let receipt = ok(send(&fleet, &owner, "POST", &path, body.clone()).await);
    let secret = receipt["secret"].as_str().unwrap();
    let stream = attach(&fleet, secret, &request, &row).await;
    assert_eq!(
        holder.until(&request, "attached").await["handover"],
        "attached"
    );
    ok(send(&fleet, &owner, "POST", &format!("{path}/revoke"), body).await);
    holder.until(&request, "cancelled").await;
    assert_eq!(
        client(&fleet, secret).get(&booking(&request)).await.status,
        StatusCode::FORBIDDEN
    );
    drop(stream);
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn a_member_ends_and_renews_the_bookings_of_their_own_tokens_only() {
    let mut fleet = Fleet::start("page-own-bookings").await;
    let admin = admin(&fleet).await;
    let developer = colleague(&fleet, &admin, "developer").await;
    let viewer = colleague(&fleet, &admin, "viewer").await;
    let (first_key, first) = token(&fleet, &developer, "First", false).await;
    let (second_key, second) = token(&fleet, &developer, "Second", false).await;
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Desk"),
            &page,
            Arc::new(TestMac::default()),
            true,
        )
        .await;
    let (holder, waiter) = (client(&fleet, &first_key), client(&fleet, &second_key));
    let row = holder.row("simulator").await;
    // Two tokens may use one id for bookings of their own.
    let same = id(0, 1);
    ok(holder.post(&booking(&same), select(&row)).await);
    holder.until(&same, "reserved").await;
    let stream = attach(&fleet, &first_key, &same, &row).await;
    holder.until(&same, "attached").await;
    ok(waiter.post(&booking(&same), select(&row)).await);
    waiter.until(&same, "pending").await;

    let listed = ok(fleet.get(OWN, &developer).await);
    let mut names: Vec<&str> = (listed["items"].as_array().unwrap().iter())
        .map(|item| item["token"]["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["First", "Second"], "{listed}");
    for key in [&first_key, &second_key] {
        assert!(!listed.to_string().contains(key.as_str()));
    }
    let empty = json!({"items": [], "direct": []});
    for other in [&admin, &viewer] {
        assert_eq!(ok(fleet.get(OWN, other).await), empty);
    }
    assert_eq!(fleet.get(OWN, "").await.status, StatusCode::UNAUTHORIZED);

    let cancel = format!("{OWN}/{same}/cancel");
    let renew = format!("{OWN}/{same}/renew");
    let give = format!("{OWN}/{same}/handover");
    let revoke = format!("{give}/revoke");
    let selected = json!({"tokenId": second});
    for path in [&give, &revoke] {
        requires_page_session(&waiter, &developer, path, &selected).await;
        for other in [&admin, &viewer] {
            let answer = send(&fleet, other, "POST", path, selected.clone()).await;
            assert_eq!(answer.status, StatusCode::NOT_FOUND);
        }
        for body in [
            json!({}),
            json!({"tokenId": second, "allow": ["files"]}),
            json!({"tokenId": second, "leaseSeconds": 60}),
        ] {
            let answer = send(&fleet, &developer, "POST", path, body).await;
            assert_eq!(answer.status, StatusCode::BAD_REQUEST);
        }
    }
    let attached = send(&fleet, &developer, "POST", &give, json!({"tokenId": first})).await;
    assert_eq!(attached.status, StatusCode::CONFLICT);
    let handover = ok(send(&fleet, &developer, "POST", &give, selected.clone()).await);
    assert_eq!(handover["allow"], json!([]));
    let secret = handover["secret"].as_str().unwrap();
    assert!(!secret.is_empty());
    let bookings = ok(fleet.get(OWN, &developer).await);
    assert!(!bookings.to_string().contains(secret));
    assert_eq!(waiter.until(&same, "pending").await["handover"], "open");
    let replacement = ok(send(&fleet, &developer, "POST", &give, selected.clone()).await);
    let next = replacement["secret"].as_str().unwrap();
    assert_ne!(secret, next);
    let route = booking(&same);
    assert_eq!(
        client(&fleet, secret).get(&route).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        client(&fleet, next).get(&route).await.status,
        StatusCode::OK
    );
    let answer = ok(send(&fleet, &developer, "POST", &revoke, selected).await);
    assert_eq!(
        client(&fleet, next).get(&route).await.status,
        StatusCode::FORBIDDEN
    );
    assert!(answer["handover"].is_null());
    assert_eq!(answer["status"], "pending");
    assert_eq!(holder.until(&same, "attached").await["status"], "attached");
    let longer = |token: &str| json!({"leaseSeconds": 900, "tokenId": token});
    // To everybody else, administrators too, it does not exist.
    for other in [&admin, &viewer] {
        for (path, body) in [
            (&cancel, json!({"tokenId": first})),
            (&renew, longer(&first)),
        ] {
            let answer = send(&fleet, other, "POST", path, body).await;
            refused(&answer, 404, Code::NoSuchBooking, "No such booking.");
        }
    }
    let answer = send(&fleet, "", "POST", &cancel, json!({})).await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    let headers = [
        ("cookie", developer.as_str()),
        ("content-type", "application/json"),
    ];
    let answer = fleet.send("POST", &cancel, &headers, "{}").await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN, "no origin");
    let answer = holder.post(&cancel, json!({})).await;
    assert!(!answer.status.is_success(), "a token has its own route");
    assert_eq!(holder.until(&same, "attached").await["status"], "attached");

    // Which of the two has to be said.
    let answer = send(&fleet, &developer, "POST", &cancel, json!({})).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.text());
    let answer = send(&fleet, &developer, "POST", &renew, longer(&second)).await;
    refused(&answer, 409, Code::NotReady, "Booking cannot be renewed.");
    let before = ok(holder.get(&booking(&same)).await)["expiresAt"].as_i64();
    let receipt = ok(send(&fleet, &developer, "POST", &renew, longer(&first)).await);
    assert!(receipt["expiresAt"].as_i64() > before, "{receipt}");
    for (body, code) in [
        (
            json!({"leaseSeconds": 1201, "tokenId": first}),
            Code::LeaseTooLong,
        ),
        (
            json!({"leaseSeconds": 60, "tokenId": first}),
            Code::InvalidLength,
        ),
    ] {
        let answer = send(&fleet, &developer, "POST", &renew, body).await;
        assert_eq!(answer.status, StatusCode::CONFLICT);
        assert_eq!(answer.json()["code"], code.word());
    }
    for body in [
        json!({"tokenId": first}),
        json!({"leaseSeconds": 0, "tokenId": first}),
    ] {
        let answer = send(&fleet, &developer, "POST", &renew, body).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    }
    let body = json!({"tokenId": second});
    ok(send(&fleet, &developer, "POST", &cancel, body).await);
    waiter.until(&same, "cancelled").await;

    // The token of the one that is left belongs to somebody else from now on.
    hand_over(&fleet, &first, "admin@example.com");
    let body = json!({"tokenId": first});
    eventually("the booking is no longer theirs", async || {
        let answer = send(&fleet, &developer, "POST", &renew, longer(&first)).await;
        answer.status == StatusCode::NOT_FOUND
    })
    .await;
    let answer = send(&fleet, &developer, "POST", &cancel, body).await;
    refused(&answer, 404, Code::NoSuchBooking, "No such booking.");
    drop(stream);
    mac.stop().await;
    fleet.stop().await;
}

/// Gives token `id` to the person with this address, in the fleet's file.
fn hand_over(fleet: &Fleet, id: &str, email: &str) {
    fn entries(value: &mut Value) -> &mut Vec<Value> {
        value.as_array_mut().unwrap()
    }
    let mut stored = stored(fleet);
    let people = entries(&mut stored["team"]["people"]);
    let mut moved = None;
    for person in people.iter_mut() {
        let tokens = entries(&mut person["tokens"]);
        if let Some(place) = tokens.iter().position(|token| token["id"] == id) {
            moved = Some(tokens.remove(place));
        }
    }
    let to = (people.iter_mut())
        .find(|person| person["email"] == email)
        .unwrap();
    entries(&mut to["tokens"]).push(moved.unwrap());
    let partial = fleet.state_dir.join("hub.json.new");
    std::fs::write(&partial, stored.to_string()).unwrap();
    let private = std::os::unix::fs::PermissionsExt::from_mode(0o600);
    std::fs::set_permissions(&partial, private).unwrap();
    std::fs::rename(&partial, fleet.state_dir.join("hub.json")).unwrap();
}

#[tokio::test]
async fn a_member_reads_the_devices_they_could_book_as_a_token_of_theirs_would() {
    let mut fleet = Fleet::start("page-own-devices").await;
    let admin = admin(&fleet).await;
    let developer = colleague(&fleet, &admin, "developer").await;
    let viewer = colleague(&fleet, &admin, "viewer").await;
    let (worker, worker_id) = token(&fleet, &admin, "Worker", true).await;
    let (key, listed) = token(&fleet, &admin, "Agent", false).await;
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(&worker, &page, Arc::new(TestMac::default()), true)
        .await;
    let agent = client(&fleet, &key);
    agent.row("simulator").await;
    const PAGES: [(&str, &str); 3] = [
        ("/api/account/devices/explain", "/api/v1/devices/explain"),
        ("/api/account/catalog", "/api/v1/catalog"),
        ("/api/account/baselines", "/api/v1/baselines"),
    ];
    // Without pools every token reaches every Mac, so a member without one sees the same.
    for (own, by_token) in PAGES {
        eventually("both see the same", async || {
            ok(fleet.get(own, &developer).await) == ok(agent.get(by_token).await)
        })
        .await;
        assert_eq!(fleet.get(own, "").await.status, StatusCode::UNAUTHORIZED);
        assert_eq!(fleet.get(own, &viewer).await.status, StatusCode::FORBIDDEN);
    }

    // A pool of the administrator's token only: the administrator still sees the Mac, the
    // developer hears of neither the Mac nor its devices.
    let rules = json!({"yes": true,
        "pools": [{"mac": worker_id, "mode": "shared", "tokens": [listed]}]});
    ok(change(&fleet, &admin, "PUT", POOLS, rules).await);
    let (explain, _) = PAGES[0];
    let rows = |answer: Value| answer["items"].as_array().unwrap().len();
    assert!(rows(ok(fleet.get(explain, &admin).await)) > 0);
    assert_eq!(rows(ok(fleet.get(explain, &developer).await)), 0);
    let (_, other) = token(&fleet, &admin, "Other", false).await;
    let selected = format!("{explain}?tokenId={listed}&platform=ios");
    let restricted = format!("{explain}?tokenId={other}");
    assert_eq!(
        ok(fleet.get(&selected, &admin).await),
        ok(agent.get("/api/v1/devices/explain?platform=ios").await)
    );
    assert_eq!(rows(ok(fleet.get(&restricted, &admin).await)), 0);
    assert!(rows(ok(fleet.get(explain, &admin).await)) > 0);
    assert_eq!(fleet.get(&selected, &developer).await.status, 404);
    assert_eq!(fleet.get(&selected, &viewer).await.status, 403);
    let repeated = format!("{selected}&tokenId={other}");
    assert_eq!(fleet.get(&repeated, &admin).await.status, 400);
    let (_, personal) = token(&fleet, &developer, "Personal", false).await;
    let personal = format!("{explain}?tokenId={personal}");
    assert_eq!(fleet.get(&personal, &admin).await.status, 404);
    assert_eq!(rows(ok(fleet.get(&personal, &developer).await)), 0);
    for (own, _) in PAGES {
        let seen = ok(fleet.get(own, &developer).await).to_string();
        assert!(
            !seen.contains("Worker") && !seen.contains("Virtual"),
            "{seen}"
        );
    }
    mac.stop().await;
    fleet.stop().await;
}

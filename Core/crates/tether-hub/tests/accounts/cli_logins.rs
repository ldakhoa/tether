//! A command line is signed in through the routes the page uses.

use super::*;

const START: &str = "/api/v1/cli/logins";
const TOKEN: &str = "/api/v1/cli/logins/token";
const PAGE: &str = "/api/account/cli-logins";

/// A question of the command line, which has no cookie, no token and no origin.
async fn ask(fleet: &Fleet, path: &str, body: Value) -> Answer {
    let headers = [("content-type", "application/json")];
    fleet.send("POST", path, &headers, body.to_string()).await
}

async fn start(fleet: &Fleet) -> (Value, Value) {
    let answer = ask(fleet, START, json!({"client":"Build machine"})).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text());
    let answer = answer.json();
    assert_eq!(answer["page"], "/cli-login");
    assert_eq!(answer["expires_in"], 600);
    assert_eq!(answer["interval"], 5);
    (answer["device_code"].clone(), answer["user_code"].clone())
}

async fn collect(fleet: &Fleet, device: &Value) -> Answer {
    ask(fleet, TOKEN, json!({"device_code":device})).await
}

async fn page(fleet: &Fleet, cookie: &str, origin: &str, body: Value) -> Answer {
    let headers = [
        ("origin", origin),
        ("cookie", cookie),
        ("content-type", "application/json"),
    ];
    fleet.send("POST", PAGE, &headers, body.to_string()).await
}

fn approve(code: &Value, kind: &str) -> Value {
    json!({"action":"approve", "user_code":code, "kind":kind, "days":7, "name":"Laptop"})
}

#[tokio::test]
async fn a_member_gives_a_command_line_a_token_that_is_fetched_once() {
    let fleet = Fleet::start("cli-login").await;
    let origin = fleet.origin();
    let admin = cookie(action(&fleet, "", setup()).await);
    let qa = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "qa").await)).await);
    let (device, user) = start(&fleet).await;
    let waiting = collect(&fleet, &device).await;
    assert_eq!(waiting.status, StatusCode::ACCEPTED);
    assert!(waiting.json()["interval"].as_u64().unwrap() >= 5);

    let offered = fleet.get(PAGE, &qa).await.json();
    assert_eq!(offered["kinds"], json!(["view", "build", "device"]));
    assert!(offered.get("pools").is_none(), "only administrators");
    // As a person may type it.
    let typed = json!(user.as_str().unwrap().to_lowercase().replace('-', " "));
    let look = json!({"action":"look", "user_code":typed});
    let look = page(&fleet, &qa, &origin, look).await;
    assert_eq!(look.status, StatusCode::OK, "{}", look.text());
    assert_eq!(look.json()["client"], "Build machine");
    assert_eq!(look.json()["address"], "127.0.0.1");
    let agreed = page(&fleet, &qa, &origin, approve(&user, "build")).await;
    assert_eq!(agreed.status, StatusCode::OK, "{}", agreed.text());
    assert!(!agreed.text().contains("thub_api_"), "not for the page");

    let given = collect(&fleet, &device).await;
    assert_eq!(given.status, StatusCode::OK, "{}", given.text());
    let given = given.json();
    assert_eq!(given["kind"], "build");
    assert_eq!(given["person"], "Tester");
    assert_eq!(collect(&fleet, &device).await.status, StatusCode::GONE);
    let token = given["token"].as_str().unwrap();
    let bearer = format!("Bearer {token}");
    let headers = [("authorization", bearer.as_str())];
    let own = fleet
        .send("GET", "/api/v1/token", &headers, Bytes::new())
        .await;
    assert_eq!(own.status, StatusCode::OK, "{}", own.text());
    let account = fleet.get("/api/account", &qa).await.json();
    let listed = &account["tokens"][0];
    assert_eq!(listed["name"], "Laptop");
    assert_eq!(listed["id"], given["id"]);

    support::eventually("the event to be written", async || {
        let path = "/api/operations/events?event=account.cli-login";
        let events = fleet.get(path, &admin).await;
        let text = events.text();
        for secret in [token, device.as_str().unwrap(), user.as_str().unwrap()] {
            assert!(!text.contains(secret));
        }
        text.contains(given["id"].as_str().unwrap())
    })
    .await;
    let mut kept = String::new();
    for file in std::fs::read_dir(&fleet.state_dir).unwrap().flatten() {
        if file.path().is_file() {
            kept += &String::from_utf8_lossy(&std::fs::read(file.path()).unwrap());
        }
    }
    for secret in [token, device.as_str().unwrap(), user.as_str().unwrap()] {
        assert!(!kept.contains(secret), "nothing secret is written down");
    }
}

#[tokio::test]
async fn a_command_line_gets_no_more_than_its_member_may_give_and_nothing_once_they_changed() {
    let fleet = Fleet::start("cli-login-refused").await;
    let origin = fleet.origin();
    let admin = cookie(action(&fleet, "", setup()).await);
    let link = invite(&fleet, &admin, "viewer").await;
    let viewer = cookie(action(&fleet, "", accept(&link)).await);
    let (device, user) = start(&fleet).await;
    for kind in ["build", "device"] {
        let refused = page(&fleet, &viewer, &origin, approve(&user, kind)).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.text());
    }
    for kind in ["mac", "admin", "operations"] {
        let refused = page(&fleet, &admin, &origin, approve(&user, kind)).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    }
    let mut unknown = approve(&user, "view");
    unknown["host"] = json!(true);
    let refused = page(&fleet, &admin, &origin, unknown).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    // A page of another site, with the member's cookie or without one.
    let foreign = "https://elsewhere.example.com";
    let refused = page(&fleet, &viewer, foreign, approve(&user, "view")).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    let headers = [("origin", foreign), ("content-type", "application/json")];
    let refused = fleet.send("POST", START, &headers, "{}").await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    let signed_out = page(&fleet, "", &origin, approve(&user, "view")).await;
    assert_eq!(signed_out.status, StatusCode::UNAUTHORIZED);

    // The viewer agrees, and changes their password before the token is fetched.
    let agreed = page(&fleet, &viewer, &origin, approve(&user, "view")).await;
    assert_eq!(agreed.status, StatusCode::OK, "{}", agreed.text());
    let change =
        json!({"action":"password", "current":"new password", "password":"another password"});
    let viewer = cookie(action(&fleet, &viewer, change).await);
    let late = collect(&fleet, &device).await;
    assert_eq!(late.status, StatusCode::FORBIDDEN, "{}", late.text());
    let account = fleet.get("/api/account", &viewer).await.json();
    assert_eq!(account["tokens"], json!([]), "no token was made");

    let (device, user) = start(&fleet).await;
    let deny = json!({"action":"deny", "user_code":user});
    let denied = page(&fleet, &viewer, &origin, deny).await;
    assert_eq!(denied.status, StatusCode::OK, "{}", denied.text());
    assert_eq!(collect(&fleet, &device).await.status, StatusCode::FORBIDDEN);
    assert_eq!(collect(&fleet, &device).await.status, StatusCode::GONE);
}

#[tokio::test]
async fn an_operator_turns_signing_in_command_lines_off_while_one_waits() {
    let fleet = Fleet::start("cli-login-off").await;
    let origin = fleet.origin();
    let early = ask(&fleet, START, json!({})).await;
    assert_eq!(early.status, StatusCode::CONFLICT, "no accounts yet");
    let admin = cookie(action(&fleet, "", setup()).await);
    let (device, user) = start(&fleet).await;
    tether_hub::settings::update(&fleet.state, |file| {
        file.insert("cli-logins".to_owned(), "off".to_owned());
        Ok(())
    })
    .unwrap();
    support::eventually("the hub to read its settings", async || {
        fleet.get(PAGE, &admin).await.json()["enabled"] == false
    })
    .await;
    for answer in [
        ask(&fleet, START, json!({})).await,
        collect(&fleet, &device).await,
        page(&fleet, &admin, &origin, approve(&user, "view")).await,
    ] {
        assert_eq!(answer.status, StatusCode::CONFLICT, "{}", answer.text());
    }
}

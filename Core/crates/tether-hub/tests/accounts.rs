mod support;

use futures_util::StreamExt;
use http::StatusCode;
use serde_json::{Value, json};
use support::{Answer, Fleet, PageServer, StandIn, WAIT};
use tether_hub_link::LinkStatus;

const PASSWORD: &str = "correct horse passing";

async fn action(fleet: &Fleet, cookie: &str, body: Value) -> Answer {
    fleet
        .send(
            "POST",
            "/api/account",
            &[
                ("origin", &fleet.origin()),
                ("cookie", cookie),
                ("content-type", "application/json"),
            ],
            body.to_string(),
        )
        .await
}

fn cookie(answer: Answer) -> String {
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text());
    let header = answer.header("set-cookie").unwrap();
    assert!(
        header.contains("Max-Age=604800")
            && header.contains("HttpOnly")
            && header.contains("SameSite=Strict")
    );
    header.split(';').next().unwrap().to_string()
}

fn setup() -> Value {
    json!({"action":"setup", "name":"Admin", "email":"admin@example.com", "password":PASSWORD})
}

fn accept(link: &Value) -> Value {
    let secret = link["link"].as_str().unwrap().split_once('#').unwrap().1;
    json!({"action":"accept", "name":"Tester", "secret":secret, "password":"new password"})
}

async fn invite(fleet: &Fleet, admin: &str, role: &str) -> Value {
    action(
        fleet,
        admin,
        json!({"action":"invite", "role":role, "email":"Tester@example.com"}),
    )
    .await
    .json()
}

async fn api(fleet: &Fleet, token: &str) -> StatusCode {
    fleet
        .send(
            "GET",
            "/api/v1/fleet",
            &[("authorization", &format!("Bearer {token}"))],
            "",
        )
        .await
        .status
}

#[tokio::test]
async fn setup_is_local_once_and_turns_off_shared_links() {
    let mut fleet = Fleet::start("account-setup").await;
    let old = fleet.join().await;
    for headers in [
        vec![],
        vec![
            ("origin", fleet.origin()),
            ("forwarded", "for=192.0.2.1".to_string()),
        ],
        vec![
            ("origin", fleet.origin()),
            ("x-forwarded-for", "192.0.2.1".to_string()),
        ],
    ] {
        let headers: Vec<_> = headers
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect();
        let answer = fleet
            .send("POST", "/api/account", &headers, setup().to_string())
            .await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN);
    }
    let admin = cookie(action(&fleet, "", setup()).await);
    assert_eq!(
        action(&fleet, "", setup()).await.status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        fleet.get("/api/fleet", &old).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert!(tether_hub::admin::add_invite(&fleet.state, "Legacy").is_err());
    let join = fleet
        .send(
            "POST",
            "/api/join",
            &[("origin", &fleet.origin())],
            json!({"secret":fleet.invite}).to_string(),
        )
        .await;
    assert_eq!(join.status, StatusCode::FORBIDDEN);
    let session = fleet.get("/api/account", &admin).await.json();
    assert_eq!(session["profile"]["role"], "admin");
    assert!(!session.to_string().contains("digest"));
    let stored = std::fs::read_to_string(fleet.state_dir.join("hub.json")).unwrap();
    assert!(!stored.contains(PASSWORD));
    fleet.restart().await;
    assert_eq!(fleet.get("/api/account", &admin).await.json(), session);
    let login = json!({"action":"sign_in", "email":" ADMIN@EXAMPLE.COM ", "password":PASSWORD});
    let second = cookie(action(&fleet, "", login).await);
    assert_ne!(admin, second);
    let owner = &session["profile"]["id"];
    assert_eq!(
        action(&fleet, &admin, json!({"action":"remove", "id":owner}))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    let settings = fleet.get("/account", "").await;
    assert_eq!(settings.status, StatusCode::OK);
    assert!(
        settings
            .header("content-security-policy")
            .unwrap()
            .contains("frame-ancestors 'none'")
    );
}

#[tokio::test]
async fn invitations_are_single_use_and_changes_interrupt_live_connections() {
    let fleet = Fleet::start("account-invites").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let first = invite(&fleet, &admin, "developer").await;
    let next = invite(&fleet, &admin, "qa").await;
    assert_eq!(
        action(&fleet, "", accept(&first)).await.status,
        StatusCode::FORBIDDEN
    );
    let (left, right) = tokio::join!(
        action(&fleet, "", accept(&next)),
        action(&fleet, "", accept(&next))
    );
    let (winner, loser) = if left.status.is_success() {
        (left, right)
    } else {
        (right, left)
    };
    let tester = cookie(winner);
    assert_eq!(loser.status, StatusCode::FORBIDDEN);
    let settings = fleet.get("/api/account", &tester).await.json();
    assert!(settings.get("members").is_none());
    assert_eq!(settings["profile"]["role"], "qa");
    assert_eq!(
        action(
            &fleet,
            &tester,
            json!({"action":"invite","email":"member@example.com","role":"admin"})
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    let page = PageServer::start("test").await;
    let token = fleet.add_mac("Studio Mac");
    let _connection = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let config = "/h/studio-mac/config.json";
    assert_ne!(
        fleet.get(config, &admin).await.json()["fleetMember"],
        fleet.get(config, &tester).await.json()["fleetMember"]
    );
    let mut socket = fleet
        .socket("/h/studio-mac/ws", Some(&tester), None)
        .await
        .unwrap();
    let id = &settings["profile"]["id"];
    assert_eq!(
        action(
            &fleet,
            &admin,
            json!({"action":"role", "id":id, "role":"viewer"})
        )
        .await
        .status,
        StatusCode::OK
    );
    let ended = tokio::time::timeout(WAIT, socket.next()).await.unwrap();
    assert!(!matches!(ended, Some(Ok(message)) if !message.is_close()));
    assert_eq!(
        fleet.get("/api/account", &tester).await.json()["profile"]["role"],
        "viewer"
    );
    assert_eq!(
        action(
            &fleet,
            &tester,
            json!({"action":"token", "name":"Builds", "host":false, "write":true, "days":30})
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        action(&fleet, &admin, json!({"action":"remove", "id":id}))
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        fleet.get("/api/fleet", &tester).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn resetting_an_account_revokes_tokens_only_when_the_link_is_used() {
    let fleet = Fleet::start("account-reset").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let tester = cookie(
        action(
            &fleet,
            "",
            accept(&invite(&fleet, &admin, "developer").await),
        )
        .await,
    );
    let create = json!({"action":"token", "name":"Runner", "days":30, "host":false, "write":true});
    let token = action(&fleet, &tester, create).await.json()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(api(&fleet, &token).await, StatusCode::OK);
    let settings = fleet.get("/api/account", &tester).await.json();
    assert!(!settings.to_string().contains(&token));
    assert!(
        !std::fs::read_to_string(fleet.state_dir.join("hub.json"))
            .unwrap()
            .contains(&token)
    );
    let token_id = &settings["tokens"][0]["id"];
    assert_eq!(
        action(&fleet, &admin, json!({"action":"revoke","id":token_id}))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    let changed = cookie(
        action(
            &fleet,
            &tester,
            json!({"action":"password","current":"new password","password":"another password"}),
        )
        .await,
    );
    assert_eq!(
        fleet.get("/api/fleet", &tester).await.status,
        StatusCode::UNAUTHORIZED
    );
    let reset = json!({"action":"reset", "id":settings["profile"]["id"]});
    let stale = action(&fleet, &admin, reset.clone()).await.json();
    let link = action(&fleet, &admin, reset).await.json();
    assert_eq!(
        action(&fleet, "", accept(&stale)).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(api(&fleet, &token).await, StatusCode::OK);
    let reset_cookie = cookie(action(&fleet, "", accept(&link)).await);
    assert_eq!(
        fleet.get("/api/fleet", &changed).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        fleet.get("/api/fleet", &reset_cookie).await.status,
        StatusCode::OK
    );
    assert_eq!(api(&fleet, &token).await, StatusCode::UNAUTHORIZED);
    assert_eq!(
        action(&fleet, "", accept(&link)).await.status,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn favorites_are_personal_and_admin_labels_leave_automation_names_alone() {
    let fleet = Fleet::start("account-favorites").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let tester = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "viewer").await)).await);
    let page = PageServer::start("studio").await;
    let token = fleet.add_mac("Studio Mac");
    let _connection = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let devices = async |cookie: &str| {
        fleet.get("/api/fleet", cookie).await.json()["hosts"][0]["devices"].clone()
    };
    support::eventually("a device is listed", async || {
        !devices(&tester).await[0].is_null()
    })
    .await;
    let device = &devices(&tester).await[0]["id"];
    let favorite =
        json!({"action":"favorite", "host":"studio-mac", "device":device, "enabled":true});
    let edit = json!({"action":"device", "host":"studio-mac", "device":device, "name":"Review phone", "hidden":true});
    assert_eq!(
        action(&fleet, &tester, favorite).await.status,
        StatusCode::OK
    );
    assert_eq!(
        action(&fleet, &tester, edit.clone()).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(action(&fleet, &admin, edit).await.status, StatusCode::OK);
    let listed = devices(&tester).await;
    assert_eq!(listed[0]["name"], "Review phone");
    assert_eq!(listed[0]["originalName"], "Test iPhone");
    assert_eq!(listed[0]["favorite"], true);
    assert_eq!(listed[0]["hidden"], true);
    assert_eq!(devices(&admin).await[0]["favorite"], false);
    let create = json!({"action":"token", "name":"Checks", "days":7, "host":false, "write":false});
    let secret = action(&fleet, &tester, create).await.json();
    let header = format!("Bearer {}", secret["token"].as_str().unwrap());
    let view = fleet
        .send("GET", "/api/v1/fleet", &[("authorization", &header)], "")
        .await
        .json();
    assert_eq!(view["hosts"][0]["devices"][0]["name"], "Test iPhone");
    let undo =
        json!({"action":"device", "host":"studio-mac", "device":device, "name":"", "hidden":false});
    assert_eq!(action(&fleet, &admin, undo).await.status, StatusCode::OK);
    assert_eq!(devices(&tester).await[0]["name"], "Test iPhone");
}

#[tokio::test]
async fn failed_sign_ins_for_unknown_addresses_also_back_off() {
    let fleet = Fleet::start("account-throttle").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let login =
        json!({"action":"sign_in","email":"unknown@example.com","password":"incorrect password"});
    for _ in 0..5 {
        assert_eq!(
            action(&fleet, "", login.clone()).await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    let blocked = action(&fleet, "", login).await;
    assert_eq!(blocked.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(
        (1..=30).contains(
            &blocked
                .header("retry-after")
                .unwrap()
                .parse::<u32>()
                .unwrap()
        )
    );
    let token =
        json!({"action":"token", "name":"Office Mac", "days":null, "host":true, "write":false});
    assert_eq!(action(&fleet, &admin, token).await.status, StatusCode::OK);
    tether_hub::admin::remove_host(&fleet.state, "Office Mac").unwrap();
    support::eventually("the token is removed", async || {
        fleet.get("/api/account", &admin).await.json()["tokens"] == json!([])
    })
    .await;
}

#[tokio::test]
async fn demoting_an_admin_revokes_their_connected_mac() {
    let fleet = Fleet::start("account-mac").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let other = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "admin").await)).await);
    let create =
        json!({"action":"token", "name":"Office Mac", "days":null, "host":true, "write":false});
    let secret = action(&fleet, &other, create).await.json();
    let token = secret["token"].as_str().unwrap();
    assert_eq!(api(&fleet, token).await, StatusCode::UNAUTHORIZED);
    let page = PageServer::start("office").await;
    let connection = fleet
        .connect(token, &page, StandIn::new("Test Phone"))
        .await;
    let profile = fleet.get("/api/account", &other).await.json();
    let demote = json!({"action":"role", "role":"qa", "id":profile["profile"]["id"]});
    assert_eq!(action(&fleet, &admin, demote).await.status, StatusCode::OK);
    support::wait_for(&connection, |status| {
        matches!(status, LinkStatus::Rejected { .. })
    })
    .await;
    assert!(
        fleet.get("/api/account", &other).await.json()["tokens"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

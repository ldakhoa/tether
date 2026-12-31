mod support;

use http::StatusCode;
use serde_json::{Value, json};
use support::{Answer, Fleet};

const HOOKS: &str = "/api/v1/webhooks";
const ITEM: &str = "/api/v1/webhooks/1";
const URL: &str = "https://hooks.example.com/reviews";
const OTHER: &str = "https://hooks.example.com/another";

async fn send(fleet: &Fleet, cookie: &str, method: &str, path: &str, fields: Value) -> Answer {
    fleet
        .send(
            method,
            path,
            &[("origin", &fleet.origin()), ("cookie", cookie)],
            fields.to_string(),
        )
        .await
}

fn ok(answer: Answer) -> Value {
    assert!(answer.status.is_success(), "{}", answer.text());
    answer.json()
}

async fn session(fleet: &Fleet, action: Value) -> String {
    let answer = send(fleet, "", "POST", "/api/account", action).await;
    assert!(answer.status.is_success(), "{}", answer.text());
    answer
        .header("set-cookie")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}

async fn admin(fleet: &Fleet) -> String {
    session(fleet, json!({"action":"setup","name":"Admin","email":"admin@example.com","password":"correct horse passing"})).await
}

#[tokio::test]
async fn a_missing_link_target_is_not_a_request_to_disable_review_hooks() {
    let mut fleet = Fleet::start("review-restore").await;
    let config = fleet.state_dir.join("review-hooks.json");
    let target = fleet.state_dir.join("approved.json");
    std::fs::write(&target, json!([URL]).to_string()).unwrap();
    std::os::unix::fs::symlink("approved.json", &config).unwrap();
    fleet.restart().await;
    let admin = admin(&fleet).await;
    let created = send(&fleet, &admin, "POST", HOOKS, json!({"url":URL})).await;
    assert_eq!(created.status, StatusCode::CREATED);

    std::fs::remove_file(&target).unwrap();
    let error = fleet.try_restart_with(|_| {}).await.unwrap_err();
    assert!(error.contains("review-hooks.json"), "{error}");
    std::fs::write(&target, json!([URL]).to_string()).unwrap();
    fleet.restart().await;
    assert_eq!(ok(fleet.get(HOOKS, &admin).await)[0]["enabled"], true);

    // Deliberately removing the approval list still disables the registration.
    std::fs::remove_file(&config).unwrap();
    fleet.restart().await;
    assert_eq!(ok(fleet.get(HOOKS, &admin).await)[0]["enabled"], false);
    fleet.stop().await;
}

#[tokio::test]
async fn exact_approval_is_required_and_secrets_stay_private() {
    let mut fleet = Fleet::start("review-hooks").await;
    let admin = admin(&fleet).await;
    let delivery = "/api/account/delivery";
    assert_eq!(
        fleet.get(delivery, "").await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        ok(fleet.get(delivery, &admin).await),
        json!({"approved":[],"email_delivery":false})
    );
    let input = json!({"url":URL,"secret":"test-signing-key"});
    let denied = send(&fleet, &admin, "POST", HOOKS, input.clone()).await;
    assert_eq!(denied.status, StatusCode::BAD_REQUEST);
    assert!(!denied.text().contains("test-signing-key"));
    let config = fleet.state_dir.join("review-hooks.json");
    std::fs::write(&config, json!([URL, OTHER]).to_string()).unwrap();
    fleet.restart().await;
    for bad in [
        json!({"url":format!("{URL}/extra")}),
        json!({"url":format!("{URL}?token=private")}),
        json!({"url":"https://user:private@hooks.example.com/reviews"}),
        json!({"url":URL,"secret":""}),
        json!({"url":URL,"enabled":0}),
    ] {
        let rejected = send(&fleet, &admin, "POST", HOOKS, bad).await;
        assert_eq!(rejected.status, StatusCode::BAD_REQUEST);
        assert!(!rejected.text().contains("private"));
    }
    let created = send(&fleet, &admin, "POST", HOOKS, input.clone()).await;
    assert_eq!(created.status, StatusCode::CREATED);
    let item = created.json();
    let configured = ok(fleet.get(delivery, &admin).await);
    assert_eq!(
        configured,
        json!({"approved":[OTHER, URL],"email_delivery":false})
    );
    assert_eq!(
        item,
        json!({"id":1,"url":URL,"enabled":true,"has_secret":true,"created_at":item["created_at"].as_i64().unwrap()})
    );
    assert_eq!(ok(fleet.get(HOOKS, &admin).await), json!([item]));
    assert_eq!(
        send(&fleet, &admin, "POST", HOOKS, input).await.status,
        StatusCode::CONFLICT
    );
    let changed = ok(send(
        &fleet,
        &admin,
        "PATCH",
        ITEM,
        json!({"url":OTHER,"enabled":false}),
    )
    .await);
    assert_eq!(changed["url"], OTHER);
    assert_eq!(changed["enabled"], false);
    assert_eq!(changed["has_secret"], true);
    let cleared = ok(send(
        &fleet,
        &admin,
        "PATCH",
        ITEM,
        json!({"secret":null,"enabled":true}),
    )
    .await);
    assert_eq!(cleared["has_secret"], false);
    std::fs::remove_file(config).unwrap();
    assert_eq!(ok(fleet.get(delivery, &admin).await), configured);
    fleet.restart().await;
    assert_eq!(ok(fleet.get(delivery, &admin).await)["approved"], json!([]));
    assert_eq!(ok(fleet.get(HOOKS, &admin).await)[0]["enabled"], false);
    assert_eq!(
        send(&fleet, &admin, "PATCH", ITEM, json!({"enabled":true}))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        ok(send(&fleet, &admin, "DELETE", ITEM, json!({})).await),
        json!({"ok":true})
    );
    assert_eq!(ok(fleet.get(HOOKS, &admin).await), json!([]));
    fleet.stop().await;
}

#[tokio::test]
async fn a_receiver_inside_the_network_needs_the_word_private_in_a_file_of_the_operator() {
    use std::os::unix::fs::PermissionsExt;
    let mut fleet = Fleet::start("review-private").await;
    let admin = admin(&fleet).await;
    let config = fleet.state_dir.join("review-hooks.json");
    let write = |text: &str, mode: u32| {
        std::fs::write(&config, text).unwrap();
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    write(
        &json!([URL, {"url": OTHER, "private": true}]).to_string(),
        0o600,
    );
    fleet.restart().await;
    for url in [URL, OTHER] {
        let created = send(&fleet, &admin, "POST", HOOKS, json!({"url":url})).await;
        assert_eq!(created.status, StatusCode::CREATED, "{}", created.text());
    }
    fleet.stop().await;

    // A file that others can read may not grant it, and a misspelled word grants nothing.
    for (text, mode, wants) in [
        (
            json!([{"url": OTHER, "private": true}]).to_string(),
            0o644,
            "chmod 600",
        ),
        (
            json!([{"url": OTHER, "privat": true}]).to_string(),
            0o600,
            "review-hooks.json",
        ),
    ] {
        write(&text, mode);
        let error = fleet.try_restart_with(|_| {}).await.unwrap_err();
        assert!(error.contains(wants), "{error}");
    }
}

#[tokio::test]
async fn only_writers_can_manage_or_list_hooks() {
    let mut fleet = Fleet::start("review-access").await;
    std::fs::write(
        fleet.state_dir.join("review-hooks.json"),
        json!([URL]).to_string(),
    )
    .unwrap();
    fleet.restart().await;
    let admin = admin(&fleet).await;
    assert_eq!(fleet.get(HOOKS, "").await.status, StatusCode::UNAUTHORIZED);
    for role in ["developer", "qa", "viewer"] {
        let invitation = ok(send(
            &fleet,
            &admin,
            "POST",
            "/api/account",
            json!({"action":"invite","role":role,"email":format!("{role}@example.com")}),
        )
        .await);
        let secret = invitation["link"]
            .as_str()
            .unwrap()
            .split_once('#')
            .unwrap()
            .1;
        let member = session(&fleet, json!({"action":"accept","name":role,"secret":secret,"password":"correct horse passing"})).await;
        let expected = if role == "viewer" {
            StatusCode::FORBIDDEN
        } else {
            StatusCode::OK
        };
        assert_eq!(fleet.get(HOOKS, &member).await.status, expected);
        if role == "viewer" {
            assert_eq!(
                send(&fleet, &member, "POST", HOOKS, json!({"url":URL}))
                    .await
                    .status,
                StatusCode::FORBIDDEN
            );
        }
    }
    let token = async |write: bool| {
        let issued = ok(send(
            &fleet,
            &admin,
            "POST",
            "/api/account",
            json!({"action":"token","name":"Reviews","write":write,"host":false}),
        )
        .await);
        format!("Bearer {}", issued["token"].as_str().unwrap())
    };
    let reader = token(false).await;
    let writer = token(true).await;
    let mac = format!("Bearer {}", fleet.add_mac("Test Mac"));
    for (method, path, body) in [
        ("POST", HOOKS, json!({"url":URL})),
        ("GET", HOOKS, json!({})),
        ("PATCH", ITEM, json!({"enabled":false})),
        ("DELETE", ITEM, json!({})),
    ] {
        let body = body.to_string();
        if method != "GET" {
            assert_eq!(
                fleet
                    .send(method, path, &[("cookie", &admin)], body.clone())
                    .await
                    .status,
                StatusCode::FORBIDDEN
            );
        }
        for (bearer, expected) in [
            (&mac, StatusCode::UNAUTHORIZED),
            (&reader, StatusCode::FORBIDDEN),
        ] {
            assert_eq!(
                fleet
                    .send(
                        method,
                        path,
                        &[("authorization", bearer), ("cookie", &admin)],
                        body.clone()
                    )
                    .await
                    .status,
                expected
            );
        }
        ok(fleet
            .send(method, path, &[("authorization", &writer)], body)
            .await);
    }
    assert_eq!(ok(fleet.get(HOOKS, &admin).await), json!([]));
    fleet.stop().await;
}

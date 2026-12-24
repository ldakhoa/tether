//! A person gives their account another address, and what an administrator or the mailbox says
//! to it.

use super::*;

fn change(current: &str, email: &str) -> Value {
    json!({"action":"change_email", "current":current, "email":email})
}

fn sign_in(email: &str, password: &str) -> Value {
    json!({"action":"sign_in", "email":email, "password":password})
}

#[tokio::test]
async fn an_administrator_agrees_to_a_new_address_when_the_hub_sends_no_mail() {
    let fleet = Fleet::start("email-change").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let link = invite(&fleet, &admin, "qa").await;
    let tester = cookie(action(&fleet, "", accept(&link)).await);
    let elsewhere = cookie(action(&fleet, "", sign_in("tester@example.com", "new password")).await);
    let made = json!({"action":"token", "name":"Script", "days":7, "host":false, "write":false});
    let token = action(&fleet, &tester, made).await.json()["token"].clone();
    let before = fleet.get("/api/account", &tester).await.json();
    // Someone else holds an open invitation to the address the tester is about to take.
    let open = json!({"action":"invite", "role":"admin", "email":"new@example.com"});
    let open = action(&fleet, &admin, open).await.json();

    let asked = action(&fleet, &tester, change("new password", "New@Example.com")).await;
    assert_eq!(asked.status, StatusCode::OK, "{}", asked.text());
    assert_eq!(asked.json()["confirm"], "administrator");
    let mine = fleet.get("/api/account", &tester).await.json();
    assert_eq!(mine["email_change"]["email"], "new@example.com");
    assert_eq!(mine["profile"]["email"], "tester@example.com");
    assert!(mine.get("email_changes").is_none(), "only administrators");
    let decide = fleet.get("/api/account", &admin).await.json();
    assert!(decide.get("email_change").is_none());
    let request = &decide["email_changes"][0];
    assert_eq!(request["from"], "tester@example.com");
    assert_eq!(request["email"], "new@example.com");
    let id = request["id"].clone();

    let approve = json!({"action":"approve_email_change", "id":id});
    let own = action(&fleet, &tester, approve.clone()).await;
    assert_eq!(own.status, StatusCode::FORBIDDEN, "{}", own.text());
    let agreed = action(&fleet, &admin, approve.clone()).await;
    assert_eq!(agreed.status, StatusCode::OK, "{}", agreed.text());
    assert_eq!(
        action(&fleet, &admin, approve).await.status,
        StatusCode::BAD_REQUEST
    );

    let after = fleet.get("/api/account", &tester).await.json();
    assert_eq!(after["profile"]["email"], "new@example.com");
    assert_eq!(after["member_id"], before["member_id"], "holds go on");
    assert!(after.get("email_change").is_none());
    let ended = fleet.get("/api/account", &elsewhere).await.json();
    assert!(ended.get("profile").is_none(), "the other browser is out");
    let listing = fleet
        .send(
            "GET",
            "/api/v1/fleet",
            &[(
                "authorization",
                &format!("Bearer {}", token.as_str().unwrap()),
            )],
            Bytes::new(),
        )
        .await;
    assert_eq!(listing.status, StatusCode::OK, "tokens stay");
    let refused = action(&fleet, "", accept(&open)).await;
    assert_eq!(
        refused.status,
        StatusCode::FORBIDDEN,
        "the invitation ended"
    );
    for (email, status) in [
        ("tester@example.com", StatusCode::UNAUTHORIZED),
        ("NEW@example.com", StatusCode::OK),
    ] {
        let answer = action(&fleet, "", sign_in(email, "new password")).await;
        assert_eq!(answer.status, status, "{email}");
    }
}

#[tokio::test]
async fn a_change_of_address_needs_the_password_and_says_nothing_about_other_accounts() {
    let fleet = Fleet::start("email-change-refused").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let tester = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "qa").await)).await);
    for (who, body, status) in [
        (
            "",
            change("new password", "a@example.com"),
            StatusCode::UNAUTHORIZED,
        ),
        (
            tester.as_str(),
            change("wrong", "a@example.com"),
            StatusCode::UNAUTHORIZED,
        ),
        (
            tester.as_str(),
            change("new password", "no address"),
            StatusCode::BAD_REQUEST,
        ),
        (
            tester.as_str(),
            change("new password", "TESTER@example.com"),
            StatusCode::BAD_REQUEST,
        ),
        (
            tester.as_str(),
            json!({"action":"confirm_email", "secret":"wrong"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            tester.as_str(),
            json!({"action":"cancel_email_change"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            admin.as_str(),
            json!({"action":"refuse_email_change", "id":"none"}),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let answer = action(&fleet, who, body.clone()).await;
        assert_eq!(answer.status, status, "{body}: {}", answer.text());
    }

    // The administrator's address answers like one nobody has.
    let mut answers = Vec::new();
    for email in ["admin@example.com", "nobody@example.com"] {
        let answer = action(&fleet, &tester, change("new password", email)).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text());
        let mut answer = answer.json();
        assert_eq!(answer["email"], email);
        answer["email"] = Value::Null;
        assert!(answer["expires"].take().is_i64());
        answers.push(answer);
    }
    assert_eq!(answers[0], answers[1]);

    // An administrator finds out on agreeing, and it changes nothing.
    let last = action(&fleet, &tester, change("new password", "ADMIN@example.com")).await;
    assert_eq!(last.status, StatusCode::OK, "{}", last.text());
    let account = fleet.get("/api/account", &admin).await.json();
    let id = account["email_changes"][0]["id"].clone();
    let agreed = json!({"action":"approve_email_change", "id":id});
    let answer = action(&fleet, &admin, agreed).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert!(
        answer.text().contains("already on the team"),
        "{}",
        answer.text()
    );
    let refuse = json!({"action":"refuse_email_change", "id":id});
    assert_eq!(action(&fleet, &admin, refuse).await.status, StatusCode::OK);

    let answer = action(&fleet, &tester, change("new password", "b@example.com")).await;
    assert_eq!(
        answer.status,
        StatusCode::TOO_MANY_REQUESTS,
        "three an hour"
    );
    assert!(answer.header("retry-after").is_some());
    let mine = fleet.get("/api/account", &tester).await.json();
    assert_eq!(mine["profile"]["email"], "tester@example.com");
}

#[tokio::test]
async fn a_new_password_ends_a_request_for_another_address() {
    let fleet = Fleet::start("email-change-password").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let tester = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "qa").await)).await);
    let asked = action(&fleet, &tester, change("new password", "new@example.com")).await;
    assert_eq!(asked.status, StatusCode::OK, "{}", asked.text());
    let account = fleet.get("/api/account", &admin).await.json();
    let id = account["email_changes"][0]["id"].clone();
    let password =
        json!({"action":"password", "current":"new password", "password":"another password"});
    let tester = cookie(action(&fleet, &tester, password).await);
    let account = fleet.get("/api/account", &admin).await.json();
    assert_eq!(account["email_changes"], json!([]));
    let agreed = json!({"action":"approve_email_change", "id":id});
    assert_eq!(
        action(&fleet, &admin, agreed).await.status,
        StatusCode::BAD_REQUEST
    );
    let mine = fleet.get("/api/account", &tester).await.json();
    assert_eq!(mine["profile"]["email"], "tester@example.com");
}

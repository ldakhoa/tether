//! The sentences a person or a script reads when the hub turns an account change down.

use http::StatusCode;
use serde_json::{Value, json};

use super::{PASSWORD, accept, action, cookie, invite, setup};
use crate::support::{Answer, Fleet};

const TAKEN: &str = "Someone with that email is already on the team.";
const OWN: &str = "You cannot remove yourself or change your own role.";

#[tokio::test]
async fn refused_account_changes_say_why() {
    let fleet = Fleet::start("account-refusals").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    refused(
        action(
            &fleet,
            "",
            json!({"action":"setup", "name":"Other", "email":"other@example.com", "password":PASSWORD}),
        )
        .await,
        StatusCode::CONFLICT,
        "This fleet already has an administrator.",
    );

    let link = invite(&fleet, &admin, "qa").await;
    let joined = cookie(action(&fleet, "", accept(&link)).await);
    refused(
        action(&fleet, "", accept(&link)).await,
        StatusCode::FORBIDDEN,
        "This link is invalid or has expired. Ask your administrator for a new one.",
    );
    assert_eq!(
        fleet.get("/api/account", &joined).await.status,
        StatusCode::OK
    );

    refused(
        action(
            &fleet,
            &admin,
            json!({"action":"invite", "role":"qa", "email":"tester@example.com"}),
        )
        .await,
        StatusCode::BAD_REQUEST,
        TAKEN,
    );

    let account = fleet.get("/api/account", &admin).await.json();
    let own = account["profile"]["id"].clone();
    for body in [
        json!({"action":"remove", "id":own}),
        json!({"action":"role", "id":own, "role":"qa"}),
    ] {
        refused(
            action(&fleet, &admin, body).await,
            StatusCode::BAD_REQUEST,
            OWN,
        );
    }
    let after: Value = fleet.get("/api/account", &admin).await.json();
    assert_eq!(after["members"], account["members"]);
}

#[track_caller]
fn refused(answer: Answer, status: StatusCode, message: &str) {
    assert_eq!(answer.status, status, "{}", answer.text());
    assert_eq!(answer.json()["error"], message);
}

//! The link that adds a Mac, from the command that makes it to the connection of the Mac.

mod support;

use http::StatusCode;
use serde_json::{Value, json};
use support::{Answer, Fleet, PageServer, StandIn, eventually};
use tether_hub::admin;
use tether_hub_link::mac_join::PATH;

async fn use_link(fleet: &Fleet, headers: &[(&str, &str)], secret: &str) -> Answer {
    let body = json!({"secret": secret}).to_string();
    fleet.send("POST", PATH, headers, body).await
}

#[tokio::test]
async fn a_link_joins_one_mac_once() {
    let fleet = Fleet::start("mac-join").await;
    let (_, first, secret) = admin::add_host_with_link(&fleet.state, "Studio Mac").unwrap();

    // A page of another site may not ask, whatever it knows.
    let foreign = [("origin", "https://elsewhere.example.com")];
    let answer = use_link(&fleet, &foreign, &secret).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);

    for body in ["", "{}", r#"{"secret":5}"#, r#"{"secret":"a","more":1}"#] {
        let answer = fleet.send("POST", PATH, &[], body).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{body}");
    }

    let answer = use_link(&fleet, &[], &secret).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text());
    let joined: Value = answer.json();
    assert_eq!(
        joined["host"],
        json!({"id": "studio-mac", "name": "Studio Mac"})
    );
    let token = joined["token"].as_str().unwrap();
    assert_ne!(token, first);

    // The token connects the Mac, and nothing else of the link still works.
    let page = PageServer::start("studio-mac").await;
    let _mac = fleet
        .connect(token, &page, StandIn::new("Test iPhone"))
        .await;
    let again = use_link(&fleet, &[], &secret).await;
    assert_eq!(again.status, StatusCode::FORBIDDEN);
    let fleet_now = fleet.state.load().unwrap();
    assert_eq!(fleet_now.hosts.len(), 1);
    assert_ne!(
        fleet_now.hosts[0].token_hash,
        tether_hub::secrets::hash(&first)
    );
}

#[tokio::test]
async fn a_link_does_not_throw_out_a_mac_that_joined_with_the_token() {
    let fleet = Fleet::start("mac-join-connected").await;
    let (_, token, secret) = admin::add_host_with_link(&fleet.state, "Studio Mac").unwrap();
    let page = PageServer::start("studio-mac").await;
    let connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let refused = use_link(&fleet, &[], &secret).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.text());
    assert!(refused.text().contains("Studio Mac"));

    // Once it has left, the link still works.
    connector.stop().await;
    eventually("the link works again", async || {
        use_link(&fleet, &[], &secret).await.status == StatusCode::OK
    })
    .await;
}

//! Shared limits on account changes that one signed-in member must not use up for everybody else,
//! least of all for the administrator who would remove them.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::{Answer, Fleet};

const PASSWORD: &str = "correct horse passing";

async fn account(fleet: &Fleet, cookie: &str, fields: Value) -> Answer {
    fleet
        .send(
            "POST",
            "/api/account",
            &[
                ("origin", &fleet.origin()),
                ("cookie", cookie),
                ("content-type", "application/json"),
            ],
            fields.to_string(),
        )
        .await
}

fn ok(answer: Answer) -> Value {
    assert!(answer.status.is_success(), "{}", answer.text());
    answer.json()
}

fn cookie(answer: &Answer) -> String {
    assert!(answer.status.is_success(), "{}", answer.text());
    let header = answer.header("set-cookie").unwrap();
    header.split(';').next().unwrap().to_owned()
}

/// Account changes by signed-in members share four turns at the hub, and each member has one of
/// them. A viewer who sends a thousand changes at once, again and again, that each need a password
/// check (here "sign out my other sessions", with their own right password, which is never counted
/// as a failure) fills only their own short queue, and the rest of their changes are refused at
/// once: the administrator who removes that viewer is answered at once, and so is every other
/// member's password, role, token or visibility change.
///
/// The flood comes from one session: the viewer's first change that goes through ends their other
/// sessions. That one person's sessions share one queue is checked in `http::account_tests`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_member_cannot_keep_an_administrator_from_removing_them() {
    support::allow_open_files(8192);
    let fleet = Fleet::start("member-turns").await;
    let setup =
        json!({"action":"setup","name":"Admin","email":"admin@example.com","password":PASSWORD});
    let admin = cookie(&account(&fleet, "", setup).await);
    let invite = json!({"action":"invite","role":"viewer","email":"viewer@example.com"});
    let link = ok(account(&fleet, &admin, invite).await);
    let secret = link["link"].as_str().unwrap().split_once('#').unwrap().1;
    let accept = json!({"action":"accept","name":"Viewer","secret":secret,"password":PASSWORD});
    let viewer = cookie(&account(&fleet, "", accept).await);
    let people = ok(fleet.get("/api/account", &admin).await);
    let viewer_id = people["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["role"] == "viewer")
        .unwrap()["id"]
        .clone();

    // The viewer sends 1,000 changes at a time, on connections opened one at a time. A change
    // refused at once is sent again a second later, the `Retry-After` the hub gives for a full
    // queue, as a client would, so that the flood keeps the viewer's queue full without spinning
    // in this process.
    let address = fleet.address;
    let origin = fleet.origin();
    let refused = Arc::new(AtomicUsize::new(0));
    let mut flood = Vec::new();
    for _ in 0..1000 {
        let mut connection = Fleet::view(address).connect_and_wait().await;
        let (origin, viewer, refused) = (origin.clone(), viewer.clone(), refused.clone());
        flood.push(tokio::spawn(async move {
            let body = json!({"action":"sign_out_others","current":PASSWORD}).to_string();
            loop {
                let headers = [
                    ("origin", origin.as_str()),
                    ("cookie", viewer.as_str()),
                    ("content-type", "application/json"),
                ];
                let Some(status) = connection
                    .send("POST", "/api/account", &headers, body.clone())
                    .await
                else {
                    return;
                };
                if status == http::StatusCode::TOO_MANY_REQUESTS {
                    refused.fetch_add(1, Ordering::Relaxed);
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }));
    }
    // Time for the flood to fill the viewer's queue: until most of it has been refused, or three
    // seconds.
    let settled = Instant::now() + Duration::from_secs(3);
    while refused.load(Ordering::Relaxed) < 900 && Instant::now() < settled {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let started = Instant::now();
    let removal = account(&fleet, &admin, json!({"action":"remove","id":viewer_id})).await;
    let waited = started.elapsed();
    for request in &flood {
        request.abort();
    }
    assert!(
        removal.status.is_success() && waited < Duration::from_millis(2500),
        "while the viewer kept the account queue busy, removing them was answered HTTP {} after {waited:?}",
        removal.status,
    );
    assert!(
        refused.load(Ordering::Relaxed) > 0,
        "none of the viewer's changes was refused at once"
    );
}

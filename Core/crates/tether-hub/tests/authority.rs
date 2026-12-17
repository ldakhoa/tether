//! Authority that must end with the person, token or Mac it belongs to, and shared limits that
//! one client must not use up for everybody else.

mod support;

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::{Answer, Fleet};

const PASSWORD: &str = "correct horse passing";

async fn post(fleet: &Fleet, cookie: &str, path: &str, fields: Value) -> Answer {
    fleet
        .send(
            "POST",
            path,
            &[
                ("origin", &fleet.origin()),
                ("cookie", cookie),
                ("content-type", "application/json"),
            ],
            fields.to_string(),
        )
        .await
}

async fn account(fleet: &Fleet, cookie: &str, fields: Value) -> Answer {
    post(fleet, cookie, "/api/account", fields).await
}

fn cookie(answer: &Answer) -> String {
    assert!(answer.status.is_success(), "{}", answer.text());
    let header = answer.header("set-cookie").unwrap();
    header.split(';').next().unwrap().to_owned()
}

async fn admin(fleet: &Fleet) -> String {
    let fields =
        json!({"action":"setup","name":"Admin","email":"admin@example.com","password":PASSWORD});
    cookie(&account(fleet, "", fields).await)
}

fn stored_sessions(fleet: &Fleet) -> usize {
    let stored: Value =
        serde_json::from_slice(&std::fs::read(fleet.state_dir.join("sessions.json")).unwrap())
            .unwrap();
    stored["sessions"]
        .as_object()
        .map(serde_json::Map::len)
        .or_else(|| stored["sessions"].as_array().map(Vec::len))
        .unwrap()
}

/// Wrong sign-ins from strangers must not turn a member with the right password away. The
/// strangers come through a trusted proxy, each from an address of its own, so what keeps turns
/// free for the member at yet another address is the share each address gets.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_sign_ins_do_not_keep_a_member_out() {
    let mut fleet = Fleet::start("sign-in-slots").await;
    let _admin = admin(&fleet).await;
    fleet
        .restart_with(|config| config.trusted_proxies = ["127.0.0.1".parse().unwrap()].into())
        .await;
    let address = fleet.address;
    let origin = fleet.origin();
    let strangers = (0..8)
        .map(|stranger| {
            let origin = origin.clone();
            tokio::spawn(async move {
                let forwarded = format!("198.51.100.{stranger}");
                // Paced and capped: an unpaced loop uses up the machine's local ports.
                for attempt in 0..80 {
                    let fields = json!({"action":"sign_in","password":"incorrect password",
                        "email":format!("nobody-{stranger}-{attempt}@example.com")});
                    Fleet::view(address)
                        .send(
                            "POST",
                            "/api/account",
                            &[
                                ("origin", &origin),
                                ("content-type", "application/json"),
                                ("x-forwarded-for", &forwarded),
                            ],
                            fields.to_string(),
                        )
                        .await;
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
        })
        .collect::<Vec<_>>();
    tokio::time::sleep(Duration::from_millis(500)).await;

    // Each of the eight addresses waits for at most two of the four turns, so the member waits
    // behind at most 16 checks: a few seconds' margin, even where a check takes half a second.
    let mut answers = Vec::new();
    for _ in 0..20 {
        let fields = json!({"action":"sign_in","email":"admin@example.com","password":PASSWORD});
        let answer = fleet
            .send(
                "POST",
                "/api/account",
                &[
                    ("origin", &origin),
                    ("content-type", "application/json"),
                    ("x-forwarded-for", "203.0.113.7"),
                ],
                fields.to_string(),
            )
            .await;
        answers.push(answer.status.as_u16());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    for stranger in strangers {
        stranger.abort();
    }
    let refused = answers.iter().filter(|status| **status == 429).count();
    assert!(
        refused <= 2,
        "{refused} of 20 right sign-ins were refused: {answers:?}"
    );
}

/// Every browser session is kept in memory and in one file that is written again for each new one,
/// so the number one invite or one account can hold has to stop somewhere.
#[tokio::test]
async fn one_invite_cannot_open_sessions_without_end() {
    let fleet = Fleet::start("endless-sessions").await;
    for _ in 0..300 {
        fleet.join().await;
    }
    let count = stored_sessions(&fleet);
    assert!(
        count <= 100,
        "{count} live sessions of one invite are stored"
    );
}

/// Signing in once more than an account may stay signed in ends its oldest session only.
#[tokio::test]
async fn an_account_keeps_its_newest_sessions() {
    let fleet = Fleet::start("account-sessions").await;
    let first = admin(&fleet).await;
    let sign_in = json!({"action":"sign_in","email":"admin@example.com","password":PASSWORD});
    let mut sessions = vec![first];
    for _ in 0..tether_hub::ACCOUNT_SESSIONS {
        sessions.push(cookie(&account(&fleet, "", sign_in.clone()).await));
    }
    assert_eq!(stored_sessions(&fleet), tether_hub::ACCOUNT_SESSIONS);
    let signed_in =
        async |cookie: &str| fleet.get("/api/account", cookie).await.json()["profile"].is_object();
    assert!(
        !signed_in(&sessions[0]).await,
        "the oldest session is still signed in"
    );
    for session in &sessions[1..] {
        assert!(signed_in(session).await);
    }

    let more_joins = Fleet::start("invite-sessions").await;
    let first = more_joins.join().await;
    for _ in 0..tether_hub::INVITE_SESSIONS {
        more_joins.join().await;
    }
    assert_eq!(stored_sessions(&more_joins), tether_hub::INVITE_SESSIONS);
    assert_eq!(
        more_joins.get("/api/fleet", &first).await.status,
        http::StatusCode::UNAUTHORIZED
    );
}

/// Whether an account exists must not show in how long a wrong sign-in takes: an unknown account
/// with a password too short to be valid must cost the hub the same hash as a known one.
#[tokio::test]
async fn a_short_password_does_not_tell_which_accounts_exist() {
    let fleet = Fleet::start("sign-in-timing").await;
    let _admin = admin(&fleet).await;
    let fastest = async |email: &str| {
        let mut fastest = Duration::MAX;
        let mut statuses = Vec::new();
        for _ in 0..3 {
            let fields = json!({"action":"sign_in","email":email,"password":"short"});
            let started = Instant::now();
            statuses.push(account(&fleet, "", fields).await.status);
            fastest = fastest.min(started.elapsed());
        }
        (fastest, statuses)
    };
    let (known, known_statuses) = fastest("admin@example.com").await;
    let (unknown, unknown_statuses) = fastest("nobody@example.com").await;
    assert_eq!(known_statuses, unknown_statuses);
    assert!(
        known < unknown * 4 + Duration::from_millis(20),
        "a known account answers in {known:?}, an unknown one in {unknown:?}"
    );
}

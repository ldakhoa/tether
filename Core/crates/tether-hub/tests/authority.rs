//! Authority that must end with the person, token or Mac it belongs to, and shared limits that
//! one client must not use up for everybody else.

mod support;

use std::time::{Duration, Instant};

use http::StatusCode;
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
/// strangers come through a trusted proxy from 600 addresses, half of them IPv4 addresses and half
/// IPv6 /48s, and every one of them has failed to sign in before. Two requests from each keep far
/// more password checks waiting than the hub can do in the seconds a request may wait, so what
/// lets the member in, from yet another address, is the turn kept for addresses with no failed
/// sign-in on record.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_sign_ins_do_not_keep_a_member_out() {
    // Two connections for each stranger, counted at both ends.
    support::allow_open_files(8192);
    let mut fleet = Fleet::start("sign-in-slots").await;
    let _admin = admin(&fleet).await;
    fleet
        .restart_with(|config| config.trusted_proxies = ["127.0.0.1".parse().unwrap()].into())
        .await;
    let address = fleet.address;
    let origin = fleet.origin();
    let strangers: Vec<String> = (1..=150)
        .map(|number| format!("192.0.2.{number}"))
        .chain((1..=150).map(|number| format!("198.51.100.{number}")))
        .chain((1..=300).map(|number| format!("2001:db8:{number:x}::1")))
        .collect();
    let wrong = |stranger: &str, attempt: &str| {
        json!({"action":"sign_in","password":"incorrect password",
            "email":format!("nobody-{}-{attempt}@example.com", stranger.replace([':', '.'], "-"))})
        .to_string()
    };

    // Every stranger fails once, sixteen at a time.
    let first = (0..16)
        .map(|lane| {
            let (origin, strangers) = (origin.clone(), strangers.clone());
            tokio::spawn(async move {
                let mut connection = Fleet::view(address).connect().await;
                let mut answers = Vec::new();
                for stranger in strangers.iter().skip(lane).step_by(16) {
                    let headers = [
                        ("origin", origin.as_str()),
                        ("content-type", "application/json"),
                        ("x-forwarded-for", stranger.as_str()),
                    ];
                    let body = wrong(stranger, "first");
                    answers.push(
                        connection
                            .send("POST", "/api/account", &headers, body)
                            .await,
                    );
                }
                answers
            })
        })
        .collect::<Vec<_>>();
    for lane in first {
        for answer in lane.await.unwrap() {
            assert_eq!(answer, Some(StatusCode::UNAUTHORIZED));
        }
    }

    // Then each keeps two wrong passwords waiting at all times. The connections are opened one at
    // a time, as the hub's listen queue may be shorter than a thousand connections at once.
    let mut attacks = Vec::new();
    for stranger in &strangers {
        for lane in 0..2 {
            let mut connection = Fleet::view(address).connect().await;
            let (origin, stranger) = (origin.clone(), stranger.clone());
            attacks.push(tokio::spawn(async move {
                for attempt in 0.. {
                    let headers = [
                        ("origin", origin.as_str()),
                        ("content-type", "application/json"),
                        ("x-forwarded-for", stranger.as_str()),
                    ];
                    let body = wrong(&stranger, &format!("{lane}-{attempt}"));
                    let answer = connection
                        .send("POST", "/api/account", &headers, body)
                        .await;
                    assert!(
                        matches!(
                            answer,
                            Some(StatusCode::UNAUTHORIZED | StatusCode::TOO_MANY_REQUESTS)
                        ),
                        "a wrong password was answered with {answer:?}"
                    );
                }
            }));
        }
    }
    tokio::time::sleep(Duration::from_secs(2)).await;

    // Without a turn of its own the member would wait behind hundreds of checks: refused, or let
    // in only near the end of the five seconds a request may wait.
    let mut answers = Vec::new();
    let mut slowest = Duration::ZERO;
    for _ in 0..20 {
        let fields = json!({"action":"sign_in","email":"admin@example.com","password":PASSWORD});
        let started = Instant::now();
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
        slowest = slowest.max(started.elapsed());
        answers.push(answer.status.as_u16());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    for attack in &attacks {
        assert!(!attack.is_finished(), "a stranger stopped early");
        attack.abort();
    }
    assert!(
        answers.iter().all(|status| *status == 200),
        "right sign-ins were refused: {answers:?}"
    );
    assert!(
        slowest < Duration::from_millis(2500),
        "a right sign-in took {slowest:?}"
    );
    eprintln!("the slowest right sign-in took {slowest:?}");
}

/// A client behind a proxy that adds to the client's own `X-Forwarded-For` must not get a second
/// address by sending one: its wrong passwords count against its own address whatever it puts in
/// front of it.
#[tokio::test]
async fn a_forwarded_field_of_the_clients_own_does_not_give_it_another_address() {
    let mut fleet = Fleet::start("forwarded-prefix").await;
    let _admin = admin(&fleet).await;
    fleet
        .restart_with(|config| config.trusted_proxies = ["127.0.0.1".parse().unwrap()].into())
        .await;
    let origin = fleet.origin();
    let wrong = json!({"action":"sign_in","email":"admin@example.com","password":"wrong password"});
    let sign_in = async |forwarded: &str| {
        let headers = [
            ("origin", origin.as_str()),
            ("content-type", "application/json"),
            ("x-forwarded-for", forwarded),
        ];
        let answer = fleet
            .send("POST", "/api/account", &headers, wrong.to_string())
            .await;
        answer.status
    };
    for prefix in ["unknown", "garbage", "", "203.0.113.9:80", "x"] {
        let status = sign_in(&format!("{prefix}, 198.51.100.7")).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{prefix}");
    }
    assert_eq!(sign_in("198.51.100.7").await, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        sign_in("unknown, 198.51.100.7").await,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(sign_in("198.51.100.8").await, StatusCode::UNAUTHORIZED);
}

/// Every browser session is kept in memory and in one file that is written again for each new one,
/// so the number one invite or one account can hold has to stop somewhere.
#[tokio::test]
async fn one_invite_cannot_open_sessions_without_end() {
    let fleet = Fleet::start("endless-sessions").await;
    let mut joined = 0;
    for _ in 0..300 {
        let answer = fleet.try_join(None).await;
        match answer.status {
            StatusCode::OK => joined += 1,
            StatusCode::CONFLICT => {}
            status => panic!("a join was answered with {status}: {}", answer.text()),
        }
    }
    assert_eq!(joined, tether_hub::INVITE_SESSIONS);
    let count = stored_sessions(&fleet);
    assert_eq!(
        count,
        tether_hub::INVITE_SESSIONS,
        "{count} live sessions of one invite are stored"
    );
}

/// Anyone holding a shared link could open it again and again, so a link with all its places
/// taken refuses new browsers rather than signing out the people who joined first. A browser that
/// opens the link again keeps its place, and one that leaves frees its place.
#[tokio::test]
async fn one_holder_of_a_shared_link_cannot_sign_the_others_out() {
    let fleet = Fleet::start("invite-sessions").await;
    let first = fleet.join().await;
    let mut others = Vec::new();
    for _ in 1..tether_hub::INVITE_SESSIONS {
        others.push(fleet.join().await);
    }
    let refused = fleet.try_join(None).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.text());
    assert!(refused.header("set-cookie").is_none());
    assert_eq!(fleet.get("/api/fleet", &first).await.status, StatusCode::OK);
    assert_eq!(stored_sessions(&fleet), tether_hub::INVITE_SESSIONS);

    let again = fleet.try_join(Some(&first)).await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.text());
    let again = cookie(&again);
    assert_eq!(fleet.get("/api/fleet", &again).await.status, StatusCode::OK);
    assert_eq!(
        fleet.get("/api/fleet", &first).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(stored_sessions(&fleet), tether_hub::INVITE_SESSIONS);

    let leave = fleet
        .send(
            "POST",
            "/api/leave",
            &[("origin", &fleet.origin()), ("cookie", &others[0])],
            "",
        )
        .await;
    assert_eq!(leave.status, StatusCode::OK);
    fleet.join().await;
    assert_eq!(fleet.try_join(None).await.status, StatusCode::CONFLICT);
    for other in &others[1..] {
        assert_eq!(fleet.get("/api/fleet", other).await.status, StatusCode::OK);
    }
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
}

/// A password stored with fewer iterations than the hub now asks for, as one stored before the
/// hub asked for as many would be, takes as long to check as any other, and is stored again with
/// the full count once its owner signs in.
#[tokio::test]
async fn a_password_stored_with_less_work_is_stored_again_at_sign_in() {
    let mut fleet = Fleet::start("old-password-work").await;
    let _admin = admin(&fleet).await;
    fleet.stop().await;
    let file = fleet.state_dir.join("hub.json");
    let mut stored: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let mut digest = [0; 64];
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA512,
        std::num::NonZeroU32::new(1_000).unwrap(),
        b"an-older-salt",
        PASSWORD.as_bytes(),
        &mut digest,
    );
    let old = json!({
        "salt": "an-older-salt",
        "digest": base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, digest),
        "iterations": 1_000,
    });
    stored["team"]["people"][0]["password"] = old.clone();
    std::fs::write(&file, serde_json::to_vec(&stored).unwrap()).unwrap();
    fleet.restart().await;

    let fastest = async |email: &str| {
        let mut fastest = Duration::MAX;
        for _ in 0..3 {
            let fields = json!({"action":"sign_in","email":email,"password":"wrong password"});
            let started = Instant::now();
            let answer = account(&fleet, "", fields).await;
            assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
            fastest = fastest.min(started.elapsed());
        }
        fastest
    };
    let known = fastest("admin@example.com").await;
    let unknown = fastest("nobody@example.com").await;
    assert!(
        known * 2 > unknown,
        "a known account answers in {known:?}, an unknown one in {unknown:?}"
    );

    let sign_in = json!({"action":"sign_in","email":"admin@example.com","password":PASSWORD});
    cookie(&account(&fleet, "", sign_in.clone()).await);
    let stored: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let password = &stored["team"]["people"][0]["password"];
    assert_eq!(password["iterations"], 220_000);
    assert_ne!(password["salt"], old["salt"]);
    cookie(&account(&fleet, "", sign_in).await);
    let wrong = json!({"action":"sign_in","email":"admin@example.com","password":"wrong password"});
    assert_eq!(
        account(&fleet, "", wrong).await.status,
        StatusCode::UNAUTHORIZED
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

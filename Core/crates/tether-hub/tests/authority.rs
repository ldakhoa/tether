//! Authority that must end with the person, token or Mac it belongs to, and shared limits that
//! one client must not use up for everybody else.

mod support;

use std::io::Write;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use http::StatusCode;
use rawzip::{CompressionMethod, ZipArchiveWriter};
use serde_json::{Value, json};
use support::{Answer, Fleet, PageServer, StandIn, WAIT, eventually};
use tether_hub_link::protocol::{CONTROL_PATH, HostMessage, PROTOCOL_VERSION};
use tether_hub_link::{HubAddress, LinkStatus, dial::Dialer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;

const PASSWORD: &str = "correct horse passing";
const FORM: &str = "multipart/form-data; boundary=TestBoundary";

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

fn ok(answer: Answer) -> Value {
    assert!(answer.status.is_success(), "{}", answer.text());
    answer.json()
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

async fn writer(fleet: &Fleet, cookie: &str, name: &str) -> String {
    let fields = json!({"action":"token","name":name,"host":false,"write":true});
    ok(account(fleet, cookie, fields).await)["token"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn member(fleet: &Fleet, admin: &str, role: &str) -> String {
    let email = format!("{role}@example.com");
    let link = ok(account(
        fleet,
        admin,
        json!({"action":"invite","role":role,"email":email}),
    )
    .await);
    let secret = link["link"].as_str().unwrap().split_once('#').unwrap().1;
    let fields = json!({"action":"accept","name":role,"secret":secret,"password":PASSWORD});
    cookie(&account(fleet, "", fields).await)
}

/// A small valid Android package with `padding` bytes that do not compress.
fn apk(padding: usize) -> Vec<u8> {
    let mut archive = ZipArchiveWriter::new(Vec::new());
    let manifest = br#"<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="com.example.notes" android:versionCode="9" android:versionName="1.2"><application android:label="Notes"/></manifest>"#;
    let mut state = 1_u64;
    let filler = (0..padding)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect::<Vec<_>>();
    for (name, bytes) in [
        ("AndroidManifest.xml", manifest.as_slice()),
        ("assets/data.bin", &filler),
    ] {
        let (mut entry, config) = archive
            .new_file(name)
            .compression_method(CompressionMethod::STORE)
            .start()
            .unwrap();
        let mut writer = config.wrap(&mut entry);
        writer.write_all(bytes).unwrap();
        let (_, description) = writer.finish().unwrap();
        entry.finish(description).unwrap();
    }
    archive.finish().unwrap()
}

fn form(name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut data = format!("--TestBoundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n").into_bytes();
    data.extend_from_slice(bytes);
    data.extend_from_slice(b"\r\n--TestBoundary--\r\n");
    data
}

async fn upload_build(fleet: &Fleet, cookie: &str, bytes: &[u8]) -> Answer {
    fleet
        .send(
            "POST",
            "/api/v1/builds",
            &[
                ("origin", &fleet.origin()),
                ("cookie", cookie),
                ("content-type", FORM),
            ],
            form("sample.apk", bytes),
        )
        .await
}

/// The entries of the folder where the library keeps files and receives uploads.
fn library_files(fleet: &Fleet) -> usize {
    match fleet.state_dir.join("library").read_dir() {
        Ok(entries) => entries.count(),
        Err(_) => 0,
    }
}

/// The size of the build the download tests fetch: well past what the operating system buffers
/// on a local connection, so a download the hub ends cannot arrive whole.
const LARGE_BUILD: usize = 48 << 20;

/// Starts downloading `path` with the request header `credential` and reads only the first
/// piece, so that the rest waits in the hub.
async fn start_download(fleet: &Fleet, path: &str, credential: &str) -> (TcpStream, usize) {
    let mut stream = TcpStream::connect(fleet.address).await.unwrap();
    let head = format!(
        "GET {path} HTTP/1.1\r\nHost: {}\r\n{credential}\r\nConnection: close\r\n\r\n",
        fleet.host()
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    let mut piece = vec![0; 64 * 1024];
    let first = stream.read(&mut piece).await.unwrap();
    assert!(
        piece[..first].starts_with(b"HTTP/1.1 200"),
        "{}",
        String::from_utf8_lossy(&piece[..first.min(400)])
    );
    (stream, first)
}

/// Reads the rest of a download started with [`start_download`], and returns how many bytes
/// came in all.
async fn finish_download((mut stream, first): (TcpStream, usize)) -> usize {
    let mut piece = vec![0; 64 * 1024];
    let mut received = first;
    while let Ok(Ok(read)) = tokio::time::timeout(WAIT, stream.read(&mut piece)).await {
        if read == 0 {
            break;
        }
        received += read;
    }
    received
}

fn hello() -> Message {
    let hello = HostMessage::Hello {
        protocol: PROTOCOL_VERSION,
        tether_version: "0.0.0".into(),
        features: Vec::new(),
        machine: None,
    };
    Message::text(serde_json::to_string(&hello).unwrap())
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
            let mut connection = Fleet::view(address).connect_and_wait().await;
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

    let refusal = async |email: &str| {
        let fields = json!({"action":"sign_in","email":email,"password":"wrong password"});
        let started = Instant::now();
        let answer = account(&fleet, "", fields).await;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
        started.elapsed()
    };
    // Other work on the computer can slow any of these down for a while, so the two kinds take
    // turns: whatever slows one slows its neighbours, and only the fastest of each count.
    let (mut known, mut unknown) = (Duration::MAX, Duration::MAX);
    for round in 0..3 {
        unknown = unknown.min(refusal(&format!("nobody-{round}@example.com")).await);
        known = known.min(refusal("admin@example.com").await);
        unknown = unknown.min(refusal(&format!("nobody-{round}@example.com")).await);
    }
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

/// The token is read when the socket opens, and the Mac joins the fleet when it says hello, up to
/// ten seconds later. Removing the Mac in between must not leave it connected.
#[tokio::test]
async fn a_mac_removed_before_its_hello_never_joins_the_fleet() {
    let mut fleet = Fleet::start("late-hello").await;
    let token = fleet.add_mac("Studio Mac");
    let cookie = fleet.join().await;
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let mut control = dial.open(CONTROL_PATH, &token).await.unwrap();

    tether_hub::admin::remove_host(&fleet.state, "Studio Mac").unwrap();
    support::eventually("the Mac is off the list", async || {
        fleet.get("/api/fleet", &cookie).await.json()["hosts"] == json!([])
    })
    .await;
    // The same token is refused by now, so the one connection left is the one made earlier.
    assert!(dial.open(CONTROL_PATH, &token).await.is_err());
    let _ = control.send(hello()).await;

    // The hub looks at every connected Mac's token once a second: give it several turns.
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut heard = Vec::new();
    while let Ok(message) = tokio::time::timeout_at(deadline.into(), control.next()).await {
        match message {
            Some(Ok(Message::Text(text))) => heard.push(text.to_string()),
            Some(Ok(Message::Close(_)) | Err(_)) | None => {
                fleet.stop().await;
                assert!(heard.is_empty(), "a removed Mac was welcomed: {heard:?}");
                return;
            }
            Some(Ok(_)) => {}
        }
    }
    panic!("the removed Mac is still connected after 6 s and was sent {heard:?}");
}

/// An administrator replaces a Mac's token by removing the Mac and adding it again under its name.
/// Whoever still has the old token must not be able to push the Mac with the new one out.
#[tokio::test]
async fn a_replaced_token_cannot_push_out_the_mac_with_the_new_one() {
    let mut fleet = Fleet::start("replaced-token").await;
    let old = fleet.add_mac("Studio Mac");
    let cookie = fleet.join().await;
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let mut waiting = dial.open(CONTROL_PATH, &old).await.unwrap();

    tether_hub::admin::remove_host(&fleet.state, "Studio Mac").unwrap();
    let new = fleet.add_mac("Studio Mac");
    let page = PageServer::start("host-a").await;
    let mac = fleet
        .connect(&new, &page, StandIn::new("Test iPhone"))
        .await;
    let devices = async || fleet.get("/api/fleet", &cookie).await.json()["hosts"][0].clone();
    support::eventually("the new connection lists its device", async || {
        devices().await["devices"][0]["name"] == "Test iPhone"
    })
    .await;
    assert!(dial.open(CONTROL_PATH, &old).await.is_err());

    let _ = waiting.send(hello()).await;
    tokio::time::sleep(Duration::from_secs(4)).await;

    let status = mac.status();
    let shown = devices().await;
    mac.stop().await;
    fleet.stop().await;
    assert!(
        matches!(status, LinkStatus::Connected { .. }),
        "the Mac with the new token is {status:?}, and the fleet shows {shown}"
    );
}

/// A person removed part way through a download gets no more of it.
#[tokio::test]
async fn a_build_download_stops_when_its_member_is_removed() {
    let fleet = Fleet::start("download-removal").await;
    let admin = admin(&fleet).await;
    let build = ok(upload_build(&fleet, &admin, &apk(LARGE_BUILD)).await);
    let viewer = member(&fleet, &admin, "viewer").await;
    let path = format!("/api/v1/builds/{}/file", build["id"]);
    let download = start_download(&fleet, &path, &format!("Cookie: {viewer}")).await;

    let people = ok(fleet.get("/api/account", &admin).await);
    let id = people["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|person| person["role"] == "viewer")
        .unwrap()["id"]
        .clone();
    ok(account(&fleet, &admin, json!({"action":"remove","id":id})).await);
    assert_eq!(
        fleet.get(&path, &viewer).await.status,
        StatusCode::UNAUTHORIZED
    );

    let received = finish_download(download).await;
    assert!(
        received < LARGE_BUILD,
        "the removed viewer still received the whole build, {received} bytes"
    );
}

/// A token revoked part way through a download gets no more of it, within about a second.
#[tokio::test]
async fn a_build_download_stops_when_its_token_is_revoked() {
    let fleet = Fleet::start("download-revoked").await;
    let admin = admin(&fleet).await;
    let build = ok(upload_build(&fleet, &admin, &apk(LARGE_BUILD)).await);
    let fields = json!({"action":"token","name":"Downloads","host":false,"write":false});
    let token = ok(account(&fleet, &admin, fields).await)["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let path = format!("/api/v1/builds/{}/file", build["id"]);
    let download = start_download(&fleet, &path, &format!("Authorization: Bearer {token}")).await;

    let id = ok(fleet.get("/api/account", &admin).await)["tokens"][0]["id"].clone();
    ok(account(&fleet, &admin, json!({"action":"revoke","id":id})).await);
    // Tokens are checked again once a second while their downloads run.
    tokio::time::sleep(Duration::from_secs(3)).await;

    let received = finish_download(download).await;
    assert!(
        received < LARGE_BUILD,
        "the revoked token still received the whole build, {received} bytes"
    );
}

/// One signed-in person with four stalled uploads must not stop the rest of the team.
#[tokio::test]
async fn one_members_stalled_uploads_do_not_stop_another_member() {
    let fleet = Fleet::start("stalled-uploads").await;
    let admin = admin(&fleet).await;
    let viewer = member(&fleet, &admin, "viewer").await;
    let before = library_files(&fleet);
    let mut stalled = Vec::new();
    for _ in 0..4 {
        let mut stream = TcpStream::connect(fleet.address).await.unwrap();
        let start = format!(
            "POST /api/v1/recordings/upload HTTP/1.1\r\nHost: {}\r\nOrigin: {}\r\nCookie: {viewer}\r\nContent-Type: {FORM}\r\nContent-Length: 1000000\r\n\r\n--TestBoundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.mp4\"\r\n\r\n",
            fleet.host(),
            fleet.origin()
        );
        stream.write_all(start.as_bytes()).await.unwrap();
        stalled.push(stream);
    }
    // Each opens a temporary file once it has its turn.
    eventually("four uploads to hold their turns", async || {
        library_files(&fleet) == before + 4
    })
    .await;

    // Those are all of the viewer's turns. Their next upload is refused, before the `tether`
    // command gives up on it after ten seconds, with a time to send it again.
    let started = Instant::now();
    let refused = fleet
        .send(
            "POST",
            "/api/v1/recordings/upload",
            &[
                ("origin", &fleet.origin()),
                ("cookie", &viewer),
                ("content-type", FORM),
            ],
            form("b.mp4", b"not a video"),
        )
        .await;
    assert_eq!(refused.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(refused.header("retry-after").as_deref(), Some("2"));
    assert_eq!(refused.header("x-tether-hub").as_deref(), Some("busy"));
    assert!(started.elapsed() < Duration::from_secs(10));

    // The stalled uploads send nothing more. A colleague keeps trying for ten seconds.
    let started = Instant::now();
    let mut refusals = 0;
    while started.elapsed() < Duration::from_secs(10) {
        let answer = upload_build(&fleet, &admin, &apk(16)).await;
        if answer.status.is_success() {
            return;
        }
        assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE);
        refusals += 1;
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    panic!("four idle uploads of one viewer refused every build upload ({refusals} tries in 10 s)");
}

/// A build upload answered with the hub's `busy` mark has left nothing behind, neither a build
/// nor a file, and the same upload sent again once a turn is free is stored exactly once.
#[tokio::test]
async fn an_upload_answered_busy_has_stored_nothing() {
    let fleet = Fleet::start("busy-stores-nothing").await;
    let admin = admin(&fleet).await;
    let empty = library_files(&fleet);
    let mut stalled = Vec::new();
    for _ in 0..4 {
        let mut stream = TcpStream::connect(fleet.address).await.unwrap();
        let start = format!(
            "POST /api/v1/builds HTTP/1.1\r\nHost: {}\r\nOrigin: {}\r\nCookie: {admin}\r\nContent-Type: {FORM}\r\nContent-Length: 1000000\r\n\r\n--TestBoundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.apk\"\r\n\r\n",
            fleet.host(),
            fleet.origin()
        );
        stream.write_all(start.as_bytes()).await.unwrap();
        stalled.push(stream);
    }
    // Each opens a temporary file once it has its turn.
    eventually("four uploads to hold their turns", async || {
        library_files(&fleet) == empty + 4
    })
    .await;
    let before = library_files(&fleet);

    let build = apk(16);
    let refused = upload_build(&fleet, &admin, &build).await;
    assert_eq!(refused.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(refused.header("x-tether-hub").as_deref(), Some("busy"));
    let builds = ok(fleet.get("/api/v1/builds", &admin).await);
    assert_eq!(builds["total"], 0, "a busy answer stored a build: {builds}");
    assert_eq!(
        library_files(&fleet),
        before,
        "a busy answer left a file in the library"
    );

    drop(stalled);
    let started = Instant::now();
    loop {
        let answer = upload_build(&fleet, &admin, &build).await;
        if answer.status.is_success() {
            break;
        }
        assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(answer.header("x-tether-hub").as_deref(), Some("busy"));
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the hub kept the turns of closed uploads"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let builds = ok(fleet.get("/api/v1/builds", &admin).await);
    assert_eq!(
        builds["total"], 1,
        "the upload sent again was not stored once: {builds}"
    );
}

/// One person's CI tokens must not be able to take every live view the hub has.
#[tokio::test]
async fn one_persons_tokens_cannot_take_every_live_view() {
    let fleet = Fleet::start("all-live-views").await;
    let admin = admin(&fleet).await;
    let developer = member(&fleet, &admin, "developer").await;
    let busy = [
        writer(&fleet, &admin, "Busy runner").await,
        writer(&fleet, &admin, "Second runner").await,
    ];
    let other = writer(&fleet, &developer, "Other runner").await;
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let mut held = Vec::new();
    for token in &busy {
        for _ in 0..200 {
            match dial.open("/api/v1/watch", token).await {
                Ok(feed) => held.push(feed),
                Err(_) => break,
            }
        }
    }
    assert!(
        dial.open("/api/v1/watch", &other).await.is_ok(),
        "one person's tokens hold all {} live views, so another person gets none",
        held.len()
    );
}

/// Starts a build upload with `token` that declares the whole of `body` and sends only the first
/// `sent` bytes of it.
async fn start_upload(fleet: &Fleet, token: &str, body: &[u8], sent: usize) -> TcpStream {
    let mut stream = TcpStream::connect(fleet.address).await.unwrap();
    let head = format!(
        "POST /api/v1/builds HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {token}\r\nContent-Type: {FORM}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        fleet.host(),
        body.len()
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.write_all(&body[..sent]).await.unwrap();
    stream
}

async fn status_line(stream: &mut TcpStream) -> String {
    let mut answer = vec![0; 1024];
    let read = tokio::time::timeout(Duration::from_secs(90), stream.read(&mut answer))
        .await
        .expect("no answer within 90 s")
        .unwrap();
    String::from_utf8_lossy(&answer[..read])
        .lines()
        .next()
        .unwrap_or("")
        .to_owned()
}

/// An upload that stops sending ends after the rate window and frees its turn, while one sent
/// slowly, but at the least pace and fast enough to finish within the time limit, runs on past
/// that window and finishes. The window here is 6 seconds instead of the usual minute, so that
/// the test does not sleep for more than one; the floor itself is tested in `uploads.rs`.
#[tokio::test]
async fn a_stalled_upload_ends_and_a_slow_one_finishes() {
    let window = Duration::from_secs(6);
    let fleet = Fleet::start_with_upload_window("idle-uploads", window).await;
    let admin = admin(&fleet).await;
    let token = writer(&fleet, &admin, "Slow runner").await;
    let body = form("sample.apk", &apk(16));
    let large = form("sample.apk", &apk(300 * 1024));
    let mut stalled = start_upload(&fleet, &token, &body, 0).await;
    let mut slow = start_upload(&fleet, &token, &large, 200).await;
    let started = Instant::now();

    // A piece every 2.5 seconds keeps the slow upload going for 7.5 seconds in all, with the
    // 24 KiB the first window asks for sent well within it.
    let pieces = [200, 120 * 1024, 250 * 1024, large.len()];
    assert!(large.len() > 250 * 1024);
    for piece in pieces.windows(2) {
        tokio::time::sleep(Duration::from_millis(2500)).await;
        slow.write_all(&large[piece[0]..piece[1]]).await.unwrap();
    }
    assert!(started.elapsed() > window);
    assert_eq!(
        status_line(&mut stalled).await,
        "HTTP/1.1 408 Request Timeout"
    );
    assert_eq!(status_line(&mut slow).await, "HTTP/1.1 201 Created");

    // The stalled upload's turn is free again: two more uploads run at once.
    let mut first = start_upload(&fleet, &token, &body, 200).await;
    let mut second = start_upload(&fleet, &token, &body, 200).await;
    first.write_all(&body[200..]).await.unwrap();
    second.write_all(&body[200..]).await.unwrap();
    assert_eq!(status_line(&mut first).await, "HTTP/1.1 201 Created");
    assert_eq!(status_line(&mut second).await, "HTTP/1.1 201 Created");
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

/// An interrupted client's temporary file and a revoked writer's completed
/// upload must both disappear. Neither can displace an existing review.
#[tokio::test]
async fn interrupted_and_revoked_uploads_leave_only_the_reviewed_build() {
    let mut fleet = Fleet::start("review-interrupt").await;
    let admin = admin(&fleet).await;
    let token = writer(&fleet, &admin, "Review job").await;
    let original = apk(32);
    let build = ok(upload_build(&fleet, &admin, &original).await);
    let path = format!("/api/v1/builds/{}", build["id"]);
    let files = || {
        std::fs::read_dir(fleet.state_dir.join("library"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let saved = files();
    assert_eq!(saved.len(), 1);
    let bytes = form("sample.apk", &apk(256 * 1024));
    let sent = bytes.len() / 2;
    for revoke in [false, true] {
        let mut partial = start_upload(&fleet, &token, &bytes, sent).await;
        support::eventually("the incoming file to reach disk", async || {
            files().len() == 2
        })
        .await;
        if revoke {
            let id = ok(fleet.get("/api/account", &admin).await)["tokens"][0]["id"].clone();
            ok(account(&fleet, &admin, json!({"action":"revoke","id":id})).await);
            partial.write_all(&bytes[sent..]).await.unwrap();
            let reply = status_line(&mut partial).await;
            assert!(
                reply.starts_with("HTTP/1.1 401 ") || reply.starts_with("HTTP/1.1 403 "),
                "{reply}"
            );
        }
        drop(partial);
        support::eventually("only the original file to remain", async || {
            files() == saved
        })
        .await;
        let rows = ok(fleet.get("/api/v1/builds", &admin).await);
        assert_eq!(rows["total"], 1);
        assert_eq!(rows["items"][0]["id"], build["id"]);
    }

    let edited = ok(fleet
        .send(
            "PATCH",
            &path,
            &[
                ("origin", &fleet.origin()),
                ("cookie", &admin),
                ("content-type", "application/json"),
            ],
            json!({"status_label":"In Progress"}).to_string(),
        )
        .await);
    assert_eq!(edited["status_label"], "In Progress");
    fleet.restart().await;
    assert_eq!(
        ok(fleet.get(&path, &admin).await)["status_label"],
        "In Progress"
    );
    assert_eq!(
        fleet
            .get(&format!("{path}/file"), &admin)
            .await
            .body
            .as_ref(),
        original
    );
    fleet.stop().await;
}

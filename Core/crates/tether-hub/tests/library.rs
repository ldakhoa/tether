mod support;

#[path = "library/archives.rs"]
mod archives;
#[path = "library/builders.rs"]
mod builders;
#[path = "library/devices.rs"]
mod devices;
#[path = "library/lease.rs"]
mod lease;
#[path = "library/operations.rs"]
mod operations;
#[path = "library/qa.rs"]
mod qa;
#[path = "library/videos.rs"]
mod videos;
#[path = "library/watch.rs"]
mod watch;

use std::io::Write;

use archives::{FORM, ios_archive, multipart, simulator_bundle};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use http::StatusCode;
use rawzip::{CompressionMethod, ZipArchiveWriter};
use serde_json::{Value, json};
use support::{Answer, Fleet};
use tether_hub_link::{HubAddress, dial::Dialer};
use tokio_tungstenite::tungstenite::Message;

fn png() -> Vec<u8> {
    STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap()
}

fn apk() -> Vec<u8> {
    apk_with(&[])
}

/// An app with a native library for each of `abis`.
fn apk_with(abis: &[&str]) -> Vec<u8> {
    let mut archive = ZipArchiveWriter::new(Vec::new());
    for abi in abis {
        let (mut entry, config) = archive
            .new_file(format!("lib/{abi}/libnotes.so"))
            .compression_method(CompressionMethod::STORE)
            .start()
            .unwrap();
        let mut writer = config.wrap(&mut entry);
        writer.write_all(b"\x7fELF").unwrap();
        let (_, description) = writer.finish().unwrap();
        entry.finish(description).unwrap();
    }
    let (mut entry, config) = archive
        .new_file("AndroidManifest.xml")
        .compression_method(CompressionMethod::STORE)
        .start()
        .unwrap();
    let mut writer = config.wrap(&mut entry);
    writer.write_all(br#"<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="com.example.notes" android:versionCode="9" android:versionName="1.2"><application android:label="Notes"/></manifest>"#).unwrap();
    let (_, description) = writer.finish().unwrap();
    entry.finish(description).unwrap();
    archive.finish().unwrap()
}

/// The same app built for real devices, as the `.ipa` an export makes. Its profile and its
/// signature are stand-ins: the hub reads neither.
fn device_ipa() -> Vec<u8> {
    ios_archive("Payload/", 2, true)
}

async fn send(fleet: &Fleet, cookie: &str, method: &str, path: &str, fields: Value) -> Answer {
    fleet
        .send(
            method,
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

async fn upload(fleet: &Fleet, cookie: &str, route: &str, data: Vec<u8>) -> Answer {
    fleet
        .send(
            "POST",
            route,
            &[
                ("origin", &fleet.origin()),
                ("cookie", cookie),
                ("content-type", FORM),
            ],
            data,
        )
        .await
}

fn session(answer: Answer) -> String {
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
    session(send(fleet,"","POST","/api/account",json!({"action":"setup","name":"Admin","email":"admin@example.com","password":"correct horse passing"})).await)
}

/// Invites a member with `role` and signs them in.
async fn colleague(fleet: &Fleet, admin: &str, role: &str) -> String {
    let invite = json!({"action":"invite","role":role,"email":format!("{role}@example.com")});
    let link = ok(send(fleet, admin, "POST", "/api/account", invite).await);
    let secret = link["link"].as_str().unwrap().split_once('#').unwrap().1;
    let accept =
        json!({"action":"accept","name":role,"secret":secret,"password":"correct horse passing"});
    session(send(fleet, "", "POST", "/api/account", accept).await)
}

fn ok(answer: Answer) -> Value {
    assert!(
        answer.status.is_success(),
        "{} {}",
        answer.status,
        answer.text()
    );
    answer.json()
}

async fn add(fleet: &Fleet, admin: &str) -> Value {
    ok(upload(
        fleet,
        admin,
        "/api/v1/builds",
        multipart(
            "sample.apk",
            &apk(),
            &[("label", "Review me"), ("comment", "From CI")],
        ),
    )
    .await)
}

fn count(fleet: &Fleet) -> usize {
    std::fs::read_dir(fleet.state_dir.join("library"))
        .unwrap()
        .count()
}

#[tokio::test]
async fn build_preview_bounds_recent_comments_without_mixing_builds() {
    let mut fleet = Fleet::start("build-preview").await;
    let admin = admin(&fleet).await;
    add(&fleet, &admin).await;
    add(&fleet, &admin).await;
    let path = "/api/v1/builds/1/preview";
    assert_eq!(fleet.get(path, "").await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        fleet.get("/api/v1/builds/3/preview", &admin).await.status,
        StatusCode::NOT_FOUND
    );
    for text in ["First".into(), "Second".into(), "🌱".repeat(281)] {
        ok(send(
            &fleet,
            &admin,
            "POST",
            "/api/v1/comments",
            json!({"build_id":1,"body":text}),
        )
        .await);
    }
    let preview = ok(fleet.get(path, &admin).await);
    assert_eq!(preview["build"]["id"], 1);
    assert_eq!(preview["build"]["abis"], json!([]));
    assert_eq!(preview["total"], 4);
    assert_eq!(preview["recordings"], 0);
    let comments = preview["comments"].as_array().unwrap();
    assert_eq!(comments.len(), 3);
    assert_eq!(comments[0]["body"], "🌱".repeat(280));
    assert_eq!(comments[0]["truncated"], true);
    assert_eq!(comments[1]["body"], "Second");
    assert_eq!(comments[2]["body"], "First");
    fleet.stop().await;
}

#[tokio::test]
async fn comments_carry_their_authors_picture_to_signed_in_members_and_never_to_a_token() {
    let mut fleet = Fleet::start("comment-pictures").await;
    let admin = admin(&fleet).await;
    let viewer = colleague(&fleet, &admin, "viewer").await;
    add(&fleet, &admin).await;
    let origin = fleet.origin();
    let headers = [
        ("origin", origin.as_str()),
        ("cookie", admin.as_str()),
        ("content-type", "image/png"),
    ];
    let set = fleet
        .send("PUT", "/api/v1/profile/picture", &headers, png())
        .await;
    let picture = ok(set)["picture"].clone();
    let comment = json!({"build_id":1,"body":"Looks right"});
    let theirs = ok(send(&fleet, &viewer, "POST", "/api/v1/comments", comment.clone()).await);
    assert!(theirs.get("authorPicture").is_none(), "{theirs}");
    let mine = ok(send(&fleet, &admin, "POST", "/api/v1/comments", comment).await);
    assert_eq!(mine["authorPicture"], picture);

    // The upload's comment, the viewer's and the administrator's, oldest first.
    let listed = ok(fleet.get("/api/v1/comments?build_id=1", &viewer).await);
    assert_eq!(listed[0]["authorPicture"], picture);
    assert!(listed[1].get("authorPicture").is_none(), "{listed}");
    assert_eq!(listed[2]["authorPicture"], picture);
    let preview = ok(fleet.get("/api/v1/builds/1/preview", &viewer).await);
    assert_eq!(preview["comments"][0]["authorPicture"], picture);

    let read = json!({"action":"token","name":"Reports","host":false,"write":false});
    let token = ok(send(&fleet, &admin, "POST", "/api/account", read).await);
    let header = format!("Bearer {}", token["token"].as_str().unwrap());
    for path in ["/api/v1/comments?build_id=1", "/api/v1/builds/1/preview"] {
        let answer = fleet
            .send("GET", path, &[("authorization", &header)], "")
            .await;
        assert!(!ok(answer).to_string().contains("authorPicture"), "{path}");
    }
    fleet.stop().await;
}

#[tokio::test]
async fn builds_for_real_devices_are_their_own_kind_in_the_library() {
    let mut fleet = Fleet::start("device-builds").await;
    let admin = admin(&fleet).await;
    add(&fleet, &admin).await;
    let send = async |name: &str, bytes: &[u8]| {
        upload(
            &fleet,
            &admin,
            "/api/v1/builds",
            multipart(name, bytes, &[]),
        )
        .await
    };
    let simulator = ok(send("Notes.app.zip", &simulator_bundle()).await);
    let device = ok(send("Notes.ipa", &device_ipa()).await);
    assert_eq!(simulator["target"], "simulator");
    assert_eq!(device["target"], "device");
    assert_eq!(device["minimum_os"], "18.0");
    assert_eq!(device["bundle_id"], simulator["bundle_id"]);
    assert_eq!(device["app_id"], simulator["app_id"]);
    let ids = async |query: &str| -> Vec<i64> {
        let page = ok(fleet
            .get(&format!("/api/v1/builds?dir=asc&{query}"), &admin)
            .await);
        let items = page["items"].as_array().unwrap();
        assert_eq!(page["total"], items.len(), "{query}");
        items
            .iter()
            .map(|row| row["id"].as_i64().unwrap())
            .collect()
    };
    // Build 1 is an APK, which serves emulators and phones.
    assert_eq!(ids("target=simulator").await, [1, 2]);
    assert_eq!(ids("target=device").await, [1, 3]);
    assert_eq!(ids("target=device&platform=ios").await, [3]);
    assert_eq!(ids("platform=ios").await, [2, 3]);
    let wrong = fleet.get("/api/v1/builds?target=phone", &admin).await;
    assert_eq!(wrong.status, StatusCode::BAD_REQUEST);

    // The same app without a profile runs on no phone, and nothing of it stays.
    let stored = count(&fleet);
    let unsigned = send("Notes.ipa", &ios_archive("Payload/", 2, false)).await;
    assert_eq!(unsigned.status, StatusCode::BAD_REQUEST);
    assert!(unsigned.text().contains("no provisioning profile"));
    assert_eq!(count(&fleet), stored);
    fleet.stop().await;
}

#[tokio::test]
async fn session_builds_require_a_matching_download_member_platform_and_digest() {
    use support::{PageServer, StandIn, eventually};
    use tether_hub_link::{MemberRef, SessionSummary};
    let fleet = Fleet::start("session-builds").await;
    let admin = admin(&fleet).await;
    let owner = fleet.get("/api/fleet", &admin).await.json()["member_id"]
        .as_str()
        .unwrap()
        .to_owned();
    add(&fleet, &admin).await;
    let digest = ring::digest::digest(&ring::digest::SHA256, &apk());
    let hash = digest
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let receipt = format!("1:{hash}");
    let page = PageServer::start("studio").await;
    let token = fleet.add_mac("Studio Mac");
    let mut mac = StandIn::new("Phone");
    let devices = &mut std::sync::Arc::get_mut(&mut mac).unwrap().devices;
    let template = devices.pop().unwrap();
    for (index, installation) in [
        receipt.clone(),
        format!("1:{}", "0".repeat(64)),
        format!("2:{hash}"),
        "malformed".to_owned(),
        receipt.clone(),
        receipt.clone(),
        receipt.clone(),
        receipt.clone(),
    ]
    .into_iter()
    .enumerate()
    {
        let mut device = template.clone();
        device.id = format!("device-{index}");
        device.platform = if index == 4 { "iOS" } else { "Android" }.into();
        device.session = Some(SessionSummary {
            installation: Some(installation),
            installation_event: None,
            id: (index != 5).then(|| format!("hold-{index}")),
            state: "waiting".into(),
            holder: if index == 6 { "local" } else { "member" }.into(),
            since: 1,
            until: Some(4_000_000_000),
            member: Some(MemberRef {
                id: if index == 7 {
                    "removed".into()
                } else {
                    owner.clone()
                },
                name: "Member".into(),
            }),
        });
        devices.push(device);
    }
    let _connector = fleet.connect_actions(&token, &page, mac, true).await;
    let listing =
        async || fleet.get("/api/fleet", &admin).await.json()["hosts"][0]["devices"].clone();
    eventually("Mac reports the sessions", async || {
        listing().await[0]["session"]["id"] == "hold-0"
    })
    .await;
    assert!(listing().await[0]["session"]["build"].is_null());
    assert_eq!(
        fleet
            .get("/api/v1/builds/1/file", &admin)
            .await
            .body
            .as_ref(),
        apk()
    );
    let rows = listing().await;
    assert!(!rows.to_string().contains(&hash));
    assert!(!rows.to_string().contains("installation"));
    assert_eq!(
        rows[0]["session"]["build"],
        json!({"id":1,"name":"Notes","version_name":"1.2","build_number":"9","version_label":"Review me","bundle_id":"com.example.notes"})
    );
    for row in &rows.as_array().unwrap()[1..] {
        assert!(row["session"].get("build").is_none(), "{row}");
    }
    ok(send(
        &fleet,
        &admin,
        "PATCH",
        "/api/v1/builds/1",
        json!({"version_name":"2.3"}),
    )
    .await);
    assert_eq!(
        listing().await[0]["session"]["build"]["version_name"],
        "2.3"
    );
    // A recording names the session it was made in only if its uploader holds it, or did lately.
    let record = async |build: i64, session: &str| {
        upload(
            &fleet,
            &admin,
            &format!("/api/v1/recordings/upload?buildId={build}&sessionId={session}"),
            multipart("a.webm", b"\x1a\x45\xdf\xa3recording", &[]),
        )
        .await
    };
    assert_eq!(record(1, "hold-0").await.status, StatusCode::CREATED);
    // Another member's hold, one taken at the Mac itself and one nobody reported.
    for session in ["hold-7", "hold-6", "hold-99", ""] {
        assert_eq!(
            record(1, session).await.status,
            StatusCode::FORBIDDEN,
            "{session}"
        );
    }
    ok(send(&fleet, &admin, "DELETE", "/api/v1/apps/1", json!({})).await);
    assert!(listing().await[0]["session"].get("build").is_none());
    let build = add(&fleet, &admin).await["id"].as_i64().unwrap();
    _connector.stop().await;
    eventually("the Mac is gone", async || listing().await[0].is_null()).await;
    assert_eq!(record(build, "hold-1").await.status, StatusCode::CREATED);
    let listed = ok(fleet
        .get(&format!("/api/v1/recordings?buildId={build}"), &admin)
        .await);
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["sessionId"], "hold-1");
}

#[tokio::test]
async fn deletion_preview_needs_a_signed_in_writer_even_for_an_unused_build() {
    let mut fleet = Fleet::start("preview-unused").await;
    let admin = admin(&fleet).await;
    let viewer = colleague(&fleet, &admin, "viewer").await;
    let build = ok(upload(
        &fleet,
        &admin,
        "/api/v1/builds",
        multipart("sample.apk", &apk(), &[]),
    )
    .await);
    let path = "/api/v1/builds/1/deletion-preview";
    assert_eq!(fleet.get(path, "").await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(fleet.get(path, &viewer).await.status, StatusCode::FORBIDDEN);
    let write = json!({"action":"token","name":"CI","host":false,"write":true});
    let token = ok(send(&fleet, &admin, "POST", "/api/account", write).await);
    let header = format!("Bearer {}", token["token"].as_str().unwrap());
    assert_eq!(
        fleet
            .send("GET", path, &[("authorization", &header)], "")
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        ok(fleet.get(path, &admin).await),
        json!({"build":build,"siblings":0,"comments":0,"images":0,"recordings":0,
            "runs":0,"running":0,"screenshots":0,"videos":0,"deliveries":0,"liveUse":"unknown"})
    );
    assert_eq!(count(&fleet), 1);
    assert_eq!(ok(fleet.get("/api/v1/builds/1", &admin).await), build);
    fleet.stop().await;
}

#[tokio::test]
async fn deletion_preview_keeps_review_history_and_the_schedule_while_a_flow_finishes() {
    let mut fleet = Fleet::start("preview-review").await;
    let admin = admin(&fleet).await;
    let qa = colleague(&fleet, &admin, "qa").await;
    add(&fleet, &admin).await;
    let sibling = add(&fleet, &admin).await;
    let build = "/api/v1/builds/1";
    let preview = "/api/v1/builds/1/deletion-preview";
    let schedule = "/api/v1/builds/1/schedule-deletion";
    let status = json!({"status_label":"In Progress","build_number":"12"});
    let edited = ok(send(&fleet, &qa, "PATCH", build, status).await);
    ok(upload(
        &fleet,
        &qa,
        "/api/v1/comments",
        multipart("note.png", &png(), &[("build_id", "1")]),
    )
    .await);
    ok(upload(
        &fleet,
        &qa,
        "/api/v1/recordings/upload?buildId=1",
        multipart("review.webm", b"\x1a\x45\xdf\xa3recording", &[]),
    )
    .await);
    let run = ok(send(
        &fleet,
        &qa,
        "POST",
        "/api/v1/runs",
        json!({"client":"test","buildId":1,"flows":[{"name":"Review"}]}),
    )
    .await);
    let path = format!("/api/v1/runs/{}", run["id"].as_str().unwrap());
    let flow = format!("{path}/flows/0");
    let passed = json!({"status":"passed","steps":[],"durationMs":2});
    ok(send(&fleet, &qa, "POST", &flow, passed).await);
    let image = format!("{flow}/screenshot");
    ok(upload(&fleet, &qa, &image, png()).await);
    let scheduled = ok(send(&fleet, &qa, "POST", schedule, json!({})).await);
    let mut selected = edited.clone();
    selected["delete_after"] = scheduled["delete_after"].clone();
    let database = rusqlite::Connection::open_with_flags(
        fleet.state_dir.join(tether_hub::history::DATABASE_FILE),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let audit = || -> (i64, i64, i64) {
        database
            .query_row(
                "SELECT COUNT(*),COALESCE(SUM(repeated),0),
                        (SELECT COUNT(*) FROM discarded_files) FROM ops_events",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap()
    };
    let before = audit();
    let mut expected = json!({"build":selected,"siblings":1,"comments":2,"images":1,"recordings":1,
        "runs":1,"running":1,"screenshots":1,"videos":0,"deliveries":0,"liveUse":"unknown"});
    for actor in [&qa, &admin] {
        assert_eq!(ok(fleet.get(preview, actor).await), expected);
    }
    assert_eq!(audit(), before);
    assert_eq!(count(&fleet), 5);
    assert_eq!(ok(fleet.get(build, &qa).await), selected);
    assert_eq!(ok(fleet.get("/api/v1/builds/2", &qa).await), sibling);
    assert_eq!(fleet.get(&image, &qa).await.body, png());

    let finish = json!({"status":"passed","exitCode":0});
    ok(send(&fleet, &qa, "POST", &format!("{path}/finish"), finish).await);
    expected["running"] = json!(0);
    assert_eq!(ok(fleet.get(preview, &qa).await), expected);
    ok(send(&fleet, &qa, "DELETE", schedule, json!({})).await);
    expected["build"] = edited;
    assert_eq!(ok(fleet.get(preview, &qa).await), expected);
    assert_eq!(count(&fleet), 5);
    fleet.stop().await;
}

#[tokio::test]
async fn immediate_deletion_preserves_the_app_and_sibling_build_and_blocks_running_flows() {
    let mut fleet = Fleet::start("delete-build").await;
    let admin = admin(&fleet).await;
    add(&fleet, &admin).await;
    add(&fleet, &admin).await;
    let build = "/api/v1/builds/1";
    let sibling = ok(fleet.get("/api/v1/builds/2", &admin).await);
    let movie = ok(upload(
        &fleet,
        &admin,
        "/api/v1/recordings/upload?buildId=1",
        multipart("review.webm", b"\x1a\x45\xdf\xa3recording", &[]),
    )
    .await);
    ok(upload(
        &fleet,
        &admin,
        "/api/v1/comments",
        multipart(
            "note.png",
            &png(),
            &[("build_id", "1"), ("body", "First only")],
        ),
    )
    .await);
    let run = ok(send(
        &fleet,
        &admin,
        "POST",
        "/api/v1/runs",
        json!({"client":"test","buildId":1,"flows":[{"name":"Review"}]}),
    )
    .await);
    let path = format!("/api/v1/runs/{}", run["id"].as_str().unwrap());
    assert_eq!(
        send(&fleet, &admin, "DELETE", build, json!({}))
            .await
            .status,
        StatusCode::CONFLICT
    );
    assert_eq!(count(&fleet), 4);
    ok(send(
        &fleet,
        &admin,
        "POST",
        &format!("{path}/finish"),
        json!({"status":"failed","exitCode":1}),
    )
    .await);
    ok(send(
        &fleet,
        &admin,
        "POST",
        &format!("{build}/schedule-deletion"),
        json!({}),
    )
    .await);
    assert_eq!(
        ok(send(&fleet, &admin, "DELETE", build, json!({})).await),
        json!({"ok":true})
    );
    assert_eq!(count(&fleet), 1);
    assert_eq!(
        send(&fleet, &admin, "DELETE", build, json!({}))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    fleet.restart().await;
    for route in [
        build,
        "/api/v1/builds/1/file",
        &path,
        movie["url"].as_str().unwrap(),
    ] {
        assert_eq!(
            fleet.get(route, &admin).await.status,
            StatusCode::NOT_FOUND,
            "{route}"
        );
    }
    assert_eq!(ok(fleet.get("/api/v1/builds/2", &admin).await), sibling);
    assert_eq!(
        ok(fleet.get("/api/v1/comments?build_id=2", &admin).await)
            .as_array()
            .unwrap()
            .len(),
        1
    );
    ok(send(&fleet, &admin, "DELETE", "/api/v1/builds/2", json!({})).await);
    assert_eq!(ok(fleet.get("/api/v1/apps", &admin).await)[0]["id"], 1);
    assert_eq!(count(&fleet), 0);
}

#[tokio::test]
async fn reviews_overrides_filtering_and_retention_survive_a_restart() {
    let mut fleet = Fleet::start("library-reviews").await;
    let admin = admin(&fleet).await;
    let first = add(&fleet, &admin).await;
    assert_eq!(first["version_name"], "1.2");
    assert_eq!(first["build_number"], "9");
    assert_eq!(first["name"], "Notes");
    assert_eq!(first["process_name"], "com.example.notes");
    assert_eq!(first["app_id"], add(&fleet, &admin).await["app_id"]);
    assert_eq!(
        fleet
            .get("/api/v1/builds/1/file", &admin)
            .await
            .body
            .as_ref(),
        apk()
    );
    let edited = ok(send(
        &fleet,
        &admin,
        "PATCH",
        "/api/v1/builds/1",
        json!({"status_label":"Done","version_name":"2.3","build_number":"17"}),
    )
    .await);
    assert!(edited["completed_at"].is_number());
    assert_eq!(edited["binary"]["build_number"], "9");
    assert_eq!(
        fleet.get("/api/v1/builds/1/file", &admin).await.status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        ok(fleet
            .get("/api/v1/builds?q=review+ME&status=Done&app_id=1", &admin)
            .await)["total"],
        1
    );
    assert_eq!(
        ok(fleet.get("/api/v1/builds?q=17", &admin).await)["total"],
        0
    );
    assert_eq!(
        ok(fleet.get("/api/v1/builds?limit=1&page=1", &admin).await)["items"][0],
        edited
    );
    let restored = ok(send(
        &fleet,
        &admin,
        "PATCH",
        "/api/v1/builds/1",
        json!({"version_name":null,"status_label":"In Progress"}),
    )
    .await);
    assert_eq!(restored["version_name"], "1.2");
    assert_eq!(restored["build_number"], "17");
    assert!(restored["completed_at"].is_null());
    for build in [1, 2] {
        ok(send(
            &fleet,
            &admin,
            "POST",
            &format!("/api/v1/builds/{build}/schedule-deletion"),
            json!({}),
        )
        .await);
    }
    ok(send(
        &fleet,
        &admin,
        "DELETE",
        "/api/v1/builds/2/schedule-deletion",
        json!({}),
    )
    .await);
    fleet.restart().await;
    assert_eq!(
        ok(fleet.get("/api/v1/comments?build_id=1", &admin).await)[0]["body"],
        "From CI"
    );
    assert_eq!(count(&fleet), 2);
    fleet.stop().await;
    let deadline = chrono::Utc::now().timestamp() + 8 * 86400;
    drop(tether_hub::history::History::open(&fleet.state_dir, deadline).unwrap());
    assert_eq!(count(&fleet), 1);
    fleet.restart().await;
    assert_eq!(
        fleet.get("/api/v1/builds/1", &admin).await.status,
        StatusCode::NOT_FOUND
    );
    assert!(ok(fleet.get("/api/v1/builds/2", &admin).await)["delete_after"].is_null());
    fleet.stop().await;
}

#[tokio::test]
async fn apps_move_whole_reviews_and_remove_all_files() {
    let mut fleet = Fleet::start("library-apps").await;
    let admin = admin(&fleet).await;
    add(&fleet, &admin).await;
    let image = b"\x89PNG\r\n\x1a\nimage";
    ok(upload(
        &fleet,
        &admin,
        "/api/v1/comments",
        multipart("a.png", image, &[("build_id", "1"), ("body", "Details")]),
    )
    .await);
    let video = b"\x1a\x45\xdf\xa3recording";
    let movie = ok(upload(
        &fleet,
        &admin,
        "/api/v1/recordings/upload?buildId=1",
        multipart("a.webm", video, &[]),
    )
    .await);
    assert_eq!(count(&fleet), 3);
    let app = json!({"name":"App","platform":"ios","bundle_id_key":"com.example.ios"});
    ok(send(&fleet, &admin, "POST", "/api/v1/apps", app.clone()).await);
    assert_eq!(
        send(&fleet, &admin, "POST", "/api/v1/apps", app)
            .await
            .status,
        StatusCode::CONFLICT
    );
    ok(send(
        &fleet,
        &admin,
        "POST",
        "/api/v1/apps/2/merge",
        json!({"platform":"android","fromAppId":1}),
    )
    .await);
    let apps = ok(fleet.get("/api/v1/apps", &admin).await);
    assert_eq!(apps.as_array().unwrap().len(), 1);
    assert_eq!(apps[0]["bundle_ids"]["android"], "com.example.notes");
    let split = ok(send(
        &fleet,
        &admin,
        "POST",
        "/api/v1/apps/2/split",
        json!({"name":"Android Notes","platform":"android"}),
    )
    .await);
    assert_eq!(
        ok(fleet.get("/api/v1/builds/1", &admin).await)["app_id"],
        split["appId"]
    );
    let comments = ok(fleet.get("/api/v1/comments?build_id=1", &admin).await);
    let photo = fleet
        .get(
            comments[1]["attachments"][0]["file_path"].as_str().unwrap(),
            &admin,
        )
        .await;
    assert_eq!(photo.header("content-type").as_deref(), Some("image/png"));
    assert_eq!(photo.body.as_ref(), image);
    let recordings = ok(fleet.get("/api/v1/recordings?buildId=1", &admin).await);
    assert_eq!(
        recordings[0]["expiresAt"].as_i64().unwrap() - recordings[0]["createdAt"].as_i64().unwrap(),
        72 * 3600
    );
    let url = movie["url"].as_str().unwrap();
    assert_eq!(fleet.get(url, &admin).await.body.as_ref(), video);
    ok(send(&fleet, &admin, "DELETE", "/api/v1/apps/3", json!({})).await);
    assert_eq!(count(&fleet), 0);
    assert_eq!(fleet.get(url, &admin).await.status, StatusCode::NOT_FOUND);
    fleet.stop().await;
}

#[tokio::test]
async fn replay_watch_is_not_a_run_and_stops_on_sign_out_or_token_revocation() {
    let fleet = Fleet::start("watch-replay").await;
    let admin = admin(&fleet).await;
    let link = ok(send(
        &fleet,
        &admin,
        "POST",
        "/api/account",
        json!({"action":"invite","role":"viewer","email":"viewer@example.com"}),
    )
    .await);
    let secret = link["link"].as_str().unwrap().split_once('#').unwrap().1;
    let viewer = session(send(&fleet,"","POST","/api/account",json!({"action":"accept","name":"Viewer","secret":secret,"password":"correct horse passing"})).await);
    let token = ok(send(
        &fleet,
        &admin,
        "POST",
        "/api/account",
        json!({"action":"token","name":"Replay","write":true,"host":false}),
    )
    .await);
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let mut publisher = dial
        .open("/api/v1/watch", token["token"].as_str().unwrap())
        .await
        .unwrap();
    let ready: Value =
        serde_json::from_str(publisher.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(ready["maxLongEdge"], 1280);
    let path = format!("/api/watch/{}", ready["id"].as_str().unwrap());
    let mut first = fleet.socket(&path, Some(&viewer), None).await.unwrap();
    let mut second = fleet.socket(&path, Some(&admin), None).await.unwrap();
    publisher.send(Message::Binary(png().into())).await.unwrap();
    for socket in [&mut first, &mut second] {
        assert_eq!(
            watch_message(socket).await,
            Message::text(r#"{"state":"live"}"#)
        );
        assert_eq!(watch_message(socket).await, Message::Binary(png().into()));
    }
    assert!(
        send(&fleet, &viewer, "POST", "/api/leave", json!({}))
            .await
            .status
            .is_success()
    );
    assert_eq!(
        watch_message(&mut first).await,
        Message::text(r#"{"state":"ended"}"#)
    );
    assert!(fleet.socket(&path, Some(&viewer), None).await.is_err());
    let account = ok(fleet.get("/api/account", &admin).await);
    ok(send(
        &fleet,
        &admin,
        "POST",
        "/api/account",
        json!({"action":"revoke","id":account["tokens"][0]["id"]}),
    )
    .await);
    assert_eq!(
        watch_message(&mut second).await,
        Message::text(r#"{"state":"ended"}"#)
    );
    let mut late = fleet.socket(&path, Some(&admin), None).await.unwrap();
    assert_eq!(
        watch_message(&mut late).await,
        Message::text(r#"{"state":"ended"}"#)
    );
    assert_eq!(
        ok(fleet.get("/api/v1/runs", &admin).await)["items"],
        json!([])
    );
}

#[tokio::test]
async fn live_run_views_are_bounded_ephemeral_and_never_forward_input() {
    let fleet = Fleet::start("run-watch").await;
    let cookie = admin(&fleet).await;
    let issue = async |write| {
        ok(send(
            &fleet,
            &cookie,
            "POST",
            "/api/account",
            json!({
                "action":"token", "name":"Runner", "host":false, "write":write
            }),
        )
        .await)["token"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let token = issue(true).await;
    let bearer = format!("Bearer {token}");
    let post = async |path: &str, fields: Value| {
        ok(fleet
            .send(
                "POST",
                path,
                &[
                    ("authorization", &bearer),
                    ("content-type", "application/json"),
                ],
                fields.to_string(),
            )
            .await)
    };
    let run = post(
        "/api/v1/runs",
        json!({"client":"runner", "flows":[{"name":"One"},{"name":"Two"}]}),
    )
    .await;
    let path = format!("/api/v1/runs/{}", run["id"].as_str().unwrap());
    let publish = format!("{path}/watch/0");
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    assert!(dial.open(&publish, &issue(false).await).await.is_err());
    assert!(dial.open(&publish, &issue(true).await).await.is_err());
    assert!(fleet.socket(&publish, Some(&cookie), None).await.is_err());
    assert!(dial.open(&format!("{path}/watch/6"), &token).await.is_err());
    let mut runner = dial.open(&publish, &token).await.unwrap();
    assert!(dial.open(&publish, &token).await.is_err());
    let ready: Value =
        serde_json::from_str(runner.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(ready["maxLongEdge"], 1280);
    let id = ready["id"].as_str().unwrap();
    assert_ne!(ready["id"], run["id"]);
    let view = format!("/api/watch/{id}");
    assert!(fleet.socket(&view, None, None).await.is_err());
    assert!(
        fleet
            .socket(&view, Some(&cookie), Some("https://example.com"))
            .await
            .is_err()
    );
    let mut second = dial.open(&format!("{path}/watch/1"), &token).await.unwrap();
    let details = ok(fleet.get(&path, &cookie).await);
    assert_eq!(details["watchSessionId"], id);
    assert_eq!(details["watchSessionIds"].as_array().unwrap().len(), 2);
    assert_eq!(details["watchDevices"][1]["slot"], 1);
    assert!(!fleet.get("/api/v1/runs", &cookie).await.text().contains(id));
    let live = Message::text(json!({"state":"live", "runId":run["id"]}).to_string());
    // A live view has four places, at most two for one person.
    let qa = colleague(&fleet, &cookie, "qa").await;
    let developer = colleague(&fleet, &cookie, "developer").await;
    let mut viewers = Vec::new();
    for person in [&cookie, &cookie, &qa, &developer] {
        let mut socket = fleet.socket(&view, Some(person), None).await.unwrap();
        assert_eq!(watch_message(&mut socket).await, live);
        viewers.push(socket);
    }
    let mut extra = fleet.socket(&view, Some(&qa), None).await.unwrap();
    assert_eq!(
        watch_message(&mut extra).await,
        Message::text(r#"{"state":"full"}"#)
    );
    let frame = Message::Binary(png().into());
    runner.send(frame.clone()).await.unwrap();
    let activity = json!({"flow":1,"step":1,"action":"type","status":"passed","characters":6});
    runner
        .send(Message::text(activity.to_string()))
        .await
        .unwrap();
    for viewer in &mut viewers {
        let received = [watch_message(viewer).await, watch_message(viewer).await];
        assert!(received.contains(&frame));
        assert!(received.contains(&Message::text(activity.to_string())));
    }
    let mut invalid = viewers.pop().unwrap();
    invalid.send(Message::text("tap")).await.unwrap();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), invalid.next())
        .await
        .unwrap();
    let mut again = fleet.socket(&view, Some(&developer), None).await.unwrap();
    assert_eq!(watch_message(&mut again).await, live);
    assert_eq!(watch_message(&mut again).await, frame);
    let mut unsafe_action = activity;
    unsafe_action["text"] = json!("never forward this");
    runner
        .send(Message::text(unsafe_action.to_string()))
        .await
        .unwrap();
    assert_eq!(
        watch_message(&mut again).await,
        Message::text(r#"{"state":"ended"}"#)
    );
    let remaining = ok(fleet.get(&path, &cookie).await);
    assert!(!remaining.to_string().contains(id));
    assert!(!remaining.to_string().contains("characters"));
    let second_id = remaining["watchSessionId"].as_str().unwrap();
    let mut other = fleet
        .socket(&format!("/api/watch/{second_id}"), Some(&cookie), None)
        .await
        .unwrap();
    assert_eq!(watch_message(&mut other).await, live);
    post(
        &format!("{path}/finish"),
        json!({"status":"aborted","exitCode":2}),
    )
    .await;
    assert_eq!(
        watch_message(&mut other).await,
        Message::text(r#"{"state":"ended"}"#)
    );
    assert!(dial.open(&publish, &token).await.is_err());
    assert!(!fleet.get(&path, &cookie).await.text().contains(second_id));
    second.close(None).await.unwrap();
}

async fn watch_message(
    socket: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
) -> Message {
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let message = socket.next().await.unwrap().unwrap();
            if !matches!(message, Message::Ping(_)) {
                return message;
            }
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn run_accepts_ten_thousand_touch_receipts_but_never_truncates_one_more() {
    let fleet = Fleet::start("library-long-run").await;
    let admin = admin(&fleet).await;
    let token = ok(send(
        &fleet,
        &admin,
        "POST",
        "/api/account",
        json!({"action":"token","name":"Runner","host":false,"write":true}),
    )
    .await);
    let bearer = format!("Bearer {}", token["token"].as_str().unwrap());
    let post = async |route: &str, input: Value| {
        fleet
            .send(
                "POST",
                route,
                &[
                    ("authorization", &bearer),
                    ("content-type", "application/json"),
                ],
                input.to_string(),
            )
            .await
    };
    let run = ok(post(
        "/api/v1/runs",
        json!({"client":"test runner","flows":[{"name":"Long"}]}),
    )
    .await);
    let path = format!("/api/v1/runs/{}", run["id"].as_str().unwrap());
    let route = format!("{path}/flows/0");
    let step = json!({"name":"tap","status":"passed","reach":"unchecked","reachNote":"The device did not verify which element received the touch.","durationMs":30});
    assert_eq!(
        post(
            &route,
            json!({"status":"passed","durationMs":300030,"steps":vec![step.clone();10_001]})
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    ok(post(
        &route,
        json!({"status":"passed","durationMs":300000,"steps":vec![step;10_000]}),
    )
    .await);
    let detail = ok(fleet.get(&path, &admin).await);
    assert_eq!(
        detail["flows"][0]["steps"].as_array().unwrap().len(),
        10_000
    );
}

#[tokio::test]
async fn run_timeline_tracks_steps_separates_failures_and_cascades_with_builds() {
    let fleet = Fleet::start("library-runs").await;
    let admin = admin(&fleet).await;
    add(&fleet, &admin).await;
    let token = ok(send(
        &fleet,
        &admin,
        "POST",
        "/api/account",
        json!({"action":"token","name":"Builds","host":false,"write":true}),
    )
    .await);
    let bearer = format!("Bearer {}", token["token"].as_str().unwrap());
    let create = json!({"client":"test runner","buildId":1,"ci":{"provider":"CI","branch":"release/QA_2","commit":"abcdef987654","jobUrl":"https://example.com/job/2"},"flows":[{"name":"Welcome"},{"name":"Payment"}]});
    let post = async |route: &str, input: Value| {
        fleet
            .send(
                "POST",
                route,
                &[
                    ("authorization", &bearer),
                    ("content-type", "application/json"),
                ],
                input.to_string(),
            )
            .await
    };
    let run = ok(post("/api/v1/runs", create).await);
    let path = format!("/api/v1/runs/{}", run["id"].as_str().unwrap());
    let finish = format!("{path}/finish");
    let image = format!("{path}/flows/0/screenshot");
    let screenshot = async |bytes: Vec<u8>| {
        fleet
            .send("POST", &image, &[("authorization", &bearer)], bytes)
            .await
    };
    assert_eq!(screenshot(png()).await.status, StatusCode::CONFLICT);
    let device = json!({"sessionId":"session","deviceName":"Test Phone","runReset":{"done":["prepare"],"failed":[]}});
    ok(post(&format!("{path}/device"), device.clone()).await);
    ok(post(&format!("{path}/flows/0/start"), device).await);
    let running = ok(fleet.get(&path, &admin).await);
    assert_eq!(running["flows"][0]["status"], "running");
    assert_eq!(running["flows"][1]["status"], "pending");
    assert_eq!(
        running["deviceReset"]["devices"][0]["runReset"]["done"][0],
        "prepare"
    );
    assert_eq!(
        post(&finish, json!({"status":"passed","exitCode":0}))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    let body = json!({"status":"failed","durationMs":20,"failureKind":"product","failureMessage":"Not visible","steps":[{"name":"tap","durationMs":20,"status":"failed","index":1,"typedText":"not retained","suggestions":[{"yaml":"tap: Next"}]}]});
    let mut body = body;
    let failed = json!({"outcome":"product","durationMs":10,"steps":1});
    let passed = json!({"outcome":"passed","durationMs":10,"steps":2,"private":"not retained"});
    for invalid in [
        json!([]),
        json!([failed]),
        json!([passed, failed]),
        json!([failed, failed, passed]),
        json!([failed,{"outcome":"passed","durationMs":i64::MAX,"steps":1}]),
        json!([failed, failed, failed, failed, passed]),
    ] {
        body["attempts"] = invalid;
        assert_eq!(
            post(&format!("{path}/flows/0"), body.clone()).await.status,
            StatusCode::BAD_REQUEST
        );
    }
    body["attempts"] = json!([failed, passed]);
    body["flaky"] = json!(false);
    body["screenshotMissed"] = json!("connection-lost");
    ok(post(&format!("{path}/flows/0"), body).await);
    assert_eq!(
        ok(fleet.get(&path, &admin).await)["flows"][0]["screenshotNote"],
        "connection-lost"
    );
    assert_eq!(
        upload(&fleet, &admin, &image, png()).await.status,
        StatusCode::FORBIDDEN
    );
    for write in [false, true] {
        let alternative = ok(send(
            &fleet,
            &admin,
            "POST",
            "/api/account",
            json!({"action":"token","name":"Second","host":false,"write":write}),
        )
        .await);
        let key = format!("Bearer {}", alternative["token"].as_str().unwrap());
        let headers = [("authorization", key.as_str())];
        assert_eq!(
            fleet.send("POST", &image, &headers, png()).await.status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            fleet
                .send(
                    "POST",
                    &finish,
                    &headers,
                    r#"{"status":"failed","exitCode":1}"#
                )
                .await
                .status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            fleet.send("GET", &path, &headers, "").await.status,
            StatusCode::OK
        );
    }
    assert_eq!(
        screenshot(b"<svg/>".to_vec()).await.status,
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    assert_eq!(
        ok(fleet.get(&path, &admin).await)["flows"][0]["screenshotNote"],
        "not-image"
    );
    assert_eq!(
        screenshot(vec![0; 5 * 1024 * 1024 + 1]).await.status,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        ok(fleet.get(&path, &admin).await)["flows"][0]["screenshotNote"],
        "too-large"
    );
    ok(screenshot(png()).await);
    ok(screenshot(png()).await);
    assert_eq!(
        screenshot(Vec::new()).await.status,
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    assert_eq!(
        post(
            &format!("{path}/flows/0"),
            json!({"status":"skipped","steps":[],"durationMs":0})
        )
        .await
        .status,
        StatusCode::CONFLICT
    );
    let count = || fleet.state_dir.join("library").read_dir().unwrap().count();
    assert_eq!(count(), 2);
    let fail = json!({"status":"failed","exitCode":1});
    ok(post(&finish, fail.clone()).await);
    assert_eq!(post(&finish, fail).await.status, StatusCode::CONFLICT);
    assert_eq!(screenshot(png()).await.status, StatusCode::CONFLICT);
    assert_eq!(fleet.get(&image, "").await.status, StatusCode::UNAUTHORIZED);
    let shot = fleet.get(&image, &admin).await;
    assert_eq!(shot.header("content-type").as_deref(), Some("image/png"));
    assert_eq!(shot.header("cache-control").as_deref(), Some("no-store"));
    assert_eq!(shot.body, png());
    let report = ok(fleet.get(&path, &admin).await);
    assert_eq!(report["flows"][0]["hasScreenshot"], true);
    assert!(report["flows"][0]["screenshotNote"].is_null());
    assert_eq!(report["failureKind"], "product");
    assert_eq!(report["flakyCount"], 1);
    assert_eq!(report["flows"][0]["flaky"], true);
    assert_eq!(report["flows"][0]["attempts"][1]["outcome"], "passed");
    assert_eq!(report["build"]["appName"], "Notes");
    assert_eq!(report["flows"][0]["device"]["deviceName"], "Test Phone");
    assert_eq!(
        report["flows"][0]["steps"][0]["suggestions"][0]["yaml"],
        "tap: Next"
    );
    assert_eq!(report["flows"][1]["status"], "not-run");
    assert!(!report.to_string().contains("not retained"));
    let matching = ok(fleet
        .get(
            "/api/v1/runs?ci=1&status=failed&flow=WEL&build=1&failureKind=product&flaky=1",
            &admin,
        )
        .await);
    assert_eq!(matching["items"][0]["id"], run["id"]);
    for term in [
        "NOTes",
        "Release%2Fqa_2",
        "ABcdef98",
        run["id"].as_str().unwrap(),
    ] {
        let route = format!("/api/v1/runs?context={term}&flow=Wel&flaky=1&ci=1&build=1");
        assert_eq!(
            ok(fleet.get(&route, &admin).await)["items"][0]["id"],
            run["id"]
        );
    }
    for filter in [
        "flaky=0",
        "flaky=1&flow=Payment",
        "context=qa%252",
        "context=example.com",
        "context=Welcome",
        "context=notes&ci=0",
    ] {
        let page = ok(fleet.get(&format!("/api/v1/runs?{filter}"), &admin).await);
        assert_eq!(page["items"], json!([]));
    }
    for term in ["%00".to_owned(), "x".repeat(501)] {
        let route = format!("/api/v1/runs?context={term}");
        assert_eq!(
            fleet.get(&route, &admin).await.status,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        ok(fleet.get("/api/v1/runs?flaky=0&flow=Payment", &admin).await)["items"][0]["id"],
        run["id"]
    );
    assert_eq!(
        fleet.get("/api/v1/runs?flaky=yes", &admin).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        ok(fleet
            .get("/api/v1/runs?failureKind=environment", &admin)
            .await)["items"],
        json!([])
    );
    assert_eq!(
        fleet
            .get("/api/v1/runs?failureKind=invalid", &admin)
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    ok(send(&fleet, &admin, "DELETE", "/api/v1/apps/1", json!({})).await);
    assert_eq!(fleet.get(&path, &admin).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        fleet.get(&image, &admin).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(count(), 0);
}

#[tokio::test]
async fn failed_expectations_keep_only_bounded_positions_on_the_failed_product_touch() {
    let fleet = Fleet::start("library-expectations").await;
    let admin = admin(&fleet).await;
    let item = json!({"group":"gone","entry":2,"before":false,"numeric":true});
    let cases = [
        (
            "tap",
            "product",
            json!([{ "group":"gone","entry":2,"before":false,"numeric":true,"text":"hidden"}]),
        ),
        ("tap", "environment", json!([item])),
        ("visible", "product", json!([item])),
        ("tap", "product", json!([item, item])),
        (
            "tap",
            "product",
            json!([{"group":"gone","entry":65,"before":false,"numeric":true}]),
        ),
        (
            "tap",
            "product",
            json!([{"group":"$(bad)","entry":2,"before":false,"numeric":true}]),
        ),
    ];
    let body = json!({"client":"test","flows":vec![json!({"name":"review"}); cases.len()]});
    let created = ok(send(&fleet, &admin, "POST", "/api/v1/runs", body).await);
    let run = format!("/api/v1/runs/{}", created["id"].as_str().unwrap());
    for (index, (name, kind, checks)) in cases.iter().enumerate() {
        let body = json!({"status":"failed","durationMs":2,"failureKind":kind,"steps":[
            {"index":0,"name":"tap","status":"passed","durationMs":1,"expectations":[item]},
            {"index":1,"name":name,"status":"failed","durationMs":1,"effect":"failed","expectations":checks}
        ]});
        ok(send(
            &fleet,
            &admin,
            "POST",
            &format!("{run}/flows/{index}"),
            body,
        )
        .await);
    }
    let report = ok(fleet.get(&run, &admin).await);
    for index in 0..cases.len() {
        let steps = &report["flows"][index]["steps"];
        assert!(steps[0].get("expectations").is_none());
        if index == 0 {
            assert_eq!(steps[1]["expectations"], json!([item]));
        } else {
            assert!(steps[1].get("expectations").is_none());
        }
    }
}

#[tokio::test]
async fn selector_patches_are_scoped_to_the_failed_touch_and_built_from_safe_mappings() {
    let fleet = Fleet::start("library-patches").await;
    let admin = admin(&fleet).await;
    let cases = [
        ("tap", "/steps/1/tap", json!({"id":"save"}), true),
        (
            "pinch",
            "/steps/1/pinch/target",
            json!({"label":"Map","exact":true,"within":2}),
            true,
        ),
        ("pinch", "/steps/1/pinch", json!({"id":"map"}), false),
        ("tap", "/steps/0/tap", json!({"id":"save"}), false),
        ("visible", "/steps/1/visible", json!({"id":"save"}), false),
        ("tap", "/steps/1/tap", json!({"id":"${INPUT}"}), false),
        ("tap", "/steps/1/tap", json!({"label":"Save"}), false),
        (
            "tap",
            "/steps/1/tap",
            json!({"id":"save","target":"other"}),
            false,
        ),
        (
            "tap",
            "/steps/1/tap",
            json!({"id":"save","within":-1}),
            false,
        ),
        (
            "tap",
            "/steps/1/tap",
            json!({"id":"save","label":"Save","exact":true}),
            false,
        ),
    ];
    let flows: Vec<_> = (0..cases.len())
        .map(|n| json!({"name":format!("review {n}")}))
        .collect();
    let body = json!({"client":"test","flows":flows});
    let created = ok(send(&fleet, &admin, "POST", "/api/v1/runs", body).await);
    let run = format!("/api/v1/runs/{}", created["id"].as_str().unwrap());
    for (index, (name, path, value, _)) in cases.iter().enumerate() {
        let mut body = json!({"status":"failed","durationMs":2,"failureKind":"product","steps":[
            {"name":"tap","status":"passed","durationMs":1},
            {"name":name,"status":"failed","durationMs":1,"selectorPath":path,
             "suggestions":[{"yaml":value.to_string(),"patch":[{"op":"remove","path":"/steps"}]}]}
        ]});
        if index == 1 {
            body["durationMs"] = json!(4);
            body["attempts"] = json!([{"outcome":"product","durationMs":2,"steps":2},
                {"outcome":"passed","durationMs":2,"steps":2}]);
        }
        let route = format!("{run}/flows/{index}");
        ok(send(&fleet, &admin, "POST", &route, body).await);
    }
    for (query, found) in [
        ("hasSelectorPatch=1&status=running&limit=1", true),
        ("hasSelectorPatch=1&flow=REVIEW%201", true),
        ("hasSelectorPatch=0", false),
        ("hasSelectorPatch=1&flow=review%203", false),
        ("hasSelectorPatch=0&flow=review%203", true),
        ("hasSelectorPatch=1&flowFailureKind=environment", false),
        ("hasSelectorPatch=1&flowFailureKind=product&flaky=0", false),
        (
            "hasSelectorPatch=1&flowFailureKind=product&flaky=0&flow=review%200",
            true,
        ),
        ("hasSelectorPatch=1&flaky=1", true),
    ] {
        let list = ok(fleet.get(&format!("/api/v1/runs?{query}"), &admin).await);
        assert_eq!(
            list["items"].as_array().unwrap().len(),
            usize::from(found),
            "{query}"
        );
        assert!(!list.to_string().contains("save"));
        if found && query.starts_with("hasSelectorPatch=1") {
            let expected = usize::from(query.contains("REVIEW%201") || query.contains("flaky=1"));
            assert_eq!(
                list["items"][0]["selectorPatchTarget"],
                json!({"flow":expected,"step":1})
            );
        } else if found {
            assert!(list["items"][0].get("selectorPatchTarget").is_none());
        }
    }
    assert_eq!(
        fleet
            .get("/api/v1/runs?hasSelectorPatch=yes", &admin)
            .await
            .status,
        400
    );
    let report = ok(fleet.get(&run, &admin).await);
    for (index, (_, path, value, valid)) in cases.iter().enumerate() {
        let suggestion = &report["flows"][index]["steps"][1]["suggestions"][0];
        assert_eq!(suggestion["yaml"], value.to_string());
        if *valid {
            assert_eq!(
                suggestion["patch"],
                json!([{"op":"replace","path":path,"value":value}])
            );
        } else {
            assert!(suggestion.get("patch").is_none());
        }
    }
}

#[tokio::test]
async fn selector_patches_preserve_valid_revisions_and_never_downgrade_invalid_ones() {
    let fleet = Fleet::start("library-patch-revision").await;
    let admin = admin(&fleet).await;
    let valid = json!("ab".repeat(32));
    let cases = [
        (0, valid.clone()),
        (1, valid.clone()),
        (0, json!("AB".repeat(32))),
        (0, json!("g".repeat(64))),
        (0, json!("a".repeat(63))),
        (0, Value::Null),
    ];
    let flows: Vec<_> = (0..cases.len())
        .map(|i| json!({"name":format!("revision {i}")}))
        .collect();
    let created = ok(send(
        &fleet,
        &admin,
        "POST",
        "/api/v1/runs",
        json!({"client":"test","flows":flows}),
    )
    .await);
    let run = format!("/api/v1/runs/{}", created["id"].as_str().unwrap());
    for (index, (position, digest)) in cases.iter().enumerate() {
        let body = json!({"status":"failed","failureKind":"product","durationMs":1,"steps":[{
            "name":"tap","index":position,"status":"failed","durationMs":1,
            "selectorPath":"/steps/0/tap","sourceSha256":digest,
            "suggestions":[{"yaml":r#"{"id":"save"}"#,"patch":[{"op":"remove","path":"/steps"}]}]
        }]});
        let route = format!("{run}/flows/{index}");
        ok(send(&fleet, &admin, "POST", &route, body).await);
    }
    let report = ok(fleet.get(&run, &admin).await);
    for index in 0..cases.len() {
        let suggestion = &report["flows"][index]["steps"][0]["suggestions"][0];
        assert_eq!(suggestion["yaml"], r#"{"id":"save"}"#);
        if index == 0 {
            assert_eq!(
                suggestion["patch"],
                json!([{
                    "op":"replace","path":"/steps/0/tap","value":{"id":"save"},"sourceSha256":valid
                }])
            );
        } else {
            assert!(suggestion.get("patch").is_none(), "{suggestion}");
        }
    }
}

#[tokio::test]
async fn flow_causes_uncover_mixed_failures_without_changing_the_run_outcome() {
    let fleet = Fleet::start("mixed-causes").await;
    let admin = admin(&fleet).await;
    let request = json!({"client":"local","flows":[{"name":"Checkout"},{"name":"Login"},
        {"name":"Checkout retry"},{"name":"Search"},{"name":"Unknown"},{"name":"Passed"}]});
    let run = ok(send(&fleet, &admin, "POST", "/api/v1/runs", request).await);
    let path = format!("/api/v1/runs/{}", run["id"].as_str().unwrap());
    assert_eq!(
        ok(fleet.get(&path, &admin).await)["failureGroups"],
        json!({})
    );
    for (index, kind) in [
        "environment",
        "product",
        "product",
        "environment",
        "legacy",
        "environment",
    ]
    .iter()
    .enumerate()
    {
        let status = if index == 5 { "passed" } else { "failed" };
        let mut result = json!({"status":status,"failureKind":kind,"durationMs":2,
            "steps":[{"name":"tap","status":status,"durationMs":1}]});
        if index == 1 {
            result["steps"][0]["selectorPath"] = json!("/steps/0/tap");
            result["steps"][0]["suggestions"] =
                json!([{"yaml":"legacy"}, {"yaml":"{\"id\":\"login\"}"}]);
        }
        if index == 2 {
            result["attempts"] = json!([{"outcome":"product","durationMs":1,"steps":1},
                {"outcome":"passed","durationMs":1,"steps":1}]);
        }
        ok(send(
            &fleet,
            &admin,
            "POST",
            &format!("{path}/flows/{index}"),
            result,
        )
        .await);
    }
    let groups = json!({"product":{"count":1,"first":1},"environment":{"count":2,"first":0},
        "flaky":{"count":1,"first":2},"unknown":{"count":1,"first":4}});
    let live = ok(fleet
        .get(
            "/api/v1/runs?flowFailureKind=environment&status=running",
            &admin,
        )
        .await);
    assert_eq!(live["items"][0]["failureGroups"], groups);
    ok(send(
        &fleet,
        &admin,
        "POST",
        &format!("{path}/finish"),
        json!({"status":"failed","exitCode":1}),
    )
    .await);
    let report = ok(fleet.get(&path, &admin).await);
    assert_eq!(report["failureKind"], "product");
    assert_eq!(report["failureGroups"], groups);
    assert_eq!(report["flakyCount"], 1);
    for filter in [
        "hasSelectorPatch=1&flow=Login",
        "failureKind=product&flowFailureKind=environment&flow=CHECK",
        "flowFailureKind=environment&flow=Checkout&flaky=0",
        "flowFailureKind=product&flow=Checkout&flaky=1",
    ] {
        let page = ok(fleet.get(&format!("/api/v1/runs?{filter}"), &admin).await);
        assert_eq!(page["items"][0]["failureGroups"], groups, "{filter}");
    }
    for filter in [
        "failureKind=environment",
        "hasSelectorPatch=1&flaky=1",
        "hasSelectorPatch=1&flow=Checkout",
        "flowFailureKind=environment&flow=Login",
        "flowFailureKind=environment&flow=Passed",
        "flowFailureKind=environment&flaky=1",
        "flowFailureKind=product&flow=Checkout&flaky=0",
    ] {
        let page = ok(fleet.get(&format!("/api/v1/runs?{filter}"), &admin).await);
        assert_eq!(page["items"], json!([]), "{filter}");
    }
    assert_eq!(
        fleet
            .get("/api/v1/runs?flowFailureKind=bogus", &admin)
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn flaky_pages_skip_unrecovered_retries_in_both_directions() {
    let fleet = Fleet::start("library-flaky").await;
    let admin = admin(&fleet).await;
    let mut recovered = Vec::new();
    for outcome in ["passed", "environment", "passed", "product"] {
        let request = json!({"client":"local","flows":[{"name":"smoke"}]});
        let run = ok(send(&fleet, &admin, "POST", "/api/v1/runs", request).await);
        let path = format!("/api/v1/runs/{}/flows/0", run["id"].as_str().unwrap());
        let result = json!({"status":"failed","failureKind":"product","durationMs":2,"flaky":true,
            "steps":[{"name":"tap","status":"failed","durationMs":1}],
            "attempts":[{"outcome":"product","durationMs":1,"steps":1},
                        {"outcome":outcome,"durationMs":1,"steps":1}]});
        ok(send(&fleet, &admin, "POST", &path, result).await);
        if outcome == "passed" {
            recovered.push(run["id"].clone());
        }
    }
    let list = "/api/v1/runs?flaky=1&limit=1";
    let first = ok(fleet.get(list, &admin).await);
    assert_eq!(first["items"][0]["id"], recovered[1]);
    let before = format!("{list}&before={}", first["nextCursor"]);
    let older = ok(fleet.get(&before, &admin).await);
    assert_eq!(older["items"][0]["id"], recovered[0]);
    assert!(older["nextCursor"].is_null());
    let after = format!("{list}&after={}", older["prevCursor"]);
    assert_eq!(ok(fleet.get(&after, &admin).await), first);
}

#[tokio::test]
async fn service_tier_is_checked_and_recorded_without_extra_fields() {
    let fleet = Fleet::start("library-tiers").await;
    let admin = admin(&fleet).await;
    let create =
        |tier: Value| json!({"client":"local","flows":[{"name":"smoke"}],"serviceTier":tier});
    for tier in [
        json!("slim"),
        json!({"name":"slim","keep":["private-value"]}),
        json!({"name":"lean","keep":["siri","siri"]}),
        json!({"name":"slim","keep":[],"token":"private-value"}),
    ] {
        let response = send(&fleet, &admin, "POST", "/api/v1/runs", create(tier)).await;
        assert_eq!(response.status, StatusCode::BAD_REQUEST);
    }
    let created = ok(send(
        &fleet,
        &admin,
        "POST",
        "/api/v1/runs",
        create(json!({"name":"slim","keep":["siri","push"]})),
    )
    .await);
    let list = ok(fleet.get("/api/v1/runs", &admin).await);
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    let detail = ok(fleet
        .get(
            &format!("/api/v1/runs/{}", created["id"].as_str().unwrap()),
            &admin,
        )
        .await);
    assert_eq!(
        detail["serviceTier"],
        json!({"name":"slim","keep":["push","siri"]})
    );
    assert_eq!(list["items"][0]["serviceTier"], detail["serviceTier"]);
}

#[tokio::test]
async fn run_pages_use_stable_cursors_and_enforce_owner_and_viewer_roles() {
    let mut fleet = Fleet::start("library-pagination").await;
    let admin = admin(&fleet).await;
    let request = json!({"client":"local","flows":[{"name":"smoke"}]});
    let mut invalid = request.clone();
    invalid["ci"] = json!({"jobUrl":"javascript:alert()"});
    assert_eq!(
        send(&fleet, &admin, "POST", "/api/v1/runs", invalid)
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    for _ in 0..3 {
        ok(send(&fleet, &admin, "POST", "/api/v1/runs", request.clone()).await);
    }
    let first = ok(fleet
        .get("/api/v1/runs?context=dMiN&limit=2&ci=0", &admin)
        .await);
    let older = ok(fleet
        .get(
            &format!(
                "/api/v1/runs?context=Admin&limit=2&before={}",
                first["nextCursor"]
            ),
            &admin,
        )
        .await);
    assert!(older["nextCursor"].is_null());
    assert_eq!(older["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        ok(fleet
            .get(
                &format!(
                    "/api/v1/runs?context=Admin&limit=2&after={}",
                    older["prevCursor"]
                ),
                &admin
            )
            .await),
        first
    );
    let run = format!("/api/v1/runs/{}", older["items"][0]["id"].as_str().unwrap());
    let image = format!("{run}/flows/0/screenshot");
    let passed = json!({"status":"passed","steps":[],"durationMs":2});
    ok(send(
        &fleet,
        &admin,
        "POST",
        &format!("{run}/flows/0"),
        passed.clone(),
    )
    .await);
    ok(upload(&fleet, &admin, &image, png()).await);
    ok(send(&fleet, &admin, "POST", &format!("{run}/flows/0"), passed).await);
    assert_eq!(
        fleet.get(&image, &admin).await.status,
        StatusCode::NOT_FOUND
    );
    ok(upload(&fleet, &admin, &image, png()).await);
    for role in ["qa", "viewer"] {
        let link = ok(send(
            &fleet,
            &admin,
            "POST",
            "/api/account",
            json!({"action":"invite","role":role,"email":format!("{role}@example.com")}),
        )
        .await);
        let secret = link["link"].as_str().unwrap().split_once('#').unwrap().1;
        let other = session(send(&fleet,"","POST","/api/account",json!({"action":"accept","name":role,"secret":secret,"password":"correct horse passing"})).await);
        assert_eq!(fleet.get(&run, &other).await.status, StatusCode::OK);
        assert_eq!(
            upload(&fleet, &other, &image, png()).await.status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(fleet.get(&image, &other).await.body, png());
        assert_eq!(
            send(
                &fleet,
                &other,
                "POST",
                &format!("{run}/finish"),
                json!({"status":"failed","exitCode":2})
            )
            .await
            .status,
            StatusCode::FORBIDDEN
        );
        if role == "viewer" {
            assert_eq!(
                send(&fleet, &other, "POST", "/api/v1/runs", request.clone())
                    .await
                    .status,
                StatusCode::FORBIDDEN
            );
        }
    }
    ok(send(
        &fleet,
        &admin,
        "POST",
        &format!("{run}/finish"),
        json!({"status":"failed","failureKind":"environment","exitCode":2}),
    )
    .await);
    fleet.stop().await;
    let now = chrono::Utc::now().timestamp();
    drop(tether_hub::history::History::open(&fleet.state_dir, now + 8 * 86400).unwrap());
    fleet.restart().await;
    assert_eq!(fleet.get(&run, &admin).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        fleet.state_dir.join("library").read_dir().unwrap().count(),
        0
    );
    assert_eq!(
        ok(fleet
            .get(
                "/api/v1/runs?status=aborted&failureKind=environment",
                &admin
            )
            .await)["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    fleet.stop().await;
}

#[tokio::test]
async fn removing_a_contributor_preserves_reviews_without_transferring_ownership() {
    let mut fleet = Fleet::start("library-remove-contributor").await;
    let admin = admin(&fleet).await;
    let account = "/api/account";
    let join = async |fleet: &Fleet| {
        let link = ok(send(
            fleet,
            &admin,
            "POST",
            account,
            json!({"action":"invite","role":"qa","email":"qa@example.com"}),
        )
        .await);
        let secret = link["link"].as_str().unwrap().split_once('#').unwrap().1;
        session(send(
            fleet,
            "",
            "POST",
            account,
            json!({"action":"accept","name":"Alex","secret":secret,"password":"correct horse passing"}),
        )
        .await)
    };
    let member = join(&fleet).await;
    let id = ok(fleet.get(account, &member).await)["profile"]["id"].clone();
    let package = apk();
    let build = ok(upload(
        &fleet,
        &member,
        "/api/v1/builds",
        multipart("notes.apk", &package, &[]),
    )
    .await);
    assert_eq!(build["id"], 1);
    assert_eq!(build["uploader"], "Alex");
    let image = png();
    let comment = ok(upload(
        &fleet,
        &member,
        "/api/v1/comments",
        multipart(
            "note.png",
            &image,
            &[("build_id", "1"), ("body", "Needs review")],
        ),
    )
    .await);
    let video = b"\x1a\x45\xdf\xa3recording";
    let clip = ok(upload(
        &fleet,
        &member,
        "/api/v1/recordings/upload?buildId=1",
        multipart("recording.webm", video, &[]),
    )
    .await);
    let comments = "/api/v1/comments?build_id=1";
    let note = &ok(fleet.get(comments, &member).await)[0];
    for field in ["id", "body", "author", "created_at"] {
        assert_eq!(
            comment[field], note[field],
            "{field} of the reply to posting"
        );
    }
    assert_eq!(note["author"], "Alex");
    assert_eq!(note["body"], "Needs review");
    assert_eq!(note["can_delete"], true);
    let attachment = note["attachments"][0]["file_path"].as_str().unwrap();
    let movie = clip["url"].as_str().unwrap();

    // Names are not identities. Two active people may share a label. A
    // rename must affect only the caller's own rows, including previews.
    for (cookie, name) in [(&admin, "Alex"), (&member, "Tester")] {
        ok(send(
            &fleet,
            cookie,
            "POST",
            account,
            json!({"action":"profile","name":name}),
        )
        .await);
    }
    let other = ok(upload(
        &fleet,
        &admin,
        "/api/v1/builds",
        multipart("admin.apk", &package, &[]),
    )
    .await);
    assert_eq!(other["uploader"], "Alex");
    let preview_path = "/api/v1/builds/1/preview";
    let preview = ok(fleet.get(preview_path, &admin).await);
    assert_eq!(preview["build"]["uploader"], "Tester");
    assert_eq!(preview["comments"][0]["author"], "Tester");
    assert_eq!(ok(fleet.get(comments, &admin).await)[0]["author"], "Tester");
    let clips_path = "/api/v1/recordings?buildId=1";
    let recordings = ok(fleet.get(clips_path, &admin).await);
    assert_eq!(recordings[0]["author"], "Tester");
    ok(send(
        &fleet,
        &member,
        "POST",
        account,
        json!({"action":"profile","name":"Alex"}),
    )
    .await);
    assert_eq!(ok(fleet.get("/api/v1/builds/1", &admin).await), build);

    let mut tokens = Vec::new();
    for (name, route, denied) in [
        ("Read", attachment, StatusCode::UNAUTHORIZED),
        ("Write", movie, StatusCode::UNAUTHORIZED),
        ("Devices", "/api/v1/devices", StatusCode::FORBIDDEN),
    ] {
        let token = ok(send(
            &fleet,
            &member,
            "POST",
            account,
            json!({"action":"token","name":name,"host":false,"write":name=="Write","devices":name=="Devices"}),
        )
        .await);
        let auth = format!("Bearer {}", token["token"].as_str().unwrap());
        assert_eq!(
            fleet
                .send("GET", route, &[("authorization", &auth)], "")
                .await
                .status,
            StatusCode::OK
        );
        tokens.push((auth, route, denied));
    }

    // Wait for the server to accept the headers and start reading the
    // multipart body. Revoke membership while the upload is still in flight.
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::time::{Duration, timeout};
    let body = multipart("late.apk", &package, &[]);
    let mut pending = BufReader::new(tokio::net::TcpStream::connect(fleet.address).await.unwrap());
    let headers = format!(
        "POST /api/v1/builds HTTP/1.1\r\nHost: {}\r\nOrigin: {}\r\nCookie: {member}\r\nContent-Type: {FORM}\r\nContent-Length: {}\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n",
        fleet.address,
        fleet.origin(),
        body.len()
    );
    pending
        .get_mut()
        .write_all(headers.as_bytes())
        .await
        .unwrap();
    let mut line = String::new();
    timeout(Duration::from_secs(5), pending.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(line.trim(), "HTTP/1.1 100 Continue");
    line.clear();
    timeout(Duration::from_secs(5), pending.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(line, "\r\n");
    ok(send(
        &fleet,
        &admin,
        "POST",
        account,
        json!({"action":"remove","id":id}),
    )
    .await);
    pending.get_mut().write_all(&body).await.unwrap();
    line.clear();
    timeout(Duration::from_secs(5), pending.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    assert!(line.starts_with("HTTP/1.1 401 "), "{line}");
    drop(pending);
    let members = ok(fleet.get(account, &admin).await);
    assert_eq!(members["members"].as_array().unwrap().len(), 1);
    assert_eq!(members["members"][0], members["profile"]);
    for stale in [
        json!({"action":"remove","id":id}),
        json!({"action":"role","id":id,"role":"viewer"}),
    ] {
        let rejected = send(&fleet, &admin, "POST", account, stale).await;
        assert_eq!(rejected.status, StatusCode::BAD_REQUEST);
        assert_eq!(rejected.json()["error"], "No such team member.");
    }

    let mut masked = build.clone();
    masked["uploader"] = json!("Removed member");
    let mut retained_note = note.clone();
    retained_note["author"] = json!("Removed member");
    let check_removed = async |fleet: &Fleet| {
        for (auth, route, denied) in &tokens {
            assert_eq!(
                fleet
                    .send("GET", route, &[("authorization", auth)], "")
                    .await
                    .status,
                *denied
            );
        }
        let builds = ok(fleet.get("/api/v1/builds", &admin).await);
        assert_eq!(builds["total"], 2);
        assert_eq!(builds["items"], json!([other, masked]));
        assert_eq!(ok(fleet.get("/api/v1/builds/1", &admin).await), masked);
        assert_eq!(
            ok(send(fleet, &admin, "PATCH", "/api/v1/builds/1", json!({})).await),
            masked
        );
        let preview = ok(fleet.get(preview_path, &admin).await);
        assert_eq!(preview["build"], masked);
        assert_eq!(preview["comments"][0]["author"], "Removed member");
        assert_eq!(preview["comments"][0]["body"], "Needs review");
        assert_eq!(
            ok(fleet.get(comments, &admin).await),
            json!([retained_note])
        );
        let clips = ok(fleet.get(clips_path, &admin).await);
        assert_eq!(clips[0]["author"], "Removed member");
        assert_eq!(ok(fleet.get("/api/v1/recordings", &admin).await), clips);
        for value in [&builds, &preview, &clips, &retained_note] {
            assert!(!value.to_string().contains(id.as_str().unwrap()));
        }
        assert_eq!(clips[0]["buildId"], 1);
        assert_eq!(clips[0]["url"], movie);
        for (path, bytes) in [
            ("/api/v1/builds/1/file", package.as_slice()),
            (attachment, image.as_slice()),
            (movie, video.as_slice()),
        ] {
            assert_eq!(
                fleet.get(path, &member).await.status,
                StatusCode::UNAUTHORIZED
            );
            let file = fleet.get(path, &admin).await;
            assert_eq!(file.status, StatusCode::OK);
            assert_eq!(file.body.as_ref(), bytes);
        }
    };
    check_removed(&fleet).await;
    fleet.restart().await;

    // Reusing the email address and display name must never restore the old identity.
    let replacement = join(&fleet).await;
    assert_ne!(
        ok(fleet.get(account, &replacement).await)["profile"]["id"],
        id
    );
    assert_eq!(
        ok(fleet.get(comments, &replacement).await)[0]["can_delete"],
        false
    );
    let route = format!("/api/v1/comments/{}", comment["id"]);
    assert_eq!(
        send(&fleet, &replacement, "DELETE", &route, json!({}))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    check_removed(&fleet).await;
    fleet.restart().await;
    check_removed(&fleet).await;
}

#[tokio::test]
async fn only_accounts_and_scoped_api_tokens_reach_builds() {
    let mut fleet = Fleet::start("library-access").await;
    let legacy = fleet.join().await;
    assert_eq!(
        fleet.get("/api/v1/apps", &legacy).await.status,
        StatusCode::UNAUTHORIZED
    );
    let admin = admin(&fleet).await;
    let route = "/api/v1/builds";
    for write in [false, true] {
        let token = ok(send(
            &fleet,
            &admin,
            "POST",
            "/api/account",
            json!({"action":"token","name":"Checks","write":write,"host":false}),
        )
        .await);
        let bearer = format!("Bearer {}", token["token"].as_str().unwrap());
        assert_eq!(
            fleet
                .send(
                    "DELETE",
                    "/api/v1/builds/1",
                    &[("authorization", &bearer)],
                    ""
                )
                .await
                .status,
            StatusCode::FORBIDDEN
        );
        if !write {
            let denied = fleet
                .send(
                    "POST",
                    "/api/v1/comments",
                    &[
                        ("authorization", &bearer),
                        ("cookie", &admin),
                        ("origin", &fleet.origin()),
                        ("content-type", FORM),
                    ],
                    multipart("test.png", b"\x89PNG\r\n\x1a\nimage", &[("build_id", "1")]),
                )
                .await;
            assert_eq!(denied.status, StatusCode::FORBIDDEN);
        }
        let answer = fleet
            .send(
                "POST",
                route,
                &[
                    ("authorization", &bearer),
                    ("content-type", FORM),
                    ("cookie", &admin),
                ],
                multipart("sample.apk", &apk(), &[]),
            )
            .await;
        assert_eq!(
            answer.status,
            if write {
                StatusCode::CREATED
            } else {
                StatusCode::FORBIDDEN
            },
            "{}",
            answer.text()
        );
    }
    let link = ok(send(
        &fleet,
        &admin,
        "POST",
        "/api/account",
        json!({"action":"invite","role":"viewer","email":"viewer@example.com"}),
    )
    .await);
    let secret = link["link"].as_str().unwrap().split_once('#').unwrap().1;
    let viewer = session(send(&fleet,"","POST","/api/account",json!({"action":"accept","name":"Viewer","secret":secret,"password":"correct horse passing"})).await);
    assert_eq!(
        fleet.get("/api/v1/builds/1/file", &viewer).await.status,
        StatusCode::OK
    );
    for (method, path) in [
        ("PATCH", "/api/v1/builds/1"),
        ("DELETE", "/api/v1/builds/1"),
        ("DELETE", "/api/v1/apps/1"),
        ("POST", "/api/v1/builds/1/schedule-deletion"),
    ] {
        assert_eq!(
            send(&fleet, &viewer, method, path, json!({})).await.status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            fleet
                .send(method, path, &[("cookie", &admin)], "{}")
                .await
                .status,
            StatusCode::FORBIDDEN
        );
    }
    for user in [&admin, &viewer] {
        ok(send(
            &fleet,
            user,
            "POST",
            "/api/v1/comments",
            json!({"build_id":1,"body":"Hello"}),
        )
        .await);
    }
    assert_eq!(
        send(&fleet, &viewer, "DELETE", "/api/v1/comments/1", json!({}))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    ok(send(&fleet, &viewer, "DELETE", "/api/v1/comments/2", json!({})).await);
    assert_eq!(
        upload(
            &fleet,
            &viewer,
            "/api/v1/comments",
            multipart("a.jpg", b"not an image", &[("build_id", "1")])
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        upload(
            &fleet,
            &admin,
            route,
            multipart("bad.apk", &apk(), &[("status", "Unexpected")])
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(count(&fleet), 1);
    let note = b"--TestBoundary\r\nContent-Disposition: form-data; name=\"build_id\"\r\n\r\n1\r\n\
        --TestBoundary\r\nContent-Disposition: form-data; name=\"body\"\r\n\r\nBrowser comment\r\n--TestBoundary--\r\n";
    ok(upload(&fleet, &viewer, "/api/v1/comments", note.to_vec()).await);
    let photo = b"--TestBoundary\r\nContent-Disposition: form-data; name=\"build_id\"\r\n\r\n1\r\n\
        --TestBoundary\r\nContent-Disposition: form-data; name=\"body\"\r\n\r\n\r\n\
        --TestBoundary\r\nContent-Disposition: form-data; name=\"attachment\"; filename=\"image.webp\"\r\n\
        Content-Type: image/webp\r\n\r\nRIFF1234WEBPtest\r\n--TestBoundary--\r\n";
    let comment = ok(upload(&fleet, &viewer, "/api/v1/comments", photo.to_vec()).await);
    let comments = ok(fleet.get("/api/v1/comments?build_id=1", &admin).await);
    assert_eq!(comments[1]["body"], "Browser comment");
    assert_eq!(comments[2]["id"], comment["id"]);
    assert_eq!(comments[2]["author"], "Viewer");
    assert_eq!(comments[2]["body"], "");
    let attachment = &comments[2]["attachments"][0];
    assert_eq!(attachment["mime"], "image/webp");
    let path = attachment["file_path"].as_str().unwrap();
    assert_eq!(
        fleet.get(path, &admin).await.body.as_ref(),
        b"RIFF1234WEBPtest"
    );
    assert_eq!(fleet.get(path, "").await.status, StatusCode::UNAUTHORIZED);
    let movie = ok(upload(
        &fleet,
        &viewer,
        "/api/v1/recordings/upload?buildId=1",
        multipart("recording.webm", b"\x1a\x45\xdf\xa3recording", &[]),
    )
    .await);
    let recordings = ok(fleet.get("/api/v1/recordings?buildId=1", &admin).await);
    assert_eq!(recordings[0]["author"], "Viewer");
    assert_eq!(recordings[0]["url"], movie["url"]);
    assert_eq!(recordings[0]["buildId"], 1);
    let preview = ok(fleet.get("/api/v1/builds/1/preview", &viewer).await);
    assert_eq!(preview["recordings"], 1);
    assert_eq!(preview["comments"][0]["image"], true);
    assert!(!preview.to_string().contains("/api/v1/"));
    let path = movie["url"].as_str().unwrap();
    assert_eq!(fleet.get(path, &viewer).await.status, StatusCode::OK);
    assert_eq!(fleet.get(path, "").await.status, StatusCode::UNAUTHORIZED);
    fleet.stop().await;
}

#[tokio::test]
async fn deferred_cases_expand_once_after_start_and_roll_back_invalid_lists() {
    let fleet = Fleet::start("external-cases").await;
    let admin = admin(&fleet).await;
    let create =
        json!({"client":"test","deferredCases":true,"flows":[{"name":"External command"}]});
    let mut early = create.clone();
    early["flows"][0]["result"] = json!({"status":"passed","durationMs":1,"steps":[]});
    let refused = send(&fleet, &admin, "POST", "/api/v1/runs", early).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let run = ok(send(&fleet, &admin, "POST", "/api/v1/runs", create).await);
    assert_eq!(run["deferredCases"], true);
    assert!(run.get("resultsStored").is_none());
    let path = format!("/api/v1/runs/{}", run["id"].as_str().unwrap());
    let route = format!("{path}/cases");
    let cases = json!({"flows":[{"name":"first"},{"name":"second"}]});
    assert_eq!(
        send(&fleet, &admin, "POST", &route, cases.clone())
            .await
            .status,
        StatusCode::CONFLICT
    );
    let start = json!({"sessionId":"slot","deviceName":"Phone"});
    ok(send(
        &fleet,
        &admin,
        "POST",
        &format!("{path}/flows/0/start"),
        start,
    )
    .await);
    for bad in [
        json!([]),
        json!([{"name":"first"},{"name":"second"},{}]),
        json!([
            {"name":"first","result":{"status":"passed","durationMs":1,"steps":[]}},
            {"name":"second","result":{"status":"maybe","durationMs":1,"steps":[]}},
        ]),
        json!(vec![json!({"name":"ok"}); 501]),
    ] {
        assert_eq!(
            send(&fleet, &admin, "POST", &route, json!({"flows":bad}))
                .await
                .status,
            StatusCode::BAD_REQUEST
        );
        let report = ok(fleet.get(&path, &admin).await);
        assert_eq!(report["flows"].as_array().unwrap().len(), 1);
        assert_eq!(report["flows"][0]["status"], "running");
        assert_eq!(report["flows"][0]["name"], "External command");
    }
    let listed = ok(send(&fleet, &admin, "POST", &route, cases.clone()).await);
    assert_eq!(listed, json!({"ok":true}));
    assert_eq!(
        send(&fleet, &admin, "POST", &route, cases).await.status,
        StatusCode::CONFLICT
    );
    let report = ok(fleet.get(&path, &admin).await);
    assert_eq!(report["flows"][1]["name"], "second");
    for flow in report["flows"].as_array().unwrap() {
        assert_eq!(flow["status"], "pending");
        assert_eq!(flow["device"]["deviceName"], "Phone");
    }
    let body = json!({"status":"passed","durationMs":200,"steps":[],"videoPending":true,"suiteRecording":true});
    ok(send(&fleet, &admin, "POST", &format!("{path}/flows/0"), body).await);
    let report = ok(fleet.get(&path, &admin).await);
    assert_eq!(report["flows"][0]["suiteRecording"], true);
    assert!(report["flows"][1]["suiteRecording"].is_null());
}

#[tokio::test]
async fn results_sent_with_a_list_are_stored_like_results_posted_one_by_one() {
    let mut fleet = Fleet::start("listed-results").await;
    let admin = admin(&fleet).await;
    let post = async |route: &str, body: Value| send(&fleet, &admin, "POST", route, body).await;
    let device =
        json!({"sessionId":"slot","deviceId":"device-a","deviceName":"Phone","platform":"ios"});
    let with_device = |mut result: Value| {
        for (key, value) in device.as_object().unwrap() {
            result[key] = value.clone();
        }
        result
    };
    let step = json!({"name":"tap","status":"failed","durationMs":80,"message":"No reply","reach":"verified"});
    let results = [
        with_device(json!({"status":"passed","durationMs":200,"steps":[],
            "videoPending":true,"suiteRecording":true})),
        with_device(json!({"status":"failed","durationMs":90,"steps":[step],
            "failureKind":"product","failureMessage":"Step 1 (tap) failed","screenshotMissed":true})),
        with_device(
            json!({"status":"skipped","durationMs":0,"steps":[],"skipReason":"tag-filter"}),
        ),
    ];
    let names = ["first", "second", "third"];
    let plain: Value = names.iter().map(|name| json!({"name":name})).collect();
    let listed: Value = (names.iter().zip(&results))
        .map(|(name, result)| json!({"name":name,"result":result}))
        .collect();
    let detail = async |path: &str| {
        let mut run = ok(fleet.get(path, &admin).await);
        for key in ["id", "createdAt"] {
            assert!(run.as_object_mut().unwrap().remove(key).is_some());
        }
        run
    };

    // One by one.
    let run = ok(post("/api/v1/runs", json!({"client":"test","flows":plain})).await);
    assert!(run.get("resultsStored").is_none());
    let path = format!("/api/v1/runs/{}", run["id"].as_str().unwrap());
    for (index, result) in results.iter().enumerate() {
        ok(post(&format!("{path}/flows/{index}"), result.clone()).await);
    }
    let expected = detail(&path).await;
    assert_eq!(expected["failed"], 1);
    assert_eq!(expected["flows"][1]["steps"][0]["message"], "No reply");
    assert_eq!(expected["flows"][2]["device"]["deviceName"], "Phone");

    // With the run. A bad entry leaves no run behind.
    let mut bad = listed.clone();
    bad[2]["result"]["status"] = json!("maybe");
    let refused = post("/api/v1/runs", json!({"client":"test","flows":bad})).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let bare = json!([{"name":"first","result":"passed"}]);
    let refused = post("/api/v1/runs", json!({"client":"test","flows":bare})).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let runs = ok(fleet.get("/api/v1/runs", &admin).await);
    assert_eq!(runs["items"].as_array().unwrap().len(), 1);
    let run = ok(post("/api/v1/runs", json!({"client":"test","flows":listed})).await);
    assert_eq!(run["resultsStored"], true);
    let path = format!("/api/v1/runs/{}", run["id"].as_str().unwrap());
    assert_eq!(detail(&path).await, expected);

    // With the test cases. A bad entry leaves the run waiting for them.
    let external =
        json!({"client":"test","deferredCases":true,"flows":[{"name":"External command"}]});
    let run = ok(post("/api/v1/runs", external).await);
    let path = format!("/api/v1/runs/{}", run["id"].as_str().unwrap());
    ok(post(&format!("{path}/flows/0/start"), device.clone()).await);
    let waiting = detail(&path).await;
    let route = format!("{path}/cases");
    let refused = post(&route, json!({"flows":bad})).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(detail(&path).await, waiting);
    let answer = ok(post(&route, json!({"flows":listed})).await);
    assert_eq!(answer, json!({"ok":true,"resultsStored":true}));
    assert_eq!(detail(&path).await, expected);
    fleet.stop().await;
}

#[tokio::test]
async fn idle_watch_ends_on_publisher_expiry_without_another_message_or_account_change() {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    let mut fleet = Fleet::start("watch-expiry").await;
    let cookie = admin(&fleet).await;
    let token = ok(send(
        &fleet,
        &cookie,
        "POST",
        "/api/account",
        json!({"action":"token","name":"Short replay","write":true,"host":false}),
    )
    .await);
    // Shorten the test credential's lifetime before opening either socket.
    // Changing the registry while subscribed would trigger explicit enforcement.
    fleet.stop().await;
    let file = fleet.state_dir.join("hub.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let entry = &mut state["team"]["people"][0]["tokens"][0];
    assert_eq!(entry["name"], "Short replay");
    let now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
    };
    let expires = now() + 4;
    entry["expires"] = json!(expires);
    std::fs::write(file, state.to_string()).unwrap();
    fleet.restart().await;
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let mut publisher = dial
        .open("/api/v1/watch", token["token"].as_str().unwrap())
        .await
        .unwrap();
    let ready: Value =
        serde_json::from_str(publisher.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    let path = format!("/api/watch/{}", ready["id"].as_str().unwrap());
    let mut viewer = fleet.socket(&path, Some(&cookie), None).await.unwrap();
    assert_eq!(
        watch_message(&mut viewer).await,
        Message::text(r#"{"state":"live"}"#)
    );
    publisher.send(Message::Binary(png().into())).await.unwrap();
    assert_eq!(
        watch_message(&mut viewer).await,
        Message::Binary(png().into())
    );
    tokio::time::sleep(Duration::from_secs(expires.saturating_sub(now()))).await;
    assert_eq!(
        watch_message(&mut viewer).await,
        Message::text(r#"{"state":"ended"}"#)
    );
    let closed = tokio::time::timeout(Duration::from_secs(2), publisher.next())
        .await
        .unwrap();
    assert!(matches!(
        closed,
        None | Some(Err(_) | Ok(Message::Close(_)))
    ));
}

#[tokio::test]
async fn a_write_token_adds_an_app_before_its_first_build_and_the_upload_goes_to_it() {
    let fleet = Fleet::start("library-app-first").await;
    let admin = admin(&fleet).await;
    let token = async |name: &str, write: bool| {
        let body = json!({"action":"token","name":name,"host":false,"write":write});
        let made = ok(send(&fleet, &admin, "POST", "/api/account", body).await);
        format!("Bearer {}", made["token"].as_str().unwrap())
    };
    let (writer, reader) = (token("Writer", true).await, token("Reader", false).await);
    let create = async |auth: &str, fields: Value| {
        fleet
            .send(
                "POST",
                "/api/v1/apps",
                &[
                    ("authorization", auth),
                    ("content-type", "application/json"),
                ],
                fields.to_string(),
            )
            .await
    };
    let app =
        json!({"name":"Notes ahead","platform":"android","bundle_id_key":"com.example.notes"});
    assert_eq!(
        create(&reader, app.clone()).await.status,
        StatusCode::FORBIDDEN
    );
    let made = create(&writer, app.clone()).await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.text());
    let made = made.json()["id"].clone();
    assert_eq!(create(&writer, app).await.status, StatusCode::CONFLICT);
    // The token renames and deletes nothing.
    let path = format!("/api/v1/apps/{made}");
    for method in ["PATCH", "DELETE"] {
        let answer = fleet
            .send(
                method,
                &path,
                &[
                    ("authorization", &writer),
                    ("content-type", "application/json"),
                ],
                json!({"name":"Other"}).to_string(),
            )
            .await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN);
    }
    let build = add(&fleet, &admin).await;
    assert_eq!(build["app_id"], made);
    let apps = ok(fleet.get("/api/v1/apps", &admin).await);
    assert_eq!(apps.as_array().unwrap().len(), 1);
    assert_eq!(apps[0]["name"], "Notes ahead");
}

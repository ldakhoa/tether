use http::StatusCode;
use rusqlite::{Connection, params};
use serde_json::json;

use super::{FORM, Fleet, add, admin, ok, send, session};

async fn token(fleet: &Fleet, cookie: &str, name: &str, write: bool) -> String {
    let reply = ok(send(
        fleet,
        cookie,
        "POST",
        "/api/account",
        json!({"action":"token","name":name,"host":false,"write":write}),
    )
    .await);
    format!("Bearer {}", reply["token"].as_str().unwrap())
}

#[tokio::test]
async fn video_settings_require_an_admin_session_and_validate_before_updating() {
    let fleet = Fleet::start("video-policy").await;
    let cookie = admin(&fleet).await;
    let writer = token(&fleet, &cookie, "writer", true).await;
    let route = "/api/v1/settings";
    assert_eq!(fleet.get(route, "").await.status, StatusCode::UNAUTHORIZED);
    let initial = ok(fleet.get(route, &cookie).await);
    assert_eq!(initial["video_pass_retention_days"], 3);
    assert_eq!(initial["video_storage_cap_mb"], 20480);
    assert_eq!(initial["video_usage_bytes"], 0);
    assert!(initial["video_effective_cap_bytes"].as_u64().unwrap() <= 20480 * 1024 * 1024u64);
    let invitation = ok(send(
        &fleet,
        &cookie,
        "POST",
        "/api/account",
        json!({"action":"invite","role":"qa","email":"qa@example.com"}),
    )
    .await);
    let secret = invitation["link"]
        .as_str()
        .unwrap()
        .split_once('#')
        .unwrap()
        .1;
    let tester=session(send(&fleet,"","POST","/api/account",json!({"action":"accept","secret":secret,"name":"Tester","password":"test fixture password"})).await);
    ok(fleet.get(route, &tester).await);
    assert_eq!(
        send(
            &fleet,
            &tester,
            "PATCH",
            route,
            json!({"video_pass_retention_days":0})
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    for method in ["GET", "PATCH"] {
        assert_eq!(
            fleet
                .send(method, route, &[("authorization", &writer)], "")
                .await
                .status,
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        fleet
            .send("PATCH", route, &[("cookie", &cookie)], "{}")
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    for bad in [
        json!({}),
        json!({"video_pass_retention_days":366}),
        json!({"video_pass_retention_days":-1}),
        json!({"video_pass_retention_days":2.5}),
        json!({"video_storage_cap_mb":99}),
        json!({"video_storage_cap_mb":10485761}),
        json!({"video_pass_retention_days":12,"video_storage_cap_mb":"1e3"}),
        json!({"video_usage_bytes":0}),
    ] {
        assert_eq!(
            send(&fleet, &cookie, "PATCH", route, bad).await.status,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        ok(fleet.get(route, &cookie).await)["video_pass_retention_days"],
        3
    );
    ok(send(
        &fleet,
        &cookie,
        "PATCH",
        route,
        json!({"video_pass_retention_days":365,"video_storage_cap_mb":10485760}),
    )
    .await);
    let form = "--TestBoundary\r\nContent-Disposition: form-data; name=\"video_pass_retention_days\"\r\n\r\n0\r\n--TestBoundary\r\nContent-Disposition: form-data; name=\"video_storage_cap_mb\"\r\n\r\n100\r\n--TestBoundary--\r\n";
    ok(fleet
        .send(
            "PATCH",
            route,
            &[
                ("cookie", &cookie),
                ("origin", &fleet.origin()),
                ("content-type", FORM),
            ],
            form,
        )
        .await);
    let saved = ok(fleet.get(route, &cookie).await);
    assert_eq!(saved["video_pass_retention_days"], 0);
    assert_eq!(saved["video_storage_cap_mb"], 100);
}

#[tokio::test]
async fn video_writes_are_bounded_and_scoped_to_the_run_creator() {
    let fleet = Fleet::start("video-writes").await;
    let cookie = admin(&fleet).await;
    let creator = token(&fleet, &cookie, "runner", true).await;
    let other = token(&fleet, &cookie, "other", true).await;
    let reader = token(&fleet, &cookie, "reader", false).await;
    let post = async |path: &str, body: serde_json::Value| {
        fleet
            .send(
                "POST",
                path,
                &[("authorization", &creator)],
                body.to_string(),
            )
            .await
    };
    let run = ok(post(
        "/api/v1/runs",
        json!({"client":"CI","flows":[{"name":"Login"},{"name":"Search"}]}),
    )
    .await);
    let path = format!("/api/v1/runs/{}", run["id"].as_str().unwrap());
    let video = format!("{path}/flows/0/video");
    let open = format!("{video}/open");
    let end = format!("{video}/end");
    let index = format!("{video}/index");
    let meta = json!({"formatVersion":1,"codec":"h264","platform":"android"});
    for key in [&other, &reader] {
        assert_eq!(
            fleet
                .send("POST", &open, &[("authorization", key)], meta.to_string())
                .await
                .status,
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        send(&fleet, &cookie, "POST", &open, meta.clone())
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        fleet.get(&index, &cookie).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        post(&end, json!({"lastSeq":-1,"reason":"done"}))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    for invalid in [
        json!([]),
        json!({}),
        json!({"formatVersion":2}),
        json!({"formatVersion":"1"}),
        json!({"formatVersion":1,"notRecorded":false}),
        json!({"formatVersion":1,"notRecorded":"unknown"}),
    ] {
        assert_eq!(post(&open, invalid).await.status, StatusCode::BAD_REQUEST);
    }
    for route in [&open, &end] {
        assert_eq!(
            post(route, json!({"extra":"a".repeat(16384)})).await.status,
            StatusCode::PAYLOAD_TOO_LARGE
        );
    }
    assert_eq!(post(&open, meta.clone()).await.status, StatusCode::CREATED);
    let reopened = post(&open, meta.clone()).await;
    assert_eq!(reopened.status, StatusCode::OK);
    assert_eq!(reopened.json()["nextSeq"], 0);
    let headers = [
        ("authorization", creator.as_str()),
        ("x-start-ms", "42"),
        ("x-keyframe", "1"),
    ];
    let chunk = format!("{video}/chunks/0");
    for bad in ["-1", "10001", "1.2", "+1"] {
        assert_eq!(
            fleet
                .send("POST", &format!("{video}/chunks/{bad}"), &headers, "abc")
                .await
                .status,
            StatusCode::BAD_REQUEST
        );
    }
    for bad in ["-1", "1.2", "+1", "18446744073709551616"] {
        assert_eq!(
            fleet
                .send(
                    "POST",
                    &chunk,
                    &[("authorization", &creator), ("x-start-ms", bad)],
                    "abc"
                )
                .await
                .status,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        fleet
            .send("POST", &chunk, &headers[..1], "abc")
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        fleet.send("POST", &chunk, &headers, "").await.status,
        StatusCode::BAD_REQUEST
    );
    let huge = fleet
        .send("POST", &chunk, &headers, vec![0; 8 * 1024 * 1024 + 1])
        .await;
    assert_eq!(huge.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(huge.json()["reason"], "chunk-too-large");
    for invalid in [
        json!({"lastSeq":-2,"reason":"done"}),
        json!({"lastSeq":10001,"reason":"done"}),
        json!({"lastSeq":0,"reason":"whatever"}),
    ] {
        assert_eq!(post(&end, invalid).await.status, StatusCode::BAD_REQUEST);
    }
    assert_eq!(ok(fleet.get(&index, &cookie).await)["ended"], false);
    let space = ok(fleet.get("/api/v1/settings", &cookie).await)["video_effective_cap_bytes"]
        .as_u64()
        .unwrap();
    let response = fleet.send("POST", &chunk, &headers, "abc").await;
    let reason = if space < 3 {
        assert_eq!(response.status, StatusCode::INSUFFICIENT_STORAGE);
        assert_eq!(response.json()["reason"], "storage-full");
        "storage-full"
    } else {
        assert_eq!(ok(response)["nextSeq"], 1);
        assert_eq!(
            ok(fleet.send("POST", &chunk, &headers, "abc").await)["duplicate"],
            true
        );
        "done"
    };
    ok(post(&end, json!({"lastSeq":0,"reason":"done"})).await);
    assert_eq!(
        fleet.send("POST", &chunk, &headers, "abc").await.status,
        StatusCode::CONFLICT
    );
    assert_eq!(post(&open, meta.clone()).await.status, StatusCode::CONFLICT);
    let data = ok(fleet
        .send("GET", &index, &[("authorization", &reader)], "")
        .await);
    assert_eq!(data["endReason"], reason);
    assert_eq!(data["meta"], meta);
    assert_eq!(fleet.get(&video, "").await.status, StatusCode::UNAUTHORIZED);
    let missing = format!("{path}/flows/1/video");
    ok(post(
        &format!("{missing}/open"),
        json!({"formatVersion":1,"notRecorded":"no-keyframe"}),
    )
    .await);
    ok(post(
        &format!("{missing}/end"),
        json!({"lastSeq":-1,"reason":"done"}),
    )
    .await);
    let detail = ok(fleet.get(&path, &cookie).await);
    assert_eq!(detail["flows"][0]["video"]["endReason"], reason);
    assert_eq!(detail["flows"][1]["video"]["notRecorded"], "no-keyframe");
}

#[tokio::test]
async fn video_ranges_are_snapshots_and_retention_does_not_remove_reports() {
    let fleet = Fleet::start("video-read").await;
    let cookie = admin(&fleet).await;
    add(&fleet, &cookie).await;
    let created = ok(send(
        &fleet,
        &cookie,
        "POST",
        "/api/v1/runs",
        json!({"client":"test","flows":[{"name":"Demo"}],"buildId":1}),
    )
    .await);
    let run = created["id"].as_str().unwrap();
    let path = format!("/api/v1/runs/{run}");
    let video = format!("{path}/flows/0/video");
    ok(send(
        &fleet,
        &cookie,
        "POST",
        &format!("{video}/open"),
        json!({"formatVersion":1}),
    )
    .await);
    let range = async |span: &str| {
        fleet
            .send("GET", &video, &[("cookie", &cookie), ("range", span)], "")
            .await
    };
    assert_eq!(
        range("bytes=0-").await.status,
        StatusCode::RANGE_NOT_SATISFIABLE
    );
    let file = {
        let database =
            Connection::open(fleet.state_dir.join(tether_hub::history::DATABASE_FILE)).unwrap();
        let name: String = database
            .query_row(
                "SELECT file FROM flow_videos WHERE run_id=?1",
                [run],
                |row| row.get(0),
            )
            .unwrap();
        let file = fleet.state_dir.join("library").join(name);
        std::fs::write(&file, b"0123456789pending").unwrap();
        database
            .execute(
                "UPDATE flow_videos SET bytes=10,next_seq=1 WHERE run_id=?1",
                params![run],
            )
            .unwrap();
        file
    };
    let current = fleet.get(&video, &cookie).await;
    assert_eq!(current.text(), "0123456789");
    assert_eq!(current.header("cache-control").as_deref(), Some("no-store"));
    assert_eq!(current.header("etag"), None);
    assert_eq!(current.header("accept-ranges").as_deref(), Some("bytes"));
    assert!(
        current
            .header("content-disposition")
            .unwrap()
            .starts_with("attachment")
    );
    for (span, expected, content) in [
        ("bytes=0-0", "0", "0-0"),
        ("bytes=5-", "56789", "5-9"),
        ("bytes=-4", "6789", "6-9"),
        ("bytes=2-100", "23456789", "2-9"),
        ("bytes=-20", "0123456789", "0-9"),
    ] {
        let part = range(span).await;
        assert_eq!(part.status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            part.header("content-range"),
            Some(format!("bytes {content}/10"))
        );
        assert_eq!(part.text(), expected);
    }
    for span in [
        "bytes=2-1",
        "bytes=10-",
        "bytes=0-2,4-7",
        "bytes=-0",
        "bytes=-",
        "bytes=+2-3",
        "bits=1-4",
        "bytes=abc-",
        "bytes=-18446744073709551616",
    ] {
        let part = range(span).await;
        assert_eq!(part.status, StatusCode::RANGE_NOT_SATISFIABLE, "{span}");
        assert!(part.body.is_empty());
        assert_eq!(part.header("content-range").as_deref(), Some("bytes */10"));
    }
    ok(send(
        &fleet,
        &cookie,
        "POST",
        &format!("{video}/end"),
        json!({"reason":"done","lastSeq":0}),
    )
    .await);
    let final_part = range("bytes=1-2").await;
    assert_eq!(
        final_part.header("cache-control").as_deref(),
        Some("private, max-age=3600")
    );
    assert!(final_part.header("etag").is_some());
    assert_eq!(
        final_part.header("etag"),
        fleet.get(&video, &cookie).await.header("etag")
    );
    ok(send(
        &fleet,
        &cookie,
        "POST",
        &format!("{path}/flows/0"),
        json!({"steps":[],"status":"passed","durationMs":2}),
    )
    .await);
    ok(send(
        &fleet,
        &cookie,
        "POST",
        &format!("{path}/finish"),
        json!({"status":"passed","exitCode":0}),
    )
    .await);
    ok(send(
        &fleet,
        &cookie,
        "PATCH",
        "/api/v1/settings",
        json!({"video_pass_retention_days":0}),
    )
    .await);
    assert!(!file.exists());
    assert_eq!(fleet.get(&video, &cookie).await.status, StatusCode::GONE);
    assert_eq!(
        ok(fleet.get(&format!("{video}/index"), &cookie).await)["evicted"],
        true
    );
    assert_eq!(
        ok(fleet.get(&path, &cookie).await)["flows"][0]["status"],
        "passed"
    );
    assert_eq!(
        ok(fleet.get("/api/v1/settings", &cookie).await)["video_usage_bytes"],
        0
    );
}

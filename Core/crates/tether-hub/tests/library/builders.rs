//! Real account, upload and revocation checks for a personal iOS builder.
use super::*;
use tether_hub_link::builder::PATH;

async fn token(fleet: &Fleet, cookie: &str, device: bool, name: &str) -> String {
    let made = ok(send(
        fleet,
        cookie,
        "POST",
        "/api/account",
        json!({"action":"token","host":false,"write":!device,"devices":device,"name":name}),
    )
    .await);
    format!("Bearer {}", made["token"].as_str().unwrap())
}

async fn call(fleet: &Fleet, auth: &str, action: &Value) -> Answer {
    fleet
        .send(
            "POST",
            PATH,
            &[
                ("authorization", auth),
                ("content-type", "application/json"),
            ],
            action.to_string(),
        )
        .await
}

async fn token_id(fleet: &Fleet, auth: &str) -> String {
    ok(fleet
        .send(
            "GET",
            "/api/v1/token",
            &[("authorization", auth)],
            Vec::new(),
        )
        .await)["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn upload(fleet: &Fleet, auth: &str, record: &Value, label: &str, bytes: &[u8]) -> Answer {
    let body = multipart(
        "Notes.app.zip",
        bytes,
        &[("builder", &record.to_string()), ("label", label)],
    );
    fleet
        .send(
            "POST",
            "/api/v1/builds",
            &[("authorization", auth), ("content-type", FORM)],
            body,
        )
        .await
}

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
const ID: &str = "10000000000000000000000000000001";
const CLAIM: &str = "20000000000000000000000000000001";

#[tokio::test]
async fn a_request_is_bound_to_both_tokens_and_the_new_upload_across_hub_restarts() {
    let mut fleet = Fleet::start("personal-builder").await;
    let owner = admin(&fleet).await;
    let other = colleague(&fleet, &owner, "developer").await;
    let agent = token(&fleet, &owner, true, "Agent").await;
    let second = token(&fleet, &owner, true, "Other agent").await;
    let mac = token(&fleet, &owner, false, "Mac").await;
    let ci = token(&fleet, &owner, false, "CI").await;
    let foreign = token(&fleet, &other, false, "Other Mac").await;
    let project = format!("notes@{}", token_id(&fleet, &mac).await);
    let request = json!({"action":"request","id":ID,"project":project,"commit":COMMIT});
    let next = json!({"action":"next","project":"notes","agent":token_id(&fleet,&agent).await,"claim":CLAIM});
    let status = json!({"action":"status","id":ID});
    let pulse = json!({"action":"pulse","id":ID,"claim":CLAIM});
    let cancel = json!({"action":"cancel","id":ID});
    let record = json!({"id":ID,"claim":CLAIM,"scheme":"Notes","xcode":"Xcode 27","commit":COMMIT});

    for (who, action) in [
        (&mac, &request),
        (&agent, &next),
        (&foreign, &next),
        (&agent, &pulse),
    ] {
        assert_eq!(
            call(&fleet, who, action).await.status,
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        send(&fleet, &owner, "POST", PATH, request.clone())
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    for (key, value, expected) in [
        ("origin", "https://example.com", StatusCode::FORBIDDEN),
        ("cookie", "test=1", StatusCode::FORBIDDEN),
        (
            "content-type",
            "text/plain",
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ),
    ] {
        assert_eq!(
            fleet
                .send(
                    "POST",
                    PATH,
                    &[("authorization", &agent), (key, value)],
                    request.to_string()
                )
                .await
                .status,
            expected
        );
    }
    for field in [
        "command",
        "repo",
        "branch",
        "scheme",
        "workspace",
        "script",
        "patch",
        "build",
    ] {
        let mut extra = request.clone();
        extra[field] = json!("ignored");
        assert_eq!(
            call(&fleet, &agent, &extra).await.status,
            StatusCode::BAD_REQUEST
        );
    }
    let created = ok(call(&fleet, &agent, &request).await);
    assert_eq!(created["job"]["state"], "queued");
    fleet.restart().await;
    assert_eq!(ok(call(&fleet, &agent, &request).await), created);
    let mut different = request.clone();
    different["commit"] = json!("b".repeat(40));
    assert_eq!(
        call(&fleet, &agent, &different).await.status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(&fleet, &second, &status).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&fleet, &second, &cancel).await.status,
        StatusCode::NOT_FOUND
    );
    assert!(ok(call(&fleet, &ci, &next).await)["job"].is_null());
    let mut wrong = next.clone();
    wrong["agent"] = json!(token_id(&fleet, &second).await);
    assert!(ok(call(&fleet, &mac, &wrong).await)["job"].is_null());
    let picked = ok(call(&fleet, &mac, &next).await);
    assert_eq!(picked["job"]["state"], "building");
    fleet.restart().await;
    assert_eq!(ok(call(&fleet, &mac, &next).await), picked);
    assert_eq!(ok(call(&fleet, &mac, &pulse).await), picked);
    let mut fresh = next.clone();
    fresh["claim"] = json!("b".repeat(32));
    assert!(ok(call(&fleet, &mac, &fresh).await)["job"].is_null());
    assert_eq!(
        call(&fleet, &ci, &pulse).await.status,
        StatusCode::NOT_FOUND
    );
    let bundle = simulator_bundle();
    let old = multipart("Notes.app.zip", &bundle, &[("label", COMMIT)]);
    let old_id = ok(fleet
        .send(
            "POST",
            "/api/v1/builds",
            &[("authorization", &mac), ("content-type", FORM)],
            old,
        )
        .await)["id"]
        .clone();
    // An unrelated upload with the same label cannot be linked to this job.
    assert_eq!(
        call(
            &fleet,
            &mac,
            &json!({"action":"finish","id":ID,"build":old_id})
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        upload(&fleet, &ci, &record, COMMIT, &bundle).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        upload(&fleet, &mac, &record, "other", &bundle).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(ok(call(&fleet, &agent, &status).await), picked);
    let app = ok(upload(&fleet, &mac, &record, COMMIT, &bundle).await);
    assert_eq!(app["id"], old_id.as_i64().unwrap() + 1);
    let ready = ok(call(&fleet, &agent, &status).await);
    assert_eq!(ready["job"]["build"], app["id"]);
    assert_eq!(ready["job"]["state"], "ready");
    assert_eq!(ready["job"]["bundle"], "com.example.notes");
    assert_eq!(ready["job"]["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(ready["job"]["xcode"], "Xcode 27");
    fleet.restart().await;
    assert_eq!(ok(call(&fleet, &agent, &request).await), ready);
    assert_eq!(ok(call(&fleet, &mac, &pulse).await), ready);
    assert_eq!(
        upload(&fleet, &mac, &record, COMMIT, &bundle).await.status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(&fleet, &agent, &cancel).await.status,
        StatusCode::CONFLICT
    );
    fleet.stop().await;
}

#[tokio::test]
async fn queue_cancellation_failure_and_revocation_do_not_transfer_or_duplicate_work() {
    let mut fleet = Fleet::start("build-cancel").await;
    let owner = admin(&fleet).await;
    let agent = token(&fleet, &owner, true, "Cloud").await;
    let mac = token(&fleet, &owner, false, "Mac").await;
    let project = format!("notes@{}", token_id(&fleet, &mac).await);
    let agent_id = token_id(&fleet, &agent).await;
    let request = |id: &str| json!({"action":"request","project":project,"id":id,"commit":COMMIT});
    let next =
        |claim: &str| json!({"action":"next","project":"notes","agent":agent_id,"claim":claim});
    let record = |id: &str, claim: &str| json!({"id":id,"claim":claim,"commit":COMMIT,"scheme":"Notes","xcode":"Xcode"});
    let second = "b".repeat(32);
    let third = "c".repeat(32);
    for id in [ID, &second, &third] {
        ok(call(&fleet, &agent, &request(id)).await);
    }
    assert_eq!(ok(call(&fleet, &mac, &next(CLAIM)).await)["job"]["id"], ID);
    assert!(ok(call(&fleet, &mac, &next(&second)).await)["job"].is_null());
    let cancel = json!({"action":"cancel","id":ID});
    for _ in 0..2 {
        assert_eq!(
            ok(call(&fleet, &agent, &cancel).await)["job"]["reason"],
            "cancelled"
        );
    }
    assert_eq!(
        upload(
            &fleet,
            &mac,
            &record(ID, CLAIM),
            COMMIT,
            &simulator_bundle()
        )
        .await
        .status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        ok(call(&fleet, &mac, &next(&second)).await)["job"]["id"],
        second
    );
    let fail = json!({"action":"fail","id":second,"claim":second,"reason":"compile","errors":["View.swift:3: error: missing value"]});
    for _ in 0..2 {
        assert_eq!(
            ok(call(&fleet, &mac, &fail).await)["job"]["errors"],
            fail["errors"]
        );
    }
    assert_eq!(
        ok(call(&fleet, &mac, &next(&third)).await)["job"]["id"],
        third
    );
    ok(send(
        &fleet,
        &owner,
        "POST",
        "/api/account",
        json!({"action":"revoke","id":agent_id}),
    )
    .await);
    let pulse = json!({"action":"pulse","id":third,"claim":third});
    assert_eq!(
        ok(call(&fleet, &mac, &pulse).await)["job"]["reason"],
        "revoked"
    );
    assert_eq!(
        upload(
            &fleet,
            &mac,
            &record(&third, &third),
            COMMIT,
            &simulator_bundle()
        )
        .await
        .status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(&fleet, &agent, &request(&third)).await.status,
        StatusCode::UNAUTHORIZED
    );
    fleet.stop().await;
}

#[tokio::test]
async fn stale_work_cannot_be_revived_and_queued_work_can_proceed() {
    let mut fleet = Fleet::start("builder-timeouts").await;
    let owner = admin(&fleet).await;
    let agent = token(&fleet, &owner, true, "Agent").await;
    let mac = token(&fleet, &owner, false, "Builder").await;
    let project = format!("notes@{}", token_id(&fleet, &mac).await);
    let agent_id = token_id(&fleet, &agent).await;
    let request = |id: &str| json!({"action":"request","project":project,"id":id,"commit":COMMIT});
    let next =
        |claim: &str| json!({"action":"next","project":"notes","agent":agent_id,"claim":claim});
    let id = |n: usize| format!("{n:032x}");
    for n in 1..=8 {
        ok(call(&fleet, &agent, &request(&id(n))).await);
    }
    assert_eq!(
        call(&fleet, &agent, &request(&id(9))).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
    let db = rusqlite::Connection::open(fleet.state_dir.join("hub.sqlite3")).unwrap();
    db.execute("UPDATE build_requests SET deadline=0 WHERE id=?1", [id(1)])
        .unwrap();
    assert_eq!(
        ok(call(&fleet, &agent, &request(&id(1))).await)["job"]["reason"],
        "offline"
    );
    ok(call(&fleet, &agent, &request(&id(9))).await);
    assert_eq!(
        ok(call(&fleet, &mac, &next(CLAIM)).await)["job"]["id"],
        id(2)
    );
    db.execute("UPDATE build_requests SET heartbeat=0 WHERE id=?1", [id(2)])
        .unwrap();
    let pulse = json!({"action":"pulse","id":id(2),"claim":CLAIM});
    assert_eq!(
        ok(call(&fleet, &mac, &pulse).await)["job"]["reason"],
        "timeout"
    );
    assert_eq!(
        call(&fleet, &mac, &next(CLAIM)).await.status,
        StatusCode::CONFLICT
    );
    let record = json!({"id":id(2),"claim":CLAIM,"commit":COMMIT,"scheme":"Notes","xcode":"Xcode"});
    assert_eq!(
        upload(&fleet, &mac, &record, COMMIT, &simulator_bundle())
            .await
            .status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        ok(call(&fleet, &mac, &next(&id(3))).await)["job"]["id"],
        id(3)
    );
    for action in ["status", "cancel"] {
        let wrong = json!({"action":action,"id":id(3),"project":format!("other@{}",project.split_once('@').unwrap().1)});
        assert_eq!(
            call(&fleet, &agent, &wrong).await.status,
            StatusCode::NOT_FOUND
        );
    }
    db.execute("UPDATE build_requests SET deadline=0 WHERE id=?1", [id(3)])
        .unwrap();
    assert_eq!(
        ok(call(&fleet, &agent, &request(&id(3))).await)["job"]["reason"],
        "timeout"
    );
    db.execute("UPDATE build_requests SET created=0 WHERE id=?1", [id(3)])
        .unwrap();
    assert_eq!(
        call(&fleet, &agent, &json!({"action":"status","id":id(3)}))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    drop(db);
    fleet.stop().await;
}

#[tokio::test]
async fn readiness_is_scoped_and_a_one_shot_mac_picks_only_its_approved_commit() {
    let mut fleet = Fleet::start("builder-readiness").await;
    let owner = admin(&fleet).await;
    let agent = token(&fleet, &owner, true, "Agent").await;
    let second = token(&fleet, &owner, true, "Other agent").await;
    let mac = token(&fleet, &owner, false, "Mac").await;
    let project = format!("notes@{}", token_id(&fleet, &mac).await);
    let agent_id = token_id(&fleet, &agent).await;
    let check = json!({"action":"check","project":project,"commit":COMMIT});
    assert_eq!(
        ok(call(&fleet, &agent, &check).await),
        json!({"agentId":agent_id,"project":project,"availability":"notSeen"})
    );
    assert_eq!(
        call(&fleet, &mac, &check).await.status,
        StatusCode::FORBIDDEN
    );
    let mut next =
        json!({"action":"next","agent":agent_id,"project":"notes","claim":CLAIM,"commit":COMMIT});
    assert!(ok(call(&fleet, &mac, &next).await)["job"].is_null());
    assert_eq!(
        ok(call(&fleet, &agent, &check).await)["availability"],
        "ready"
    );
    assert_eq!(
        ok(call(&fleet, &second, &check).await)["availability"],
        "notSeen"
    );
    let wrong = "f".repeat(40);
    let other = json!({"action":"check","project":project,"commit":wrong});
    assert_eq!(
        ok(call(&fleet, &agent, &other).await)["availability"],
        "otherRevision"
    );
    fleet.restart().await;
    assert_eq!(
        ok(call(&fleet, &agent, &check).await)["availability"],
        "notSeen"
    );
    let old_id = "e".repeat(32);
    for (id, sha) in [(&*old_id, &*wrong), (ID, COMMIT)] {
        let pending = json!({"action":"request","project":project,"id":id,"commit":sha});
        assert_eq!(
            ok(call(&fleet, &agent, &pending).await)["job"]["state"],
            "queued"
        );
    }
    next["busy"] = json!(true);
    assert!(ok(call(&fleet, &mac, &next).await)["job"].is_null());
    assert_eq!(
        ok(call(&fleet, &agent, &check).await)["availability"],
        "busy"
    );
    next["busy"] = json!(false);
    next["recover"] = json!(true);
    assert!(ok(call(&fleet, &mac, &next).await)["job"].is_null());
    next["recover"] = json!(false);
    assert_eq!(ok(call(&fleet, &mac, &next).await)["job"]["id"], ID);
    next["recover"] = json!(true);
    assert_eq!(ok(call(&fleet, &mac, &next).await)["job"]["id"], ID);
    assert_eq!(
        ok(call(&fleet, &agent, &check).await)["availability"],
        "busy"
    );
    let earlier = json!({"action":"status","id":old_id});
    assert_eq!(
        ok(call(&fleet, &agent, &earlier).await)["job"]["state"],
        "queued"
    );
    let cancel = json!({"action":"cancel","id":ID});
    ok(call(&fleet, &agent, &cancel).await);
    assert_eq!(call(&fleet, &mac, &next).await.status, StatusCode::CONFLICT);
    assert_eq!(
        ok(call(&fleet, &agent, &check).await)["availability"],
        "notSeen"
    );
    fleet.stop().await;
}

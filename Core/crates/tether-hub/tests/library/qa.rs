use super::*;
use std::sync::{Arc, Mutex};
use support::{PageServer, StandIn, eventually};
use tether_hub_link::{DeviceSummary, HostActions, MemberRef, SessionSummary};

struct Mac(Mutex<DeviceSummary>);
#[async_trait::async_trait]
impl HostActions for Mac {
    async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
        panic!("Checking a QA intent must never pair the Mac")
    }
    fn supports_transfer(&self) -> bool {
        true
    }
    async fn devices(&self) -> Vec<DeviceSummary> {
        vec![self.0.lock().unwrap().clone()]
    }
}

const ROUTE: &str = "/api/hosts/worker/qa";
async fn post(fleet: &Fleet, login: &str, body: &Value) -> Answer {
    send(fleet, login, "POST", ROUTE, body.clone()).await
}

fn inspect(member: &Value, build: i64, session: Option<&str>) -> Value {
    json!({"action":"inspect","member":member,"device":"test-device","build":build,"session":session})
}

async fn confirm(fleet: &Fleet, login: &str, target: &Value, clean: bool) -> Value {
    let current = ok(post(fleet, login, target).await);
    let mut fields = target.clone();
    fields["action"] = json!("confirm");
    fields["revision"] = current["revision"].clone();
    fields["clean"] = json!(clean);
    let permit = ok(post(fleet, login, &fields).await);
    assert_eq!(permit["boot"], current["boot"]);
    assert!(
        permit["confirmation"]
            .as_str()
            .is_some_and(|s| s.len() >= 32)
    );
    let retry = post(fleet, login, &fields).await;
    assert_eq!(retry.status, StatusCode::CONFLICT);
    fields.as_object_mut().unwrap().remove("clean");
    fields.as_object_mut().unwrap().remove("revision");
    fields["confirmation"] = permit["confirmation"].clone();
    fields["action"] = json!("install");
    fields
}

fn hold(member: &Value, id: &str) -> SessionSummary {
    SessionSummary {
        id: Some(id.into()),
        member: Some(MemberRef {
            id: member.as_str().unwrap().into(),
            name: "Tester".into(),
        }),
        holder: "member".into(),
        state: "held".into(),
        since: 2,
        until: None,
        installation: None,
        installation_event: None,
    }
}

async fn wait_session(fleet: &Fleet, cookie: &str, id: &str) {
    eventually("host reports selected hold", async || {
        fleet.get("/api/fleet", cookie).await.json()["hosts"][0]["devices"][0]["session"]["id"]
            == id
    })
    .await
}

#[tokio::test]
async fn interrupted_archives_leave_only_the_build_under_review() {
    let mut fleet = Fleet::start("qa-archive").await;
    let owner = admin(&fleet).await;
    let build = add(&fleet, &owner).await;
    let file = format!("/api/v1/builds/{}/file", build["id"]);
    let original = fleet.get(&file, &owner).await;
    assert_eq!(original.status, StatusCode::OK);
    let zip = simulator_bundle();
    for (name, partial) in [
        ("Notes.app.zip", &zip[..zip.len() / 2]),
        ("Notes.tar.gz", &b"\x1f\x8b\x08\x00"[..]),
    ] {
        let reply = upload(
            &fleet,
            &owner,
            "/api/v1/builds",
            multipart(name, partial, &[]),
        )
        .await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{name}");
        assert_eq!(count(&fleet), 1);
        let list = ok(fleet.get("/api/v1/builds", &owner).await);
        assert_eq!(list["total"], 1);
        assert_eq!(list["items"][0]["id"], build["id"]);
        assert_eq!(fleet.get(&file, &owner).await.body, original.body);
    }
    let next = ok(upload(
        &fleet,
        &owner,
        "/api/v1/builds",
        multipart("Notes.app.zip", &zip, &[]),
    )
    .await);
    assert_ne!(next["id"], build["id"]);
    assert_eq!(next["platform"], "ios");
    assert_ne!(next["app_id"], build["app_id"]);
    assert_eq!(count(&fleet), 2);
    fleet.stop().await;
}

#[tokio::test]
async fn qa_install_and_reset_are_granted_once_only_to_the_confirmed_cold_or_resumed_target() {
    for ios in [false, true] {
        let mut fleet = Fleet::start(if ios { "qa-ios" } else { "qa-android" }).await;
        let owner = admin(&fleet).await;
        let user = colleague(&fleet, &owner, "viewer").await;
        let member = fleet.get("/api/fleet", &user).await.json()["member_id"].clone();
        let token = ok(send(
            &fleet,
            &owner,
            "POST",
            "/api/account",
            json!({"action":"token","name":"Worker","host":true,"write":false}),
        )
        .await);
        let key = token["token"].as_str().unwrap();
        let settings = ok(fleet.get("/api/account", &owner).await);
        let mac_id = &settings["tokens"][0]["id"];
        let session = hash("fleet-device:worker/test-device".as_bytes());
        let profile = json!({"mac":mac_id,"tokens":[],"mode":"shared","profiles":[
            {"session_id":session,"model":"Demo","os_version":"26.0","traits":"form=phone","disposable_qa":true}]});
        std::fs::write(
            fleet.state_dir.join("device-pools.json"),
            json!([profile]).to_string(),
        )
        .unwrap();
        fleet.restart().await;
        let page = PageServer::start("worker").await;
        let mut row = StandIn::new("Demo").devices[0].clone();
        row.id = "test-device".into();
        row.model = Some("Demo".into());
        row.state = "shutdown".into();
        if !ios {
            row.kind = "emulator".into();
            row.platform = "Android".into();
        }
        let mac = Arc::new(Mac(Mutex::new(row)));
        let connector = fleet.connect_actions(key, &page, mac.clone(), true).await;
        let one = add(&fleet, &owner).await["id"].as_i64().unwrap();
        let two = ok(upload(
            &fleet,
            &owner,
            "/api/v1/builds",
            multipart("Notes.app.zip", &simulator_bundle(), &[]),
        )
        .await)["id"]
            .as_i64()
            .unwrap();
        let build = if ios { two } else { one };
        let mut target = inspect(&member, build, None);
        eventually("cold selected Mac", async || {
            post(&fleet, &user, &target).await.status == StatusCode::OK
        })
        .await;
        let info = ok(post(&fleet, &user, &target).await);
        let hosts = ok(fleet.get("/api/fleet", &user).await);
        let host = &hosts["hosts"][0];
        assert_eq!(host["id"], "worker");
        assert_eq!(info["hostName"], host["name"]);
        assert_eq!(info["deviceName"], host["devices"][0]["name"]);
        assert_eq!(info["boot"], true);
        assert_eq!(info["installed"], false);
        assert_eq!(info["canClean"], true);
        assert_eq!(ok(post(&fleet, &user, &target).await), info);
        assert_eq!(
            post(&fleet, &owner, &target).await.status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            post(
                &fleet,
                &user,
                &inspect(&member, if ios { one } else { two }, None)
            )
            .await
            .status,
            StatusCode::CONFLICT
        );
        let mut permit = confirm(&fleet, &user, &target, true).await;
        assert!(mac.0.lock().unwrap().session.is_none());
        permit["session"] = json!("one");
        assert_eq!(
            post(&fleet, &user, &permit).await.status,
            StatusCode::TOO_EARLY
        );
        {
            let mut row = mac.0.lock().unwrap();
            row.state = "booted".into();
            row.session = Some(hold(&member, "one"));
        }
        connector.devices_changed();
        wait_session(&fleet, &user, "one").await;
        assert_eq!(
            post(&fleet, &user, &target).await.status,
            StatusCode::CONFLICT
        );
        target["session"] = json!("one");
        let mut reset = permit.clone();
        reset["action"] = json!("reset");
        assert_eq!(
            post(&fleet, &user, &reset).await.status,
            StatusCode::CONFLICT
        );
        let (a, b) = tokio::join!(post(&fleet, &user, &permit), post(&fleet, &user, &permit));
        let (granted, refused) = if a.status == StatusCode::OK {
            (a, b)
        } else {
            (b, a)
        };
        assert_eq!(refused.status, StatusCode::CONFLICT);
        let granted = ok(granted);
        assert_eq!(granted["clean"], true);
        assert_eq!(granted["bundleId"], "com.example.notes");
        let download = fleet
            .get(&format!("/api/v1/builds/{build}/file"), &user)
            .await;
        let digest = ring::digest::digest(&ring::digest::SHA256, &download.body);
        let sha = digest
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        assert_eq!(granted["sha256"], sha);
        assert_eq!(
            post(&fleet, &user, &reset).await.status,
            StatusCode::TOO_EARLY
        );
        {
            let mut row = mac.0.lock().unwrap();
            let current = row.session.as_mut().unwrap();
            current.installation = Some(format!("{build}:{sha}"));
            current.installation_event = Some(1);
        }
        connector.devices_changed();
        eventually("installed receipt", async || {
            ok(post(&fleet, &user, &target).await)["installed"] == true
        })
        .await;
        assert_eq!(
            ok(post(&fleet, &user, &reset).await)["bundleId"],
            "com.example.notes"
        );
        assert_eq!(
            post(&fleet, &user, &reset).await.status,
            StatusCode::CONFLICT
        );
        assert_eq!(
            post(&fleet, &user, &permit).await.status,
            StatusCode::CONFLICT
        );
        // Reading a resumed link only reports the existing install. Reinstallation
        // requires a new explicit confirmation, bound to this exact session.
        let resumed = ok(post(&fleet, &user, &target).await);
        assert_eq!(resumed["boot"], false);
        assert_eq!(resumed["installed"], true);
        // Reinstall of the same archive must wait for a new successful Mac
        // report. The earlier receipt cannot authorize another reset.
        let mut again = confirm(&fleet, &user, &target, true).await;
        assert_eq!(ok(post(&fleet, &user, &again).await)["clean"], true);
        again["action"] = json!("reset");
        assert_eq!(
            post(&fleet, &user, &again).await.status,
            StatusCode::TOO_EARLY
        );
        let listing = fleet.get("/api/fleet", &user).await.json();
        assert!(!listing.to_string().contains("installation_event"));
        mac.0
            .lock()
            .unwrap()
            .session
            .as_mut()
            .unwrap()
            .installation_event = Some(2);
        connector.devices_changed();
        eventually("this reinstall completed", async || {
            match post(&fleet, &user, &again).await.status {
                StatusCode::TOO_EARLY => false,
                StatusCode::OK => true,
                code => panic!("unexpected reset response {code}"),
            }
        })
        .await;
        assert_eq!(
            post(&fleet, &user, &again).await.status,
            StatusCode::CONFLICT
        );
        // A coalesced report that skips a successful install cannot prove
        // that the selected upload is still the one on the device.
        let mut another = confirm(&fleet, &user, &target, true).await;
        assert_eq!(ok(post(&fleet, &user, &another).await)["clean"], true);
        let before = ok(post(&fleet, &user, &target).await);
        mac.0
            .lock()
            .unwrap()
            .session
            .as_mut()
            .unwrap()
            .installation_event = Some(4);
        connector.devices_changed();
        eventually("coalesced install report", async || {
            ok(post(&fleet, &user, &target).await)["revision"] != before["revision"]
        })
        .await;
        another["action"] = json!("reset");
        assert_eq!(
            post(&fleet, &user, &another).await.status,
            StatusCode::CONFLICT
        );
        let next = confirm(&fleet, &user, &target, false).await;
        mac.0.lock().unwrap().session = Some(hold(&member, "two"));
        connector.devices_changed();
        wait_session(&fleet, &user, "two").await;
        assert_eq!(
            post(&fleet, &user, &next).await.status,
            StatusCode::CONFLICT
        );
        let mut changed = next;
        changed["session"] = json!("two");
        assert_eq!(
            post(&fleet, &user, &changed).await.status,
            StatusCode::CONFLICT
        );
        connector.stop().await;
        fleet.stop().await;
    }
}

fn hash(bytes: &[u8]) -> String {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, bytes))
}

#[tokio::test]
async fn a_qa_confirmation_cannot_move_between_browsers_reviews_or_device_reports() {
    let mut fleet = Fleet::start("qa-denials").await;
    let owner = admin(&fleet).await;
    let user = colleague(&fleet, &owner, "viewer").await;
    let other = session(
        send(
            &fleet,
            "",
            "POST",
            "/api/account",
            json!({
                "action":"sign_in","email":"viewer@example.com","password":"correct horse passing"
            }),
        )
        .await,
    );
    let member = fleet.get("/api/fleet", &user).await.json()["member_id"].clone();
    let key = fleet.add_mac("Worker");
    let page = PageServer::start("worker").await;
    let mut row = StandIn::new("Disposable").devices[0].clone();
    row.id = "test-device".into();
    row.platform = "Android".into();
    row.kind = "emulator".into();
    row.session = Some(hold(&member, "live"));
    let mac = Arc::new(Mac(Mutex::new(row)));
    let connector = fleet.connect_actions(&key, &page, mac.clone(), true).await;
    wait_session(&fleet, &user, "live").await;
    let build = add(&fleet, &owner).await["id"].as_i64().unwrap();
    let target = inspect(&member, build, Some("live"));
    let info = ok(post(&fleet, &user, &target).await);
    assert_eq!(info["canClean"], false);
    assert_ne!(
        info["revision"],
        ok(post(&fleet, &other, &target).await)["revision"]
    );
    assert_eq!(
        fleet
            .send(
                "POST",
                ROUTE,
                &[
                    ("origin", "https://other.example"),
                    ("cookie", &user),
                    ("content-type", "application/json")
                ],
                target.to_string()
            )
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let mut extra = target.clone();
    extra["clean"] = json!(false);
    assert_eq!(
        post(&fleet, &user, &extra).await.status,
        StatusCode::BAD_REQUEST
    );
    let mut request = target.clone();
    request["action"] = json!("confirm");
    request["revision"] = info["revision"].clone();
    request["clean"] = json!(true);
    assert_eq!(
        post(&fleet, &user, &request).await.status,
        StatusCode::CONFLICT
    );
    request["clean"] = json!(false);
    assert_eq!(
        post(&fleet, &other, &request).await.status,
        StatusCode::CONFLICT
    );
    let permit = confirm(&fleet, &user, &target, false).await;
    let mut wrong = permit.clone();
    wrong["session"] = json!("previous");
    for (login, fields) in [(&other, &permit), (&user, &wrong)] {
        let denied = post(&fleet, login, fields).await;
        assert_eq!(denied.status, StatusCode::CONFLICT);
        assert!(
            !denied
                .text()
                .contains(permit["confirmation"].as_str().unwrap())
        );
    }
    let reply = ok(post(&fleet, &user, &permit).await);
    assert_eq!(reply["clean"], false);
    let mut reset = permit.clone();
    reset["action"] = json!("reset");
    assert_eq!(
        post(&fleet, &user, &reset).await.status,
        StatusCode::CONFLICT
    );
    // An unknown outcome must be checked manually, never retried.
    assert_eq!(
        post(&fleet, &user, &permit).await.status,
        StatusCode::CONFLICT
    );
    let permit = confirm(&fleet, &user, &target, false).await;
    mac.0.lock().unwrap().session = Some(hold(&json!("other-member"), "different"));
    connector.devices_changed();
    eventually("the holder changed", async || {
        post(&fleet, &user, &target).await.status == StatusCode::CONFLICT
    })
    .await;
    mac.0.lock().unwrap().session = Some(hold(&member, "live"));
    connector.devices_changed();
    wait_session(&fleet, &user, "live").await;
    assert_eq!(
        post(&fleet, &user, &permit).await.status,
        StatusCode::CONFLICT
    );
    let next = confirm(&fleet, &user, &target, false).await;
    connector.stop().await;
    let connector = fleet.connect_actions(&key, &page, mac.clone(), true).await;
    wait_session(&fleet, &user, "live").await;
    assert_eq!(
        post(&fleet, &user, &next).await.status,
        StatusCode::CONFLICT
    );
    let next = confirm(&fleet, &user, &target, false).await;
    ok(send(
        &fleet,
        &owner,
        "PATCH",
        "/api/v1/builds/1",
        json!({"status_label":"Done"}),
    )
    .await);
    assert_eq!(
        post(&fleet, &user, &next).await.status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        post(&fleet, &user, &target).await.status,
        StatusCode::CONFLICT
    );
    let signed_out = fleet
        .send(
            "POST",
            "/api/leave",
            &[("origin", &fleet.origin()), ("cookie", &user)],
            "",
        )
        .await;
    assert!(signed_out.status.is_success());
    assert!(!post(&fleet, &user, &next).await.status.is_success());
    connector.stop().await;
    fleet.stop().await;
}

/// Waits until the hub lists the device in `state`, so every step of a restart is observed.
async fn wait_state(fleet: &Fleet, cookie: &str, state: &str) {
    eventually("host reports the device state", async || {
        fleet.get("/api/fleet", cookie).await.json()["hosts"][0]["devices"][0]["state"] == state
    })
    .await
}

/// A restart from the page (`restart_device`) keeps the hold: the device goes booted, shutdown,
/// booting and booted again. The confirmation given before it is dropped and nothing starts by
/// itself; the same member then confirms, installs and resets the same build again. A device
/// outside a disposable pool gets the install without the clear, before and after.
#[tokio::test]
async fn the_same_build_is_confirmed_installed_and_reset_again_after_a_restart() {
    for pooled in [true, false] {
        let mut fleet = Fleet::start(if pooled {
            "qa-restart-pool"
        } else {
            "qa-restart"
        })
        .await;
        let owner = admin(&fleet).await;
        let user = colleague(&fleet, &owner, "viewer").await;
        let member = fleet.get("/api/fleet", &user).await.json()["member_id"].clone();
        let token = ok(send(
            &fleet,
            &owner,
            "POST",
            "/api/account",
            json!({"action":"token","name":"Worker","host":true,"write":false}),
        )
        .await);
        let key = token["token"].as_str().unwrap().to_owned();
        if pooled {
            let settings = ok(fleet.get("/api/account", &owner).await);
            let mac_id = &settings["tokens"][0]["id"];
            let session = hash("fleet-device:worker/test-device".as_bytes());
            let profile = json!({"mac":mac_id,"tokens":[],"mode":"shared","profiles":[
                {"session_id":session,"model":"Demo","os_version":"26.0","traits":"form=phone","disposable_qa":true}]});
            std::fs::write(
                fleet.state_dir.join("device-pools.json"),
                json!([profile]).to_string(),
            )
            .unwrap();
            fleet.restart().await;
        }
        let page = PageServer::start("worker").await;
        let mut row = StandIn::new("Demo").devices[0].clone();
        row.id = "test-device".into();
        row.model = Some("Demo".into());
        row.state = "booted".into();
        row.session = Some(hold(&member, "one"));
        let mac = Arc::new(Mac(Mutex::new(row)));
        let connector = fleet.connect_actions(&key, &page, mac.clone(), true).await;
        add(&fleet, &owner).await;
        let build = ok(upload(
            &fleet,
            &owner,
            "/api/v1/builds",
            multipart("Notes.app.zip", &simulator_bundle(), &[]),
        )
        .await)["id"]
            .as_i64()
            .unwrap();
        wait_session(&fleet, &user, "one").await;
        let target = inspect(&member, build, Some("one"));
        eventually("the build can be checked", async || {
            post(&fleet, &user, &target).await.status == StatusCode::OK
        })
        .await;
        let info = ok(post(&fleet, &user, &target).await);
        assert_eq!(info["canClean"], pooled);
        assert_eq!(info["installed"], false);
        let digest = {
            let download = fleet
                .get(&format!("/api/v1/builds/{build}/file"), &user)
                .await;
            ring::digest::digest(&ring::digest::SHA256, &download.body)
                .as_ref()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        };
        let mut events: u64 = 0;
        // The browser installs what the hub granted and the Mac reports one new installation.
        let installed = async |events: &mut u64| {
            *events += 1;
            let current = *events;
            {
                let mut row = mac.0.lock().unwrap();
                let session = row.session.as_mut().unwrap();
                session.installation = Some(format!("{build}:{digest}"));
                session.installation_event = Some(current);
            }
            connector.devices_changed();
            eventually("installed receipt", async || {
                ok(post(&fleet, &user, &target).await)["installed"] == true
            })
            .await;
        };
        // One full round: confirm, install, and on a disposable device reset.
        let round = async |events: &mut u64| {
            let permit = confirm(&fleet, &user, &target, pooled).await;
            let granted = ok(post(&fleet, &user, &permit).await);
            assert_eq!(granted["clean"], pooled);
            assert_eq!(granted["bundleId"], "com.example.notes");
            installed(events).await;
            let mut reset = permit.clone();
            reset["action"] = json!("reset");
            if pooled {
                eventually("the reset is granted", async || {
                    match post(&fleet, &user, &reset).await.status {
                        StatusCode::TOO_EARLY => false,
                        StatusCode::OK => true,
                        code => panic!("unexpected reset response {code}"),
                    }
                })
                .await;
            }
            // Used once: neither step is granted again.
            assert_eq!(
                post(&fleet, &user, &reset).await.status,
                StatusCode::CONFLICT
            );
            assert_eq!(
                post(&fleet, &user, &permit).await.status,
                StatusCode::CONFLICT
            );
        };
        round(&mut events).await;

        // A confirmation is open when the page restarts the device.
        let pending = confirm(&fleet, &user, &target, pooled).await;
        for state in ["shutdown", "booting", "booted"] {
            mac.0.lock().unwrap().state = state.into();
            connector.devices_changed();
            wait_state(&fleet, &user, state).await;
        }
        wait_session(&fleet, &user, "one").await;
        // The earlier confirmation was dropped with the shutdown and grants nothing now.
        assert_eq!(
            post(&fleet, &user, &pending).await.status,
            StatusCode::CONFLICT
        );
        let mut stale_reset = pending.clone();
        stale_reset["action"] = json!("reset");
        assert_eq!(
            post(&fleet, &user, &stale_reset).await.status,
            StatusCode::CONFLICT
        );
        // Nothing started by itself: the device still has exactly the one installation.
        assert_eq!(
            mac.0
                .lock()
                .unwrap()
                .session
                .as_ref()
                .unwrap()
                .installation_event,
            Some(events)
        );
        let resumed = ok(post(&fleet, &user, &target).await);
        assert_eq!(resumed["boot"], false);
        assert_eq!(resumed["installed"], true);
        assert_eq!(resumed["canClean"], pooled);

        // The same member installs and resets the same build again.
        round(&mut events).await;
        connector.stop().await;
        fleet.stop().await;
    }
}

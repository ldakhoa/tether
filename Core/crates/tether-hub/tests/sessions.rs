//! One person per device across the link: the hub names members to Macs that keep sessions,
//! shows who holds each device, sets the fleet's grace period and ends the sessions of removed
//! invites; Macs and hubs from before sessions keep working with each other.

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use http::StatusCode;
use support::*;
use tether_hub::admin;
use tether_hub_link::connector::FleetAdmission;
use tether_hub_link::protocol::{
    CONTROL_PATH, HOLDER_AGENT, HOLDER_LOCAL, HOLDER_MEMBER, PROTOCOL_VERSION, SESSION_HELD,
    SESSION_WAITING,
};
use tether_hub_link::{DeviceSummary, HostActions, MemberRef, SessionSummary};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{WebSocketStream, client_async};

/// A Mac that keeps sessions, with devices a test sets, recording what the hub asks of it.
#[derive(Default)]
struct SessionMac {
    transfer: bool,
    confirmation: bool,
    live_grace: bool,
    devices: Mutex<Vec<DeviceSummary>>,
    pairings: Mutex<Vec<Option<MemberRef>>>,
    graces: Mutex<Vec<Duration>>,
    member_lists: Mutex<Vec<Vec<String>>>,
    admissions: Mutex<Vec<FleetAdmission>>,
    ends: Mutex<Vec<(String, String)>>,
}

#[async_trait::async_trait]
impl HostActions for SessionMac {
    fn supports_transfer(&self) -> bool {
        self.transfer
    }
    fn supports_confirmation(&self) -> bool {
        self.confirmation
    }
    fn supports_disconnect_grace(&self) -> bool {
        self.live_grace
    }
    async fn start_pairing(&self, _: &str, member: Option<MemberRef>) -> Result<String, String> {
        self.pairings.lock().unwrap().push(member);
        Ok("123456".into())
    }
    async fn devices(&self) -> Vec<DeviceSummary> {
        self.devices.lock().unwrap().clone()
    }
    async fn session_grace(&self, grace: Duration) {
        self.graces.lock().unwrap().push(grace);
    }
    async fn members(&self, members: Vec<String>, administrators: Vec<String>) {
        assert!(administrators.is_empty());
        self.member_lists.lock().unwrap().push(members);
    }
    async fn admission(&self, settings: FleetAdmission) {
        self.admissions.lock().unwrap().push(settings);
    }
    /// Ends the session only when `member` holds `device`, as a Mac does.
    async fn end_session(&self, member: &str, device: &str) -> Result<(), String> {
        self.ends
            .lock()
            .unwrap()
            .push((member.to_owned(), device.to_owned()));
        let mut devices = self.devices.lock().unwrap();
        let held = devices.iter_mut().find(|candidate| {
            candidate.id == device
                && candidate
                    .session
                    .as_ref()
                    .and_then(|session| session.member.as_ref())
                    .is_some_and(|holder| holder.id == member)
        });
        match held {
            Some(device) => {
                device.session = None;
                Ok(())
            }
            None => Err("That session is not yours to end.".into()),
        }
    }
}

fn device(number: u32, name: &str, session: Option<SessionSummary>) -> DeviceSummary {
    DeviceSummary {
        id: format!("00000000-0000-0000-0000-00000000A00{number}"),
        name: name.into(),
        kind: "simulator".into(),
        platform: "iOS".into(),
        os_version: None,
        worker_image: None,
        service_tier: None,
        capabilities: Default::default(),
        state: "booted".into(),
        session,
        start: None,
        model: None,
        unavailable_reason: None,
        lab: None,
        tags: Vec::new(),
        traits: Default::default(),
    }
}

fn session(holder: &str, member: Option<MemberRef>, until: Option<i64>) -> SessionSummary {
    SessionSummary {
        installation: None,
        installation_event: None,
        id: None,
        state: if until.is_some() {
            SESSION_WAITING
        } else {
            SESSION_HELD
        }
        .into(),
        holder: holder.into(),
        member,
        since: 1_800_000_000,
        until,
    }
}

async fn join_with(fleet: &Fleet, secret: &str) -> String {
    let response = fleet
        .send(
            "POST",
            "/api/join",
            &[
                ("origin", &fleet.origin()),
                ("content-type", "application/json"),
            ],
            format!(r#"{{"secret":"{secret}"}}"#),
        )
        .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text());
    let cookie = response.header("set-cookie").unwrap();
    cookie.split(';').next().unwrap().to_owned()
}

#[tokio::test]
async fn names_members_to_a_mac_and_shows_who_holds_each_device() {
    let fleet = Fleet::start_with_grace("sessions", Duration::from_secs(90)).await;
    let (_, other_secret) = admin::add_invite(&fleet.state, "Other team").unwrap();
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let mac = Arc::new(SessionMac::default());
    let connector = fleet
        .connect_actions(&token, &page, mac.clone(), true)
        .await;

    // The fleet's grace and its two members reach the Mac with the welcome.
    eventually("the grace and the members arrive", async || {
        !mac.graces.lock().unwrap().is_empty() && !mac.member_lists.lock().unwrap().is_empty()
    })
    .await;
    assert_eq!(*mac.graces.lock().unwrap(), [Duration::from_secs(90)]);
    assert_eq!(mac.member_lists.lock().unwrap()[0].len(), 2);

    let cookie = fleet.join().await;
    let other_cookie = join_with(&fleet, &other_secret).await;
    let me = fleet.get("/api/fleet", &cookie).await.json();
    let other = fleet.get("/api/fleet", &other_cookie).await.json();
    let my_id = me["member_id"].as_str().unwrap().to_owned();
    let other_id = other["member_id"].as_str().unwrap().to_owned();
    assert_ne!(my_id, other_id);
    assert!(mac.member_lists.lock().unwrap()[0].contains(&my_id));
    assert_eq!(me["hosts"][0]["sessions"], true);
    assert_eq!(me["session_grace_seconds"], 90);

    // A pairing request names the member, by the id the page knows them by.
    let code = fleet
        .send(
            "POST",
            "/api/hosts/studio-mac/pairing",
            &[("cookie", &cookie), ("origin", &fleet.origin())],
            r#"{"browser":"Chrome on Mac"}"#,
        )
        .await;
    assert_eq!(code.status, StatusCode::OK, "{}", code.text());
    assert_eq!(
        *mac.pairings.lock().unwrap(),
        [Some(MemberRef {
            id: my_id.clone(),
            name: "Test team".into()
        })]
    );

    // The Mac says who holds what; the hub names members as it names them now.
    *mac.devices.lock().unwrap() = vec![
        device(
            1,
            "Test iPhone",
            Some(session(
                HOLDER_MEMBER,
                Some(MemberRef {
                    id: my_id.clone(),
                    name: "The name at pairing".into(),
                }),
                None,
            )),
        ),
        device(
            2,
            "Test iPad",
            Some(session(HOLDER_LOCAL, None, Some(1_800_000_300))),
        ),
        device(3, "Test Watch", Some(session(HOLDER_AGENT, None, None))),
        device(4, "Spare iPhone", None),
    ];
    connector.devices_changed();
    eventually("the sessions are listed", async || {
        let hosts = fleet.get("/api/fleet", &other_cookie).await.json()["hosts"].clone();
        hosts[0]["devices"][0]["session"].is_object()
    })
    .await;
    let host = fleet.get("/api/fleet", &other_cookie).await.json()["hosts"][0].clone();
    let devices = &host["devices"];
    assert_eq!(devices[0]["session"]["member"]["name"], "Test team");
    assert_eq!(devices[0]["session"]["member"]["id"], my_id.as_str());
    assert_eq!(devices[1]["session"]["state"], "waiting");
    assert_eq!(devices[1]["session"]["until"], 1_800_000_300);
    assert_eq!(devices[1]["session"]["holder"], "local");
    assert!(devices[1]["session"].get("member").is_none());
    assert_eq!(devices[2]["session"]["holder"], "agent");
    assert!(devices[3].get("session").is_none());
    // Only the device nobody holds is free, running or not.
    assert_eq!((&host["free"], &host["total"]), (&1.into(), &4.into()));

    // `status` shows the same, and the fleet's grace.
    let settings = tether_hub::command::Settings::for_folder(fleet.state_dir.clone());
    let mut out = Vec::new();
    tether_hub::command::run(
        &tether_hub::command::Command::Status { json: true },
        &settings,
        "tether-hub",
        &mut out,
    )
    .await
    .unwrap();
    let status: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(status["hub"]["session_grace_seconds"], 90);
    assert_eq!(
        status["hosts"][0]["devices"][0]["session"]["member"]["name"],
        "Test team"
    );
    let mut out = Vec::new();
    tether_hub::command::run(
        &tether_hub::command::Command::Status { json: false },
        &settings,
        "tether-hub",
        &mut out,
    )
    .await
    .unwrap();
    let table = String::from_utf8(out).unwrap();
    assert!(table.contains("Test team, for "), "{table}");
    assert!(table.contains("someone at that Mac"), "{table}");

    // Removing an invite tells the Mac, which ends that member's sessions.
    admin::remove_invite(&fleet.state, "Test team").unwrap();
    eventually(
        "the Mac hears the members without the removed one",
        async || {
            mac.member_lists
                .lock()
                .unwrap()
                .last()
                .is_some_and(|members| members == std::slice::from_ref(&other_id))
        },
    )
    .await;
    connector.stop().await;
}

async fn dial(fleet: &Fleet, token: &str) -> WebSocketStream<TcpStream> {
    let stream = TcpStream::connect(fleet.address).await.unwrap();
    let mut request = format!("ws://{}{CONTROL_PATH}", fleet.host())
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    client_async(request, stream).await.unwrap().0
}

async fn next_text(control: &mut WebSocketStream<TcpStream>) -> serde_json::Value {
    loop {
        match tokio::time::timeout(WAIT, control.next()).await.unwrap() {
            Some(Ok(Message::Text(text))) => return serde_json::from_str(&text).unwrap(),
            Some(Ok(_)) => {}
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn leaving_during_pairing_rejects_the_old_code_and_releases_the_turn() {
    let fleet = Fleet::start("leave-during-pairing").await;
    let token = fleet.add_mac("Studio Mac");
    let mut control = dial(&fleet, &token).await;
    let hello = serde_json::json!({"type": "hello", "protocol": PROTOCOL_VERSION, "tether_version": "0.3.1"});
    control
        .send(Message::Text(hello.to_string().into()))
        .await
        .unwrap();
    assert_eq!(next_text(&mut control).await["type"], "welcome");
    let pair = |cookie: String| {
        let view = Fleet::view(fleet.address);
        let origin = fleet.origin();
        tokio::spawn(async move {
            view.send(
                "POST",
                "/api/hosts/studio-mac/pairing",
                &[("cookie", &cookie), ("origin", &origin)],
                "{}",
            )
            .await
        })
    };
    let cookie = fleet.join().await;
    let former = pair(cookie.clone());
    let old = next_text(&mut control).await;
    assert_eq!(old["type"], "start_pairing");
    let left = fleet
        .send(
            "POST",
            "/api/leave",
            &[("cookie", &cookie), ("origin", &fleet.origin())],
            "{}",
        )
        .await;
    assert_eq!(left.status, StatusCode::OK);
    let result = tokio::time::timeout(Duration::from_secs(5), former)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.status, StatusCode::UNAUTHORIZED);
    let current = pair(fleet.join().await);
    let new = next_text(&mut control).await;
    assert_eq!(new["type"], "start_pairing");
    assert_ne!(old["request"], new["request"]);
    for (request, code) in [(old, "111111"), (new, "222222")] {
        let answer =
            serde_json::json!({"type":"pairing_code", "request":request["request"], "code":code});
        control
            .send(Message::Text(answer.to_string().into()))
            .await
            .unwrap();
    }
    let result = current.await.unwrap();
    assert_eq!(result.status, StatusCode::OK);
    assert_eq!(result.json()["code"], "222222");
}

#[tokio::test]
async fn shows_no_sessions_for_a_mac_from_before_them() {
    let fleet = Fleet::start_with_grace("old-mac-sessions", Duration::from_secs(90)).await;
    let token = fleet.add_mac("Studio Mac");
    let cookie = fleet.join().await;

    // A Mac from before sessions: its hello lists nothing.
    let mut control = dial(&fleet, &token).await;
    let hello = serde_json::json!({"type": "hello", "protocol": PROTOCOL_VERSION, "tether_version": "0.3.1"});
    control
        .send(Message::Text(hello.to_string().into()))
        .await
        .unwrap();
    let welcome = next_text(&mut control).await;
    assert_eq!(welcome["type"], "welcome");
    assert_eq!(
        welcome["features"],
        serde_json::json!(["load", "sessions", "admission"])
    );
    assert_eq!(welcome["session_grace_seconds"], 90);
    assert_eq!(welcome["load_limit_percent"], 80);

    // Whatever it says about sessions is not shown.
    let devices = serde_json::json!({"type": "devices", "devices": [
        {"id": "00000000-0000-0000-0000-00000000A001", "name": "Test iPhone", "kind": "simulator",
         "platform": "iOS", "state": "booted",
         "session": {"state": "held", "holder": "agent", "since": 1_800_000_000}}
    ]});
    control
        .send(Message::Text(devices.to_string().into()))
        .await
        .unwrap();
    eventually("the device is listed", async || {
        fleet.get("/api/fleet", &cookie).await.json()["hosts"][0]["devices"][0]["name"]
            == "Test iPhone"
    })
    .await;
    let host = fleet.get("/api/fleet", &cookie).await.json()["hosts"][0].clone();
    assert_eq!(host["sessions"], false);
    assert!(host["devices"][0].get("session").is_none(), "{host}");

    // It gets no member list: the first message after the welcome is the pairing request, and
    // that request names the member, which an old Mac ignores.
    let view = Fleet::view(fleet.address);
    let origin = fleet.origin();
    let cookie_for_pairing = cookie.clone();
    let pairing = tokio::spawn(async move {
        view.send(
            "POST",
            "/api/hosts/studio-mac/pairing",
            &[("cookie", &cookie_for_pairing), ("origin", &origin)],
            r#"{"browser":"Chrome on Mac"}"#,
        )
        .await
    });
    let request = next_text(&mut control).await;
    assert_eq!(request["type"], "start_pairing");
    assert_eq!(request["member"]["name"], "Test team");
    let answer = serde_json::json!({"type": "pairing_code", "request": request["request"], "code": "123456"});
    control
        .send(Message::Text(answer.to_string().into()))
        .await
        .unwrap();
    let pairing = pairing.await.unwrap();
    assert_eq!(pairing.status, StatusCode::OK, "{}", pairing.text());
}

fn end_request(fleet: &Fleet, cookie: &str, device: &str) -> impl Future<Output = Answer> + use<> {
    let view = Fleet::view(fleet.address);
    let origin = fleet.origin();
    let cookie = cookie.to_owned();
    let body = serde_json::json!({ "device": device }).to_string();
    async move {
        view.send(
            "POST",
            "/api/hosts/studio-mac/end-session",
            &[("cookie", &cookie), ("origin", &origin)],
            body,
        )
        .await
    }
}

#[tokio::test]
async fn never_dispatches_an_ambiguous_device_only_end() {
    let fleet = Fleet::start("stale-session-end").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let cookie = fleet.join().await;
    let member = MemberRef {
        id: fleet.get("/api/fleet", &cookie).await.json()["member_id"]
            .as_str()
            .unwrap()
            .to_owned(),
        name: "Test team".into(),
    };
    let own = session(HOLDER_MEMBER, Some(member), None);
    let phone = device(1, "Phone", Some(own.clone()));
    for mac in [
        SessionMac {
            transfer: true,
            ..Default::default()
        },
        SessionMac {
            confirmation: true,
            ..Default::default()
        },
        SessionMac {
            live_grace: true,
            ..Default::default()
        },
        SessionMac::default(),
    ] {
        let mac = Arc::new(mac);
        let mut exact = own.clone();
        exact.id = Some("previous".into());
        // Even before the first exact report, modern links cannot fall back to
        // device-only ends. Older links are identified once they report an ID.
        let mut devices = vec![phone.clone(), device(2, "Free", None)];
        if !mac.transfer && !mac.confirmation && !mac.live_grace {
            devices.push(device(3, "Tablet", Some(exact.clone())));
        }
        *mac.devices.lock().unwrap() = devices;
        let connector = fleet
            .connect_actions(&token, &page, mac.clone(), true)
            .await;
        let listed =
            async || fleet.get("/api/fleet", &cookie).await.json()["hosts"][0]["devices"].clone();
        eventually("initial holds arrive", async || {
            listed().await[0]["name"] == "Phone"
        })
        .await;
        let refused = async |id: &str| {
            let response = end_request(&fleet, &cookie, id).await;
            assert_eq!(response.status, StatusCode::CONFLICT, "{}", response.text());
            assert!(
                mac.ends.lock().unwrap().is_empty(),
                "device-only end reached the Mac for {id}"
            );
        };
        refused("missing").await;
        refused(&device(2, "Free", None).id).await;
        refused(&phone.id).await;
        *mac.devices.lock().unwrap() = vec![device(1, "Replacement", Some(own.clone()))];
        connector.devices_changed();
        eventually("replacement hold arrives", async || {
            listed().await[0]["name"] == "Replacement"
        })
        .await;
        refused(&phone.id).await;
        connector.stop().await;
    }
}

#[tokio::test]
async fn ends_a_members_own_session_on_the_mac_and_no_one_elses() {
    let fleet = Fleet::start_with_grace("end-session", Duration::from_secs(90)).await;
    let (_, other_secret) = admin::add_invite(&fleet.state, "Other team").unwrap();
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let mac = Arc::new(SessionMac::default());
    let connector = fleet
        .connect_actions(&token, &page, mac.clone(), true)
        .await;
    // The fleet's limit reaches a Mac that applies it, with the grace.
    eventually("the limits arrive", async || {
        !mac.admissions.lock().unwrap().is_empty()
    })
    .await;
    assert_eq!(
        *mac.admissions.lock().unwrap(),
        [FleetAdmission {
            load_limit_percent: Some(80),
            agent_devices: None
        }]
    );

    let cookie = fleet.join().await;
    let other_cookie = join_with(&fleet, &other_secret).await;
    let my_id = fleet.get("/api/fleet", &cookie).await.json()["member_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let waiting = |id: &str| {
        Some(session(
            HOLDER_MEMBER,
            Some(MemberRef {
                id: id.to_owned(),
                name: "Test team".into(),
            }),
            Some(1_800_000_300),
        ))
    };
    *mac.devices.lock().unwrap() = vec![device(1, "Test iPhone", waiting(&my_id))];
    connector.devices_changed();
    eventually("the session is listed", async || {
        fleet.get("/api/fleet", &cookie).await.json()["hosts"][0]["devices"][0]["session"]
            .is_object()
    })
    .await;
    let host = fleet.get("/api/fleet", &cookie).await.json()["hosts"][0].clone();
    assert_eq!(host["ends_sessions"], true);
    assert_eq!(host["admission"], true);
    assert_eq!(host["load_limit"], 80);

    // The hub refuses a device-only end from anyone except the reported owner.
    let refused = end_request(
        &fleet,
        &other_cookie,
        "00000000-0000-0000-0000-00000000A001",
    )
    .await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.text());
    assert!(mac.ends.lock().unwrap().is_empty());
    assert!(mac.devices.lock().unwrap()[0].session.is_some());

    // Without a cookie, or from another origin, nothing reaches the Mac.
    let anonymous = end_request(&fleet, "", "00000000-0000-0000-0000-00000000A001").await;
    assert_eq!(
        anonymous.status,
        StatusCode::UNAUTHORIZED,
        "{}",
        anonymous.text()
    );
    let foreign = fleet
        .send(
            "POST",
            "/api/hosts/studio-mac/end-session",
            &[("cookie", &cookie), ("origin", "https://example.com")],
            r#"{"device":"00000000-0000-0000-0000-00000000A001"}"#,
        )
        .await;
    assert_eq!(foreign.status, StatusCode::FORBIDDEN);
    assert!(mac.ends.lock().unwrap().is_empty());

    // The member who holds it ends it.
    let ended = end_request(&fleet, &cookie, "00000000-0000-0000-0000-00000000A001").await;
    assert_eq!(ended.status, StatusCode::OK, "{}", ended.text());
    assert_eq!(
        mac.ends.lock().unwrap().last().unwrap(),
        &(
            my_id.clone(),
            "00000000-0000-0000-0000-00000000A001".to_owned()
        )
    );
    assert!(mac.devices.lock().unwrap()[0].session.is_none());
    connector.stop().await;
}

#[tokio::test]
async fn shows_which_mac_is_over_the_limit_and_asks_an_old_one_for_nothing_new() {
    let fleet = Fleet::start_with_grace("over-limit", Duration::from_secs(90)).await;
    let new_token = fleet.add_mac("Studio Mac");
    let old_token = fleet.add_mac("Old Mac");
    let cookie = fleet.join().await;
    let load = |cpu: f64, memory: f64, starting: bool| {
        serde_json::json!({"type": "load", "cpu_percent": cpu, "memory_percent": memory,
            "memory_total_bytes": 17_179_869_184u64, "starting_device": starting})
        .to_string()
    };
    let owner = fleet.get("/api/fleet", &cookie).await.json()["member_id"].clone();
    let waiting_device = serde_json::json!({"type": "devices", "devices": [
        {"id": "00000000-0000-0000-0000-00000000A001", "name": "Test iPhone", "kind": "simulator",
         "platform": "iOS", "state": "booting",
         "session": {"state":"held", "holder":"member", "since":1_800_000_000,
                     "member":{"id":owner, "name":"Test team"}},
         "start": {"reason": "another_starting", "until": 1_800_000_060}}
    ]})
    .to_string();

    // A Mac that applies the limit, and one from before it that keeps sessions.
    let mut new_mac = dial(&fleet, &new_token).await;
    let hello = serde_json::json!({"type": "hello", "protocol": PROTOCOL_VERSION,
        "tether_version": "0.4.0", "features": ["sessions", "admission", "end_session"]});
    new_mac
        .send(Message::Text(hello.to_string().into()))
        .await
        .unwrap();
    assert_eq!(next_text(&mut new_mac).await["type"], "welcome");
    let mut old_mac = dial(&fleet, &old_token).await;
    let hello = serde_json::json!({"type": "hello", "protocol": PROTOCOL_VERSION,
        "tether_version": "0.3.1", "features": ["sessions"]});
    old_mac
        .send(Message::Text(hello.to_string().into()))
        .await
        .unwrap();
    assert_eq!(next_text(&mut old_mac).await["type"], "welcome");
    for control in [&mut new_mac, &mut old_mac] {
        for message in [load(95.0, 50.0, false), waiting_device.clone()] {
            control.send(Message::Text(message.into())).await.unwrap();
        }
    }
    let hosts = async || fleet.get("/api/fleet", &cookie).await.json()["hosts"].clone();
    eventually("both Macs report", async || {
        let hosts = hosts().await;
        hosts[0]["load"].is_object()
            && hosts[1]["load"].is_object()
            && hosts[0]["devices"][0].is_object()
            && hosts[1]["devices"][0].is_object()
    })
    .await;
    let listed = hosts().await;
    let (new, old) = (&listed[0], &listed[1]);
    assert_eq!(new["name"], "Studio Mac");
    assert_eq!(
        new["overload"],
        serde_json::json!({"cpu": true, "memory": false})
    );
    assert_eq!(new["devices"][0]["start"]["reason"], "another_starting");
    // The old Mac does not apply the limit, so it is not shown over it, and what it says about
    // starts is not passed on.
    assert_eq!(old["admission"], false);
    assert!(old["overload"].is_null(), "{old}");
    assert!(old["load_limit"].is_null(), "{old}");
    assert!(old["devices"][0].get("start").is_none(), "{old}");
    assert_eq!(old["ends_sessions"], false);

    // The processor does not count while a device starts; memory does.
    new_mac
        .send(Message::Text(load(95.0, 50.0, true).into()))
        .await
        .unwrap();
    eventually("the start is seen", async || {
        hosts().await[0]["overload"].is_null()
    })
    .await;
    new_mac
        .send(Message::Text(load(95.0, 90.0, true).into()))
        .await
        .unwrap();
    eventually("memory over the limit is seen", async || {
        hosts().await[0]["overload"] == serde_json::json!({"cpu": false, "memory": true})
    })
    .await;

    // Ending a session on the old Mac is refused by the hub, which never asks it.
    let view = Fleet::view(fleet.address);
    let origin = fleet.origin();
    let old_end = view
        .send(
            "POST",
            "/api/hosts/old-mac/end-session",
            &[("cookie", &cookie), ("origin", &origin)],
            r#"{"device":"00000000-0000-0000-0000-00000000A001"}"#,
        )
        .await;
    assert_eq!(old_end.status, StatusCode::CONFLICT);
    assert!(
        old_end.text().contains("older Tether"),
        "{}",
        old_end.text()
    );

    // The new Mac is asked, and its refusal reaches the member.
    let new_end = tokio::spawn(end_request(
        &fleet,
        &cookie,
        "00000000-0000-0000-0000-00000000A001",
    ));
    // (The member list came first, after the welcome.)
    let asked = loop {
        let message = next_text(&mut new_mac).await;
        if message["type"] != "members" {
            break message;
        }
    };
    assert_eq!(asked["type"], "end_session");
    assert!(asked.get("target").is_none());
    assert_eq!(asked["device"], "00000000-0000-0000-0000-00000000A001");
    let answer = serde_json::json!({"type": "session_end_answer", "request": asked["request"],
        "ended": false, "reason": "That session is not yours to end."});
    new_mac
        .send(Message::Text(answer.to_string().into()))
        .await
        .unwrap();
    let new_end = new_end.await.unwrap();
    assert_eq!(new_end.status, StatusCode::CONFLICT);
    assert!(new_end.text().contains("not yours"), "{}", new_end.text());
    drop(old_mac);
}

#[tokio::test]
async fn a_device_started_or_quit_outside_tether_is_listed_at_the_links_next_check() {
    use tether_hub_link::connector::{Connector, ConnectorConfig, DEVICE_POLL_INTERVAL};
    let fleet = Fleet::start("outside-changes").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let mac = Arc::new(SessionMac::default());
    // The hub link's own interval, as a program that is told of no change keeps it.
    let config = ConnectorConfig::new(fleet.origin(), &token, page.address);
    let _connector = Connector::start(config, mac.clone()).unwrap();
    let cookie = fleet.join().await;
    let listed = async || {
        fleet.get("/api/fleet", &cookie).await.json()["hosts"][0]["devices"]
            .as_array()
            .map_or(0, Vec::len)
    };
    eventually("the Mac connects", async || {
        fleet.get("/api/fleet", &cookie).await.json()["hosts"][0]["connected"] == true
    })
    .await;

    // Nothing tells the link: someone starts a simulator, and later quits it.
    for (devices, count) in [(vec![device(1, "Test iPhone", None)], 1), (Vec::new(), 0)] {
        let changed = std::time::Instant::now();
        *mac.devices.lock().unwrap() = devices;
        eventually("the change is listed", async || listed().await == count).await;
        assert!(
            changed.elapsed() < DEVICE_POLL_INTERVAL + Duration::from_secs(10),
            "{:?}",
            changed.elapsed()
        );
    }
}

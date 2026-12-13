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
    devices: Mutex<Vec<DeviceSummary>>,
    pairings: Mutex<Vec<Option<MemberRef>>>,
    graces: Mutex<Vec<Duration>>,
    member_lists: Mutex<Vec<Vec<String>>>,
}

#[async_trait::async_trait]
impl HostActions for SessionMac {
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
    async fn members(&self, members: Vec<String>) {
        self.member_lists.lock().unwrap().push(members);
    }
}

fn device(number: u32, name: &str, session: Option<SessionSummary>) -> DeviceSummary {
    DeviceSummary {
        id: format!("00000000-0000-0000-0000-00000000A00{number}"),
        name: name.into(),
        kind: "simulator".into(),
        platform: "iOS".into(),
        os_version: None,
        state: "booted".into(),
        session,
    }
}

fn session(holder: &str, member: Option<MemberRef>, until: Option<i64>) -> SessionSummary {
    SessionSummary {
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
    let settings = tether_hub::command::Settings {
        state_dir: Some(fleet.state_dir.clone()),
        ..Default::default()
    };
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
    assert_eq!(welcome["features"], serde_json::json!(["load", "sessions"]));
    assert_eq!(welcome["session_grace_seconds"], 90);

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

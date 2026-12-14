//! One person per device, as agents meet it: an agent connection's calls on a device ask the
//! host's device sessions first, `release_device` gives a device back, and a session that does not
//! keep to them (a paired browser's) is never asked. Against a fake, and once over the socket.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use serde_json::{Value, json};
use tether_core::device_holds::fake::FakeDeviceHolds;
use tether_core::model::DeviceState;
use tether_core::server::AgentServer;
use tether_core::server::socket::scratch_socket_path;
use tether_core::tools::{Tool, ToolFailure};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

fn agent(holds: &Arc<FakeDeviceHolds>) -> Harness {
    let holds = holds.clone();
    let h = Harness::with(vec![], move |t| t.holds = Some(holds));
    h.session.keep_to_device_holds();
    h
}

#[tokio::test]
async fn release_device_is_offered_only_where_sessions_are_kept() {
    let without = Harness::new(vec![]);
    assert!(!without.host.offers(Tool::ReleaseDevice));
    assert!(
        !without
            .session
            .offered_tools()
            .await
            .contains(&Tool::ReleaseDevice)
    );
    let with = agent(&Arc::new(FakeDeviceHolds::default()));
    assert!(
        with.session
            .offered_tools()
            .await
            .contains(&Tool::ReleaseDevice)
    );
}

#[tokio::test]
async fn an_agents_call_on_a_free_device_takes_it_and_one_on_a_persons_device_is_refused() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let h = agent(&holds);
    h.text("screenshot", json!({"device": "FAKE-IPHONE"})).await;
    assert!(holds.held_by_agents.lock().unwrap().contains("FAKE-IPHONE"));

    holds.hold_for_person("FAKE-IPAD");
    let refused = h
        .call("boot_device", json!({"device": "FAKE-IPAD"}))
        .await
        .unwrap_err();
    assert!(
        matches!(&refused, ToolFailure::Failed(m) if m.contains("in use by") && m.contains("another device")),
        "{refused:?}"
    );
    // Refused before anything reached the device, and the activity list says why.
    let ipad = h
        .host
        .registry
        .devices(true)
        .await
        .into_iter()
        .find(|device| device.id == "FAKE-IPAD")
        .unwrap();
    assert_eq!(ipad.state, DeviceState::Shutdown);
    let finished = h.feed.finished();
    let last = finished.last().unwrap();
    assert_eq!(last.device_id.as_deref(), Some("FAKE-IPAD"));
    assert!(format!("{:?}", last.outcome).contains("in use by"));

    // A call with no device asks nothing.
    let before = holds.calls.lock().unwrap().len();
    h.text("list_devices", json!({})).await;
    assert_eq!(holds.calls.lock().unwrap().len(), before);
}

#[tokio::test]
async fn release_device_gives_the_device_back_without_taking_it_first() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let h = agent(&holds);
    h.text("screenshot", json!({"device": "FAKE-IPHONE"})).await;
    let calls = holds.calls.lock().unwrap().len();

    let text = h
        .text("release_device", json!({"device": "FAKE-IPHONE"}))
        .await;
    assert_eq!(text, "Released Fake iPhone: anyone can use it now.");
    assert!(holds.held_by_agents.lock().unwrap().is_empty());
    assert_eq!(holds.calls.lock().unwrap().len(), calls);

    let again = h
        .text("release_device", json!({"device": "FAKE-IPHONE"}))
        .await;
    assert_eq!(
        again,
        "The agents did not hold Fake iPhone; nothing changed."
    );
    // A person's device is not the agents' to give away.
    holds.hold_for_person("FAKE-IPAD");
    let theirs = h
        .text("release_device", json!({"device": "FAKE-IPAD"}))
        .await;
    assert!(theirs.starts_with("The agents did not hold"), "{theirs}");
    assert!(holds.held_by_person.lock().unwrap().contains("FAKE-IPAD"));
}

#[tokio::test]
async fn a_session_that_does_not_keep_to_the_holds_is_never_asked() {
    // A paired browser's session: the remote control checks its calls itself.
    let holds = Arc::new(FakeDeviceHolds::default());
    let shared = holds.clone();
    let h = Harness::with(vec![], move |t| t.holds = Some(shared));
    holds.hold_for_person("FAKE-IPHONE");
    h.text("screenshot", json!({"device": "FAKE-IPHONE"})).await;
    assert!(holds.calls.lock().unwrap().is_empty());
}

/// Waits until the fake has heard `count` start events.
async fn starts(holds: &FakeDeviceHolds, count: usize) -> Vec<(&'static str, String)> {
    for _ in 0..200 {
        if holds.starts.lock().unwrap().len() >= count {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    holds.starts.lock().unwrap().clone()
}

#[tokio::test]
async fn an_agents_start_of_a_device_takes_the_macs_turn_and_says_how_long_it_waited() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let h = agent(&holds);
    *holds.start_note.lock().unwrap() =
        Some("It waited 12 seconds for another device on this Mac to start first.".into());
    let text = h.text("boot_device", json!({"device": "FAKE-IPAD"})).await;
    assert_eq!(
        text,
        "Booted Fake iPad. It waited 12 seconds for another device on this Mac to start first."
    );
    assert_eq!(
        starts(&holds, 2).await,
        [
            ("begin", "FAKE-IPAD".to_owned()),
            ("end", "FAKE-IPAD".to_owned())
        ]
    );

    // Booting a device that is already running starts nothing, so it asks nothing.
    holds.starts.lock().unwrap().clear();
    h.text("boot_device", json!({"device": "FAKE-IPAD"})).await;
    // A restart turns the device on again: it takes the turn, and holds it to the end.
    *holds.start_note.lock().unwrap() = None;
    let restarted = h
        .text("restart_device", json!({"device": "FAKE-IPAD"}))
        .await;
    assert_eq!(restarted, "Restarted Fake iPad. It is running again.");
    assert_eq!(
        starts(&holds, 2).await,
        [
            ("begin", "FAKE-IPAD".to_owned()),
            ("end", "FAKE-IPAD".to_owned())
        ]
    );
}

#[tokio::test]
async fn a_start_the_mac_refuses_leaves_the_device_as_it_was() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let h = agent(&holds);
    *holds.refuse_starts.lock().unwrap() = Some(
        "The agents already keep 1 device started on this Mac, as many as it allows. release_device frees one.".into(),
    );
    let refused = h
        .call("boot_device", json!({"device": "FAKE-IPAD"}))
        .await
        .unwrap_err();
    assert!(
        matches!(&refused, ToolFailure::Failed(m) if m.contains("release_device frees one")),
        "{refused:?}"
    );
    let ipad = h
        .host
        .registry
        .devices(true)
        .await
        .into_iter()
        .find(|device| device.id == "FAKE-IPAD")
        .unwrap();
    assert_eq!(ipad.state, DeviceState::Shutdown);
    // Nothing to end: the turn was never given.
    assert_eq!(starts(&holds, 1).await, [("begin", "FAKE-IPAD".to_owned())]);

    // A paired browser's start is the remote control's to queue, not the agents'.
    let browser = Harness::with(vec![], {
        let holds = holds.clone();
        move |t| t.holds = Some(holds)
    });
    holds.starts.lock().unwrap().clear();
    browser
        .text("boot_device", json!({"device": "FAKE-IPAD"}))
        .await;
    assert!(holds.starts.lock().unwrap().is_empty());
}

// MARK: Over the socket

struct Wire {
    lines: tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
    write: tokio::net::unix::OwnedWriteHalf,
    next_id: i64,
    instructions: String,
}

impl Wire {
    async fn connect(path: &std::path::Path) -> Self {
        let (read, write) = UnixStream::connect(path).await.unwrap().into_split();
        let mut wire = Self {
            lines: BufReader::new(read).lines(),
            write,
            next_id: 1,
            instructions: String::new(),
        };
        let initialized = wire
            .request(
                "initialize",
                json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "wire", "version": "1"}}),
            )
            .await;
        wire.instructions = initialized["result"]["instructions"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        wire.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
        wire
    }

    async fn send(&mut self, message: Value) {
        self.write
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        loop {
            let line = tokio::time::timeout(Duration::from_secs(10), self.lines.next_line())
                .await
                .expect("a response in time")
                .unwrap()
                .expect("the connection stays open");
            let message: Value = serde_json::from_str(&line).unwrap();
            if message["id"] == json!(id) {
                return message;
            }
        }
    }
}

fn text_of(response: &Value) -> String {
    response["result"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test(flavor = "multi_thread")]
async fn every_agent_connection_keeps_to_the_holds_and_is_told_how() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let approvals = ScriptedApprovals::new(vec![]);
    let feed = Arc::new(Feed::default());
    let backend = Arc::new(tether_core::testing::FakeBackend::new());
    let (mut host, _home) = host(approvals, feed, backend);
    host.holds = Some(holds.clone());
    let path = scratch_socket_path("holds");
    let server = AgentServer::new(host, path.clone(), "1.0.0");
    server.start().await.unwrap();
    let mut wire = Wire::connect(&path).await;

    assert!(wire.instructions.contains("release_device"));
    assert!(wire.instructions.contains("every agent counts as one"));
    let listed = wire.request("tools/list", json!({})).await;
    assert!(
        listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "release_device")
    );

    holds.hold_for_person("FAKE-IPHONE");
    let refused = wire
        .request(
            "tools/call",
            json!({"name": "screenshot", "arguments": {"device": "FAKE-IPHONE"}}),
        )
        .await;
    assert_eq!(refused["result"]["isError"], true);
    assert!(text_of(&refused).contains("in use by"), "{refused}");
    server.stop().await;

    // Without sessions, nothing about them is said or offered.
    let plain = Harness::new(vec![]);
    let (host, _home) = common::host(
        ScriptedApprovals::new(vec![]),
        Arc::new(Feed::default()),
        plain.backend.clone(),
    );
    let path = scratch_socket_path("no-holds");
    let server = AgentServer::new(host, path.clone(), "1.0.0");
    server.start().await.unwrap();
    let wire = Wire::connect(&path).await;
    assert!(!wire.instructions.contains("release_device"));
    server.stop().await;
}

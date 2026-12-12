//! `restart_device`: what it does in which order, what it refuses, and that it finishes what it
//! started.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::json;
use tether_core::device::with_cancellation;
use tether_core::host::{AgentClient, ApprovalDecision};
use tether_core::model::*;
use tether_core::testing::FakeBackend;
use tether_core::tools::remote::{RemoteTools, remote_tool};
use tether_core::tools::{ToolFailure, ToolSession};
use tokio_util::sync::CancellationToken;

fn device(
    id: &str,
    kind: DeviceKind,
    platform: DevicePlatform,
    state: DeviceState,
) -> DeviceDescriptor {
    DeviceDescriptor {
        id: id.into(),
        name: format!("Test {id}"),
        kind,
        platform,
        os_version: "15".into(),
        model_name: "Model".into(),
        model_identifier: None,
        state,
        backend_id: "fake".into(),
        unavailability_reason: None,
    }
}

/// A running and a stopped simulator, a watch, a running emulator and a real phone.
fn setup(script: Vec<Option<ApprovalDecision>>) -> Harness {
    use DeviceKind::{Emulator, Physical, Simulator};
    use DevicePlatform::{Android, Ios, WatchOs};
    use DeviceState::{Booted, Booting, Shutdown};
    let backend = Arc::new(FakeBackend::with_devices(
        "fake",
        vec![
            device("SIM", Simulator, Ios, Booted),
            device("OFF", Simulator, Ios, Shutdown),
            device("WATCH", Simulator, WatchOs, Booted),
            device("EMU", Emulator, Android, Booted),
            device("STARTING", Emulator, Android, Booting),
            device("PHONE", Physical, Ios, Booted),
        ],
    ));
    let approvals = ScriptedApprovals::new(script);
    let feed = Arc::new(Feed::default());
    let (host, home) = host(approvals.clone(), feed.clone(), backend.clone());
    let host = Arc::new(host);
    let session = ToolSession::new(host.clone(), AgentClient::new("Test Agent"));
    Harness {
        backend,
        approvals,
        feed,
        host,
        session,
        home,
    }
}

fn failure(result: Result<tether_core::tools::ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Failed(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

async fn state_of(h: &Harness, id: &str) -> DeviceState {
    h.host.registry.resolve(Some(id)).await.unwrap().state
}

#[tokio::test]
async fn restart_shuts_down_and_boots_again() {
    let h = setup(vec![]);
    let text = h.text("restart_device", json!({"device": "SIM"})).await;
    assert_eq!(text, "Restarted Test SIM. It is running again.");
    assert_eq!(h.backend.power(), ["shutdown SIM", "boot SIM"]);
    assert_eq!(
        h.feed.finished().last().unwrap().summary,
        "Restart Test SIM"
    );
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    h.text("restart_device", json!({"device": "WATCH"})).await;
}

#[tokio::test]
async fn an_android_emulator_restarts_without_its_saved_state() {
    let h = setup(vec![]);
    h.text("restart_device", json!({"device": "EMU"})).await;
    assert_eq!(h.backend.power(), ["shutdown EMU", "cold_boot EMU"]);
}

#[tokio::test]
async fn restart_refuses_a_real_device_and_one_that_is_not_running() {
    let h = setup(vec![]);
    for (id, why) in [
        ("PHONE", "real device"),
        ("OFF", "not running"),
        ("STARTING", "still starting"),
    ] {
        let message = failure(h.call("restart_device", json!({"device": id})).await);
        assert!(message.contains(why), "{id}: {message}");
    }
    assert!(h.backend.power().is_empty());
}

#[tokio::test]
async fn a_restart_that_fails_says_how_far_it_got() {
    let h = setup(vec![]);
    h.backend.fail_power("shutdown", "simctl is busy.");
    let message = failure(h.call("restart_device", json!({"device": "SIM"})).await);
    assert!(
        message.starts_with("Test SIM was not restarted: it did not shut down."),
        "{message}"
    );
    assert!(message.contains("simctl is busy."), "{message}");
    assert_eq!(h.backend.power(), ["shutdown SIM"]);

    let h = setup(vec![]);
    h.backend.fail_power("boot", "No space left.");
    let message = failure(h.call("restart_device", json!({"device": "SIM"})).await);
    assert!(
        message.starts_with("Test SIM was not restarted: it shut down and did not start again."),
        "{message}"
    );
    assert!(message.contains("No space left."), "{message}");
}

#[tokio::test]
async fn a_restart_finishes_when_its_caller_stops_waiting() {
    let h = setup(vec![]);
    let gate = h.backend.hold_boots();
    let token = CancellationToken::new();
    let call = with_cancellation(
        token.clone(),
        h.call("restart_device", json!({"device": "SIM"})),
    );
    let cancel = async {
        // The device is off and its boot is waiting: the worst moment to give up.
        while h.backend.power().len() < 2 {
            tokio::task::yield_now().await;
        }
        token.cancel();
    };
    let (result, ()) = tokio::join!(call, cancel);
    assert!(matches!(result, Err(ToolFailure::Cancelled)), "{result:?}");
    gate.add_permits(1);
    while state_of(&h, "SIM").await != DeviceState::Booted {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn a_paired_browser_restarts_a_device() {
    let spec = remote_tool("restart_device").unwrap();
    assert!(spec.arguments.is_empty() && spec.takes_device());
    let h = setup(vec![]);
    RemoteTools::new(h.host.clone())
        .call(
            AgentClient::new("Test Browser"),
            "SIM",
            "restart_device",
            "{}",
            std::time::Duration::from_secs(60),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    assert_eq!(h.backend.power(), ["shutdown SIM", "boot SIM"]);
}

//! Managing Android emulators from the agent tools: `boot_device` with `cold_boot`, on a fake
//! backend that only records what it was asked.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::json;
use tether_core::model::*;
use tether_core::testing::FakeBackend;
use tether_core::tools::ToolFailure;
use tether_core::tools::catalog::Tool;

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

/// A stopped and a running Android emulator, and a stopped simulator.
fn setup(script: Vec<Option<tether_core::host::ApprovalDecision>>) -> Harness {
    use DeviceKind::{Emulator, Simulator};
    use DevicePlatform::{Android, Ios};
    let backend = Arc::new(FakeBackend::with_devices(
        "fake",
        vec![
            device("EMU", Emulator, Android, DeviceState::Shutdown),
            device("RUNNING", Emulator, Android, DeviceState::Booted),
            device("SIM", Simulator, Ios, DeviceState::Shutdown),
        ],
    ));
    let approvals = ScriptedApprovals::new(script);
    let feed = Arc::new(Feed::default());
    let (host, home) = host(approvals.clone(), feed.clone(), backend.clone());
    let host = Arc::new(host);
    let session = tether_core::tools::ToolSession::new(
        host.clone(),
        tether_core::host::AgentClient::new("Test Agent"),
    );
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

// MARK: Cold boot

#[test]
fn boot_device_offers_cold_boot_and_says_what_it_is_for() {
    let schema = Tool::BootDevice.input_schema();
    assert_eq!(schema["properties"]["cold_boot"]["type"], "boolean");
    assert_eq!(schema["required"], json!(["device"]));
    assert!(Tool::BootDevice.description().contains("cold_boot"));
    assert!(!Tool::BootDevice.needs_approval());
}

#[tokio::test]
async fn cold_boot_starts_a_stopped_emulator_without_its_saved_state() {
    let h = setup(vec![]);
    let text = h
        .text("boot_device", json!({"device": "EMU", "cold_boot": true}))
        .await;
    assert_eq!(text, "Booted Test EMU cold, without its saved state.");
    assert_eq!(h.backend.cold_booted(), ["EMU"]);
    assert_eq!(
        h.feed.finished().last().unwrap().summary,
        "Cold boot Test EMU"
    );
    assert!(h.approvals.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_plain_boot_is_not_cold() {
    let h = setup(vec![]);
    for arguments in [
        json!({"device": "EMU"}),
        json!({"device": "SIM", "cold_boot": false}),
    ] {
        h.text("boot_device", arguments).await;
    }
    assert!(h.backend.cold_booted().is_empty());
}

#[tokio::test]
async fn cold_boot_is_refused_for_a_running_emulator_and_for_other_devices() {
    let h = setup(vec![]);
    let running = failure(
        h.call(
            "boot_device",
            json!({"device": "RUNNING", "cold_boot": true}),
        )
        .await,
    );
    assert!(running.contains("already running"), "{running}");
    assert!(running.contains("shutdown_device"), "{running}");
    let simulator = failure(
        h.call("boot_device", json!({"device": "SIM", "cold_boot": true}))
            .await,
    );
    assert!(simulator.contains("Android emulators"), "{simulator}");
    assert!(h.backend.cold_booted().is_empty());
}

#[tokio::test]
async fn cold_boot_must_be_a_boolean() {
    let h = setup(vec![]);
    match h
        .call("boot_device", json!({"device": "EMU", "cold_boot": "yes"}))
        .await
    {
        Err(ToolFailure::Invalid(message)) => assert!(message.contains("cold_boot"), "{message}"),
        other => panic!("expected invalid params, got {other:?}"),
    }
}

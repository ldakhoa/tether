//! Managing Android emulators from the agent tools: `boot_device` with `cold_boot` and
//! `wipe_emulator_data`, on a fake backend that only records what it was asked.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::json;
use tether_core::host::ApprovalDecision;
use tether_core::model::*;
use tether_core::testing::FakeBackend;
use tether_core::tools::ToolFailure;
use tether_core::tools::catalog::{Tool, parse_allow};
use tether_core::tools::remote::{REMOTE_HOST_TOOLS, REMOTE_TOOLS, remote_tool};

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

// MARK: Wipe data

#[test]
fn wipe_emulator_data_always_asks_and_erases_data() {
    let tool = Tool::WipeEmulatorData;
    assert_eq!(tool.name(), "wipe_emulator_data");
    assert_eq!(Tool::from_name("wipe_emulator_data"), Some(tool));
    assert!(tool.needs_approval() && tool.erases_data());
    assert_eq!(tool.annotations().destructive, Some(true));
    assert_eq!(tool.input_schema()["required"], json!(["device"]));
    for needle in [
        "approves",
        "cannot be undone",
        "shutdown_device",
        "Android emulators",
    ] {
        assert!(tool.description().contains(needle), "{needle}");
    }
    // `--allow all` never covers it.
    assert!(!parse_allow("all").unwrap().tools.contains(&tool));
}

#[test]
fn a_paired_browser_can_never_wipe_an_emulator() {
    assert!(remote_tool("wipe_emulator_data").is_none());
    for remote in REMOTE_TOOLS.iter().chain(REMOTE_HOST_TOOLS.iter()) {
        assert!(!remote.tool.erases_data(), "{}", remote.name());
        assert!(
            remote.arguments.iter().all(|a| !a.contains("wipe")),
            "{}",
            remote.name()
        );
    }
}

#[tokio::test]
async fn wiping_asks_by_name_every_time_then_wipes() {
    let h = setup(vec![
        Some(ApprovalDecision::AllowForSession),
        Some(ApprovalDecision::AllowOnce),
    ]);
    for _ in 0..2 {
        let text = h.text("wipe_emulator_data", json!({"device": "EMU"})).await;
        assert!(
            text.starts_with("Wiped the Android emulator \"Test EMU\" (EMU)"),
            "{text}"
        );
    }
    let asked = h.approvals.asked.lock().unwrap().clone();
    assert_eq!(
        asked.len(),
        2,
        "allowing it for the session must not allow the next"
    );
    assert_eq!(asked[0].tool, "wipe_emulator_data");
    assert_eq!(asked[0].title, "Wipe the data of the emulator Test EMU?");
    let detail = asked[0].detail.clone().unwrap();
    assert!(
        detail.contains("Test Agent wants to wipe the Android emulator Test EMU (EMU)"),
        "{detail}"
    );
    assert!(detail.contains("cannot be undone"), "{detail}");
    assert!(asked[0].erases_data && asked[0].asked_every_time);
    assert_eq!(asked[0].device_id.as_deref(), Some("EMU"));
    assert_eq!(h.backend.wiped(), ["EMU", "EMU"]);
    assert_eq!(
        h.feed.finished().last().unwrap().summary,
        "Wipe emulator Test EMU"
    );
}

#[tokio::test]
async fn declining_leaves_the_emulator_alone() {
    let h = setup(vec![Some(ApprovalDecision::Deny)]);
    match h.call("wipe_emulator_data", json!({"device": "EMU"})).await {
        Err(ToolFailure::Denied(message)) => {
            assert_eq!(message, "The user declined to wipe the emulator Test EMU.")
        }
        other => panic!("expected a denial, got {other:?}"),
    }
    assert!(h.backend.wiped().is_empty());
}

#[tokio::test]
async fn a_running_emulator_or_another_device_is_refused_before_anyone_is_asked() {
    let h = setup(vec![]);
    let running = failure(
        h.call("wipe_emulator_data", json!({"device": "RUNNING"}))
            .await,
    );
    assert!(running.contains("shutdown_device"), "{running}");
    let simulator = failure(h.call("wipe_emulator_data", json!({"device": "SIM"})).await);
    assert!(simulator.contains("is a simulator"), "{simulator}");
    match h.call("wipe_emulator_data", json!({})).await {
        Err(ToolFailure::Invalid(message)) => {
            assert!(message.contains("\"device\" is required"), "{message}")
        }
        other => panic!("expected invalid params, got {other:?}"),
    }
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    assert!(h.backend.wiped().is_empty());
}

#[tokio::test]
async fn it_cannot_run_inside_a_batch() {
    let h = setup(vec![]);
    let result = h
        .call(
            "batch",
            json!({"steps": [{"tool": "wipe_emulator_data", "arguments": {"device": "EMU"}}]}),
        )
        .await;
    assert!(
        matches!(&result, Err(ToolFailure::Invalid(m)) if m.contains("cannot run inside a batch")),
        "{result:?}"
    );
    assert!(h.backend.wiped().is_empty());
}

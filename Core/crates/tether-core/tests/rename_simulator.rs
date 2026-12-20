//! `rename_simulator`: changing the name a simulator or an Android emulator is listed under, on a
//! fake backend, as an agent calls it.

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
        os_version: "26.0".into(),
        model_name: "Model".into(),
        model_identifier: None,
        state,
        backend_id: "fake".into(),
        unavailability_reason: None,
        simulator: Default::default(),
    }
}

/// A stopped simulator, a running Android emulator and a real iPhone.
fn setup() -> Harness {
    use DeviceKind::{Emulator, Physical, Simulator};
    use DevicePlatform::{Android, Ios};
    let backend = Arc::new(FakeBackend::with_devices(
        "fake",
        vec![
            device("SIM", Simulator, Ios, DeviceState::Shutdown),
            device("EMU", Emulator, Android, DeviceState::Booted),
            device("PHONE", Physical, Ios, DeviceState::Booted),
        ],
    ));
    let approvals = ScriptedApprovals::new(vec![]);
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

async fn name_of(h: &Harness, id: &str) -> String {
    h.host
        .registry
        .devices(false)
        .await
        .into_iter()
        .find(|d| d.id == id)
        .map(|d| d.name)
        .unwrap()
}

#[test]
fn rename_simulator_asks_no_one_and_erases_nothing() {
    let tool = Tool::RenameSimulator;
    assert_eq!(tool.name(), "rename_simulator");
    assert_eq!(Tool::from_name("rename_simulator"), Some(tool));
    assert!(!tool.needs_approval() && !tool.erases_data());
    assert_eq!(tool.annotations().destructive, Some(false));
    assert_eq!(tool.annotations().idempotent, Some(true));
    assert_eq!(tool.input_schema()["required"], json!(["device", "name"]));
    assert!(tool.description().contains("id stays"));
}

#[tokio::test]
async fn a_simulator_and_a_running_emulator_are_renamed_without_asking() {
    let h = setup();
    let text = h
        .text(
            "rename_simulator",
            json!({"device": "SIM", "name": "  Checkout flow "}),
        )
        .await;
    assert_eq!(
        text,
        "Renamed the simulator \"Test SIM\" (SIM) to \"Checkout flow\". Its id stays the same."
    );
    assert_eq!(name_of(&h, "SIM").await, "Checkout flow");
    let text = h
        .text(
            "rename_simulator",
            json!({"device": "EMU", "name": "Pixel for tests"}),
        )
        .await;
    assert!(
        text.starts_with("Renamed the Android emulator \"Test EMU\""),
        "{text}"
    );
    assert_eq!(name_of(&h, "EMU").await, "Pixel for tests");
    assert_eq!(
        h.feed.finished().last().unwrap().summary,
        "Rename Android emulator Test EMU as Pixel for tests"
    );
    // The same name again changes nothing and says so.
    let text = h
        .text(
            "rename_simulator",
            json!({"device": "SIM", "name": "Checkout flow"}),
        )
        .await;
    assert!(text.ends_with("Nothing was changed."), "{text}");
    assert!(h.approvals.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_real_device_and_a_bad_name_are_refused() {
    let h = setup();
    match h
        .call(
            "rename_simulator",
            json!({"device": "PHONE", "name": "Mine"}),
        )
        .await
    {
        Err(ToolFailure::Failed(message)) => {
            assert!(message.contains("is a real device"), "{message}")
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(name_of(&h, "PHONE").await, "Test PHONE");
    let long = "x".repeat(129);
    for name in ["   ", "Two\nlines", long.as_str()] {
        let result = h
            .call("rename_simulator", json!({"device": "SIM", "name": name}))
            .await;
        assert!(
            matches!(result, Err(ToolFailure::Invalid(_))),
            "{name:?}: {result:?}"
        );
    }
    assert!(matches!(
        h.call("rename_simulator", json!({"device": "SIM"})).await,
        Err(ToolFailure::Invalid(_))
    ));
    assert_eq!(name_of(&h, "SIM").await, "Test SIM");
}

#[tokio::test]
async fn it_cannot_run_inside_a_batch() {
    let h = setup();
    let result = h
        .call(
            "batch",
            json!({"steps": [{"tool": "rename_simulator", "arguments": {"name": "Batch"}}]}),
        )
        .await;
    assert!(
        matches!(&result, Err(ToolFailure::Invalid(m)) if m.contains("cannot run inside a batch")),
        "{result:?}"
    );
}

//! `select_device`, the mirroring tools and `remove_device_from_list` against a fake window.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::json;
use tether_core::host::ActivityOutcome;
use tether_core::tools::{Tool, ToolFailure};
use tether_core::window::WindowAction;
use tether_core::window::fake::FakeWindowHost;

const WINDOW_TOOLS: [Tool; 5] = [
    Tool::SelectDevice,
    Tool::StartMirroring,
    Tool::StopMirroring,
    Tool::ReconnectMirroring,
    Tool::RemoveDeviceFromList,
];

fn setup() -> (Harness, Arc<FakeWindowHost>) {
    let window = Arc::new(FakeWindowHost::default());
    let host = window.clone();
    let h = Harness::with(vec![], move |t| t.window = Some(host));
    (h, window)
}

fn failure(result: Result<tether_core::tools::ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Failed(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

#[tokio::test]
async fn the_tools_are_listed_only_with_a_window() {
    let without = Harness::new(vec![]);
    let (with, _) = setup();
    for tool in WINDOW_TOOLS {
        assert!(!without.host.offers(tool), "{tool:?}");
        assert!(!without.session.offered_tools().await.contains(&tool));
        assert!(with.host.offers(tool), "{tool:?}");
        assert!(with.session.offered_tools().await.contains(&tool));
    }
}

#[test]
fn the_catalog_entries_say_when_to_use_them_and_ask_no_one() {
    let names: Vec<&str> = WINDOW_TOOLS.iter().map(|t| t.name()).collect();
    assert_eq!(
        names,
        [
            "select_device",
            "start_mirroring",
            "stop_mirroring",
            "reconnect_mirroring",
            "remove_device_from_list"
        ]
    );
    for tool in WINDOW_TOOLS {
        assert!(!tool.needs_approval(), "{tool:?}");
        assert!(!tool.is_serialized(), "{tool:?}");
        assert!(!tool.erases_data(), "{tool:?}");
        let annotations = tool.annotations();
        assert!(!annotations.read_only);
        assert_eq!(annotations.destructive, Some(false));
        assert!(!annotations.open_world);
        assert!(
            tool.description().contains("Tether"),
            "{tool:?} names the app"
        );
    }
    assert!(Tool::SelectDevice.description().contains("Rarely needed"));
    assert!(Tool::StartMirroring.description().contains("Rarely needed"));
    assert!(
        Tool::StopMirroring
            .description()
            .contains("only when the user asks")
    );
    assert!(Tool::ReconnectMirroring.description().contains("frozen"));
    assert!(
        Tool::RemoveDeviceFromList
            .description()
            .contains("Settings ▸ Simulators ▸ Removed Devices")
    );
    assert_eq!(
        Tool::ReconnectMirroring.annotations().idempotent,
        Some(false)
    );
    assert_eq!(Tool::SelectDevice.annotations().idempotent, Some(true));
    assert_eq!(
        Tool::RemoveDeviceFromList.input_schema()["required"],
        json!(["device"])
    );
    assert_eq!(Tool::SelectDevice.input_schema()["required"], json!([]));
    assert_eq!(
        Tool::StartMirroring.input_schema()["properties"]["device"]["type"],
        "string"
    );
}

#[tokio::test]
async fn each_tool_asks_the_window_for_its_action_and_returns_its_sentence() {
    let (h, window) = setup();
    let expected = [
        ("select_device", WindowAction::SelectDevice),
        ("start_mirroring", WindowAction::StartMirroring),
        ("stop_mirroring", WindowAction::StopMirroring),
        ("reconnect_mirroring", WindowAction::ReconnectMirroring),
        ("remove_device_from_list", WindowAction::RemoveFromList),
    ];
    for (tool, action) in expected {
        let text = h.text(tool, json!({"device": "Fake iPhone"})).await;
        assert_eq!(text, format!("Did {} for FAKE-IPHONE.", action.as_str()));
    }
    assert_eq!(
        window.calls(),
        expected
            .iter()
            .map(|(_, action)| (*action, "FAKE-IPHONE".to_owned()))
            .collect::<Vec<_>>()
    );
    // Nobody was asked, and the activity list names the device.
    assert!(h.approvals.asked_titles().is_empty());
    let finished = h.feed.finished();
    assert!(
        finished
            .iter()
            .any(|a| a.summary == "Select Fake iPhone in Tether"
                && a.outcome == ActivityOutcome::Succeeded),
        "{finished:?}"
    );
    assert!(
        finished
            .iter()
            .any(|a| a.summary == "Remove Fake iPhone from the list")
    );
}

#[tokio::test]
async fn the_only_booted_device_is_the_default_except_for_removing() {
    let (h, window) = setup();
    h.text("start_mirroring", json!({})).await;
    assert_eq!(
        window.calls(),
        [(WindowAction::StartMirroring, "FAKE-IPHONE".to_owned())]
    );
    match h.call("remove_device_from_list", json!({})).await {
        Err(ToolFailure::Invalid(message)) => {
            assert!(message.contains("\"device\" is required"), "{message}")
        }
        other => panic!("expected invalid params, got {other:?}"),
    }
    assert_eq!(window.calls().len(), 1);
}

#[tokio::test]
async fn a_mirror_needs_a_running_device_and_the_window_is_not_asked() {
    let (h, window) = setup();
    for tool in ["start_mirroring", "stop_mirroring", "reconnect_mirroring"] {
        let message = failure(h.call(tool, json!({"device": "FAKE-IPAD"})).await);
        assert_eq!(
            message,
            "Fake iPad is not running, so it has no mirror; boot_device starts it."
        );
    }
    // Selecting and removing a device that is shut down is fine.
    h.text("select_device", json!({"device": "FAKE-IPAD"}))
        .await;
    h.text("remove_device_from_list", json!({"device": "FAKE-IPAD"}))
        .await;
    assert_eq!(
        window.calls(),
        [
            (WindowAction::SelectDevice, "FAKE-IPAD".to_owned()),
            (WindowAction::RemoveFromList, "FAKE-IPAD".to_owned()),
        ]
    );
}

#[tokio::test]
async fn a_real_device_cannot_be_removed_from_the_list() {
    let (h, window) = setup();
    let message = failure(
        h.call("remove_device_from_list", json!({"device": "FAKE-PHONE"}))
            .await,
    );
    assert!(
        message.starts_with("Fake Phone is a real device"),
        "{message}"
    );
    assert!(window.calls().is_empty());
}

#[tokio::test]
async fn the_windows_refusal_is_the_agents_failure() {
    let (h, window) = setup();
    window.refuse("Fake iPhone is removed from Tether's list.");
    let message = failure(
        h.call("select_device", json!({"device": "FAKE-IPHONE"}))
            .await,
    );
    assert_eq!(message, "Fake iPhone is removed from Tether's list.");
}

#[tokio::test]
async fn an_unknown_device_fails_before_the_window_is_asked() {
    let (h, window) = setup();
    assert!(
        h.call("select_device", json!({"device": "Nope"}))
            .await
            .is_err()
    );
    assert!(window.calls().is_empty());
}

//! `unpair_device` against a fake window: it always asks, it is refused for what cannot be
//! unpaired before anyone is asked, and it reaches the window with the device.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::json;
use tether_core::device::DeviceRegistry;
use tether_core::host::{ActivityOutcome, AgentClient, ApprovalDecision};
use tether_core::model::*;
use tether_core::testing::FakeBackend;
use tether_core::tools::catalog::{Tool, parse_allow};
use tether_core::tools::{HostPaths, ToolFailure, ToolHost, ToolSession};
use tether_core::window::WindowAction;
use tether_core::window::fake::FakeWindowHost;

fn device(
    id: &str,
    name: &str,
    kind: DeviceKind,
    platform: DevicePlatform,
    state: DeviceState,
    reason: Option<&str>,
) -> DeviceDescriptor {
    DeviceDescriptor {
        id: id.into(),
        name: name.into(),
        kind,
        platform,
        os_version: "27.1".into(),
        model_name: "Model".into(),
        model_identifier: None,
        state,
        backend_id: "fake".into(),
        unavailability_reason: reason.map(Into::into),
        simulator: Default::default(),
    }
}

/// A paired iPhone and iPad (one locked), an unpaired iPhone, a paired watch and a simulator.
fn devices() -> Vec<DeviceDescriptor> {
    use DeviceKind::{Physical, Simulator};
    use DevicePlatform::{Ios, IpadOs, WatchOs};
    vec![
        device(
            "PHONE",
            "Test Phone",
            Physical,
            Ios,
            DeviceState::Booted,
            None,
        ),
        device(
            "PAD",
            "Test Pad",
            Physical,
            IpadOs,
            DeviceState::Unavailable,
            Some("Locked since it restarted: unlock it once with the passcode."),
        ),
        device(
            "STRANGER",
            "Test Stranger",
            Physical,
            Ios,
            DeviceState::Unavailable,
            Some(DeviceDescriptor::NOT_PAIRED_REASON),
        ),
        device(
            "WATCH",
            "Test Watch",
            Physical,
            WatchOs,
            DeviceState::Booted,
            None,
        ),
        device(
            "SIM",
            "Test Simulator",
            Simulator,
            Ios,
            DeviceState::Booted,
            None,
        ),
    ]
}

fn setup(script: Vec<Option<ApprovalDecision>>) -> (Harness, Arc<FakeWindowHost>) {
    let window = Arc::new(FakeWindowHost::default());
    let backend = Arc::new(FakeBackend::with_devices("fake", devices()));
    let approvals = ScriptedApprovals::new(script);
    let feed = Arc::new(Feed::default());
    let registry = DeviceRegistry::new(vec![backend.clone()]);
    let mut host = ToolHost::new(registry, approvals.clone(), feed.clone());
    let home = tether_scratch::folder("unpair-home");
    host.paths = HostPaths::for_home(home.clone());
    host.window = Some(window.clone());
    let host = Arc::new(host);
    let session = ToolSession::new(host.clone(), AgentClient::new("Test Agent"));
    (
        Harness {
            backend,
            approvals,
            feed,
            host,
            session,
            home,
        },
        window,
    )
}

fn failure(result: Result<tether_core::tools::ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Failed(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

// MARK: The catalog entry

#[test]
fn the_catalog_entry_says_when_to_use_it_and_that_it_always_asks() {
    let tool = Tool::UnpairDevice;
    assert_eq!(tool.name(), "unpair_device");
    assert_eq!(Tool::from_name("unpair_device"), Some(tool));
    assert!(tool.is_window());
    assert!(tool.needs_approval());
    assert!(tool.erases_data());
    assert!(tool.is_serialized());
    let annotations = tool.annotations();
    assert!(!annotations.read_only);
    assert_eq!(annotations.destructive, Some(true));
    assert_eq!(annotations.idempotent, Some(false));
    assert!(!annotations.open_world);
    assert_eq!(annotations.title, "Unpair device");

    let description = tool.description();
    for needle in [
        "Unpair a real iPhone or iPad",
        "cannot be undone from this Mac",
        "always asks the person",
        "--allow all never cover it",
        "only when the user asks",
        "Simulators, emulators and devices that are not paired are refused",
    ] {
        assert!(description.contains(needle), "{needle}");
    }

    let schema = tool.input_schema();
    assert_eq!(schema["required"], json!(["device"]));
    assert_eq!(schema["properties"]["device"]["type"], "string");
}

#[tokio::test]
async fn the_tool_is_offered_only_with_a_window() {
    let without = Harness::new(vec![]);
    let (with, _) = setup(vec![]);
    assert!(!without.host.offers(Tool::UnpairDevice));
    assert!(
        !without
            .session
            .offered_tools()
            .await
            .contains(&Tool::UnpairDevice)
    );
    assert!(with.host.offers(Tool::UnpairDevice));
    assert!(
        with.session
            .offered_tools()
            .await
            .contains(&Tool::UnpairDevice)
    );
}

#[tokio::test]
async fn the_device_must_be_named() {
    let (h, window) = setup(vec![]);
    match h.call("unpair_device", json!({})).await {
        Err(ToolFailure::Invalid(message)) => {
            assert!(message.contains("\"device\" is required"), "{message}")
        }
        other => panic!("expected invalid params, got {other:?}"),
    }
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    assert!(window.calls().is_empty());
}

// MARK: Asking

#[tokio::test]
async fn it_asks_naming_the_device_and_the_window_is_asked_after_the_answer() {
    let (h, window) = setup(vec![Some(ApprovalDecision::AllowOnce)]);
    let text = h.text("unpair_device", json!({"device": "PHONE"})).await;
    assert_eq!(text, "Did unpairDevice for PHONE.");
    assert_eq!(
        window.calls(),
        [(WindowAction::UnpairDevice, "PHONE".to_owned())]
    );

    let asked = h.approvals.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].tool, "unpair_device");
    assert_eq!(asked[0].title, "Unpair Test Phone from this Mac?");
    let detail = asked[0].detail.clone().unwrap();
    assert!(detail.contains("Test Agent wants this Mac to stop trusting Test Phone"));
    assert!(
        detail.contains("cable") && detail.contains("Trust"),
        "{detail}"
    );
    assert!(detail.contains("cannot undo"), "{detail}");
    assert_eq!(asked[0].device_id.as_deref(), Some("PHONE"));
    assert!(asked[0].erases_data);

    let finished = h.feed.finished();
    let entry = finished.last().unwrap();
    assert_eq!(entry.summary, "Unpair Test Phone");
    assert_eq!(entry.outcome, ActivityOutcome::Succeeded);
    // While it waited for the answer the list said what was being asked.
    let lines: Vec<String> = h
        .feed
        .activities
        .lock()
        .unwrap()
        .iter()
        .map(|a| a.summary.clone())
        .collect();
    assert!(
        lines.iter().any(|line| line == "Unpair device"),
        "{lines:?}"
    );
}

#[tokio::test]
async fn an_iphone_that_is_locked_can_still_be_unpaired() {
    let (h, window) = setup(vec![Some(ApprovalDecision::AllowOnce)]);
    h.text("unpair_device", json!({"device": "PAD"})).await;
    assert_eq!(
        window.calls(),
        [(WindowAction::UnpairDevice, "PAD".to_owned())]
    );
}

#[tokio::test]
async fn it_asks_every_time_even_after_allow_for_the_session_or_always() {
    for first in [
        ApprovalDecision::AllowForSession,
        ApprovalDecision::AllowAlways,
    ] {
        let (h, window) = setup(vec![
            Some(first),
            Some(ApprovalDecision::AllowOnce),
            Some(ApprovalDecision::AllowOnce),
        ]);
        for device in ["PHONE", "PHONE", "PAD"] {
            h.text("unpair_device", json!({"device": device})).await;
        }
        let asked = h.approvals.asked.lock().unwrap().clone();
        assert_eq!(asked.len(), 3, "{first:?}: every call asked");
        assert!(
            asked
                .iter()
                .all(|r| r.tool == "unpair_device" && r.erases_data)
        );
        assert_eq!(window.calls().len(), 3);
    }
}

#[tokio::test]
async fn an_answer_for_another_tool_never_covers_it() {
    // Allowing other tools for the session leaves unpairing asked.
    let (h, window) = setup(vec![
        Some(ApprovalDecision::AllowForSession),
        Some(ApprovalDecision::Deny),
    ]);
    let app = tether_scratch::folder("unpair-apps").join("Notes.app");
    std::fs::create_dir_all(&app).unwrap();
    h.text("install_app", json!({"device": "SIM", "path": app}))
        .await;
    match h.call("unpair_device", json!({"device": "PHONE"})).await {
        Err(ToolFailure::Denied(message)) => {
            assert_eq!(message, "The user declined to unpair Test Phone.")
        }
        other => panic!("expected a denial, got {other:?}"),
    }
    assert!(window.calls().is_empty());
    assert_eq!(h.approvals.asked.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn declining_leaves_the_device_alone() {
    let (h, window) = setup(vec![Some(ApprovalDecision::Deny)]);
    match h.call("unpair_device", json!({"device": "PHONE"})).await {
        Err(ToolFailure::Denied(message)) => {
            assert_eq!(message, "The user declined to unpair Test Phone.")
        }
        other => panic!("expected a denial, got {other:?}"),
    }
    assert!(window.calls().is_empty());
    assert_eq!(
        h.feed.finished().last().unwrap().outcome,
        ActivityOutcome::Denied
    );
}

#[test]
fn headless_allow_all_never_covers_it_and_naming_it_still_asks() {
    let all = parse_allow("all").unwrap();
    assert!(!all.tools.contains(&Tool::UnpairDevice));
    assert!(all.still_ask.is_empty());

    let named = parse_allow("unpair_device").unwrap();
    assert!(named.tools.is_empty());
    assert_eq!(named.still_ask, [Tool::UnpairDevice]);
}

// MARK: Refusals

#[tokio::test]
async fn a_simulator_is_refused_in_one_sentence_and_nobody_is_asked() {
    let (h, window) = setup(vec![]);
    let message = failure(h.call("unpair_device", json!({"device": "SIM"})).await);
    assert_eq!(
        message,
        "Test Simulator is a simulator or emulator, which is not paired with this Mac; only a real iPhone or iPad can be unpaired."
    );
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    assert!(window.calls().is_empty());
}

#[tokio::test]
async fn an_emulator_is_refused() {
    let mut list = devices();
    list.push(device(
        "EMU",
        "Test Emulator",
        DeviceKind::Emulator,
        DevicePlatform::Android,
        DeviceState::Booted,
        None,
    ));
    let window = Arc::new(FakeWindowHost::default());
    let backend = Arc::new(FakeBackend::with_devices("fake", list));
    let approvals = ScriptedApprovals::new(vec![]);
    let feed = Arc::new(Feed::default());
    let mut host = ToolHost::new(
        DeviceRegistry::new(vec![backend]),
        approvals.clone(),
        feed.clone(),
    );
    host.window = Some(window.clone());
    let session = ToolSession::new(Arc::new(host), AgentClient::new("Test Agent"));
    let args = json!({"device": "EMU"});
    let map = args.as_object().unwrap();
    let message = failure(session.call("unpair_device", map).await);
    assert!(message.starts_with("Test Emulator is a simulator or emulator"));
    assert!(approvals.asked.lock().unwrap().is_empty());
    assert!(window.calls().is_empty());
}

#[tokio::test]
async fn a_watch_is_refused() {
    let (h, window) = setup(vec![]);
    let message = failure(h.call("unpair_device", json!({"device": "WATCH"})).await);
    assert_eq!(
        message,
        "Test Watch is not an iPhone or iPad, and only those can be unpaired from Tether."
    );
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    assert!(window.calls().is_empty());
}

#[tokio::test]
async fn a_device_that_is_not_paired_is_refused_naming_the_fix() {
    let (h, window) = setup(vec![]);
    let message = failure(h.call("unpair_device", json!({"device": "STRANGER"})).await);
    assert_eq!(
        message,
        "Test Stranger is not paired with this Mac, so there is nothing to unpair; to pair it, connect it with a cable, unlock it and tap Trust."
    );
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    assert!(window.calls().is_empty());
}

#[tokio::test]
async fn the_windows_refusal_is_the_agents_failure() {
    let (h, window) = setup(vec![Some(ApprovalDecision::AllowOnce)]);
    window.refuse("devicectl could not unpair Test Phone: it is not connected.");
    let message = failure(h.call("unpair_device", json!({"device": "PHONE"})).await);
    assert_eq!(
        message,
        "devicectl could not unpair Test Phone: it is not connected."
    );
}

#[tokio::test]
async fn an_unknown_device_fails_before_anyone_is_asked() {
    let (h, window) = setup(vec![]);
    assert!(
        h.call("unpair_device", json!({"device": "Nope"}))
            .await
            .is_err()
    );
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    assert!(window.calls().is_empty());
}

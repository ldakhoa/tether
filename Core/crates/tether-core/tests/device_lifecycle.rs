//! `restart_device` and `erase_device`: what they do in which order, what they refuse, who is
//! asked, and that they finish what they started.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::json;
use tether_core::device::with_cancellation;
use tether_core::host::{AgentClient, ApprovalDecision};
use tether_core::model::*;
use tether_core::testing::FakeBackend;
use tether_core::tools::catalog::{Tool, parse_allow};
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
        simulator: Default::default(),
    }
}

/// A running and a stopped simulator, a watch, a running emulator and a real phone.
fn setup(script: Vec<Option<ApprovalDecision>>) -> Harness {
    use DeviceKind::{Emulator, Physical, Simulator};
    use DevicePlatform::{Android, Ios, WatchOs};
    use DeviceState::{Booted, Booting, Shutdown};
    let mut sim = device("SIM", Simulator, Ios, Booted);
    sim.simulator.can_start_slim = true;
    let backend = Arc::new(FakeBackend::with_devices(
        "fake",
        vec![
            sim,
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
async fn a_restart_this_mac_would_refuse_leaves_the_simulator_running() {
    let h = setup(vec![]);
    h.backend.fail_power(
        "check_boot_as",
        "This Mac does not accept the requested service tier.",
    );
    let message = failure(
        h.call("restart_device", json!({"device": "SIM", "slim": true}))
            .await,
    );
    assert!(message.contains("service tier"), "{message}");
    assert!(h.backend.power().is_empty());
    assert_eq!(state_of(&h, "SIM").await, DeviceState::Booted);
    // An emulator has no tiers: nothing is checked for it.
    h.text("restart_device", json!({"device": "EMU"})).await;
    assert_eq!(h.backend.power(), ["shutdown EMU", "cold_boot EMU"]);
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
async fn erasing_a_running_simulator_shuts_it_down_wipes_it_and_starts_it_again() {
    let h = setup(vec![Some(ApprovalDecision::AllowOnce)]);
    let text = h.text("erase_device", json!({"device": "SIM"})).await;
    assert_eq!(
        text,
        "Erased Test SIM (SIM): every app and all the data on it are gone. It is running again."
    );
    assert_eq!(h.backend.power(), ["shutdown SIM", "wipe SIM", "boot SIM"]);
    let asked = h.approvals.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert!(asked[0].erases_data);
    assert_eq!(
        asked[0].title,
        "Erase all content and settings of Test SIM?"
    );
    let detail = asked[0].detail.clone().unwrap_or_default();
    assert!(
        detail.contains("Every app and all the data on it are removed"),
        "{detail}"
    );
}

#[tokio::test]
async fn erasing_a_stopped_simulator_leaves_it_stopped() {
    let h = setup(vec![Some(ApprovalDecision::AllowOnce)]);
    let text = h.text("erase_device", json!({"device": "OFF"})).await;
    assert!(
        text.ends_with("It is shut down; boot_device starts it."),
        "{text}"
    );
    assert_eq!(h.backend.power(), ["wipe OFF"]);
    assert_eq!(state_of(&h, "OFF").await, DeviceState::Shutdown);
}

#[tokio::test]
async fn erasing_is_asked_every_time_and_never_covered_by_allow_all() {
    let h = setup(vec![
        Some(ApprovalDecision::AllowAlways),
        Some(ApprovalDecision::AllowOnce),
    ]);
    h.text("erase_device", json!({"device": "OFF"})).await;
    h.text("erase_device", json!({"device": "OFF"})).await;
    assert_eq!(h.approvals.asked.lock().unwrap().len(), 2);
    assert!(
        !parse_allow("all")
            .unwrap()
            .tools
            .contains(&Tool::EraseDevice)
    );
}

#[tokio::test]
async fn a_declined_erase_touches_nothing() {
    let h = setup(vec![Some(ApprovalDecision::Deny)]);
    let result = h.call("erase_device", json!({"device": "SIM"})).await;
    assert!(matches!(result, Err(ToolFailure::Denied(_))), "{result:?}");
    assert!(h.backend.power().is_empty());
}

#[tokio::test]
async fn a_real_device_is_never_erased_and_nobody_is_asked_about_it() {
    let h = setup(vec![]);
    let message = failure(h.call("erase_device", json!({"device": "PHONE"})).await);
    assert!(message.contains("never erases one"), "{message}");
    assert!(message.ends_with("Nothing was erased."), "{message}");
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    assert!(h.backend.power().is_empty());
}

#[tokio::test]
async fn a_wipe_that_fails_does_not_leave_the_device_off() {
    let h = setup(vec![Some(ApprovalDecision::AllowOnce)]);
    h.backend.fail_power("wipe", "The disk refused.");
    let message = failure(h.call("erase_device", json!({"device": "SIM"})).await);
    assert!(message.contains("was not erased"), "{message}");
    assert!(message.contains("The disk refused."), "{message}");
    assert!(message.ends_with("It was started again."), "{message}");
    assert_eq!(state_of(&h, "SIM").await, DeviceState::Booted);
}

#[tokio::test]
async fn a_paired_browser_restarts_and_erases_without_the_macs_question() {
    let restart = remote_tool("restart_device").unwrap();
    assert!(restart.arguments == ["slim"] && restart.takes_device());
    let erase = remote_tool("erase_device").unwrap();
    assert!(erase.arguments.is_empty() && erase.takes_device());
    let h = setup(vec![]);
    let remote = RemoteTools::new(h.host.clone());
    for name in ["restart_device", "erase_device"] {
        remote
            .call(
                AgentClient::new("Test Browser"),
                "SIM",
                name,
                "{}",
                std::time::Duration::from_secs(60),
                CancellationToken::new(),
            )
            .await
            .unwrap_or_else(|error| panic!("{name}: {error}"));
    }
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    assert_eq!(h.backend.wiped(), ["SIM"]);
}

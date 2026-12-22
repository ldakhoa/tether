//! The one gate for a fleet agent's pinned device (docs/fleet-lab-phones.md): a simulator or
//! emulator, or a real phone enrolled on this Mac and held by the session's own lease. Against
//! the fake backend: no real device is listed or touched.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use common::*;
use serde_json::json;
use tether_core::device_holds::fake::FakeDeviceHolds;
use tether_core::lab::HeldPhones;
use tether_core::model::DeviceState;
use tether_core::tools::{ToolFailure, ToolSession};

const PHONE: &str = "FAKE-PHONE";
const GONE: &str = "The device is no longer available.";

/// The lab's answer for one lease: held while `held` is set.
#[derive(Default)]
struct Lab {
    held: AtomicBool,
}

#[async_trait::async_trait]
impl HeldPhones for Lab {
    async fn holds(&self, device_id: &str) -> bool {
        device_id == PHONE && self.held.load(Ordering::SeqCst)
    }

    async fn installing(&self, _: &str, _: &str) -> Result<(), String> {
        Err("No installs in this test.".into())
    }
}

/// A host whose real phone is connected, unlocked and ready.
fn host_with_ready_phone() -> Harness {
    let host = Harness::new(vec![]);
    let mut devices = tether_core::testing::sample_devices("fake");
    devices[2].state = DeviceState::Booted;
    devices[2].unavailability_reason = None;
    host.backend.set_devices(devices);
    host
}

fn session(host: &Harness, lab: Option<Arc<Lab>>) -> ToolSession {
    ToolSession::new(
        host.host.clone(),
        tether_core::host::AgentClient::new("Fleet agent"),
    )
    .pin_device(
        PHONE.into(),
        Arc::new(FakeDeviceHolds::default()),
        lab.map(|lab| lab as Arc<dyn HeldPhones>),
    )
}

fn gate_refused(result: &Result<tether_core::tools::ToolOutput, ToolFailure>) -> bool {
    matches!(result, Err(ToolFailure::Denied(message)) if message == GONE)
}

/// Every operation a holder can send, with the pinned phone named.
fn operations() -> Vec<(&'static str, serde_json::Value)> {
    let device = PHONE;
    vec![
        ("screenshot", json!({"device":device})),
        ("describe_ui", json!({"device":device})),
        ("watch_frame", json!({"device":device})),
        ("tap", json!({"device":device,"x":10,"y":10})),
        ("double_tap", json!({"device":device,"x":10,"y":10})),
        ("long_press", json!({"device":device,"x":10,"y":10})),
        (
            "swipe",
            json!({"device":device,"from_x":1,"from_y":1,"to_x":5,"to_y":5}),
        ),
        ("scroll", json!({"device":device,"direction":"down"})),
        ("settle", json!({"device":device})),
        ("go_back", json!({"device":device})),
        ("type_text", json!({"device":device,"text":"a"})),
        ("press_key", json!({"device":device,"key":"return"})),
        ("press_button", json!({"device":device,"button":"home"})),
        ("hide_keyboard", json!({"device":device})),
        (
            "launch_app",
            json!({"device":device,"bundle_id":"com.example.lakeside"}),
        ),
        (
            "clear_app_data",
            json!({"device":device,"bundle_id":"com.example.lakeside"}),
        ),
        ("boot_device", json!({"device":device})),
        ("shutdown_device", json!({"device":device})),
    ]
}

#[tokio::test]
async fn a_real_phone_nobody_enrolled_is_refused_for_every_operation() {
    let host = host_with_ready_phone();
    // No lab at all (the Mac runs without --lab-devices), as with pin_virtual_device.
    let plain = ToolSession::new(
        host.host.clone(),
        tether_core::host::AgentClient::new("Fleet agent"),
    )
    .pin_virtual_device(PHONE.into(), Arc::new(FakeDeviceHolds::default()));
    let without_lab = session(&host, None);
    // A lab that does not hold the phone for this lease (not enrolled, or another lease's).
    let not_held = session(&host, Some(Arc::new(Lab::default())));
    for (tool, args) in operations() {
        for session in [&plain, &without_lab, &not_held] {
            let result = session.call(tool, args.as_object().unwrap()).await;
            assert!(gate_refused(&result), "{tool}: {result:?}");
        }
    }
    // Nothing reached the phone: no session was opened on it, or it saw no event.
    if let Some(phone) = host.backend.fake_session(PHONE) {
        assert!(phone.events().is_empty(), "{:?}", phone.events());
    }
}

#[tokio::test]
async fn a_held_lab_phone_passes_the_gate_but_never_boots_shuts_down_or_clears_ios_data() {
    let host = host_with_ready_phone();
    let lab = Arc::new(Lab::default());
    lab.held.store(true, Ordering::SeqCst);
    let session = session(&host, Some(lab.clone()));
    let args = json!({"device":PHONE});
    let result = session.call("screenshot", args.as_object().unwrap()).await;
    assert!(!gate_refused(&result), "{result:?}");
    for (tool, args) in [
        ("boot_device", json!({"device":PHONE})),
        ("shutdown_device", json!({"device":PHONE})),
        (
            "clear_app_data",
            json!({"device":PHONE,"bundle_id":"com.example.lakeside"}),
        ),
    ] {
        let result = session.call(tool, args.as_object().unwrap()).await;
        assert!(
            matches!(&result, Err(ToolFailure::Denied(message)) if message != GONE),
            "{tool}: {result:?}"
        );
    }
    // The hold ends (released, or the phone was gone for a minute): the next call is refused.
    lab.held.store(false, Ordering::SeqCst);
    let result = session.call("screenshot", args.as_object().unwrap()).await;
    assert!(gate_refused(&result), "{result:?}");
}

#[tokio::test]
async fn a_simulator_still_passes_the_same_gate() {
    let host = host_with_ready_phone();
    let session = ToolSession::new(
        host.host.clone(),
        tether_core::host::AgentClient::new("Fleet agent"),
    )
    .pin_device(
        "FAKE-IPHONE".into(),
        Arc::new(FakeDeviceHolds::default()),
        Some(Arc::new(Lab::default())),
    );
    let args = json!({"device":"FAKE-IPHONE"});
    assert!(
        session
            .call("screenshot", args.as_object().unwrap())
            .await
            .is_ok()
    );
}

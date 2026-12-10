//! `incoming_call`, `incoming_sms` and `system_action`'s fingerprint touch, run against the
//! scripted host.

mod common;

use std::time::Duration;

use common::*;
use serde_json::{Value, json};
use tether_core::host::AgentClient;
use tether_core::model::{DeviceKind, DevicePlatform, EmulatorEvent};
use tether_core::testing::FakeEvent;
use tether_core::tools::remote::{REMOTE_TOOLS, RemoteTools};
use tether_core::tools::{Tool, ToolFailure};
use tokio_util::sync::CancellationToken;

const EMULATOR: &str = "FAKE-ANDROID";

fn with_emulator() -> Harness {
    let h = Harness::new(vec![]);
    let mut devices = tether_core::testing::sample_devices("fake");
    let mut android = devices[0].clone();
    android.id = EMULATOR.into();
    android.name = "Fake Pixel".into();
    android.kind = DeviceKind::Emulator;
    android.platform = DevicePlatform::Android;
    devices.push(android);
    h.backend.set_devices(devices);
    h
}

fn events(h: &Harness) -> Vec<FakeEvent> {
    h.backend.fake_session(EMULATOR).unwrap().events()
}

/// What the agent is told when a call fails.
async fn refusal(h: &Harness, tool: &str, arguments: Value) -> String {
    match h.call(tool, arguments).await {
        Ok(output) => {
            assert!(output.is_error, "{tool} worked: {}", output.joined_text());
            output.joined_text()
        }
        Err(failure) => failure.to_string(),
    }
}

async fn browser(h: &Harness, tool: &str, arguments: Value) -> Result<String, ToolFailure> {
    RemoteTools::new(h.host.clone())
        .call(
            AgentClient::new("Test Browser"),
            EMULATOR,
            tool,
            &arguments.to_string(),
            Duration::from_secs(10),
            CancellationToken::new(),
        )
        .await
        .map(|output| output.joined_text())
}

#[tokio::test]
async fn a_call_rings_and_ends_and_a_message_arrives_without_a_question() {
    let h = with_emulator();
    let ringing = h
        .text(
            "incoming_call",
            json!({"device": EMULATOR, "action": "ring", "number": "5550100"}),
        )
        .await;
    assert!(
        ringing.contains("A call from 5550100 is ringing."),
        "{ringing}"
    );
    let ended = h
        .text(
            "incoming_call",
            json!({"device": EMULATOR, "action": "End", "number": "5550100"}),
        )
        .await;
    assert_eq!(ended, "Ended the call from 5550100, if there was one.");
    let delivered = h
        .text(
            "incoming_sms",
            json!({"device": EMULATOR, "number": "+15550100", "text": "Code 123456\nBye"}),
        )
        .await;
    assert_eq!(delivered, "Delivered a text message from +15550100.");
    assert_eq!(
        events(&h),
        vec![
            FakeEvent::EmulatorEvent(EmulatorEvent::IncomingCall {
                number: "5550100".into()
            }),
            FakeEvent::EmulatorEvent(EmulatorEvent::EndCall {
                number: "5550100".into()
            }),
            FakeEvent::EmulatorEvent(EmulatorEvent::IncomingSms {
                number: "+15550100".into(),
                text: "Code 123456\nBye".into()
            }),
        ]
    );
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn a_number_or_a_message_outside_the_limits_never_reaches_the_device() {
    let h = with_emulator();
    for (tool, arguments, mentions) in [
        (
            "incoming_call",
            json!({"action": "ring", "number": "555-0100"}),
            "\"number\" must be",
        ),
        (
            "incoming_call",
            json!({"action": "ring", "number": "5550100\nkill"}),
            "\"number\" must be",
        ),
        (
            "incoming_call",
            json!({"action": "hold", "number": "5550100"}),
            "\"action\" must be",
        ),
        (
            "incoming_call",
            json!({"action": "ring"}),
            "\"number\" is required",
        ),
        (
            "incoming_sms",
            json!({"number": "5550100", "text": "a\rkill"}),
            "\"text\" must be",
        ),
        (
            "incoming_sms",
            json!({"number": "5550100", "text": "a".repeat(501)}),
            "\"text\" must be",
        ),
        (
            "incoming_sms",
            json!({"number": "5550100", "text": ""}),
            "\"text\" is required",
        ),
    ] {
        let mut arguments = arguments;
        arguments["device"] = json!(EMULATOR);
        let failure = refusal(&h, tool, arguments.clone()).await;
        assert!(failure.contains(mentions), "{arguments}: {failure}");
    }
    assert!(events(&h).is_empty());
}

#[tokio::test]
async fn a_simulator_takes_no_calls() {
    let h = with_emulator();
    let failure = refusal(
        &h,
        "incoming_call",
        json!({"device": "FAKE-IPHONE", "action": "ring", "number": "5550100"}),
    )
    .await;
    assert!(failure.contains("only an Android emulator"), "{failure}");
}

#[tokio::test]
async fn a_finger_touches_the_sensor_of_an_emulator_only() {
    let h = with_emulator();
    let touched = h
        .text(
            "system_action",
            json!({"device": EMULATOR, "action": "touch_fingerprint"}),
        )
        .await;
    assert!(
        touched.starts_with("Touched the fingerprint sensor with finger 1."),
        "{touched}"
    );
    assert!(touched.contains("screen lock"), "{touched}");
    h.text(
        "system_action",
        json!({"device": EMULATOR, "action": "Touch_Fingerprint", "finger": 10}),
    )
    .await;
    for finger in [json!(0), json!(11), json!("1 2")] {
        let failure = refusal(
            &h,
            "system_action",
            json!({"device": EMULATOR, "action": "touch_fingerprint", "finger": finger}),
        )
        .await;
        assert!(
            failure.contains("\"finger\" must be"),
            "{finger}: {failure}"
        );
    }
    assert_eq!(
        events(&h),
        vec![
            FakeEvent::EmulatorEvent(EmulatorEvent::FingerprintTouch { finger: 1 }),
            FakeEvent::EmulatorEvent(EmulatorEvent::FingerprintTouch { finger: 10 }),
        ]
    );
    let simulator = refusal(
        &h,
        "system_action",
        json!({"device": "FAKE-IPHONE", "action": "touch_fingerprint"}),
    )
    .await;
    assert!(
        simulator.contains("fingerprint sensor, which only an Android emulator"),
        "{simulator}"
    );
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn a_browser_touches_the_sensor_with_the_first_finger_only() {
    let h = with_emulator();
    browser(&h, "system_action", json!({"action": "touch_fingerprint"}))
        .await
        .unwrap();
    let chosen = browser(
        &h,
        "system_action",
        json!({"action": "touch_fingerprint", "finger": 2}),
    )
    .await;
    assert!(matches!(chosen, Err(ToolFailure::Invalid(_))), "{chosen:?}");
    assert_eq!(
        events(&h),
        vec![FakeEvent::EmulatorEvent(EmulatorEvent::FingerprintTouch {
            finger: 1
        })]
    );
}

#[tokio::test]
async fn a_browser_may_ring_and_text_an_emulator_with_only_those_arguments() {
    let arguments = |tool: Tool| {
        REMOTE_TOOLS
            .iter()
            .find(|listed| listed.tool == tool)
            .map(|listed| listed.arguments.to_vec())
    };
    assert_eq!(
        arguments(Tool::IncomingCall),
        Some(vec!["action", "number"])
    );
    assert_eq!(arguments(Tool::IncomingSms), Some(vec!["number", "text"]));

    let h = with_emulator();
    browser(
        &h,
        "incoming_call",
        json!({"action": "ring", "number": "5550100"}),
    )
    .await
    .unwrap();
    browser(
        &h,
        "incoming_sms",
        json!({"number": "5550100", "text": "hello"}),
    )
    .await
    .unwrap();
    assert_eq!(events(&h).len(), 2);
    assert!(h.approvals.asked_titles().is_empty());

    let extra = browser(
        &h,
        "incoming_sms",
        json!({"number": "5550100", "text": "hello", "pdu": "00"}),
    )
    .await;
    assert!(matches!(extra, Err(ToolFailure::Invalid(_))), "{extra:?}");
    assert_eq!(events(&h).len(), 2);
}

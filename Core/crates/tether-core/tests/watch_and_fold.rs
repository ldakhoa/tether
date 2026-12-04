//! Apple Watch controls (`press_button` with `side`, `action` and `hold_ms`, `rotate_crown`) and
//! the read-only posture of a foldable in `get_device_settings`, against the scripted host.

mod common;

use std::time::Duration;

use common::*;
use serde_json::json;
use tether_core::model::*;
use tether_core::testing::{FakeEvent, sample_devices};
use tether_core::tools::{Tool, ToolFailure};

/// The sample devices plus a booted Apple Watch Ultra.
fn with_watch(h: &Harness) {
    let mut devices = sample_devices("fake");
    let mut watch = devices[0].clone();
    watch.id = "FAKE-WATCH".into();
    watch.name = "Fake Watch".into();
    watch.platform = DevicePlatform::WatchOs;
    watch.os_version = "10.2".into();
    watch.model_name = "Apple Watch Ultra 2 (49mm)".into();
    devices.push(watch);
    h.backend.set_devices(devices);
}

fn watch(h: &Harness) -> std::sync::Arc<tether_core::testing::FakeSession> {
    h.backend.fake_session("FAKE-WATCH").unwrap()
}

#[tokio::test]
async fn presses_and_holds_the_watch_buttons() {
    let h = Harness::new(vec![]);
    with_watch(&h);
    assert_eq!(
        h.text(
            "press_button",
            json!({"device": "FAKE-WATCH", "button": "side"})
        )
        .await,
        "Pressed the side button."
    );
    assert_eq!(
        h.text(
            "press_button",
            json!({"device": "FAKE-WATCH", "button": "action"})
        )
        .await,
        "Pressed the action button."
    );
    assert_eq!(
        h.text(
            "press_button",
            json!({"device": "FAKE-WATCH", "button": "side", "hold_ms": 2000})
        )
        .await,
        "Held the side button for 2000 ms."
    );
    assert_eq!(
        watch(&h).events(),
        vec![
            FakeEvent::Button(HardwareButton::Side),
            FakeEvent::Button(HardwareButton::Action),
            FakeEvent::HeldButton(HardwareButton::Side, Duration::from_millis(2000)),
        ]
    );
    let summaries: Vec<String> = h.feed.finished().into_iter().map(|a| a.summary).collect();
    assert_eq!(summaries[2], "Hold side button for 2000 ms");
}

#[tokio::test]
async fn rejects_a_hold_out_of_range() {
    let h = Harness::new(vec![]);
    for hold in [0, 10_001] {
        assert!(matches!(
            h.call("press_button", json!({"button": "home", "hold_ms": hold}))
                .await,
            Err(ToolFailure::Invalid(_))
        ));
    }
}

#[tokio::test]
async fn turns_the_crown() {
    let h = Harness::new(vec![]);
    with_watch(&h);
    assert_eq!(
        h.text(
            "rotate_crown",
            json!({"device": "FAKE-WATCH", "amount": 100})
        )
        .await,
        "Turned the Digital Crown by 100 over 300 ms."
    );
    assert_eq!(
        h.text(
            "rotate_crown",
            json!({"device": "FAKE-WATCH", "amount": -27.5, "duration_ms": 0})
        )
        .await,
        "Turned the Digital Crown by -27.5 over 0 ms."
    );
    assert_eq!(
        watch(&h).events(),
        vec![
            FakeEvent::Crown(100.0, Duration::from_millis(300)),
            FakeEvent::Crown(-27.5, Duration::ZERO),
        ]
    );
}

#[tokio::test]
async fn the_crown_needs_a_watch_and_a_sensible_amount() {
    let h = Harness::new(vec![]);
    assert_eq!(
        h.call("rotate_crown", json!({"amount": 10}))
            .await
            .unwrap_err(),
        ToolFailure::Failed("This device has no Digital Crown.".into())
    );
    for amount in [json!(0), json!(1001), json!(-1001), json!("ten")] {
        assert!(matches!(
            h.call("rotate_crown", json!({"amount": amount})).await,
            Err(ToolFailure::Invalid(_))
        ));
    }
    assert!(matches!(
        h.call("rotate_crown", json!({})).await,
        Err(ToolFailure::Invalid(_))
    ));
    assert!(h.phone().events().is_empty());
}

#[tokio::test]
async fn rotate_crown_is_listed_only_while_a_watch_is_known() {
    let h = Harness::new(vec![]);
    let listed = h.session.offered_tools().await;
    assert!(!listed.contains(&Tool::RotateCrown));
    assert!(listed.contains(&Tool::PressButton));
    with_watch(&h);
    assert!(h.session.offered_tools().await.contains(&Tool::RotateCrown));
}

#[test]
fn the_watch_tools_take_their_turn_and_describe_the_buttons() {
    assert!(Tool::RotateCrown.is_serialized());
    assert!(!Tool::RotateCrown.needs_approval());
    let schema = serde_json::Value::Object(Tool::PressButton.input_schema());
    let buttons = &schema["properties"]["button"]["enum"];
    assert!(buttons.as_array().unwrap().contains(&json!("side")));
    assert!(buttons.as_array().unwrap().contains(&json!("action")));
    assert_eq!(schema["properties"]["hold_ms"]["type"], "integer");
    let crown = serde_json::Value::Object(Tool::RotateCrown.input_schema());
    assert_eq!(crown["required"], json!(["amount"]));
    assert_eq!(crown["properties"]["duration_ms"]["type"], "integer");
}

fn cover() -> ActiveDisplay {
    ActiveDisplay {
        id: 1,
        name: "Cover".into(),
        info: DisplayInfo {
            pixel_width: 1398.0,
            pixel_height: 2034.0,
            scale: 3.0,
        },
    }
}

#[tokio::test]
async fn a_foldable_reports_its_posture_and_display_with_its_settings() {
    let h = Harness::new(vec![]);
    let plain = h.text("get_device_settings", json!({})).await;
    assert!(!plain.contains("posture"), "{plain}");

    h.phone().set_posture_state(PostureState {
        posture: DevicePosture::Closed,
        settable: vec![],
        unsupported_reason: Some("This Xcode gives no way to fold a simulator".into()),
        display: Some(cover()),
    });
    let text = h.text("get_device_settings", json!({})).await;
    assert!(
        text.contains(
            "posture: closed (cannot be changed: This Xcode gives no way to fold a simulator.)"
        ),
        "{text}"
    );
    assert!(
        text.contains("display: Cover (screen 1), 466x678 points at 3x"),
        "{text}"
    );
}

#[test]
fn posture_lines_name_what_can_be_set() {
    let lines = tether_core::tools::settings::posture_lines(&PostureState {
        posture: DevicePosture::HalfOpen,
        settable: vec![DevicePosture::Closed, DevicePosture::Open],
        unsupported_reason: None,
        display: None,
    });
    assert_eq!(
        lines,
        vec!["posture: half_open (can be set to closed, open)"]
    );
}

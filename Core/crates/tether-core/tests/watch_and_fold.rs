//! Apple Watch controls (`press_button` with `side`, `action` and `hold_ms`, `rotate_crown`) and
//! the posture of a foldable in `get_device_settings` and `set_device_setting`, against the
//! scripted host.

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
        hinge_angle: None,
        angle_settable: false,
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
        hinge_angle: None,
        angle_settable: false,
    });
    assert_eq!(
        lines,
        vec!["posture: half_open (can be set to closed, open)"]
    );
}

fn settable_foldable() -> PostureState {
    PostureState {
        posture: DevicePosture::Closed,
        settable: vec![
            DevicePosture::Closed,
            DevicePosture::HalfOpen,
            DevicePosture::Open,
        ],
        unsupported_reason: None,
        display: Some(cover()),
        hinge_angle: Some(0.0),
        angle_settable: true,
    }
}

#[test]
fn posture_lines_show_the_hinge_angle() {
    let lines = tether_core::tools::settings::posture_lines(&settable_foldable());
    assert_eq!(
        lines[0],
        "posture: closed (can be set to closed, half_open, open)"
    );
    assert!(
        lines.contains(&"hinge_angle: 0° (0 closed to 180 flat; can be set)".to_owned()),
        "{lines:?}"
    );
}

#[tokio::test]
async fn a_fleet_device_can_change_posture_but_not_other_settings() {
    let host = Harness::new(vec![]);
    host.phone().set_posture_state(settable_foldable());
    let lease = std::sync::Arc::new(tether_core::device_holds::fake::FakeDeviceHolds::default());
    let session = tether_core::tools::ToolSession::new(
        host.host.clone(),
        tether_core::host::AgentClient::new("Fleet agent"),
    )
    .pin_virtual_device("FAKE-IPHONE".into(), lease.clone());
    let change = async |setting: &str, value: &str| {
        let args = json!({"device":"FAKE-IPHONE", "setting":setting,"value":value});
        session
            .call("set_device_setting", args.as_object().unwrap())
            .await
    };
    assert!(matches!(
        change("hinge_angle", "90").await,
        Err(ToolFailure::Denied(_))
    ));
    change("posture", "half_open").await.unwrap();
    lease.hold_for_person("FAKE-IPHONE");
    assert!(change("posture", "open").await.is_err());
    assert_eq!(
        host.phone().events(),
        vec![FakeEvent::Fold(FoldRequest::Posture(
            DevicePosture::HalfOpen
        ))]
    );
}

#[tokio::test]
async fn set_device_setting_folds_a_foldable_to_a_posture() {
    let h = Harness::new(vec![]);
    h.phone().set_posture_state(settable_foldable());
    let text = h
        .text(
            "set_device_setting",
            json!({"setting": "posture", "value": "Half Open"}),
        )
        .await;
    assert!(text.starts_with("Set posture to half_open on "), "{text}");
    assert!(text.contains("posture: half_open"), "{text}");
    assert!(text.contains("hinge_angle: 130°"), "{text}");
    assert!(
        h.phone()
            .events()
            .contains(&FakeEvent::Fold(FoldRequest::Posture(
                DevicePosture::HalfOpen
            )))
    );
}

#[tokio::test]
async fn set_device_setting_sets_the_hinge_angle() {
    let h = Harness::new(vec![]);
    h.phone().set_posture_state(settable_foldable());
    let text = h
        .text(
            "set_device_setting",
            json!({"setting": "hinge_angle", "value": 90}),
        )
        .await;
    assert!(text.contains("hinge_angle: 90°"), "{text}");
    assert!(text.contains("posture: half_open"), "{text}");
    let text = h
        .text(
            "set_device_setting",
            json!({"setting": "hinge_angle", "value": "180"}),
        )
        .await;
    assert!(text.contains("posture: open"), "{text}");
    assert!(
        h.phone()
            .events()
            .contains(&FakeEvent::Fold(FoldRequest::HingeAngle(180.0)))
    );
}

#[tokio::test]
async fn fold_values_are_checked_before_the_device_is_asked() {
    let h = Harness::new(vec![]);
    h.phone().set_posture_state(settable_foldable());
    for (setting, value, expected) in [
        (
            "posture",
            json!("sideways"),
            "\"closed\", \"half_open\", \"open\"",
        ),
        (
            "posture",
            json!("unknown"),
            "\"closed\", \"half_open\", \"open\"",
        ),
        ("hinge_angle", json!(200), "from 0 to 180"),
        ("hinge_angle", json!(-1), "from 0 to 180"),
        ("hinge_angle", json!(true), "from 0 to 180"),
    ] {
        let failure = h
            .call(
                "set_device_setting",
                json!({"setting": setting, "value": value}),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(&failure, ToolFailure::Invalid(message) if message.contains(expected)),
            "{setting} {failure}"
        );
    }
    assert!(
        !h.phone()
            .events()
            .iter()
            .any(|e| matches!(e, FakeEvent::Fold(_)))
    );
}

#[tokio::test]
async fn folding_fails_with_the_reason_where_it_cannot() {
    let h = Harness::new(vec![]);
    let failure = h
        .call(
            "set_device_setting",
            json!({"setting": "posture", "value": "open"}),
        )
        .await
        .unwrap_err();
    assert!(
        failure.to_string().contains("only a foldable device"),
        "{failure}"
    );

    h.phone().set_posture_state(PostureState {
        posture: DevicePosture::Closed,
        settable: vec![],
        unsupported_reason: Some("This simulator cannot be folded from outside".into()),
        display: Some(cover()),
        hinge_angle: None,
        angle_settable: false,
    });
    let failure = h
        .call(
            "set_device_setting",
            json!({"setting": "hinge_angle", "value": 90}),
        )
        .await
        .unwrap_err();
    assert!(
        failure.to_string().contains(
            "cannot set hinge_angle to 90°: This simulator cannot be folded from outside."
        ),
        "{failure}"
    );
}

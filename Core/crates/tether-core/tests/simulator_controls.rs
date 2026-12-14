mod common;

use common::Harness;
use serde_json::json;
use tether_core::host::ApprovalDecision;
use tether_core::model::{DeviceKind, DevicePlatform};
use tether_core::testing::FakeEvent;
use tether_core::tools::ToolFailure;

#[tokio::test]
async fn paste_asks_on_each_call_and_only_dispatches_approved_text() {
    let h = Harness::new(vec![
        Some(ApprovalDecision::AllowOnce),
        Some(ApprovalDecision::Deny),
    ]);
    let unicode = "Résumé 👋\n日本語";
    let result = h.text("paste_text", json!({"text": unicode})).await;
    assert_eq!(
        result,
        "Copied the text to the device's pasteboard and pasted it."
    );
    assert!(matches!(
        h.call("paste_text", json!({"text": "declined", "insert": false}))
            .await,
        Err(ToolFailure::Denied(_))
    ));
    assert_eq!(h.approvals.asked_titles().len(), 2);
    assert_eq!(
        h.phone().events(),
        vec![FakeEvent::Paste {
            text: unicode.into(),
            insert: true
        }]
    );
}

#[tokio::test]
async fn placeholder_dispatches_without_camera_approval() {
    let h = Harness::new(vec![]);
    let text = h
        .text("set_camera_feed", json!({"source": "placeholder"}))
        .await;
    assert!(text.contains("animated test pattern"));
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn an_android_emulator_is_asked_about_its_clipboard_not_a_simulator_pasteboard() {
    let h = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    let mut devices = tether_core::testing::sample_devices("fake");
    let mut android = devices[0].clone();
    android.id = "FAKE-ANDROID".into();
    android.name = "Fake Pixel".into();
    android.kind = DeviceKind::Emulator;
    android.platform = DevicePlatform::Android;
    devices.push(android);
    h.backend.set_devices(devices);
    let result = h
        .text(
            "paste_text",
            json!({"device": "FAKE-ANDROID", "text": "Xin chào", "insert": false}),
        )
        .await;
    assert_eq!(result, "Copied the text to the device's pasteboard.");
    assert_eq!(
        h.approvals.asked_titles(),
        vec!["Write to the clipboard on Fake Pixel?"]
    );
    let session = h.backend.fake_session("FAKE-ANDROID").unwrap();
    assert_eq!(
        session.events(),
        vec![FakeEvent::Paste {
            text: "Xin chào".into(),
            insert: false
        }]
    );
}

#[tokio::test]
async fn reading_the_pasteboard_asks_once_and_returns_its_text_or_null() {
    let h = Harness::new(vec![Some(ApprovalDecision::AllowForSession)]);
    h.phone().set_pasteboard(Some("Résumé 👋\n"));
    let first = h.text("get_pasteboard", json!({})).await;
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&first).unwrap(),
        json!({"text": "Résumé 👋\n"})
    );
    h.phone().set_pasteboard(None);
    let second = h.text("get_pasteboard", json!({})).await;
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&second).unwrap(),
        json!({"text": null})
    );
    assert_eq!(
        h.approvals.asked_titles(),
        vec!["Read the pasteboard on Fake iPhone?"]
    );
}

#[tokio::test]
async fn a_declined_read_returns_nothing_of_the_pasteboard() {
    let h = Harness::new(vec![Some(ApprovalDecision::Deny)]);
    h.phone().set_pasteboard(Some("secret"));
    assert!(matches!(
        h.call("get_pasteboard", json!({})).await,
        Err(ToolFailure::Denied(_))
    ));
}

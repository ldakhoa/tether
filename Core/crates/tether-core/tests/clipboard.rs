mod common;

use common::Harness;
use serde_json::{Value, json};
use tether_core::host::ApprovalDecision;
use tether_core::model::{DeviceKind, DevicePlatform};
use tether_core::testing::FakeEvent;
use tether_core::tools::ToolFailure;
use tether_core::tools::clipboard::{
    EMPTY_CLIPBOARD, EMULATOR_LIMIT, MAX_TEXT_BYTES, NOTHING_COPIED,
};

fn failed(result: Result<tether_core::tools::ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Failed(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

async fn answer(h: &Harness, arguments: Value) -> Value {
    serde_json::from_str(&h.text("copy_selection", arguments).await).unwrap()
}

/// The harness's devices and one more, of this platform and kind.
fn with_device(h: &Harness, platform: DevicePlatform, kind: DeviceKind) {
    let mut devices = tether_core::testing::sample_devices("fake");
    let mut other = devices[0].clone();
    other.id = "FAKE-OTHER".into();
    other.name = "Fake Other".into();
    other.platform = platform;
    other.kind = kind;
    devices.push(other);
    h.backend.set_devices(devices);
}

#[tokio::test]
async fn copying_returns_what_the_key_copied_without_asking() {
    let h = Harness::new(vec![]);
    h.phone().set_clipboard_contents("what was there before");
    h.phone().set_selection(Some("selected\ntext"));
    assert_eq!(h.text("copy_selection", json!({})).await, "selected\ntext");
    assert_eq!(
        answer(&h, json!({"cut": true, "format": "json"})).await,
        json!({"copied": true, "text": "selected\ntext"})
    );
    assert_eq!(
        h.phone().events(),
        vec![
            FakeEvent::Copied { cut: false },
            FakeEvent::Copied { cut: true }
        ]
    );
    assert!(h.approvals.asked_titles().is_empty());
    // The activity list says what was done, never what was copied.
    let activities = format!("{:?}", h.feed.finished());
    assert!(activities.contains("Cut the selection"), "{activities}");
    assert!(!activities.contains("selected"), "{activities}");
}

#[tokio::test]
async fn a_copy_of_nothing_says_so_and_returns_nothing_of_the_clipboard() {
    let h = Harness::new(vec![]);
    h.phone().set_clipboard_contents("copied on the Mac");
    assert_eq!(
        failed(h.call("copy_selection", json!({})).await),
        NOTHING_COPIED
    );
    assert_eq!(
        answer(&h, json!({"format": "json"})).await,
        json!({"copied": false, "pressed": true, "reason": NOTHING_COPIED})
    );
}

#[tokio::test]
async fn an_emulator_that_copied_nothing_names_its_limit_too() {
    let h = Harness::new(vec![]);
    with_device(&h, DevicePlatform::Android, DeviceKind::Emulator);
    assert_eq!(
        failed(
            h.call("copy_selection", json!({"device": "Fake Other"}))
                .await
        ),
        format!("{NOTHING_COPIED} {EMULATOR_LIMIT}")
    );
}

#[tokio::test]
async fn a_device_without_a_clipboard_gets_its_reason_and_no_key() {
    let h = Harness::new(vec![]);
    h.phone()
        .set_clipboard_unavailable(Some("No clipboard here."));
    assert_eq!(
        failed(h.call("copy_selection", json!({})).await),
        "No clipboard here."
    );
    assert_eq!(
        answer(&h, json!({"format": "json"})).await,
        json!({"copied": false, "pressed": false, "reason": "No clipboard here."})
    );
    assert_eq!(
        failed(h.call("set_clipboard", json!({"text": "x"})).await),
        "No clipboard here."
    );
    assert!(h.phone().events().is_empty());
}

#[tokio::test]
async fn text_too_long_to_send_stays_on_the_device() {
    let h = Harness::new(vec![]);
    // Fits as it is, not as a JSON string, where each line break is two bytes.
    h.phone()
        .set_selection(Some(&"\n".repeat(MAX_TEXT_BYTES / 2)));
    assert_eq!(
        h.text("copy_selection", json!({})).await.len(),
        MAX_TEXT_BYTES / 2
    );
    let reply = answer(&h, json!({"format": "json"})).await;
    assert_eq!(reply["copied"], false);
    assert_eq!(reply["pressed"], true);
    assert!(reply["reason"].as_str().unwrap().contains("too large"));
}

#[tokio::test]
async fn reading_the_clipboard_asks_the_person() {
    let h = Harness::new(vec![
        Some(ApprovalDecision::AllowOnce),
        Some(ApprovalDecision::Deny),
        Some(ApprovalDecision::AllowForSession),
    ]);
    h.phone().set_clipboard_contents("on the clipboard");
    assert_eq!(h.text("get_clipboard", json!({})).await, "on the clipboard");
    assert!(matches!(
        h.call("get_clipboard", json!({})).await,
        Err(ToolFailure::Denied(_))
    ));
    h.phone().set_clipboard_contents("");
    assert_eq!(h.text("get_clipboard", json!({})).await, EMPTY_CLIPBOARD);
    // Allowed for the session, the ordinary kind of approval: no fourth question.
    assert_eq!(h.text("get_clipboard", json!({})).await, EMPTY_CLIPBOARD);
    let asked = h.approvals.asked_titles();
    assert_eq!(asked.len(), 3);
    assert!(asked[0].starts_with("Read the clipboard of "), "{asked:?}");
}

#[tokio::test]
async fn a_device_whose_kind_has_no_clipboard_is_refused_without_a_question() {
    for (platform, kind, expected) in [
        (
            DevicePlatform::Ios,
            DeviceKind::Physical,
            "real iPhone or iPad",
        ),
        (
            DevicePlatform::Android,
            DeviceKind::Physical,
            "over gRPC. Pasting still types the text.",
        ),
        (
            DevicePlatform::WatchOs,
            DeviceKind::Simulator,
            "watchOS simulator",
        ),
        (
            DevicePlatform::VisionOs,
            DeviceKind::Simulator,
            "visionOS simulator",
        ),
    ] {
        let h = Harness::new(vec![]);
        with_device(&h, platform, kind);
        let message = failed(
            h.call("get_clipboard", json!({"device": "FAKE-OTHER"}))
                .await,
        );
        assert!(message.contains(expected), "{message}");
        assert!(h.approvals.asked_titles().is_empty());
    }
}

#[tokio::test]
async fn a_device_that_cannot_give_its_clipboard_is_refused_before_the_question() {
    let h = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    h.phone().set_clipboard_unavailable(Some(
        "The clipboard needs an emulator that Tether controls over gRPC.",
    ));
    assert_eq!(
        failed(h.call("get_clipboard", json!({})).await),
        "The clipboard needs an emulator that Tether controls over gRPC."
    );
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn setting_the_clipboard_does_not_ask_and_pastes_nothing() {
    let h = Harness::new(vec![]);
    assert_eq!(
        h.text("set_clipboard", json!({"text": "Xin chào 👋"}))
            .await,
        "Put the text on the device's clipboard."
    );
    assert_eq!(
        h.text("set_clipboard", json!({"text": ""})).await,
        "Emptied the device's clipboard."
    );
    assert_eq!(
        h.phone().events(),
        vec![
            FakeEvent::ClipboardSet("Xin chào 👋".into()),
            FakeEvent::ClipboardSet(String::new())
        ]
    );
    assert!(h.approvals.asked_titles().is_empty());
    assert!(matches!(
        h.call(
            "set_clipboard",
            json!({"text": "a".repeat(MAX_TEXT_BYTES + 1)})
        )
        .await,
        Err(ToolFailure::Invalid(_))
    ));
}

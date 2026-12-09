mod common;

use common::Harness;
use serde_json::json;
use tether_core::host::ApprovalDecision;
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
    assert!(result.contains("pressed Cmd+V"));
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

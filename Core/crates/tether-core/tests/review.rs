//! End-to-end tests for visual review tools: `request_review`, `list_reviews`, `get_review`,
//! `resolve_note`, `save_review`, and browser access through `RemoteTools`.

mod common;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use common::*;
use serde_json::{Value, json};
use tether_core::accessibility::pixels::Pixels;
use tether_core::host::AgentClient;
use tether_core::model::{Rect, Size};
use tether_core::review::{
    AnnotationShape, ElementAnchor, FixedReviewHost, NoteKind, ReviewContextOptions, ReviewDraft,
    ReviewHost, ReviewHostOutcome, ReviewNoteDraft, ReviewOutcome, ReviewRequest,
    ReviewScreenDraft, ReviewStore,
};
use tether_core::tools::remote::RemoteTools;
use tether_core::tools::{Content, ToolFailure};
use tokio_util::sync::CancellationToken;

fn sample_png(w: u32, h: u32, color: [u8; 3]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(w as usize * h as usize * 3);
    for _ in 0..(w as usize * h as usize) {
        rgb.extend_from_slice(&color);
    }
    Pixels {
        width: w,
        height: h,
        rgb,
    }
    .to_png()
}

struct SubmittingReviewHost {
    store: Arc<ReviewStore>,
}

#[async_trait]
impl ReviewHost for SubmittingReviewHost {
    async fn request_review(&self, request: ReviewRequest) -> ReviewHostOutcome {
        let draft = ReviewDraft {
            expected_revision: None,
            device_generation: None,
            device_id: request.device_id,
            device_name: request.device_name,
            device_kind: "simulator".into(),
            requested_by: request.client.map(|c| c.name),
            prompt: Some(request.message),
            outcome: ReviewOutcome::Submitted,
            context: ReviewContextOptions::default(),
            screens: vec![ReviewScreenDraft {
                title: Some("Booking".into()),
                bundle_id: Some("com.example.Lakeside".into()),
                size: Size::new(402.0, 874.0),
                scale: 1.0,
                png_bytes: sample_png(402, 874, [24, 24, 28]),
                elements: vec![],
            }],
            notes: vec![ReviewNoteDraft {
                number: 1,
                screen_index: 1,
                kind: NoteKind::Bug,
                text: "Heart stays empty after tapping".into(),
                shapes: vec![AnnotationShape::Rect {
                    frame: Rect::new(340.0, 60.0, 50.0, 50.0),
                    color: "#ff3b30".into(),
                }],
                elements: vec![ElementAnchor {
                    reference: Some("@e11".into()),
                    role: "Button".into(),
                    label: Some("Save to favorites".into()),
                    value: Some("Not saved".into()),
                    identifier: Some("save_favorite".into()),
                    enabled: true,
                    frame: Rect::new(346.0, 66.0, 44.0, 44.0),
                }],
                linked_notes: vec![],
                network: vec![],
            }],
            network_summary: None,
            logs_summary: None,
        };
        let saved = self.store.save_review(draft).unwrap();
        ReviewHostOutcome::Submitted {
            review_id: saved.id,
        }
    }
}

#[tokio::test]
async fn request_review_approved_and_declined_and_nobody_there() {
    let approved = Harness::with(vec![], |host| {
        host.review_host = Some(Arc::new(FixedReviewHost(ReviewHostOutcome::Approved)));
    });
    let output = approved
        .call("request_review", json!({"message": "Check booking screen"}))
        .await
        .unwrap();
    assert!(output.joined_text().contains("approved the screen"));

    let declined = Harness::with(vec![], |host| {
        host.review_host = Some(Arc::new(FixedReviewHost(ReviewHostOutcome::Declined)));
    });
    let err = declined
        .call("request_review", json!({"message": "Check booking screen"}))
        .await
        .unwrap_err();
    assert!(matches!(err, ToolFailure::Denied(_)));

    let nobody = Harness::with(vec![], |host| {
        host.review_host = None;
    });
    let err = nobody
        .call("request_review", json!({"message": "Check booking screen"}))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Nobody is here to review"));
}

#[tokio::test]
async fn request_review_returns_notes_and_images_then_resolve_note_closes_loop() {
    let harness = Harness::with(vec![], |host| {
        host.review_host = Some(Arc::new(SubmittingReviewHost {
            store: Arc::clone(&host.reviews),
        }));
    });

    let output = harness
        .call(
            "request_review",
            json!({"message": "Please verify favorites button"}),
        )
        .await
        .unwrap();
    let text = output.joined_text();
    assert!(text.contains("Review r1"), "{text}");
    assert!(text.contains("① bug"), "{text}");
    assert!(text.contains("@e11 Button \"Save to favorites\""), "{text}");
    assert!(text.contains("Heart stays empty after tapping"), "{text}");
    let image_count = output
        .content
        .iter()
        .filter(|c| matches!(c, Content::Image { .. }))
        .count();
    // Marked screenshot + note-1 crop.
    assert_eq!(image_count, 2);

    // list_reviews shows the open review.
    let listed = harness
        .call("list_reviews", json!({"open_only": true, "format": "json"}))
        .await
        .unwrap();
    let parsed: Value = serde_json::from_str(&listed.joined_text()).unwrap();
    assert_eq!(parsed["reviews"].as_array().unwrap().len(), 1);
    assert_eq!(parsed["reviews"][0]["id"], "r1");
    assert_eq!(parsed["reviews"][0]["openNotes"], 1);

    // get_review("latest") reads it back.
    let fetched = harness
        .call(
            "get_review",
            json!({"id": "latest", "include_images": false}),
        )
        .await
        .unwrap();
    assert!(fetched.joined_text().contains("Review r1"));

    // resolve_note closes the note and captures an after-crop.
    let resolved = harness
        .call(
            "resolve_note",
            json!({
                "review_id": "r1",
                "note": 1,
                "summary": "Fixed favorite toggle state update."
            }),
        )
        .await
        .unwrap();
    assert!(
        resolved
            .joined_text()
            .contains("All notes in this review are now addressed."),
        "{}",
        resolved.joined_text()
    );

    // No open reviews remain.
    let open_after = harness
        .call("list_reviews", json!({"open_only": true, "format": "json"}))
        .await
        .unwrap();
    let parsed_after: Value = serde_json::from_str(&open_after.joined_text()).unwrap();
    assert!(parsed_after["reviews"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn paired_browser_can_save_review_and_unblock_pending_request_review() {
    struct HangingHost;
    #[async_trait]
    impl ReviewHost for HangingHost {
        async fn request_review(&self, _request: ReviewRequest) -> ReviewHostOutcome {
            std::future::pending::<ReviewHostOutcome>().await
        }
    }

    let harness = Arc::new(Harness::with(vec![], |host| {
        host.review_host = Some(Arc::new(HangingHost));
    }));

    let agent = Arc::clone(&harness);
    let agent_task = tokio::spawn(async move {
        agent
            .call("request_review", json!({"message": "Review from browser"}))
            .await
    });

    // Wait until the pending request is registered in ReviewStore.
    let request_id = loop {
        let pending = harness.host.reviews.pending(Some("FAKE-IPHONE"));
        if let Some(req) = pending.first() {
            break req.id.clone();
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };

    let remote = RemoteTools::new(Arc::clone(&harness.host));
    let listed = remote
        .call(
            AgentClient::new("Browser"),
            "FAKE-IPHONE",
            "list_reviews",
            r#"{"format":"json"}"#,
            Duration::from_secs(5),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let list_json: Value = serde_json::from_str(&listed.joined_text()).unwrap();
    assert_eq!(list_json["pending"][0]["id"], request_id);

    // Browser submits a note answering the pending request_review.
    let registration = harness.phone().review_registration();
    let save_args = json!({
        "device_registration":registration,
        "request_id": request_id,
        "notes": [{
            "number": 1,
            "kind": "change",
            "text": "Align total with price",
            "shapes": [{"kind": "rect", "frame": {"x": 20, "y": 100, "width": 120, "height": 30}, "color": "#ff3b30"}]
        }]
    })
    .to_string();
    let saved = remote
        .call(
            AgentClient::new("Browser"),
            "FAKE-IPHONE",
            "save_review",
            &save_args,
            Duration::from_secs(5),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(saved.joined_text().contains("Review r1"));

    // The agent's blocked request_review unblocks with the browser's review!
    let agent_result = agent_task.await.unwrap().unwrap();
    assert!(
        agent_result
            .joined_text()
            .contains("Align total with price")
    );

    // Browser can read raw screen image for in-place editing.
    let raw_detail = remote
        .call(
            AgentClient::new("Browser"),
            "FAKE-IPHONE",
            "get_review",
            r#"{"id":"r1","include_images":true,"raw_screens":true,"format":"json"}"#,
            Duration::from_secs(5),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let raw_json: Value = serde_json::from_str(&raw_detail.joined_text()).unwrap();
    assert_eq!(raw_json["inlineImages"], json!(["screen-1.png"]));
    let image_count = raw_detail
        .content
        .iter()
        .filter(|c| matches!(c, tether_core::tools::Content::Image { .. }))
        .count();
    assert_eq!(image_count, 1);

    // Browser can edit r1 in-place without creating r2.
    let edit_args = json!({
        "device_registration":registration,
        "review_id": "r1",
        "edit_token": raw_json["editToken"],
        "format": "json",
        "notes": [{
            "number": 1,
            "kind": "bug",
            "text": "Updated from browser",
            "shapes": [{"kind": "rect", "frame": {"x": 20, "y": 100, "width": 120, "height": 30}, "color": "#0a84ff"}]
        }]
    })
    .to_string();
    let edited = remote
        .call(
            AgentClient::new("Browser"),
            "FAKE-IPHONE",
            "save_review",
            &edit_args,
            Duration::from_secs(5),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let edited_json: Value = serde_json::from_str(&edited.joined_text()).unwrap();
    assert_ne!(edited_json["editToken"], raw_json["editToken"]);
    assert_eq!(edited_json["id"], "r1");
    assert_eq!(edited_json["notes"][0]["text"], "Updated from browser");

    // Browser can accept a note and delete the review.
    let accepted = remote
        .call(
            AgentClient::new("Browser"),
            "FAKE-IPHONE",
            "save_review",
            &json!({"device_registration":registration,"review_id":"r1","edit_token":edited_json["editToken"],"format":"json","note_status":{"note":1,"status":"accepted"}}).to_string(),
            Duration::from_secs(5),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let accepted_json: Value = serde_json::from_str(&accepted.joined_text()).unwrap();
    assert_ne!(accepted_json["editToken"], edited_json["editToken"]);
    assert_eq!(accepted_json["notes"][0]["status"], "accepted");

    let deleted = remote
        .call(
            AgentClient::new("Browser"),
            "FAKE-IPHONE",
            "save_review",
            &json!({"device_registration":registration,"review_id":"r1","edit_token":accepted_json["editToken"],"remove":true})
                .to_string(),
            Duration::from_secs(5),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(deleted.joined_text().contains("Deleted review r1"));
    assert!(harness.host.reviews.list(None, false, 10).is_empty());
}

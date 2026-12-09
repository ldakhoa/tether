//! Ref snapshots, gestures and settle through the tool pipeline.

mod common;

use common::Harness;
use serde_json::{Value, json};
use tether_core::model::{Point, Rect, TouchPhase, UiElement};
use tether_core::orientation::DeviceOrientation;

fn screen(title: &str, button: &str, y: f64) -> UiElement {
    UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
        UiElement::new("Heading", Rect::new(24.0, 40.0, 200.0, 40.0)).label(title),
        UiElement::new("Button", Rect::new(24.0, y, 200.0, 40.0))
            .identifier("primary")
            .label(button),
    ])
}

async fn output(h: &Harness, tool: &str, args: Value) -> Value {
    serde_json::from_str(&h.text(tool, args).await).unwrap()
}

#[tokio::test]
async fn tap_at_the_live_center_then_settle_and_use_the_diff_ref() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(screen("Welcome", "Continue", 150.0));
    let first = output(&h, "describe_ui", json!({"refs": true, "format": "json"})).await;
    assert_eq!(first["elements"][1]["ref"], "@e2");
    phone.set_ui_tree(screen("Welcome", "Continue", 230.0));
    phone.set_tree_after_tap(screen("Details", "Finish", 300.0));

    let tapped = output(&h, "tap", json!({"ref": "@e2", "settle": true})).await;
    assert_eq!(tapped["settle"]["settled"], true);
    assert_eq!(tapped["settle"]["reason"], "ax-quiet");
    assert!(tapped["settle"]["waited_ms"].as_u64().unwrap() >= 250);
    assert_eq!(tapped["diff"]["removed"][1]["ref"], "@e2");
    let added = &tapped["diff"]["added"][1];
    assert_eq!(added["label"], "Finish");
    assert_eq!(added["ref"], "@e4");
    let center = Point::new(124.0, 250.0);
    assert_eq!(
        phone.touches(),
        [(TouchPhase::Began, center), (TouchPhase::Ended, center)]
    );
    h.text("tap", json!({"ref": added["ref"]})).await;
    assert_eq!(
        phone.touches().last(),
        Some(&(TouchPhase::Ended, Point::new(124.0, 320.0)))
    );
}

#[tokio::test]
async fn unsuitable_refs_never_send_a_touch() {
    let h = Harness::new(vec![]);
    let failure = |error: tether_core::tools::ToolFailure| error.to_string();
    let no_snapshot = h.call("tap", json!({"ref": "@e1"})).await.unwrap_err();
    assert!(failure(no_snapshot).starts_with("no_snapshot:"));

    let phone = h.phone();
    phone.set_ui_tree(screen("Welcome", "Continue", 230.0));
    h.text("describe_ui", json!({"refs": true})).await;
    let unknown = h.call("tap", json!({"ref": "@e99"})).await.unwrap_err();
    assert!(failure(unknown).starts_with("unknown_ref:"));

    phone.set_ui_tree(screen("Welcome", "Continue", 880.0));
    let offscreen = h
        .call("double_tap", json!({"ref": "@e2"}))
        .await
        .unwrap_err();
    assert!(failure(offscreen).starts_with("offscreen:"));

    phone.set_ui_tree(screen("Details", "Finish", 230.0));
    let stale = h
        .call("long_press", json!({"ref": "@e2"}))
        .await
        .unwrap_err();
    assert!(failure(stale).starts_with("stale_ref:"));
    assert!(phone.touches().is_empty());
}

#[tokio::test]
async fn settle_reports_quiet_frames_in_upright_space() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_display_change_tokens(&[42]);
    phone.set_orientation(DeviceOrientation::LandscapeLeft);
    let result = output(&h, "settle", json!({"format": "json"})).await;
    assert_eq!(result["reason"], "frames-quiet");
    assert_eq!(result["settled"], true);
    assert!(!result["diff"]["added"].as_array().unwrap().is_empty());

    let next = output(&h, "settle", json!({"format": "json"})).await;
    assert_eq!(
        next["diff"],
        json!({"added": [], "removed": [], "changed": []})
    );
}

#[tokio::test]
async fn settle_times_out_cleanly_and_returns_the_changes_it_could_read() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(screen("Welcome", "Continue", 230.0));
    h.text("describe_ui", json!({"refs": true})).await;
    h.phone().set_ui_tree(screen("Details", "Finish", 230.0));
    let result = output(&h, "settle", json!({"timeout_ms": 30, "format": "json"})).await;
    assert_eq!(result["settled"], false);
    assert_eq!(result["reason"], "timeout");
    assert!(result["waited_ms"].as_u64().unwrap() >= 30);
    assert_eq!(result["diff"]["added"][1]["ref"], "@e4");
}

#[tokio::test]
async fn settle_waits_for_the_tree_and_display_token_to_stop_changing() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    // The first pair changes only the token. The second pair changes only the tree.
    phone.set_display_change_tokens(&[1, 2]);
    let moving = screen("Welcome", "Continue", 140.0);
    phone.show_ui_trees_first(vec![moving.clone(), moving]);
    phone.set_ui_tree(screen("Welcome", "Continue", 230.0));
    let result = output(&h, "settle", json!({"format": "json"})).await;
    assert_eq!(result["reason"], "frames-quiet");
    assert!(result["waited_ms"].as_u64().unwrap() >= 750);
}

#[tokio::test]
async fn each_device_has_its_own_refs_and_diff_baseline() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(screen("Phone", "Open", 180.0));
    h.text(
        "describe_ui",
        json!({"refs": true, "device": "Fake iPhone"}),
    )
    .await;
    h.text("boot_device", json!({"device": "Fake iPad"})).await;

    let error = h
        .call("tap", json!({"ref": "@e2", "device": "Fake iPad"}))
        .await
        .unwrap_err();
    assert!(error.to_string().starts_with("no_snapshot:"));
    let tablet = h.backend.fake_session("FAKE-IPAD").unwrap();
    tablet.set_ui_tree(screen("Tablet", "Load", 310.0));
    h.text("describe_ui", json!({"refs": true, "device": "Fake iPad"}))
        .await;

    phone.set_ui_tree(screen("Phone", "Opened", 180.0));
    let tablet_result = output(
        &h,
        "settle",
        json!({"device": "Fake iPad", "format": "json"}),
    )
    .await;
    assert_eq!(
        tablet_result["diff"],
        json!({"added": [], "removed": [], "changed": []})
    );
    let phone_result = output(
        &h,
        "settle",
        json!({"device": "Fake iPhone", "format": "json"}),
    )
    .await;
    assert_eq!(
        phone_result["diff"]["changed"][0]["after"]["label"],
        "Opened"
    );

    h.text("tap", json!({"ref": "@e2", "device": "Fake iPad"}))
        .await;
    assert_eq!(
        tablet.touches().last(),
        Some(&(TouchPhase::Ended, Point::new(124.0, 330.0)))
    );
    assert!(phone.touches().is_empty());
}

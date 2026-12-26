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
async fn only_target_checks_may_narrow_hit_testing() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(screen("Welcome", "Continue", 150.0));
    let snapshot = output(&h, "describe_ui", json!({"refs": true, "format": "json"})).await;
    assert_eq!(phone.target_reads(), 0);

    phone.set_tree_after_tap(screen("Details", "Finish", 150.0));
    let result = h
        .text(
            "batch",
            json!({"steps": [
                {"tool":"tap", "arguments":{"ref":snapshot["elements"][1]["ref"]}},
                {"tool":"wait_for", "arguments":{"label":"Finish"}},
                {"tool":"describe_ui", "arguments":{"refs":true}}
            ]}),
        )
        .await;
    assert!(result.contains("Finish"));
    assert_eq!(phone.target_reads(), 1);

    h.text("tap", json!({"identifier": "primary", "settle": true}))
        .await;
    // Both position checks may narrow sampling. The settle reads must be complete.
    assert_eq!(phone.target_reads(), 3);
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

#[tokio::test(start_paused = true)]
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

/// A price that changes on every read, in a label whose width follows its text.
fn ticker(price: u32) -> UiElement {
    let text = format!("BTC {price}");
    UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
        UiElement::new(
            "StaticText",
            Rect::new(24.0, 40.0, 8.0 * text.len() as f64, 20.0),
        )
        .label(text),
        UiElement::new("Button", Rect::new(24.0, 300.0, 200.0, 40.0)).label("Buy"),
    ])
}

#[tokio::test(start_paused = true)]
async fn settle_ends_when_only_text_keeps_changing() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    let tokens: Vec<u64> = (1..=40).collect();
    phone.set_display_change_tokens(&tokens);
    phone.show_ui_trees_first((1..=40).map(|i| ticker(9 * 10u32.pow(i % 4))).collect());
    let result = output(
        &h,
        "settle",
        json!({"format": "json", "allow_changing_text": true}),
    )
    .await;
    assert_eq!(result["reason"], "layout-quiet");
    assert_eq!(result["settled"], true);
    let waited = result["waited_ms"].as_u64().unwrap();
    assert!((600..2_000).contains(&waited), "waited {waited} ms");
}

#[tokio::test(start_paused = true)]
async fn settle_keeps_waiting_while_an_element_moves() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    let tokens: Vec<u64> = (1..=40).collect();
    phone.set_display_change_tokens(&tokens);
    phone.show_ui_trees_first(
        (0..40)
            .map(|i| screen("Welcome", "Continue", 100.0 + f64::from(i)))
            .collect(),
    );
    let result = output(&h, "settle", json!({"timeout_ms": 1_200, "format": "json"})).await;
    assert_eq!(result["reason"], "timeout");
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

#[tokio::test]
async fn tap_returns_the_exact_matching_tree_and_usable_refs() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(screen("Late", "Other", 166.0));
    let mut pending = screen("Early", "Confirm", 150.0);
    pending.children[1].value = Some("Not saved".into());
    let mut saved = screen("Ready", "Confirm", 150.0);
    saved.children[1].value = Some("Saved".into());
    phone.show_ui_trees_first(vec![pending, saved]);
    let answer = output(
        &h,
        "tap",
        json!({"x":30,"y":170,"wait_for":{"value":"Saved"},"return_ui":true,"format":"json"}),
    )
    .await;
    assert_eq!(answer["ui"]["elements"][0]["label"], "Ready");
    assert_eq!(phone.touches().len(), 2);
    let next = answer["ui"]["elements"][1]["ref"].clone();
    phone.set_ui_tree(screen("Ready", "Confirm", 150.0));
    phone.set_tree_after_tap(screen("Done", "Close", 160.0));
    let change = output(
        &h,
        "tap",
        json!({"ref":next,"wait_for":{"identifier":"primary","label":"Close"},"return_diff":true}),
    )
    .await;
    assert!(change["diff"].to_string().contains("Close"));
    assert_eq!(phone.touches().len(), 4);
}

#[tokio::test]
async fn invalid_observation_never_taps_and_timeout_never_retaps() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(screen("Before", "Start", 160.0));
    for mut args in [
        json!({"wait_for":{"typo":"Done"}}),
        json!({"wait_for":true}),
        json!({"wait_for":{"timeout_ms":0}}),
        json!({"wait_for":{"label":"Done"},"settle":true}),
        json!({"return_ui":true,"return_diff":true}),
        json!({"interactive_only":true}),
    ] {
        args["x"] = json!(40);
        args["y"] = json!(170);
        h.call("tap", args).await.unwrap_err();
    }
    assert!(phone.touches().is_empty());
    // The wait runs out after the tap went out: an error that still carries the screen.
    let timed_out = h
        .call(
            "tap",
            json!({"x":40,"y":170,"wait_for":{"label":"Done","timeout_ms":0},"return_ui":true}),
        )
        .await
        .unwrap();
    assert!(timed_out.is_error);
    let text = timed_out.joined_text();
    assert!(text.contains("Tapped"));
    assert!(text.contains("Timed out"));
    assert!(text.contains("@e"), "{text}");
    assert_eq!(phone.touches().len(), 2);
}

#[tokio::test]
async fn explicit_targets_and_unambiguous_intents_always_stay_local() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(screen("Welcome", "Continue", 150.0));
    let tree = output(&h, "describe_ui", json!({"refs":true,"format":"json"})).await;
    for args in [
        json!({"ref":tree["elements"][1]["ref"]}),
        json!({"identifier":"primary"}),
        json!({"label":"Continue"}),
        json!({"intent":"primary"}),
        json!({"intent":"continue"}),
    ] {
        h.text("tap", args).await;
    }
    assert!(phone.decision_inputs().is_empty());
    assert_eq!(phone.touches().len(), 10);
}

#[tokio::test]
async fn single_step_decision_must_still_match_the_same_screen() {
    use tether_core::device::TapDecision;
    let h = Harness::new(vec![]);
    let phone = h.phone();
    let mut first = screen("Private heading", "Continue", 150.0);
    first.children.push(
        UiElement::new("TextField", Rect::new(20.0, 240.0, 200.0, 40.0))
            .label("Private field")
            .value("Private value"),
    );
    phone.set_ui_tree(first.clone());
    phone.set_tap_decision(TapDecision::Choose(0));
    let args = json!({"intent":"Proceed to the next screen"});
    assert!(h.text("tap", args.clone()).await.contains("Route: Jev"));
    assert_eq!(phone.decision_inputs(), vec![vec!["Continue"]]);
    phone.show_ui_trees_first(vec![first.clone()]);
    phone.set_ui_tree(screen("Second", "Replace", 150.0));
    let e = h.call("tap", args.clone()).await.unwrap_err();
    assert!(e.to_string().contains("handoff:refresh"));
    for d in [
        TapDecision::Ask,
        TapDecision::Wait,
        TapDecision::Plan,
        TapDecision::Choose(1),
        TapDecision::Disabled,
        TapDecision::RateLimited,
        TapDecision::Unavailable,
    ] {
        phone.set_tap_decision(d);
        assert!(
            h.call("tap", args.clone())
                .await
                .unwrap_err()
                .to_string()
                .contains("No tap sent")
        );
    }
    first
        .children
        .push(UiElement::new("Button", Rect::new(20.0, 320.0, 200.0, 40.0)).label("Continue"));
    phone.set_ui_tree(first);
    phone.set_tap_decision(TapDecision::Choose(0));
    for args in [
        args,
        json!({"intent":"Continue"}),
        json!({"intent":" "}),
        json!({"ref":"@e1","intent":"Go"}),
        json!({"intent":"go","x":0,"y":0}),
    ] {
        h.call("tap", args).await.unwrap_err();
    }
    assert_eq!(phone.touches().len(), 2);
}

#[tokio::test]
async fn a_decision_does_not_override_the_keyboard_an_overlay_or_a_disabled_button() {
    use tether_core::device::TapDecision;
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_tap_decision(TapDecision::Choose(0));
    for role in ["Alert", "Sheet", "Keyboard"] {
        let mut tree = screen("Draft", "Preview", 560.0);
        tree.children
            .push(UiElement::new(role, Rect::new(0.0, 520.0, 402.0, 354.0)));
        phone.set_ui_tree(tree);
        for intent in ["Preview", "Show how it looks"] {
            h.call("tap", json!({"intent":intent})).await.unwrap_err();
        }
    }
    let mut disabled = screen("Draft", "Preview", 560.0);
    disabled.children[1].is_enabled = false;
    phone.set_ui_tree(disabled);
    for intent in ["Preview", "Show how it looks"] {
        h.call("tap", json!({"intent":intent})).await.unwrap_err();
    }
    phone.set_ui_tree(screen("Draft", "Preview", 560.0));
    phone.set_hit_test_result(Some(
        UiElement::new("Button", Rect::new(0.0, 520.0, 402.0, 200.0)).label("Other"),
    ));
    h.call("tap", json!({"intent":"Show how it looks"}))
        .await
        .unwrap_err();
    assert!(phone.touches().is_empty());
}

// Exercise the complete tool path with live frame tokens.
async fn assert_still_changing(case: &str, source: impl Fn(u32) -> UiElement) {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_display_change_tokens(&(1..=40).collect::<Vec<u64>>());
    phone.show_ui_trees_first((0..40).map(source).collect());
    let r = output(
        &h,
        "settle",
        json!({"format":"json","timeout_ms":1550,"allow_changing_text":true}),
    )
    .await;
    println!(
        "observed {case} reason={} settled={} ms={}",
        r["reason"], r["settled"], r["waited_ms"]
    );
    assert_eq!(r["reason"], "timeout", "{case}");
}

#[tokio::test(start_paused = true)]
async fn pixels_still_moving_static_tree() {
    assert_still_changing("frames_only", |_| screen("Welcome", "Continue", 250.0)).await;
}

#[tokio::test(start_paused = true)]
async fn button_moves_sideways_and_changes_text() {
    assert_still_changing("moving_button", |i| {
        let mut tree = screen("Welcome", &format!("Next {i}"), 250.0);
        tree.children[1].frame.x = if i % 2 == 0 { 10.0 } else { 185.0 };
        tree
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn frames_after_one_text_change() {
    assert_still_changing("once", |i| ticker(if i == 0 { 900 } else { 901 })).await;
}

#[tokio::test(start_paused = true)]
async fn slider_is_still_changing() {
    assert_still_changing("slider", |i| {
        let mut tree = screen("Welcome", "Continue", 250.0);
        tree.children[1].role = "Slider".to_owned();
        tree.children[1].value = Some(format!("{i}%"));
        tree
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn drifting_button_behind_ticker() {
    assert_still_changing("subpixel_drift", |i| {
        let mut tree = ticker(i);
        tree.children[1].frame.y += 0.4 * f64::from(i);
        tree
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn ticker_beside_webview_does_not_end_wait() {
    assert_still_changing("webview", |i| {
        let mut tree = ticker(i);
        tree.children.push(
            UiElement::new("WebView", Rect::new(10.0, 460.0, 380.0, 250.0)).identifier("hybrid"),
        );
        tree
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn accessibility_hint_changes() {
    assert_still_changing("hint", |i| {
        let mut tree = screen("Welcome", "Continue", 250.0);
        tree.children[1].hint = Some(format!("Next step {i}"));
        tree
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn changing_text_requires_explicit_opt_in() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_display_change_tokens(&(1..=40).collect::<Vec<u64>>());
    phone.show_ui_trees_first((0..40).map(ticker).collect());
    let r = output(&h, "settle", json!({"format":"json", "timeout_ms":1550})).await;
    assert_eq!(r["reason"], "timeout");
}

#[tokio::test(start_paused = true)]
async fn tap_cannot_return_layout_quiet_during_loading() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_display_change_tokens(&(1..=40).collect::<Vec<u64>>());
    phone.show_ui_trees_first((0..40).map(ticker).collect());
    let r = output(
        &h,
        "tap",
        json!({"x":64,"y":320,"settle":true,"format":"json","timeout_ms":1550}),
    )
    .await;
    assert_eq!(r["settle"]["reason"], "timeout");
    assert_eq!(phone.touches().len(), 2);
}

/// A settings row whose switch sits at its far end, as iOS reports it: one element as wide as
/// the row.
fn switch_row() -> UiElement {
    UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
        UiElement::new("CheckBox", Rect::new(36.0, 257.0, 330.0, 28.0))
            .identifier("SHOW_BORDERS")
            .label("Show Borders")
            .value("0")
            .traits(&["switch"]),
    ])
}

#[tokio::test]
async fn a_ref_touches_a_switch_row_where_a_selector_does() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(switch_row());
    let switch = Point::new(321.0, 271.0);

    h.text("tap", json!({"identifier": "SHOW_BORDERS"})).await;
    assert_eq!(phone.touches().last(), Some(&(TouchPhase::Ended, switch)));

    let snapshot = output(&h, "describe_ui", json!({"refs": true, "format": "json"})).await;
    let reference = snapshot["elements"][0]["ref"].clone();
    let tapped = h.text("tap", json!({"ref": reference})).await;
    assert!(tapped.contains("at (321, 271)"), "{tapped}");
    assert_eq!(phone.touches().last(), Some(&(TouchPhase::Ended, switch)));
    for tool in ["double_tap", "long_press"] {
        h.text(tool, json!({"ref": reference})).await;
        assert_eq!(
            phone.touches().last(),
            Some(&(TouchPhase::Ended, switch)),
            "{tool}"
        );
    }
}

#[tokio::test]
async fn a_ref_to_one_of_two_identical_buttons_touches_that_one() {
    let card = |y: f64| {
        UiElement::new("Group", Rect::new(0.0, y, 402.0, 120.0)).children(vec![
            UiElement::new("Button", Rect::new(24.0, y + 20.0, 160.0, 44.0)).label("Edit"),
            UiElement::new("Button", Rect::new(200.0, y + 20.0, 160.0, 44.0)).label("Practice"),
        ])
    };
    let tree = UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
        UiElement::new("Heading", Rect::new(24.0, 40.0, 200.0, 40.0)).label("Alarms"),
        card(120.0),
        card(300.0),
    ]);
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(tree);
    let snapshot = output(&h, "describe_ui", json!({"refs": true, "format": "json"})).await;
    let edits: Vec<_> = snapshot["elements"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["label"] == "Edit")
        .map(|e| e["ref"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(edits.len(), 2);
    for (edit, y) in [(&edits[1], 342.0), (&edits[0], 162.0)] {
        h.text("tap", json!({"ref": edit})).await;
        assert_eq!(
            phone.touches().last(),
            Some(&(TouchPhase::Ended, Point::new(104.0, y))),
            "{edit}"
        );
    }
}

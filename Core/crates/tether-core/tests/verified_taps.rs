//! A location from a previous observation is never proof of a new state.
mod common;
use common::Harness;
use serde_json::{Value, json};
use tether_core::model::{Rect, UiElement};

fn button(y: f64) -> UiElement {
    UiElement::new("Button", Rect::new(32., y, 160., 48.))
        .identifier("send")
        .label("Send")
}
fn status(text: &str) -> UiElement {
    UiElement::new("StaticText", Rect::new(30., 100., 180., 34.))
        .identifier("receipt")
        .label(text)
}
fn screen(text: &str) -> UiElement {
    UiElement::new("Application", Rect::new(0., 0., 402., 874.))
        .children(vec![button(180.), status(text)])
}
async fn fixture(tree: UiElement) -> Harness {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(tree);
    h.text("describe_ui", json!({"refs":true})).await;
    h
}
fn request() -> Value {
    json!({"x":110,"y":202,"wait_for":{"identifier":"receipt","label":"Done","timeout_ms":300}})
}

#[tokio::test]
async fn two_live_hits_confirm_only_the_wait_and_do_not_publish_a_tree() {
    let h = fixture(screen("Pending")).await;
    let phone = h.phone();
    phone.set_hit_sequence(vec![
        Some(status("Pending")),
        Some(status("Done")),
        Some(status("Done")),
    ]);
    // A full read would still say Pending in this fake.
    let result: Value = serde_json::from_str(&h.text("tap", request()).await).unwrap();
    assert!(result["wait_for"].as_str().unwrap().contains("Done"));
    assert!(result.get("ui").is_none());
    assert_eq!(phone.remaining_hits(), 0);
    phone.set_tree_after_tap(screen("Done"));
    let diff: Value = serde_json::from_str(
        &h.text("tap", json!({"x":110,"y":202,"return_diff":true}))
            .await,
    )
    .unwrap();
    assert!(diff["diff"].to_string().contains("Pending"));
    assert!(diff["diff"].to_string().contains("Done"));
}

#[tokio::test]
async fn a_transient_value_a_moved_element_or_another_recipient_cannot_confirm() {
    let mut wrong = status("Done");
    wrong.identifier = Some("other".into());
    let mut moved = status("Done");
    moved.frame.y = 800.;
    for last in [None, Some(wrong), Some(moved), Some(status("Pending"))] {
        let h = fixture(screen("Pending")).await;
        let phone = h.phone();
        phone.set_hit_sequence(vec![Some(status("Pending")), Some(status("Done")), last]);
        let error = h.call("tap", request()).await.unwrap_err();
        assert!(error.to_string().contains("Timed out"), "{error}");
        assert_eq!(phone.touches().len(), 2);
    }
}

#[tokio::test]
async fn a_requested_tree_or_diff_is_full_and_uses_the_new_observation() {
    for field in ["return_ui", "return_diff"] {
        let h = fixture(screen("Pending")).await;
        let phone = h.phone();
        phone.set_hit_sequence(vec![Some(status("Pending"))]);
        let mut after = screen("Done");
        after.children.push(
            UiElement::new("WebView", Rect::new(0., 300., 400., 420.)).children(vec![
                UiElement::new("Button", Rect::new(8., 330., 220., 44.)).label("View order"),
            ]),
        );
        phone.set_tree_after_tap(after);
        let mut args = request();
        args[field] = json!(true);
        let result = h.text("tap", args).await;
        assert!(result.contains("View order") && result.contains("Done"));
        assert_eq!(phone.remaining_hits(), 1);
    }
}

#[tokio::test]
async fn duplicates_web_content_and_negative_conditions_use_full_reads() {
    for case in ["duplicate", "web", "web-leaf", "gone", "short"] {
        let mut tree = screen("Pending");
        match case {
            "duplicate" => tree.children.push(status("Another")),
            "web-leaf" => tree.children[1].traits.push("webContent".into()),
            "web" => tree
                .children
                .push(UiElement::new("WebArea", Rect::new(10., 290., 310., 90.))),
            _ => {}
        }
        let h = fixture(tree).await;
        let phone = h.phone();
        phone.set_hit_sequence(vec![Some(status("Pending"))]);
        phone.set_tree_after_tap(screen("Done"));
        let mut args = request();
        if case == "gone" {
            args["wait_for"]["gone"] = json!(true);
            args["wait_for"]["label"] = json!("Pending");
        }
        if case == "short" {
            args["wait_for"]["timeout_ms"] = json!(0);
        }
        h.text("tap", args).await;
        assert_eq!(phone.remaining_hits(), 1, "{case}");
    }
}

#[tokio::test]
async fn a_web_hit_after_a_native_tap_cannot_replace_the_new_page() {
    let h = fixture(screen("Pending")).await;
    let phone = h.phone();
    let remote = status("Done").traits(&["webContent"]);
    phone.set_hit_sequence(vec![
        Some(status("Pending")),
        Some(remote.clone()),
        Some(remote),
    ]);
    // Two otherwise identical hits are not proof that the native control changed.
    let error = h.call("tap", request()).await.unwrap_err();
    assert!(error.to_string().contains("Timed out"), "{error}");
    assert_eq!(phone.touches().len(), 2);
}

#[tokio::test]
async fn a_known_button_still_requires_a_matching_live_recipient() {
    let h = fixture(screen("Pending")).await;
    let phone = h.phone();
    phone.set_native_tap_tree(screen("Pending"));
    phone.set_hit_test(Some(button(180.)));
    h.text("tap", json!({"identifier":"send"})).await;
    assert_eq!(phone.target_reads(), 0);
    assert_eq!(phone.touches().len(), 2);
    let mut cover = button(180.);
    cover.identifier = Some("cover".into());
    phone.set_hit_test(Some(cover));
    let error = h
        .call("tap", json!({"identifier":"send"}))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("covered"), "{error}");
    assert!(phone.target_reads() >= 2);
    assert_eq!(phone.touches().len(), 2);
}

#[tokio::test]
async fn actions_publish_the_matching_tree_without_an_extra_read() {
    for (name, mut arguments) in [
        (
            "swipe",
            json!({"from_x":80,"from_y":350,"to_x":80,"to_y":170,"duration_ms":16}),
        ),
        ("type_text", json!({"text":"hello"})),
        ("launch_app", json!({"bundle_id":"com.example.Notes"})),
    ] {
        let h = fixture(screen("Pending")).await;
        let phone = h.phone();
        phone.set_ui_tree(screen("Later"));
        let reads = if name == "type_text" {
            vec![screen("Before typing"), screen("Ready")]
        } else {
            vec![screen("Ready")]
        };
        phone.show_ui_trees_first(reads);
        arguments["wait_for"] = json!({"identifier":"receipt","label":"Ready","timeout_ms":0});
        arguments["return_ui"] = json!(true);
        let answer: Value = serde_json::from_str(&h.text(name, arguments).await).unwrap();
        assert_eq!(answer["ui"]["elements"][1]["label"], "Ready", "{name}");
        assert!(answer["wait_for"].as_str().unwrap().contains("Ready"));
        assert!(!answer.to_string().contains("Later"));
        let change = h
            .text("type_text", json!({"text":"a","return_diff":true}))
            .await;
        assert!(change.contains("Later") && change.contains("Ready"));
    }
}

#[tokio::test]
async fn invalid_observations_fail_before_any_action_in_a_batch() {
    let h = fixture(screen("Pending")).await;
    let phone = h.phone();
    phone.clear_events();
    for bad in [
        json!({"wait_for":{"bad_field":true}}),
        json!({"interactive_only":true}),
        json!({"return_ui":true,"return_diff":true}),
        json!({"return_ui":true,"format":"xml"}),
        json!({"wait_for":{"label":"Done"},"settle":true}),
    ] {
        let mut args = bad;
        args["text"] = json!("hello");
        let batch = json!({"steps":[
            {"tool":"tap","arguments":{"x":20,"y":30}},
            {"tool":"type_text","arguments":args}
        ]});
        assert!(h.call("batch", batch).await.is_err());
    }
    assert!(phone.events().is_empty());
}

#[tokio::test]
async fn a_failed_post_action_wait_stops_a_batch_without_replaying_input() {
    let h = fixture(screen("Pending")).await;
    let phone = h.phone();
    phone.clear_events();
    let result = h.call("batch",json!({"steps":[
        {"tool":"type_text","arguments":{"text":"a","wait_for":{"label":"Missing","timeout_ms":0}}},
        {"tool":"tap","arguments":{"x":120,"y":200}}
    ]})).await.unwrap();
    assert!(result.is_error);
    assert!(result.joined_text().contains("Inspect the current UI"));
    assert!(result.joined_text().contains("Stopped at step 1"));
    assert!(phone.touches().is_empty());
    let events = phone.events();
    phone.clear_events();
    h.text("type_text", json!({"text":"a"})).await;
    assert!(!events.is_empty());
    assert_eq!(events, phone.events());
}

#[tokio::test]
async fn a_submit_must_not_return_the_field_check_from_before_return() {
    let h = fixture(screen("Pending")).await;
    let phone = h.phone();
    phone.show_ui_trees_first(vec![screen("Before typing"), screen("Still editing")]);
    phone.set_ui_tree(screen("Submitted"));
    let result = h
        .text(
            "type_text",
            json!({"text":"a","submit":true,"return_ui":true}),
        )
        .await;
    let data: Value = serde_json::from_str(&result).unwrap();
    assert_eq!(data["ui"]["elements"][1]["label"], "Submitted");
}

#[tokio::test]
async fn exact_labels_still_read_the_whole_screen_and_require_a_stable_display() {
    for (label, tokens, rechecks) in [
        ("Send", [11, 11, 11], 0),
        ("Send", [11, 12, 12], 1),
        ("Sen", [11, 11, 11], 2),
    ] {
        let h = fixture(screen("Ready")).await;
        let phone = h.phone();
        phone.set_display_change_tokens(&tokens);
        phone.set_hit_test(Some(button(180.)));
        h.text("tap", json!({"label":label})).await;
        assert_eq!(phone.touches().len(), 2);
        assert_eq!(phone.target_reads(), rechecks, "{label} {tokens:?}");
    }

    let h = fixture(screen("Ready")).await;
    let phone = h.phone();
    let mut duplicate = screen("Ready");
    duplicate.children.push(button(240.).identifier("second"));
    phone.set_ui_tree(duplicate);
    phone.set_display_change_tokens(&[11]);
    phone.set_hit_test(Some(button(180.)));
    h.call("tap", json!({"label":"Send"})).await.unwrap_err();
    assert!(phone.touches().is_empty());
}

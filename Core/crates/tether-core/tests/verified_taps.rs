//! A location from a previous observation is never proof of a new state.
mod common;
use common::Harness;
use serde_json::{Value, json};
use std::time::Duration;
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

#[tokio::test(start_paused = true)]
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
    phone.set_hit_test_result(Some(button(180.)));
    h.text("tap", json!({"identifier":"send"})).await;
    assert_eq!(phone.target_reads(), 0);
    assert_eq!(phone.touches().len(), 2);
    let mut cover = button(180.);
    cover.identifier = Some("cover".into());
    phone.set_hit_test_result(Some(cover));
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
        arguments["format"] = json!("json");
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
            json!({"text":"a","submit":true,"return_ui":true,"format":"json"}),
        )
        .await;
    let data: Value = serde_json::from_str(&result).unwrap();
    assert_eq!(data["ui"]["elements"][1]["label"], "Submitted");
}

#[tokio::test(start_paused = true)]
async fn labels_read_the_whole_screen_and_stay_put_while_something_else_draws() {
    for (label, tokens, hit, rechecks) in [
        ("Send", [11, 11, 11], Some(button(180.)), 0),
        // Something drew, but the button is still where it was read.
        ("Send", [11, 12, 12], Some(button(180.)), 0),
        ("Sen", [11, 11, 11], Some(button(180.)), 1),
        // Nothing answers for the button, so a second read has to.
        ("Send", [11, 12, 12], None, 1),
        ("Sen", [11, 11, 11], None, 2),
    ] {
        let h = fixture(screen("Ready")).await;
        let phone = h.phone();
        phone.set_display_change_tokens(&tokens);
        phone.set_hit_test_result(hit);
        h.text("tap", json!({"label":label})).await;
        assert_eq!(phone.touches().len(), 2);
        assert_eq!(phone.target_reads(), rechecks, "{label} {tokens:?}");
    }

    // The button slid away after the read. A read that shows where it went decides.
    let h = fixture(screen("Ready")).await;
    let phone = h.phone();
    phone.set_hit_sequence(vec![Some(button(180.)), Some(button(190.))]);
    phone.set_hit_test_result(Some(button(180.)));
    h.text("tap", json!({"label":"Sen"})).await;
    assert_eq!(phone.target_reads(), 2);

    let h = fixture(screen("Ready")).await;
    let phone = h.phone();
    let mut duplicate = screen("Ready");
    duplicate.children.push(button(240.).identifier("second"));
    phone.set_ui_tree(duplicate);
    phone.set_display_change_tokens(&[11]);
    phone.set_hit_test_result(Some(button(180.)));
    h.call("tap", json!({"label":"Send"})).await.unwrap_err();
    assert!(phone.touches().is_empty());
}

#[tokio::test]
async fn batch_returns_the_verified_last_tree_and_preserves_prior_results() {
    let h = fixture(screen("Before")).await;
    let phone = h.phone();
    phone.set_tree_after_tap(screen("Done"));
    let result = h.call("batch",json!({"return_ui":true,"steps":[
        {"tool":"tap","arguments":{"x":30,"y":170},"wait_for":{"identifier":"receipt","label":"Done"}},
        {"tool":"tap","arguments":{"x":30,"y":180,"format":"json"},"wait_for":{"label":"Done"}}
    ]})).await.unwrap();
    assert!(!result.is_error);
    let tether_core::tools::Content::Text(text) = &result.content[0] else {
        panic!()
    };
    let answer: Value = serde_json::from_str(text).unwrap();
    assert!(answer["wait_for"].as_str().unwrap().contains("Done"));
    let items = answer["ui"]["elements"].as_array().unwrap();
    assert!(
        items
            .iter()
            .any(|e| e["label"] == "Done" && e["ref"].is_string())
    );
    assert!(!text.contains("Before"));
    assert!(result.joined_text().contains("Step 1"));
    assert_eq!(phone.touches().len(), 4);
}

#[tokio::test]
async fn batch_validates_even_the_last_condition_before_starting() {
    let h = fixture(screen("Before")).await;
    for last in [
        json!({"tool":"tap","arguments":{"x":20,"y":30,"wait_for":{"label":"X"}},"wait_for":{"label":"Z"}}),
        json!({"tool":"tap","arguments":{"x":20,"y":30,"return_diff":true}}),
        json!({"tool":"tap","arguments":{"x":20,"y":30},"wait_for":{"typo":true}}),
        json!({"tool":"list_devices","wait_for":{"label":"X"}}),
    ] {
        assert!(
            h.call(
                "batch",
                json!({"return_ui":true,"steps":[{"tool":"tap","arguments":{"x":20,"y":20}},last]})
            )
            .await
            .is_err()
        );
    }
    assert!(h.phone().touches().is_empty());
}

fn wheel(value: &str) -> UiElement {
    UiElement::new("PickerWheel", Rect::new(105., 160., 60., 220.)).value(value)
}

#[tokio::test(start_paused = true)]
async fn picker_reads_live_hits_and_returns_the_verified_full_tree() {
    let before = screen("Before").children(vec![wheel("7 o’clock")]);
    let h = fixture(before).await;
    let phone = h.phone();
    let a = Some(wheel("7 o’clock"));
    let b = Some(wheel("8 o’clock"));
    let c = Some(wheel("9 o’clock"));
    phone.set_hit_sequence(vec![
        a.clone(),
        a.clone(),
        a,
        b.clone(),
        b.clone(),
        b.clone(),
        b,
        c.clone(),
        c.clone(),
        c,
    ]);
    phone.set_tree_after_tap(screen("Done").children(vec![wheel("9 o’clock"), status("Done")]));
    let answer = h
        .text(
            "set_picker_value",
            json!({"ref":"@e1","value":"9","return_ui":true}),
        )
        .await;
    assert!(answer.contains("Done") && answer.contains("9 o’clock"));
    assert_eq!(phone.touches().len(), 4);
    assert_eq!(phone.remaining_hits(), 0);
}

#[tokio::test(start_paused = true)]
async fn picker_stops_on_missing_or_moved_wheels_and_stuck_values() {
    let h = fixture(screen("Before").children(vec![wheel("7 o’clock")])).await;
    let phone = h.phone();
    assert!(
        h.call(
            "set_picker_value",
            json!({"ref":"@e1","value":"   ","direction":"next"})
        )
        .await
        .is_err()
    );
    let args = json!({"ref":"@e1","value":"9"});
    assert!(h.call("set_picker_value", args.clone()).await.is_err());
    let mut moved = wheel("7 o’clock");
    moved.frame.x += 10.;
    phone.set_hit_test_result(Some(moved));
    assert!(h.call("set_picker_value", args.clone()).await.is_err());
    assert!(phone.touches().is_empty());
    phone.set_hit_test_result(Some(wheel("7 o’clock")));
    assert!(h.call("set_picker_value", args).await.is_err());
    assert_eq!(phone.touches().len(), 2);
}

/// Reads of the screen and time one tap by label takes on a display that last drew `ago`.
async fn tap_on_a_display_still_for(ago: Option<Duration>) -> (usize, Duration) {
    tap_while_the_button_answers(ago, true).await
}

async fn tap_while_the_button_answers(ago: Option<Duration>, answers: bool) -> (usize, Duration) {
    let h = fixture(screen("Ready")).await;
    let phone = h.phone();
    if let Some(ago) = ago {
        phone.set_display_still(ago);
    }
    phone.set_hit_test_result(answers.then(|| button(180.)));
    let start = tokio::time::Instant::now();
    h.text("tap", json!({"label":"Send"})).await;
    assert_eq!(phone.touches().len(), 2);
    (phone.target_reads(), start.elapsed())
}

#[tokio::test(start_paused = true)]
async fn an_element_on_a_display_that_stayed_still_is_at_rest_after_one_read() {
    let (reads, at_once) = tap_on_a_display_still_for(Some(Duration::from_secs(4))).await;
    assert_eq!(reads, 1);
    // A display that drew a moment ago only has to stay still for the rest of the time.
    let (reads, soon) = tap_on_a_display_still_for(Some(Duration::from_millis(150))).await;
    assert_eq!(reads, 1);
    let remaining = soon - at_once;
    assert!(
        (45..=70).contains(&remaining.as_millis()),
        "waited {remaining:?}"
    );
    // One that cannot tell needs the button to answer twice from the same place...
    let (reads, unknown) = tap_on_a_display_still_for(None).await;
    assert_eq!(reads, 1);
    assert_eq!(unknown - at_once, Duration::from_millis(100));
    // ...or two reads that agree.
    let (reads, unknown) = tap_while_the_button_answers(None, false).await;
    assert_eq!(reads, 2);
    assert_eq!(unknown - at_once, Duration::from_millis(200));
}

/// How long a wait for "Done" takes when the second read shows it and the display reports `frames`.
async fn wait_with_frames(frames: &[u64]) -> Duration {
    let h = fixture(screen("Pending")).await;
    let phone = h.phone();
    phone.show_ui_trees_first(vec![screen("Pending")]);
    phone.set_ui_tree(screen("Done"));
    if !frames.is_empty() {
        phone.set_display_change_tokens(frames);
    }
    let start = tokio::time::Instant::now();
    h.text("wait_for", json!({"label":"Done","timeout_ms":3000}))
        .await;
    start.elapsed()
}

#[tokio::test(start_paused = true)]
async fn a_wait_reads_again_when_the_display_has_drawn_and_rests() {
    let within = |time: Duration, range: std::ops::RangeInclusive<u128>| {
        assert!(range.contains(&time.as_millis()), "waited {time:?}");
    };
    within(wait_with_frames(&[1, 2]).await, 60..=80);
    // A display that never rests is read while it moves.
    let moving: Vec<u64> = (1..=100).collect();
    within(wait_with_frames(&moving).await, 150..=170);
    // Nothing drawn proves nothing: the tree can change behind the same picture.
    within(wait_with_frames(&[1]).await, 250..=260);
    within(wait_with_frames(&[]).await, 250..=260);
}

/// Taps the button's ref while the app lists `native` and a hit test answers `hit`.
async fn tap_ref(native: UiElement, hit: Option<UiElement>, still: u64) -> (Harness, bool) {
    let h = fixture(screen("Pending")).await;
    let phone = h.phone();
    phone.set_native_tap_tree(native);
    phone.set_hit_test_result(hit);
    phone.set_display_still(Duration::from_millis(still));
    let tapped = h.call("tap", json!({"ref":"@e1"})).await.is_ok();
    (h, tapped)
}

#[tokio::test]
async fn a_ref_found_by_the_app_and_a_live_hit_test_needs_no_full_read() {
    let (h, tapped) = tap_ref(screen("Pending"), Some(button(180.)), 500).await;
    assert!(tapped);
    assert_eq!(h.phone().target_reads(), 0);
    assert_eq!(h.phone().touches().len(), 2);

    // It moved and is tapped where it is now.
    let mut moved = screen("Pending");
    moved.children[0] = button(300.);
    let (h, tapped) = tap_ref(moved, Some(button(300.)), 500).await;
    assert!(tapped);
    assert_eq!(h.phone().target_reads(), 0);
}

#[tokio::test]
async fn a_ref_without_that_proof_is_looked_up_on_the_whole_screen() {
    let mut twice = screen("Pending");
    twice.children.push(button(300.));
    let mut gone = screen("Pending");
    gone.children.remove(0);
    let web = button(180.).traits(&["webContent"]);
    let cover = button(180.).identifier("cover");
    for (case, native, hit, still) in [
        ("silent", screen("Pending"), None, 500),
        ("web page over it", screen("Pending"), Some(web), 500),
        ("covered", screen("Pending"), Some(cover), 500),
        ("ambiguous", twice, Some(button(180.)), 500),
        ("gone", gone, Some(button(180.)), 500),
        (
            "still answering a touch",
            screen("Pending"),
            Some(button(180.)),
            20,
        ),
    ] {
        let (h, _) = tap_ref(native, hit, still).await;
        assert_eq!(h.phone().target_reads(), 1, "{case}");
    }
}

/// The frame of the receipt in the UI that a tap returns once the receipt says "Done", and how
/// long the tap took. The display draws for `moving` after it; `sliding` is read before the rest.
async fn receipt_after(moving: u64, sliding: Vec<UiElement>) -> (Value, Duration) {
    let h = fixture(screen("Pending")).await;
    let phone = h.phone();
    phone.show_ui_trees_first(sliding);
    phone.set_ui_tree(screen("Done"));
    phone.set_display_moving_for(Duration::from_millis(moving));
    let start = tokio::time::Instant::now();
    let text = h
        .text(
            "tap",
            json!({"x":110,"y":202,"wait_for":{"label":"Done"},"return_ui":true,"format":"json"}),
        )
        .await;
    let mut answer: Value = serde_json::from_str(&text).unwrap();
    let wait = answer["wait_for"].as_str().unwrap();
    assert!(wait.contains("appeared"));
    assert!(!wait.contains("changed again"));
    let receipt = answer["ui"]["elements"][1]["frame"].take();
    (receipt, start.elapsed())
}

fn slid(x: f64) -> UiElement {
    let mut tree = screen("Done");
    tree.children[1].frame.x += x;
    tree
}

#[tokio::test(start_paused = true)]
async fn the_ui_after_a_wait_is_the_one_at_rest() {
    let resting = receipt_after(0, vec![]).await.0;
    // The condition already holds while the page slides.
    let (frame, time) = receipt_after(500, vec![slid(90.), slid(40.), slid(12.)]).await;
    assert_eq!(frame, resting);
    assert!((500..=800).contains(&time.as_millis()), "took {time:?}");
    // A spinner draws for ever, and two reads that agree are enough.
    let (frame, time) = receipt_after(60_000, vec![]).await;
    assert_eq!(frame, resting);
    assert!(time.as_millis() <= 300, "took {time:?}");
    // Something that moves for ever does not hold the answer up for ever.
    let moving = (1..100).map(|step| slid(f64::from(step))).collect();
    let (_, time) = receipt_after(60_000, moving).await;
    assert!((900..=1300).contains(&time.as_millis()), "took {time:?}");
}

#[tokio::test(start_paused = true)]
async fn a_condition_that_no_longer_holds_at_rest_is_reported() {
    let h = fixture(screen("Pending")).await;
    let phone = h.phone();
    phone.show_ui_trees_first(vec![screen("Done")]);
    phone.set_ui_tree(screen("Later"));
    phone.set_display_moving_for(Duration::from_millis(200));
    let text = h
        .text(
            "tap",
            json!({"x":110,"y":202,"wait_for":{"label":"Done"},"return_ui":true}),
        )
        .await;
    assert!(text.contains("changed again before the screen came to rest"));
    assert!(text.contains("Later"));
    assert_eq!(phone.touches().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn an_app_acts_on_the_last_touch_before_it_is_ended() {
    // The display answers the touch for 400 ms, or draws without end.
    for (moving, least, most) in [(400, 450, 600), (60_000, 800, 900)] {
        for (tool, arguments) in [
            ("terminate_app", json!({"bundle_id": "com.example.Notes"})),
            (
                "launch_app",
                json!({"bundle_id": "com.example.Notes", "terminate_running": true}),
            ),
        ] {
            let h = fixture(screen("Ready")).await;
            let phone = h.phone();
            phone.set_display_moving_for(Duration::from_millis(moving));
            let start = tokio::time::Instant::now();
            h.text(tool, arguments).await;
            let waited = start.elapsed().as_millis();
            assert!(waited >= least, "{tool}: {waited} ms");
            if tool == "terminate_app" {
                assert!(waited <= most, "{tool}: {waited} ms");
            }
        }
    }
    // Nothing to wait for on a display at rest, or one that cannot tell.
    for still in [Some(Duration::from_secs(1)), None] {
        let h = fixture(screen("Ready")).await;
        if let Some(still) = still {
            h.phone().set_display_still(still);
        }
        let start = tokio::time::Instant::now();
        h.text("terminate_app", json!({"bundle_id": "com.example.Notes"}))
            .await;
        assert!(start.elapsed() < Duration::from_millis(50));
    }
}

//! Argument combinations that agents send and that have one clear meaning are accepted; the rest
//! are refused before anything is sent, with a message that says what to remove.
mod common;

use common::Harness;
use serde_json::{Value, json};
use std::time::Duration;
use tether_core::model::{Rect, TouchPhase, UiElement};
use tether_core::tools::{Content, ToolFailure, ToolOutput};

fn screen(nodes: Vec<UiElement>) -> UiElement {
    UiElement::new("Application", Rect::new(0., 0., 402., 874.)).children(nodes)
}

fn button(label: &str, y: f64) -> UiElement {
    UiElement::new("Button", Rect::new(25., y, 150., 40.))
        .label(label)
        .identifier(label.to_lowercase())
}

/// Cancel is at y 100 and Delete at y 300.
fn dialog() -> UiElement {
    screen(vec![button("Cancel", 100.), button("Delete", 300.)])
}

fn done() -> UiElement {
    screen(vec![button("Done", 100.)])
}

fn taps(h: &Harness) -> usize {
    h.phone()
        .touches()
        .iter()
        .filter(|(phase, _)| *phase == TouchPhase::Began)
        .count()
}

fn first_json(output: &ToolOutput) -> Value {
    let Content::Text(text) = &output.content[0] else {
        panic!("expected text first");
    };
    serde_json::from_str(text).unwrap_or_else(|e| panic!("{e}: {text}"))
}

fn labels(answer: &Value) -> Vec<String> {
    answer["ui"]["elements"]
        .as_array()
        .unwrap_or_else(|| panic!("no ui in {answer}"))
        .iter()
        .filter_map(|e| e["label"].as_str().map(str::to_owned))
        .collect()
}

async fn refused(h: &Harness, tool: &str, args: Value) -> String {
    match h.call(tool, args).await.unwrap_err() {
        ToolFailure::Invalid(message) => message,
        other => panic!("expected a refusal, got {other}"),
    }
}

// MARK: settle with return_ui

#[tokio::test(start_paused = true)]
async fn settle_with_return_ui_settles_then_returns_the_screen_in_place_of_the_diff() {
    for tool in ["tap", "double_tap", "long_press"] {
        let h = Harness::new(vec![]);
        let phone = h.phone();
        phone.set_ui_tree(dialog());
        phone.set_tree_after_tap(done());
        let output = h
            .call(
                tool,
                json!({"x":40,"y":120,"settle":true,"return_ui":true,"interactive_only":true,"format":"json"}),
            )
            .await
            .unwrap();
        assert!(!output.is_error, "{tool}");
        let answer = first_json(&output);
        assert!(answer["action"].as_str().unwrap().contains("40, 120"));
        assert_eq!(answer["settle"]["settled"], true, "{answer}");
        assert!(answer["settle"]["waited_ms"].is_u64());
        assert!(answer.get("diff").is_none(), "{answer}");
        assert_eq!(labels(&answer), ["Done"], "{tool}");
        assert!(answer["ui"]["elements"][0]["ref"].is_string());
    }
}

#[tokio::test(start_paused = true)]
async fn the_refs_after_settle_with_return_ui_are_usable() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(dialog());
    phone.set_tree_after_tap(done());
    let answer = first_json(
        &h.call(
            "tap",
            json!({"x":40,"y":120,"settle":true,"return_ui":true,"format":"json"}),
        )
        .await
        .unwrap(),
    );
    let done_ref = answer["ui"]["elements"][0]["ref"].clone();
    h.text("tap", json!({"ref": done_ref})).await;
    assert_eq!(taps(&h), 2);
}

#[tokio::test(start_paused = true)]
async fn settle_with_return_ui_in_text_format() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(dialog());
    phone.set_tree_after_tap(done());
    let text = h
        .text(
            "tap",
            json!({"x":40,"y":120,"settle":true,"return_ui":true,"format":"text"}),
        )
        .await;
    assert!(text.starts_with("Tapped"), "{text}");
    assert!(text.contains("settle={\"reason\": "), "{text}");
    assert!(text.contains("Done") && text.contains("@e"), "{text}");
}

#[tokio::test(start_paused = true)]
async fn settle_with_return_diff_is_settle() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(dialog());
    h.text("describe_ui", json!({"refs":true})).await;
    phone.set_tree_after_tap(done());
    let answer = first_json(
        &h.call(
            "tap",
            json!({"x":40,"y":120,"settle":true,"return_diff":true}),
        )
        .await
        .unwrap(),
    );
    assert_eq!(answer["settle"]["settled"], true);
    assert!(answer["diff"].to_string().contains("Done"));
    assert!(answer.get("ui").is_none());
}

#[tokio::test(start_paused = true)]
async fn settle_with_return_ui_uses_the_timeout_of_settle() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(dialog());
    let message = refused(
        &h,
        "tap",
        json!({"x":40,"y":120,"settle":true,"return_ui":true,"timeout_ms":40000}),
    )
    .await;
    assert!(message.contains("timeout_ms"), "{message}");
    assert_eq!(taps(&h), 0);
}

#[tokio::test(start_paused = true)]
async fn a_batch_ending_on_a_settled_tap_returns_the_settled_screen() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(dialog());
    phone.set_tree_after_tap(done());
    let output = h
        .call(
            "batch",
            json!({"return_ui":true,"steps":[
                {"tool":"tap","arguments":{"x":40,"y":120,"settle":true,"format":"json"}}
            ]}),
        )
        .await
        .unwrap();
    assert!(!output.is_error);
    let answer = first_json(&output);
    assert_eq!(answer["settle"]["settled"], true);
    assert_eq!(labels(&answer), ["Done"]);
}

// MARK: Still refused, and what to remove

#[tokio::test(start_paused = true)]
async fn the_remaining_conflicts_are_refused_and_name_what_to_remove() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(dialog());
    let at = json!({"x":40,"y":120});
    let mut both = at.clone();
    both["return_ui"] = json!(true);
    both["return_diff"] = json!(true);
    let message = refused(&h, "tap", both).await;
    assert!(message.contains("remove return_diff"), "{message}");

    let mut settled_wait = at.clone();
    settled_wait["settle"] = json!(true);
    settled_wait["wait_for"] = json!({"label":"Done"});
    let message = refused(&h, "tap", settled_wait).await;
    assert!(message.contains("remove settle"), "{message}");

    let message = refused(
        &h,
        "swipe",
        json!({"from_x":10,"from_y":10,"to_x":10,"to_y":200,"settle":true,"return_ui":true}),
    )
    .await;
    assert!(message.contains("remove settle"), "{message}");
    assert_eq!(taps(&h), 0);
}

#[tokio::test(start_paused = true)]
async fn two_targets_that_disagree_tap_nothing() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(dialog());
    h.text("describe_ui", json!({"refs":true})).await;
    // Cancel by label, Delete by coordinates: a guess would delete.
    let message = refused(
        &h,
        "tap",
        json!({"label":"Cancel","x":100,"y":320,"return_ui":true}),
    )
    .await;
    assert!(message.contains("label"), "{message}");
    assert!(
        message.contains("x/y and label each name a target"),
        "{message}"
    );
    assert!(message.contains("remove x/y, or remove label"), "{message}");
    assert!(message.contains("nothing was sent"), "{message}");
    for args in [
        json!({"identifier":"cancel","x":100,"y":320}),
        json!({"ref":"@e2","label":"Cancel"}),
        json!({"ref":"@e2","x":100,"y":320}),
        json!({"label":"Cancel","ref":"@e3","x":100,"y":320}),
    ] {
        let message = refused(&h, "tap", args).await;
        assert!(message.contains("each name a target"), "{message}");
    }
    let message = refused(&h, "double_tap", json!({"label":"Cancel","x":1,"y":2})).await;
    assert!(message.starts_with("double_tap:"), "{message}");
    // In a batch the conflict is found before the first step runs.
    let message = refused(
        &h,
        "batch",
        json!({"steps":[
            {"tool":"tap","arguments":{"x":10,"y":10}},
            {"tool":"tap","arguments":{"label":"Cancel","x":100,"y":320}}
        ]}),
    )
    .await;
    assert!(message.contains("step 2"), "{message}");
    assert!(phone.touches().is_empty());
}

// MARK: timeout_ms

#[tokio::test(start_paused = true)]
async fn a_top_level_timeout_is_the_waits_when_wait_for_has_none() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(dialog());
    let output = h
        .call(
            "tap",
            json!({"x":40,"y":120,"wait_for":{"label":"Done"},"timeout_ms":400,"return_ui":true,"format":"json"}),
        )
        .await
        .unwrap();
    assert!(output.is_error);
    let message = first_json(&output)["wait_for"].as_str().unwrap().to_owned();
    assert!(message.contains("Timed out after 400 ms"), "{message}");

    // And without a screen, the failure carries the same time.
    let error = h
        .call(
            "tap",
            json!({"x":40,"y":120,"wait_for":{"label":"Done"},"timeout_ms":400}),
        )
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("Timed out after 400 ms"),
        "{error}"
    );

    // The default of the wait stays 5000.
    let output = h
        .call(
            "tap",
            json!({"x":40,"y":120,"wait_for":{"label":"Done"},"return_ui":true,"format":"json"}),
        )
        .await
        .unwrap();
    assert!(
        first_json(&output)["wait_for"]
            .as_str()
            .unwrap()
            .contains("Timed out after 5000 ms")
    );
}

#[tokio::test(start_paused = true)]
async fn the_two_timeouts_may_agree_and_a_wait_may_exceed_the_settle_limit() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(dialog());
    phone.set_tree_after_tap(done());
    let output = h
        .call(
            "tap",
            json!({"x":40,"y":120,"wait_for":{"label":"Done","timeout_ms":40000},"timeout_ms":40000,"return_ui":true}),
        )
        .await
        .unwrap();
    assert!(!output.is_error);
    assert_eq!(taps(&h), 1);
}

#[tokio::test(start_paused = true)]
async fn two_timeouts_that_differ_are_refused_before_any_input() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(dialog());
    let message = refused(
        &h,
        "tap",
        json!({"x":40,"y":120,"wait_for":{"label":"Done","timeout_ms":500},"timeout_ms":400}),
    )
    .await;
    assert!(
        message.contains("timeout_ms (400) and wait_for.timeout_ms (500) disagree"),
        "{message}"
    );
    assert!(
        message.contains("Remove the top-level timeout_ms"),
        "{message}"
    );
    assert_eq!(taps(&h), 0);
}

#[tokio::test(start_paused = true)]
async fn timeout_ms_alone_is_still_ignored_and_out_of_range_is_refused() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(dialog());
    h.text("tap", json!({"x":40,"y":120,"timeout_ms":9000}))
        .await;
    let message = refused(
        &h,
        "tap",
        json!({"x":40,"y":120,"return_ui":true,"timeout_ms":700000}),
    )
    .await;
    assert!(message.contains("timeout_ms"), "{message}");
    assert_eq!(taps(&h), 1);
}

/// How long a `return_ui` that cannot find the screen at rest takes, with the given `timeout_ms`.
async fn time_to_return_ui(timeout_ms: Option<u64>) -> Duration {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    let moving: Vec<UiElement> = (0..400)
        .map(|n| {
            screen(vec![
                button("Cancel", 100.),
                UiElement::new("StaticText", Rect::new(25., 500., 100., 20.)).label(format!("{n}")),
            ])
        })
        .collect();
    phone.set_ui_tree(dialog());
    phone.show_ui_trees_first(moving);
    phone.set_display_moving_for(Duration::from_secs(600));
    let mut args = json!({"x":40,"y":120,"return_ui":true});
    if let Some(ms) = timeout_ms {
        args["timeout_ms"] = json!(ms);
    }
    let start = tokio::time::Instant::now();
    let output = h.call("tap", args).await.unwrap();
    assert!(!output.is_error);
    start.elapsed()
}

#[tokio::test(start_paused = true)]
async fn timeout_ms_with_return_ui_is_the_longest_wait_for_the_screen_to_rest() {
    let default = time_to_return_ui(None).await;
    assert!((900..=1500).contains(&default.as_millis()), "{default:?}");
    let short = time_to_return_ui(Some(300)).await;
    assert!(short < default, "{short:?}");
    assert!(short.as_millis() <= 600, "{short:?}");
    let long = time_to_return_ui(Some(3000)).await;
    assert!(long > default, "{long:?}");
    assert!(long.as_millis() <= 3600, "{long:?}");
}

#[tokio::test(start_paused = true)]
async fn a_screen_at_rest_does_not_wait_for_the_timeout() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(dialog());
    let start = tokio::time::Instant::now();
    h.text(
        "tap",
        json!({"x":40,"y":120,"return_ui":true,"timeout_ms":20000}),
    )
    .await;
    assert!(start.elapsed().as_millis() < 1000, "{:?}", start.elapsed());
}

// MARK: A batch whose last step says format text

#[tokio::test(start_paused = true)]
async fn a_batch_returns_its_screen_as_text_when_the_last_step_says_so() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(dialog());
    phone.set_tree_after_tap(done());
    let output = h
        .call(
            "batch",
            json!({"return_ui":true,"steps":[
                {"tool":"tap","arguments":{"x":40,"y":120,"format":"text"}}
            ]}),
        )
        .await
        .unwrap();
    assert!(!output.is_error);
    let text = output.joined_text();
    assert!(text.contains("Button \"Done\""), "{text}");
    assert_eq!(taps(&h), 1);
}

#[tokio::test(start_paused = true)]
async fn an_explicit_return_ui_false_on_the_last_step_stays_a_contradiction() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(dialog());
    let message = refused(
        &h,
        "batch",
        json!({"return_ui":true,"steps":[
            {"tool":"tap","arguments":{"x":40,"y":120}},
            {"tool":"tap","arguments":{"x":40,"y":120,"return_ui":false,"format":"text"}}
        ]}),
    )
    .await;
    assert!(message.contains("step 2"), "{message}");
    assert!(message.contains("return_ui false"), "{message}");
    assert_eq!(taps(&h), 0);
}

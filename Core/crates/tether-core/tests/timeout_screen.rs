//! A wait that runs out still hands back the screen that was asked for, with fresh refs, and the
//! input that was already delivered is never sent again.
mod common;

use common::Harness;
use serde_json::{Value, json};
use tether_core::model::{Rect, TouchPhase, UiElement};
use tether_core::tools::{Content, ToolFailure, ToolOutput};

fn screen(nodes: Vec<UiElement>) -> UiElement {
    UiElement::new("Application", Rect::new(0., 0., 402., 874.)).children(nodes)
}

fn button(label: &str, y: f64) -> UiElement {
    UiElement::new("Button", Rect::new(25., y, 150., 40.)).label(label)
}

fn text(label: &str) -> UiElement {
    UiElement::new("StaticText", Rect::new(25., 600., 300., 30.)).label(label)
}

fn page(number: usize, done: bool) -> UiElement {
    let mut nodes = vec![button("Next", 700.), text(&format!("Page {number}"))];
    if done {
        nodes.push(button("Done", 100.));
    }
    screen(nodes)
}

/// A screen that never shows "Done": every wait for it runs out.
fn stuck() -> UiElement {
    screen(vec![button("Start", 160.), text("Loading")])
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

fn labels(answer: &Value, key: &str) -> Vec<String> {
    answer[key]["elements"]
        .as_array()
        .unwrap_or_else(|| panic!("no elements in {key}: {answer}"))
        .iter()
        .filter_map(|e| e["label"].as_str().map(str::to_owned))
        .collect()
}

fn assert_screen_has_refs(answer: &Value) {
    let elements = answer["ui"]["elements"].as_array().unwrap();
    assert!(
        elements
            .iter()
            .all(|e| e["ref"].as_str().is_some_and(|r| r.starts_with("@e")))
    );
}

#[tokio::test(start_paused = true)]
async fn a_timed_out_tap_returns_an_error_with_the_latest_screen() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(stuck());
    let output = h
        .call(
            "tap",
            json!({"x":40,"y":170,"wait_for":{"label":"Done","timeout_ms":300},"return_ui":true,"format":"json"}),
        )
        .await
        .unwrap();
    assert!(output.is_error);
    let answer = first_json(&output);
    assert!(answer["action"].as_str().unwrap().starts_with("Tapped"));
    let message = answer["wait_for"].as_str().unwrap();
    assert!(
        message.contains("Timed out after 300 ms waiting for the element with label \"Done\""),
        "{message}"
    );
    assert!(message.contains("delivered") && message.contains("do not repeat"));
    assert_eq!(labels(&answer, "ui"), ["Start", "Loading"]);
    assert_screen_has_refs(&answer);
    // The input went out once and is not sent again to look at the screen.
    assert_eq!(taps(&h), 1);
}

#[tokio::test(start_paused = true)]
async fn the_refs_of_a_timed_out_screen_can_be_used_at_once() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(stuck());
    let output = h
        .call(
            "tap",
            json!({"x":40,"y":170,"wait_for":{"label":"Done","timeout_ms":100},"return_ui":true,"format":"json"}),
        )
        .await
        .unwrap();
    let answer = first_json(&output);
    let start = answer["ui"]["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["label"] == "Start")
        .unwrap()["ref"]
        .clone();
    h.text("tap", json!({"ref": start})).await;
    assert_eq!(taps(&h), 2);
}

#[tokio::test(start_paused = true)]
async fn a_timed_out_tap_follows_interactive_only_and_text_format() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(stuck());
    let wait = json!({"label":"Done","timeout_ms":100});
    let output = h
        .call(
            "tap",
            json!({"x":40,"y":170,"wait_for":wait,"return_ui":true,"interactive_only":true,"format":"json"}),
        )
        .await
        .unwrap();
    assert!(output.is_error);
    assert_eq!(labels(&first_json(&output), "ui"), ["Start"]);

    let output = h
        .call(
            "tap",
            json!({"x":40,"y":170,"wait_for":wait,"return_ui":true,"format":"text"}),
        )
        .await
        .unwrap();
    assert!(output.is_error);
    let all = output.joined_text();
    assert!(all.starts_with("Tapped"), "{all}");
    assert!(all.contains("Timed out after 100 ms"), "{all}");
    assert!(all.contains("Start") && all.contains("Loading"), "{all}");
    assert!(all.contains("@e"), "{all}");
}

#[tokio::test(start_paused = true)]
async fn a_timed_out_tap_with_return_diff_returns_the_changes() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(stuck());
    h.text("describe_ui", json!({"refs":true})).await;
    phone.set_tree_after_tap(screen(vec![button("Start", 160.), text("Still loading")]));
    let output = h
        .call(
            "tap",
            json!({"x":40,"y":170,"wait_for":{"label":"Done","timeout_ms":100},"return_diff":true}),
        )
        .await
        .unwrap();
    assert!(output.is_error);
    let answer = first_json(&output);
    assert!(answer["wait_for"].as_str().unwrap().contains("Timed out"));
    assert!(answer["diff"].to_string().contains("Still loading"));
    assert!(answer.get("ui").is_none());
}

#[tokio::test(start_paused = true)]
async fn a_timed_out_wait_without_a_screen_stays_a_failure_with_todays_text() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(stuck());
    let error = h
        .call(
            "tap",
            json!({"x":40,"y":170,"wait_for":{"label":"Done","timeout_ms":100}}),
        )
        .await
        .unwrap_err();
    let ToolFailure::Failed(message) = error else {
        panic!("expected a failure");
    };
    assert!(message.starts_with("Tapped"), "{message}");
    assert!(
        message.contains("Post-tap observation failed: Timed out after 100 ms"),
        "{message}"
    );
    assert!(message.contains("Inspect the current UI before retrying."));
    assert_eq!(taps(&h), 1);
}

#[tokio::test(start_paused = true)]
async fn a_wait_that_is_met_is_not_an_error_and_names_no_timeout() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(stuck());
    phone.set_tree_after_tap(page(1, true));
    let output = h
        .call(
            "tap",
            json!({"x":40,"y":170,"wait_for":{"label":"Done","timeout_ms":300},"return_ui":true,"format":"json"}),
        )
        .await
        .unwrap();
    assert!(!output.is_error);
    let answer = first_json(&output);
    assert!(answer["wait_for"].as_str().unwrap().contains("appeared"));
    assert!(labels(&answer, "ui").contains(&"Done".to_owned()));
}

#[tokio::test(start_paused = true)]
async fn a_timed_out_step_stops_a_return_ui_batch_with_the_screen() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(stuck());
    let output = h
        .call(
            "batch",
            json!({"return_ui":true,"steps":[
                {"tool":"tap","arguments":{"x":5,"y":5}},
                {"tool":"tap","arguments":{"x":40,"y":170},"wait_for":{"label":"Done","timeout_ms":200}},
                {"tool":"tap","arguments":{"x":6,"y":6,"format":"json"}}
            ]}),
        )
        .await
        .unwrap();
    assert!(output.is_error);
    let answer = first_json(&output);
    assert_eq!(
        answer["stopped"],
        "Stopped at step 2 of 3 (tap). Step 3 did not run."
    );
    assert!(answer["wait_for"].as_str().unwrap().contains("Timed out"));
    assert_eq!(labels(&answer, "ui"), ["Start", "Loading"]);
    assert_screen_has_refs(&answer);
    assert!(output.joined_text().contains("Step 1 (tap): Tapped"));
    // The third step never ran, and the second was not sent again.
    assert_eq!(taps(&h), 2);
}

#[tokio::test(start_paused = true)]
async fn a_timed_out_last_step_of_a_return_ui_batch_follows_interactive_only() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(stuck());
    let output = h
        .call(
            "batch",
            json!({"return_ui":true,"steps":[
                {"tool":"tap","arguments":{"x":40,"y":170,"interactive_only":true,"format":"json"},"wait_for":{"label":"Done","timeout_ms":200}}
            ]}),
        )
        .await
        .unwrap();
    assert!(output.is_error);
    let answer = first_json(&output);
    assert_eq!(answer["stopped"], "Stopped at step 1 of 1 (tap).");
    assert_eq!(labels(&answer, "ui"), ["Start"]);
}

#[tokio::test(start_paused = true)]
async fn a_step_that_asks_for_the_screen_gets_it_in_a_batch_without_return_ui() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(stuck());
    let output = h
        .call(
            "batch",
            json!({"steps":[
                {"tool":"tap","arguments":{"x":40,"y":170,"return_ui":true,"format":"json"},"wait_for":{"label":"Done","timeout_ms":200}},
                {"tool":"tap","arguments":{"x":6,"y":6}}
            ]}),
        )
        .await
        .unwrap();
    assert!(output.is_error);
    let answer = first_json(&output);
    assert_eq!(
        answer["stopped"],
        "Stopped at step 1 of 2 (tap). Step 2 did not run."
    );
    assert_eq!(labels(&answer, "ui"), ["Start", "Loading"]);
    assert_eq!(taps(&h), 1);
}

#[tokio::test(start_paused = true)]
async fn a_batch_that_asked_for_no_screen_fails_as_before() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(stuck());
    let output = h
        .call(
            "batch",
            json!({"steps":[
                {"tool":"tap","arguments":{"x":40,"y":170},"wait_for":{"label":"Done","timeout_ms":200}},
                {"tool":"tap","arguments":{"x":6,"y":6}}
            ]}),
        )
        .await
        .unwrap();
    assert!(output.is_error);
    let all = output.joined_text();
    assert!(
        all.contains("Stopped at step 1 of 2 (tap): Tapped"),
        "{all}"
    );
    assert!(all.contains("Timed out after 200 ms"), "{all}");
    assert!(!all.contains("\"ui\""), "{all}");
    assert_eq!(taps(&h), 1);
}

#[tokio::test(start_paused = true)]
async fn an_exhausted_repeat_until_returns_the_screen_in_a_return_ui_batch() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(page(1, false));
    phone.set_trees_after_touches((2..10).map(|n| page(n, false)).collect());
    let steps = json!([
        {"tool":"tap","arguments":{"label":"Next"},"repeat_until":{"label":"Done","max_times":3}},
        {"tool":"tap","arguments":{"x":5,"y":5,"format":"json"}}
    ]);
    let output = h
        .call("batch", json!({"return_ui":true,"steps":steps}))
        .await
        .unwrap();
    assert!(output.is_error);
    let answer = first_json(&output);
    assert_eq!(
        answer["stopped"],
        "Stopped at step 1 of 2 (tap). Step 2 did not run."
    );
    assert!(
        answer["action"]
            .as_str()
            .unwrap()
            .contains("Ran 3 times (max_times)")
    );
    // The screen the third run left, not the one the step began on.
    assert!(
        labels(&answer, "ui").contains(&"Page 4".to_owned()),
        "{answer}"
    );
    assert_screen_has_refs(&answer);
    assert_eq!(taps(&h), 3);

    // Without return_ui the failure is the text it always was.
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(page(1, false));
    phone.set_trees_after_touches((2..10).map(|n| page(n, false)).collect());
    let output = h.call("batch", json!({"steps":steps})).await.unwrap();
    assert!(output.is_error);
    let all = output.joined_text();
    assert!(all.contains("Stopped at step 1 of 2"), "{all}");
    assert!(!all.contains("\"ui\""), "{all}");
}

#[tokio::test(start_paused = true)]
async fn a_repeat_that_changed_nothing_still_shows_the_screen_it_stopped_on() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(page(1, false));
    let output = h
        .call(
            "batch",
            json!({"return_ui":true,"steps":[
                {"tool":"tap","arguments":{"label":"Next","format":"json"},"repeat_until":{"label":"Done","max_times":5}}
            ]}),
        )
        .await
        .unwrap();
    assert!(output.is_error);
    let answer = first_json(&output);
    assert!(
        answer["action"]
            .as_str()
            .unwrap()
            .contains("left the screen unchanged")
    );
    assert!(labels(&answer, "ui").contains(&"Page 1".to_owned()));
    assert_eq!(taps(&h), 1);
}

#[tokio::test(start_paused = true)]
async fn standalone_wait_for_returns_the_screen_that_met_it_or_the_latest() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(page(2, true));
    let met = h
        .call(
            "wait_for",
            json!({"label":"Done","return_ui":true,"format":"json"}),
        )
        .await
        .unwrap();
    assert!(!met.is_error);
    let answer = first_json(&met);
    assert!(answer["wait_for"].as_str().unwrap().contains("appeared"));
    assert!(answer.get("action").is_none());
    assert!(labels(&answer, "ui").contains(&"Page 2".to_owned()));
    assert_screen_has_refs(&answer);

    phone.set_ui_tree(stuck());
    let out = h
        .call(
            "wait_for",
            json!({"label":"Done","timeout_ms":300,"return_ui":true,"interactive_only":true,"format":"json"}),
        )
        .await
        .unwrap();
    assert!(out.is_error);
    let answer = first_json(&out);
    let message = answer["wait_for"].as_str().unwrap();
    assert!(
        message.contains("Timed out after 300 ms waiting for the element with label \"Done\""),
        "{message}"
    );
    assert_eq!(labels(&answer, "ui"), ["Start"]);

    let out = h
        .call(
            "wait_for",
            json!({"label":"Done","timeout_ms":100,"return_ui":true,"format":"text"}),
        )
        .await
        .unwrap();
    assert!(out.is_error);
    let all = out.joined_text();
    assert!(all.starts_with("Timed out after 100 ms"), "{all}");
    assert!(all.contains("Loading") && all.contains("@e"), "{all}");
}

#[tokio::test(start_paused = true)]
async fn standalone_wait_for_without_return_ui_is_as_it_was() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(page(1, true));
    assert!(
        h.text("wait_for", json!({"label":"Done"}))
            .await
            .starts_with("Element with label \"Done\" appeared")
    );
    phone.set_ui_tree(stuck());
    let error = h
        .call("wait_for", json!({"label":"Done","timeout_ms":100}))
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Timed out after 100 ms waiting for the element with label \"Done\" to appear."
    );
    let error = h
        .call("wait_for", json!({"label":"Done","interactive_only":true}))
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("interactive_only requires return_ui")
    );
}

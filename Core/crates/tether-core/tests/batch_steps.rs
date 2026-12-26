//! Conditional and repeated batch steps: `when` and `repeat_until` are judged on live reads, and
//! a step is never sent again unless the screen changed after the previous run.
mod common;

use common::Harness;
use serde_json::{Value, json};
use tether_core::host::ActivityOutcome;
use tether_core::model::{Rect, TouchPhase, UiElement};
use tether_core::tools::{Content, ToolFailure};

fn screen(nodes: Vec<UiElement>) -> UiElement {
    UiElement::new("Application", Rect::new(0., 0., 402., 874.)).children(nodes)
}

fn button(label: &str, y: f64) -> UiElement {
    UiElement::new("Button", Rect::new(25., y, 150., 40.)).label(label)
}

fn text(label: &str) -> UiElement {
    UiElement::new("StaticText", Rect::new(25., 600., 300., 30.)).label(label)
}

fn wifi(on: bool) -> UiElement {
    UiElement::new("Switch", Rect::new(300., 200., 60., 30.))
        .label("Wi-Fi")
        .value(if on { "1" } else { "0" })
}

fn taps(h: &Harness) -> usize {
    h.phone()
        .touches()
        .iter()
        .filter(|(phase, _)| *phase == TouchPhase::Began)
        .count()
}

fn first_json(output: &tether_core::tools::ToolOutput) -> Value {
    let Content::Text(text) = &output.content[0] else {
        panic!("expected text first");
    };
    serde_json::from_str(text).unwrap()
}

#[tokio::test(start_paused = true)]
async fn when_skips_a_step_whose_element_is_absent_and_the_batch_goes_on() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(screen(vec![button("Continue", 300.)]));
    let output = h
        .call(
            "batch",
            json!({"steps":[
                {"tool":"tap","arguments":{"label":"Allow"},"when":{"label":"Allow","role":"Button"}},
                {"tool":"tap","arguments":{"label":"Continue"}}
            ]}),
        )
        .await
        .unwrap();
    assert!(!output.is_error);
    let all = output.joined_text();
    assert!(all.starts_with("Ran 1 of 2 steps; skipped step 1"), "{all}");
    assert!(
        all.contains("Step 1 (tap): Skipped: no element with label \"Allow\""),
        "{all}"
    );
    assert!(all.contains("Step 2 (tap): Tapped"), "{all}");
    assert_eq!(taps(&h), 1);
    let feed = h.feed.finished();
    let skipped = feed
        .iter()
        .find(|a| a.summary.starts_with("Skipped"))
        .expect("the skipped step is in the activity list");
    assert_eq!(skipped.outcome, ActivityOutcome::Succeeded);
}

#[tokio::test(start_paused = true)]
async fn when_runs_the_step_when_its_element_is_there_and_judges_a_live_read() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(screen(vec![button("Allow", 300.)]));
    let steps = json!({"steps":[
        {"tool":"tap","arguments":{"label":"Allow"},"when":{"label":"Allow"}}
    ]});
    assert!(
        h.text("batch", steps.clone())
            .await
            .starts_with("Ran 1 step.")
    );
    assert_eq!(taps(&h), 1);
    // A snapshot from before still shows the dialog; the live screen no longer does.
    h.text("describe_ui", json!({"refs":true})).await;
    phone.set_ui_tree(screen(vec![button("Continue", 300.)]));
    let skipped = h.text("batch", steps).await;
    assert!(skipped.contains("Skipped"), "{skipped}");
    assert_eq!(taps(&h), 1);
}

#[tokio::test(start_paused = true)]
async fn when_compares_values_and_gone_and_can_wait_for_its_element() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    let turn_on = json!({"steps":[
        {"tool":"tap","arguments":{"label":"Wi-Fi"},"when":{"label":"Wi-Fi","value":"0"}}
    ]});
    phone.set_ui_tree(screen(vec![wifi(true)]));
    assert!(h.text("batch", turn_on.clone()).await.contains("Skipped"));
    assert_eq!(taps(&h), 0);
    phone.set_ui_tree(screen(vec![wifi(false)]));
    assert!(!h.text("batch", turn_on).await.contains("Skipped"));
    assert_eq!(taps(&h), 1);

    let only_without_banner = json!({"steps":[
        {"tool":"tap","arguments":{"x":200,"y":400},"when":{"label":"Offline","gone":true}}
    ]});
    phone.set_ui_tree(screen(vec![text("Offline")]));
    let skipped = h.text("batch", only_without_banner).await;
    assert!(
        skipped.contains("an element with label \"Offline\" is still on screen"),
        "{skipped}"
    );
    assert_eq!(taps(&h), 1);

    // With a timeout the condition is waited for; a later read can make it hold.
    phone.show_ui_trees_first(vec![screen(vec![]), screen(vec![])]);
    phone.set_ui_tree(screen(vec![button("Allow", 300.)]));
    let waited = h
        .text(
            "batch",
            json!({"steps":[
                {"tool":"tap","arguments":{"label":"Allow"},"when":{"label":"Allow","timeout_ms":2000}}
            ]}),
        )
        .await;
    assert!(!waited.contains("Skipped"), "{waited}");
    assert_eq!(taps(&h), 2);
}

#[tokio::test(start_paused = true)]
async fn a_skipped_last_step_still_returns_the_live_screen_for_return_ui() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(screen(vec![button("Continue", 300.)]));
    phone.set_tree_after_tap(screen(vec![button("Home", 300.)]));
    let output = h
        .call(
            "batch",
            json!({"return_ui":true,"steps":[
                {"tool":"tap","arguments":{"label":"Continue"}},
                {"tool":"tap","arguments":{"label":"Allow","format":"json"},"when":{"label":"Allow"}}
            ]}),
        )
        .await
        .unwrap();
    assert!(!output.is_error);
    let answer = first_json(&output);
    assert_eq!(answer["skipped"], true);
    assert!(
        answer["action"]
            .as_str()
            .unwrap()
            .contains("Step 2 (tap) skipped")
    );
    let elements = answer["ui"]["elements"].as_array().unwrap();
    assert!(
        elements
            .iter()
            .any(|e| e["label"] == "Home" && e["ref"].is_string()),
        "{answer}"
    );
    assert!(output.joined_text().contains("Step 1 (tap): Tapped"));
    assert_eq!(taps(&h), 1);
}

fn page(number: usize, done: bool) -> UiElement {
    let mut nodes = vec![button("Next", 700.), text(&format!("Page {number}"))];
    if done {
        nodes.push(button("Done", 100.));
    }
    screen(nodes)
}

#[tokio::test(start_paused = true)]
async fn repeat_until_runs_until_its_condition_holds_and_zero_times_when_it_already_does() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(page(1, false));
    phone.set_trees_after_touches(vec![page(2, false), page(3, true)]);
    let repeat = json!({"steps":[
        {"tool":"tap","arguments":{"label":"Next"},"repeat_until":{"label":"Done","max_times":5}}
    ]});
    let output = h.text("batch", repeat.clone()).await;
    assert!(
        output.contains("Ran 2 times, until an element with label \"Done\""),
        "{output}"
    );
    assert_eq!(taps(&h), 2);
    let ran = h.text("batch", repeat).await;
    assert!(ran.contains("Ran 0 times"), "{ran}");
    assert_eq!(taps(&h), 2);
}

#[tokio::test(start_paused = true)]
async fn repeat_until_stops_at_max_times() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(page(1, false));
    phone.set_trees_after_touches((2..10).map(|n| page(n, false)).collect());
    let output = h
        .call(
            "batch",
            json!({"steps":[
                {"tool":"tap","arguments":{"label":"Next"},"repeat_until":{"label":"Done","max_times":3}},
                {"tool":"tap","arguments":{"x":5,"y":5}}
            ]}),
        )
        .await
        .unwrap();
    assert!(output.is_error);
    let all = output.joined_text();
    assert!(all.contains("Stopped at step 1 of 2"), "{all}");
    assert!(all.contains("Ran 3 times (max_times)"), "{all}");
    assert_eq!(taps(&h), 3);
}

#[tokio::test(start_paused = true)]
async fn repeat_until_never_resends_an_input_that_changed_nothing() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(page(1, false));
    let output = h
        .call(
            "batch",
            json!({"steps":[
                {"tool":"tap","arguments":{"label":"Next"},"repeat_until":{"label":"Done","max_times":5}}
            ]}),
        )
        .await
        .unwrap();
    assert!(output.is_error);
    assert!(
        output
            .joined_text()
            .contains("Run 1 left the screen unchanged, so it was not sent again"),
        "{}",
        output.joined_text()
    );
    assert_eq!(taps(&h), 1);
}

#[tokio::test(start_paused = true)]
async fn repeat_until_never_runs_again_while_the_screen_keeps_changing() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    // Every read differs from the one before (an animation that never ends): the step may not
    // be sent again, because the screen never came to rest after the first run.
    let moving: Vec<UiElement> = (0..100)
        .map(|n| {
            let mut tree = page(1, false);
            tree.children[1].label = Some(format!("Frame {n}"));
            tree
        })
        .collect();
    phone.show_ui_trees_first(moving);
    phone.set_ui_tree(page(1, false));
    let output = h
        .call(
            "batch",
            json!({"steps":[
                {"tool":"tap","arguments":{"x":100,"y":720},"repeat_until":{"label":"Done","max_times":5}}
            ]}),
        )
        .await
        .unwrap();
    assert!(output.is_error);
    assert!(
        output.joined_text().contains("kept changing"),
        "{}",
        output.joined_text()
    );
    assert_eq!(taps(&h), 1);
}

#[tokio::test(start_paused = true)]
async fn repeat_until_judges_each_run_on_the_screen_at_rest() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(page(1, false));
    // Each tap moves on one page; the condition is a value only the third page has.
    phone.set_trees_after_touches(vec![page(2, false), page(3, false), page(4, true)]);
    let output = h
        .text(
            "batch",
            json!({"steps":[
                {"tool":"tap","arguments":{"x":100,"y":720},"repeat_until":{"label":"Page 3","max_times":5}}
            ]}),
        )
        .await;
    assert!(output.contains("Ran 2 times"), "{output}");
    assert_eq!(taps(&h), 2);
}

#[tokio::test(start_paused = true)]
async fn a_repeated_last_step_returns_the_screen_that_met_its_condition() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(page(1, false));
    phone.set_trees_after_touches(vec![page(2, true)]);
    let output = h
        .call(
            "batch",
            json!({"return_ui":true,"steps":[
                {"tool":"tap","arguments":{"label":"Next","interactive_only":true,"format":"json"},"repeat_until":{"label":"Done","max_times":4}}
            ]}),
        )
        .await
        .unwrap();
    assert!(!output.is_error);
    let answer = first_json(&output);
    assert!(answer["action"].as_str().unwrap().starts_with("Ran once"));
    let elements = answer["ui"]["elements"].as_array().unwrap();
    assert!(elements.iter().any(|e| e["label"] == "Done"), "{answer}");
    // interactive_only kept: the static text is not part of the screen returned.
    assert!(!elements.iter().any(|e| e["label"] == "Page 2"), "{answer}");
    assert!(answer.get("skipped").is_none());
}

#[tokio::test]
async fn malformed_conditions_fail_before_any_input() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(page(1, false));
    let tap = json!({"x":20,"y":30});
    for (step, expected) in [
        (
            json!({"tool":"tap","arguments":tap,"repeat_until":{"label":"Done"}}),
            "max_times",
        ),
        (
            json!({"tool":"tap","arguments":tap,"repeat_until":{"label":"Done","max_times":21}}),
            "max_times",
        ),
        (
            json!({"tool":"tap","arguments":tap,"repeat_until":{"label":"Done","max_times":2},"wait_for":{"label":"X"}}),
            "without wait_for",
        ),
        (
            json!({"tool":"tap","arguments":{"x":1,"y":2,"return_diff":true},"repeat_until":{"label":"Done","max_times":2}}),
            "without wait_for",
        ),
        (
            json!({"tool":"list_apps","repeat_until":{"label":"Done","max_times":2}}),
            "cannot repeat",
        ),
        (
            json!({"tool":"tap","arguments":tap,"when":{"label":"Done","max_times":2}}),
            "unknown argument",
        ),
        (
            json!({"tool":"tap","arguments":tap,"when":{"gone":true}}),
            "give a label",
        ),
        (
            json!({"tool":"tap","arguments":tap,"when":"Done"}),
            "an object",
        ),
        (
            json!({"tool":"tap","arguments":tap,"repeat_until":{"label":"Done","max_times":2,"timeout_ms":5}}),
            "unknown argument",
        ),
    ] {
        let batch = json!({"steps":[{"tool":"tap","arguments":{"x":1,"y":1}}, step]});
        match h.call("batch", batch).await {
            Err(ToolFailure::Invalid(message)) => {
                assert!(message.contains(expected), "{message}")
            }
            other => panic!("expected invalid arguments, got {other:?}"),
        }
    }
    assert!(h.phone().touches().is_empty());
}

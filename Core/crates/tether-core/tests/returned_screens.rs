//! A screen returned with an answer is text, one element per line, unless the call asks for JSON.
//! Changes since the last snapshot stay JSON unless the call asks for text.
mod common;

use common::Harness;
use serde_json::{Value, json};
use tether_core::model::{Rect, UiElement};
use tether_core::tools::{Content, ToolOutput};

const HEADER: &str = "Screen 402×874 points, origin top-left.";

fn screen(nodes: Vec<UiElement>) -> UiElement {
    UiElement::new("Application", Rect::new(0., 0., 402., 874.)).children(nodes)
}

fn button(label: &str, y: f64) -> UiElement {
    UiElement::new("Button", Rect::new(25., y, 150., 40.)).label(label)
}

fn harness() -> Harness {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(screen(vec![button("Go", 100.)]));
    h
}

fn first_text(output: &ToolOutput) -> &str {
    let Content::Text(text) = &output.content[0] else {
        panic!("expected text first");
    };
    text
}

fn first_json(output: &ToolOutput) -> Value {
    let text = first_text(output);
    serde_json::from_str(text).unwrap_or_else(|e| panic!("{e}: {text}"))
}

async fn answer(h: &Harness, tool: &str, args: Value) -> ToolOutput {
    h.call(tool, args).await.unwrap()
}

/// The lines of a text answer, the screen's elements last.
fn lines(output: &ToolOutput) -> Vec<&str> {
    first_text(output).lines().collect()
}

#[tokio::test(start_paused = true)]
async fn an_action_returns_its_screen_as_text_and_as_json_when_asked() {
    let tap = json!({"x":40,"y":120,"return_ui":true});
    let text = answer(&harness(), "tap", tap.clone()).await;
    assert_eq!(
        first_text(&text),
        format!("Tapped (40, 120).\n{HEADER}\n@e1 Button \"Go\" (25,100 150×40)")
    );

    let mut asked = tap;
    asked["format"] = json!("json");
    let answer = answer(&harness(), "tap", asked).await;
    assert_eq!(
        first_text(&answer),
        concat!(
            r#"{"action":"Tapped (40, 120).","ui":{"checkedTap":true,"elements":[{"center":{"x":100.0,"y":120.0},"#,
            r#""enabled":true,"frame":{"height":40.0,"width":150.0,"x":25.0,"y":100.0},"#,
            r#""label":"Go","ref":"@e1","role":"Button","selected":false}],"pinchRef":true,"#,
            r#""screen":{"height":874.0,"width":402.0},"scrollSearch":true}}"#
        )
    );
}

#[tokio::test(start_paused = true)]
async fn text_says_which_field_is_focused_or_secure_and_what_part_of_a_clipped_element_shows() {
    let h = harness();
    h.phone().set_ui_tree(screen(vec![
        UiElement::new("TextField", Rect::new(25., 100., 300., 40.))
            .label("Email")
            .traits(&["focused", "nonSecure"]),
        UiElement::new("SecureTextField", Rect::new(25., 160., 300., 40.)).label("Password"),
        button("Below", 850.),
    ]));
    let text = h.text("describe_ui", json!({"refs":true})).await;
    assert_eq!(
        text,
        format!(
            "{HEADER}\n\
             @e1 TextField \"Email\" (25,100 300×40) focused secure=false\n\
             @e2 SecureTextField \"Password\" (25,160 300×40) secure=true\n\
             @e3 Button \"Below\" (25,850 150×40) visible=(25,850 150×24)"
        )
    );
}

#[tokio::test(start_paused = true)]
async fn wait_for_returns_text_when_met_and_when_time_runs_out() {
    let h = harness();
    let met = answer(&h, "wait_for", json!({"label":"Go","return_ui":true})).await;
    assert!(!met.is_error);
    let said = lines(&met);
    assert!(
        said[0].starts_with("Element with label \"Go\" appeared"),
        "{said:?}"
    );
    assert_eq!(said[1..], [HEADER, "@e1 Button \"Go\" (25,100 150×40)"]);

    let late = json!({"label":"Done","timeout_ms":100,"return_ui":true});
    let timed_out = answer(&h, "wait_for", late.clone()).await;
    assert!(timed_out.is_error);
    let said = lines(&timed_out);
    assert!(said[0].starts_with("Timed out after 100 ms"), "{said:?}");
    assert_eq!(said[1], HEADER);

    let mut asked = late;
    asked["format"] = json!("json");
    let as_json = first_json(&answer(&h, "wait_for", asked).await);
    assert_eq!(as_json["wait_for"], said[0]);
}

#[tokio::test(start_paused = true)]
async fn a_settled_screen_states_how_it_settled_above_the_elements() {
    let tap = json!({"x":40,"y":120,"settle":true,"return_ui":true});
    let text = answer(&harness(), "tap", tap.clone()).await;
    let said = lines(&text);
    assert_eq!(said[0], "Tapped (40, 120).");
    let mut asked = tap;
    asked["format"] = json!("json");
    let as_json = first_json(&answer(&harness(), "tap", asked).await);
    assert_eq!(
        said[1],
        format!(
            "settle={{\"reason\": {}, \"settled\": true, \"waited_ms\": {}}}",
            as_json["settle"]["reason"], as_json["settle"]["waited_ms"]
        )
    );
    assert_eq!(said[2..], [HEADER, "@e1 Button \"Go\" (25,100 150×40)"]);
}

fn batch(steps: Value) -> Value {
    json!({"return_ui":true,"steps":steps})
}

#[tokio::test(start_paused = true)]
async fn a_batch_returns_its_screen_in_the_format_of_the_last_step() {
    let text = answer(
        &harness(),
        "batch",
        batch(json!([{"tool":"tap","x":40,"y":120}])),
    )
    .await;
    assert_eq!(
        first_text(&text),
        format!("Tapped (40, 120).\n{HEADER}\n@e1 Button \"Go\" (25,100 150×40)")
    );
    let asked = answer(
        &harness(),
        "batch",
        batch(json!([{"tool":"tap","x":40,"y":120,"format":"json"}])),
    )
    .await;
    assert_eq!(first_json(&asked)["ui"]["elements"][0]["ref"], "@e1");
}

#[tokio::test(start_paused = true)]
async fn a_skipped_last_step_says_so_above_the_screen() {
    let mut step = json!({"tool":"tap","x":40,"y":120,"when":{"label":"Done"}});
    let text = answer(&harness(), "batch", batch(json!([step]))).await;
    assert!(!text.is_error);
    assert_eq!(
        lines(&text),
        [
            "Step 1 (tap) skipped: no element with label \"Done\" is on screen.",
            "skipped=true",
            HEADER,
            "@e1 Button \"Go\" (25,100 150×40)",
        ]
    );
    step["format"] = json!("json");
    let asked = first_json(&answer(&harness(), "batch", batch(json!([step]))).await);
    assert_eq!(asked["skipped"], true);
    assert_eq!(asked["ui"]["elements"][0]["ref"], "@e1");
}

#[tokio::test(start_paused = true)]
async fn a_repeated_last_step_returns_the_screen_in_either_format() {
    let mut step = json!({"tool":"tap","x":40,"y":120,"repeat_until":{"label":"Go","max_times":3}});
    let text = answer(&harness(), "batch", batch(json!([step]))).await;
    assert_eq!(
        lines(&text),
        [
            "Ran 0 times: an element with label \"Go\" is on screen already.",
            HEADER,
            "@e1 Button \"Go\" (25,100 150×40)",
        ]
    );
    step["format"] = json!("json");
    let asked = first_json(&answer(&harness(), "batch", batch(json!([step]))).await);
    assert_eq!(asked["ui"]["elements"][0]["ref"], "@e1");
}

#[tokio::test(start_paused = true)]
async fn a_failed_step_states_the_stop_above_the_screen() {
    let waiting = json!({"tool":"tap","x":40,"y":120,"wait_for":{"label":"Done","timeout_ms":100}});
    let steps = json!([waiting, {"tool":"tap","x":6,"y":6}]);
    let output = answer(&harness(), "batch", batch(steps)).await;
    assert!(output.is_error);
    let said = lines(&output);
    assert_eq!(said[0], "Tapped (40, 120).");
    assert!(said[1].starts_with("Timed out after 100 ms"), "{said:?}");
    assert_eq!(
        said[2..],
        [
            "stopped=\"Stopped at step 1 of 2 (tap). Step 2 did not run.\"",
            HEADER,
            "@e1 Button \"Go\" (25,100 150×40)",
        ]
    );

    // The last step's format decides, though it never ran.
    let steps = json!([waiting, {"tool":"tap","x":6,"y":6,"format":"json"}]);
    let asked = first_json(&answer(&harness(), "batch", batch(steps)).await);
    assert_eq!(
        asked["stopped"],
        "Stopped at step 1 of 2 (tap). Step 2 did not run."
    );
    assert_eq!(asked["ui"]["elements"][0]["ref"], "@e1");
}

#[tokio::test(start_paused = true)]
async fn a_repeat_that_ran_out_states_the_stop_above_the_screen() {
    let steps = json!([
        {"tool":"tap","x":40,"y":120,"repeat_until":{"label":"Done","max_times":5}}
    ]);
    let output = answer(&harness(), "batch", batch(steps)).await;
    assert!(output.is_error);
    let said = lines(&output);
    assert!(said[0].contains("left the screen unchanged"), "{said:?}");
    assert_eq!(
        said[1..],
        [
            "stopped=\"Stopped at step 1 of 1 (tap).\"",
            HEADER,
            "@e1 Button \"Go\" (25,100 150×40)",
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn changes_are_still_json_unless_asked_for_as_text() {
    for options in [json!({"return_diff":true}), json!({"settle":true})] {
        let h = harness();
        h.text("describe_ui", json!({"refs":true})).await;
        let mut tap = json!({"x":40,"y":120});
        for (key, value) in options.as_object().unwrap() {
            tap[key] = value.clone();
        }
        let output = answer(&h, "tap", tap.clone()).await;
        assert!(first_json(&output)["diff"].is_object(), "{tap}");
        tap["format"] = json!("text");
        let text = answer(&h, "tap", tap).await;
        assert!(first_text(&text).contains("+0 added"), "{text:?}");
    }
}

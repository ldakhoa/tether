//! `run_steps`: text commands run in order on one device, each as a call of its own tool, and
//! the run stops once the screen is no longer the page the commands were written for.
mod common;

use common::Harness;
use serde_json::json;
use tether_core::host::ActivityOutcome;
use tether_core::model::{Rect, TouchPhase, UiElement};
use tether_core::tools::ToolFailure;

fn screen(nodes: Vec<UiElement>) -> UiElement {
    UiElement::new("Application", Rect::new(0., 0., 402., 874.))
        .label("Example")
        .children(nodes)
}

fn navigation(title: &str) -> UiElement {
    UiElement::new("NavigationBar", Rect::new(0., 60., 402., 44.)).children(vec![
        UiElement::new("StaticText", Rect::new(150., 70., 100., 24.)).label(title),
    ])
}

fn button(label: &str, y: f64) -> UiElement {
    UiElement::new("Button", Rect::new(25., y, 150., 40.)).label(label)
}

fn text(label: &str, y: f64) -> UiElement {
    UiElement::new("StaticText", Rect::new(25., y, 300., 30.)).label(label)
}

fn field(identifier: &str, y: f64) -> UiElement {
    UiElement::new("TextField", Rect::new(25., y, 350., 40.)).identifier(identifier)
}

fn taps(h: &Harness) -> usize {
    h.phone()
        .touches()
        .iter()
        .filter(|(phase, _)| *phase == TouchPhase::Began)
        .count()
}

fn feed_tools(h: &Harness) -> Vec<String> {
    h.feed.finished().into_iter().map(|a| a.tool).collect()
}

/// A page with a title, a line of text and three buttons, the last one disabled.
fn first_page() -> UiElement {
    screen(vec![
        navigation("Welcome"),
        text("Choose a plan to continue.", 140.),
        button("Monthly", 200.),
        button("Yearly", 260.),
        button("Next", 320.),
        button("Restore", 380.).disabled(),
    ])
}

/// The page `Next` opens: another title, and a `Next` button of its own.
fn second_page() -> UiElement {
    screen(vec![
        navigation("Payment"),
        text("Enter your card.", 140.),
        button("Next", 320.),
        button("Cancel", 380.),
    ])
}

#[tokio::test(start_paused = true)]
async fn commands_on_one_screen_all_run_and_the_screen_comes_back_as_text() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(first_page());
    let output = h
        .call(
            "run_steps",
            json!({"commands": "```\n- tap \"Monthly\"\n- tap \"Yearly\"\n```"}),
        )
        .await
        .unwrap();
    assert!(!output.is_error);
    let all = output.joined_text();
    assert!(all.starts_with("2. tap \"Monthly\": Tapped"), "{all}");
    assert!(all.contains("\n3. tap \"Yearly\": Tapped"), "{all}");
    assert!(!all.contains("Stopped"), "{all}");
    // The screen, in describe_ui's text form with refs, static text included.
    assert!(all.contains("\n\nScreen 402×874 points"), "{all}");
    assert!(all.contains("\"Choose a plan to continue.\""), "{all}");
    assert!(all.contains("@e"), "{all}");
    assert_eq!(output.summary.as_deref(), Some("Ran 2 commands"));
    assert_eq!(taps(&h), 2);
    // Each command is its own entry in the activity feed, as its tool would be, and none of
    // these tools asks for approval, so nobody was asked.
    assert_eq!(feed_tools(&h), ["run_steps", "tap", "tap"]);
    assert!(
        h.feed
            .finished()
            .iter()
            .all(|a| a.outcome == ActivityOutcome::Succeeded)
    );
    assert!(h.approvals.asked_titles().is_empty());
}

#[tokio::test(start_paused = true)]
async fn consecutive_fills_become_one_fill_call() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(screen(vec![
        navigation("Sign In"),
        field("email", 200.),
        field("password", 260.),
        button("Sign In", 400.),
    ]));
    let output = h
        .call(
            "run_steps",
            json!({"commands": "fill #email \"someone@example.com\"\nfill #password \"pa\\\"ss\"\ntap \"Sign In\""}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(!output.is_error, "{all}");
    assert!(
        all.starts_with(
            "1–2. fill #email \"someone@example.com\"; fill #password \"pa\\\"ss\": Filled"
        ),
        "{all}"
    );
    assert!(all.contains("\n3. tap \"Sign In\": Tapped"), "{all}");
    assert_eq!(feed_tools(&h), ["run_steps", "fill", "tap"]);
    assert_eq!(output.summary.as_deref(), Some("Ran 3 commands"));
}

#[tokio::test(start_paused = true)]
async fn a_tap_that_opens_another_page_stops_the_rest_without_an_error() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(first_page());
    phone.set_tree_after_tap(second_page());
    let output = h
        .call(
            "run_steps",
            json!({"commands": "tap \"Next\"\ntap \"Next\"\ntap \"Monthly\""}),
        )
        .await
        .unwrap();
    assert!(!output.is_error);
    let all = output.joined_text();
    assert!(all.starts_with("1. tap \"Next\": Tapped"), "{all}");
    assert!(
        all.contains(
            "\nStopped before line 2 (tap \"Next\"): line 1 left the page these commands were written for: the screen's title changed from \"Welcome\" to \"Payment\". The remaining 2 commands, from line 2, did not run."
        ),
        "{all}"
    );
    // The new page comes back, and its own Next button was not touched.
    assert!(all.contains("\"Enter your card.\""), "{all}");
    assert_eq!(taps(&h), 1);
    assert_eq!(feed_tools(&h), ["run_steps", "tap"]);
    assert_eq!(output.summary.as_deref(), Some("Stopped before line 2"));
}

#[tokio::test(start_paused = true)]
async fn a_missing_or_disabled_element_stops_before_its_command() {
    for (command, why) in [
        ("tap \"Annual\"", "\"Annual\" is not on the current screen"),
        ("tap \"Restore\"", "\"Restore\" is disabled"),
        (
            "fill #coupon \"SAVE\"",
            "#coupon is not on the current screen",
        ),
        ("tap @e99", "@e99 is not on the current screen"),
    ] {
        let h = Harness::new(vec![]);
        h.phone().set_ui_tree(first_page());
        let output = h
            .call(
                "run_steps",
                json!({"commands": format!("tap \"Monthly\"\n{command}\ntap \"Yearly\"")}),
            )
            .await
            .unwrap();
        assert!(!output.is_error);
        let all = output.joined_text();
        assert!(
            all.contains(&format!(
                "\nStopped before line 2 ({command}): {why}. The remaining 2 commands, from line 2, did not run."
            )),
            "{all}"
        );
        assert_eq!(taps(&h), 1, "{command}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_failing_command_stops_the_run_with_its_error() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(screen(vec![field("note", 200.), button("Save", 300.)]));
    phone.set_typing_failure(Some("The keyboard is not up."));
    let output = h
        .call(
            "run_steps",
            json!({"commands": "tap #note\ntype \"hello\"\ntap \"Save\""}),
        )
        .await
        .unwrap();
    assert!(output.is_error);
    let all = output.joined_text();
    assert!(all.contains("\n2. type \"hello\": failed. "), "{all}");
    assert!(
        all.contains(
            "\nStopped at line 2: it failed, and nothing was sent again. The remaining 1 command, from line 3, did not run."
        ),
        "{all}"
    );
    assert!(all.contains("Screen 402×874 points"), "{all}");
    assert_eq!(taps(&h), 1);
    let feed = h.feed.finished();
    let tools: Vec<&str> = feed.iter().map(|a| a.tool.as_str()).collect();
    assert_eq!(tools, ["run_steps", "tap", "type_text"]);
    assert!(matches!(feed[0].outcome, ActivityOutcome::Failed(_)));
    assert!(matches!(feed[2].outcome, ActivityOutcome::Failed(_)));
    assert_eq!(feed[0].summary, "Failed at line 2");
}

#[tokio::test(start_paused = true)]
async fn a_line_that_is_not_a_command_refuses_everything() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(first_page());
    let error = h
        .call(
            "run_steps",
            json!({"commands": "tap \"Monthly\"\nnow press the yearly button"}),
        )
        .await
        .unwrap_err();
    let ToolFailure::Invalid(message) = error else {
        panic!("expected a refusal");
    };
    assert!(
        message.starts_with("run_steps: line 2 (\"now press the yearly button\") is not a command"),
        "{message}"
    );
    assert!(message.ends_with("Nothing was done."), "{message}");
    assert_eq!(taps(&h), 0);
    // done and handoff are for a goal's end, not for run_steps.
    let error = h
        .call(
            "run_steps",
            json!({"commands": "tap \"Monthly\"\ndone \"ok\""}),
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("ends a goal"), "{error}");
    assert_eq!(taps(&h), 0);
}

#[tokio::test(start_paused = true)]
async fn after_a_launch_the_next_command_needs_its_element_on_the_launched_screen() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(first_page());
    let output = h
        .call(
            "run_steps",
            json!({"commands": "launch \"Notes Demo\"\ntap \"Monthly\"\ntap \"Nowhere\""}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(!output.is_error, "{all}");
    assert!(all.starts_with("1. launch \"Notes Demo\": "), "{all}");
    assert!(all.contains("\n2. tap \"Monthly\": Tapped"), "{all}");
    assert!(
        all.contains(
            "Stopped before line 3 (tap \"Nowhere\"): \"Nowhere\" is not on the current screen."
        ),
        "{all}"
    );
    assert_eq!(phone.launches()[0].0, "com.example.Notes");
}

//! `run_steps`: text commands run in order on one device, each as a call of its own tool, and
//! the run stops once the screen is no longer the page the commands were written for.
mod common;

use std::sync::Arc;

use common::Harness;
use serde_json::json;
use tether_core::host::ActivityOutcome;
use tether_core::model::{Rect, TouchPhase, UiElement};
use tether_core::prompts::fake::FakePromptHost;
use tether_core::prompts::{Prompt, PromptButton};
use tether_core::testing::FakeScroll;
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
async fn a_run_starts_from_the_screen_the_device_shows_now() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(first_page());
    // The agent is shown the first page, with refs.
    h.call("run_steps", json!({"commands": "tap \"Monthly\""}))
        .await
        .unwrap();
    // Something else moves the device on, and the next commands are written for that page.
    phone.set_ui_tree(second_page());
    let output = h
        .call(
            "run_steps",
            json!({"commands": "tap \"Next\"\ntap \"Cancel\""}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(!all.contains("Stopped"), "{all}");
    assert!(all.contains("\n2. tap \"Cancel\": Tapped"), "{all}");
    assert_eq!(taps(&h), 3);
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
async fn a_run_never_repeats_a_password() {
    let h = Harness::new(vec![]);
    let password = UiElement::new("SecureTextField", Rect::new(25., 260., 350., 40.))
        .identifier("password")
        .traits(&["focused"]);
    h.phone()
        .set_ui_tree(screen(vec![field("email", 200.), password]));
    let run = async |commands: &str| {
        let result = h.call("run_steps", json!({"commands": commands})).await;
        let text = match result {
            Ok(output) => output.joined_text(),
            Err(failure) => failure.to_string(),
        };
        // Without the screen: a real secure field reports no text, and the fake one does.
        text.split("\n\nScreen ").next().unwrap().to_owned()
    };

    let filled = run("fill #email \"ada\"\nfill #password \"hunter2\"\ntype \"hunter2\"").await;
    assert!(
        filled.starts_with("1–2. fill #email \"ada\"; fill #password (text hidden): Filled"),
        "{filled}"
    );
    assert!(
        filled.contains(
            "\n3. type (text hidden): Typed hidden text into SecureTextField \"password\"."
        ),
        "{filled}"
    );
    // A field that is not there could be a mistyped name of the password's.
    let missing = run("fill #pasword \"hunter2\"").await;
    assert!(missing.contains("fill #pasword (text hidden)"), "{missing}");
    for text in [filled, missing] {
        assert!(!text.contains("hunter2"), "{text}");
    }
    for (line, shown) in [
        ("fill #password hunter2", "fill …"),
        ("- fill #password hunter2", "fill …"),
        ("1. type \"hunter2", "type …"),
        ("2) Type hunter2", "Type …"),
        ("type_text \"hunter2\"", "type_text …"),
        ("hunter2\"", "…"),
        ("type:hunter2", "…"),
    ] {
        let refused = run(line).await;
        assert!(
            refused.contains(&format!("line 1 (\"{shown}\") ")),
            "{refused}"
        );
        assert!(!refused.contains("hunter2"), "{refused}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_missing_or_disabled_element_stops_before_its_command() {
    for (command, shown, why) in [
        (
            "tap \"Annual\"",
            "tap \"Annual\"",
            "\"Annual\" is not on the current screen",
        ),
        (
            "tap \"Restore\"",
            "tap \"Restore\"",
            "\"Restore\" is disabled",
        ),
        (
            "fill #coupon \"SAVE\"",
            "fill #coupon (text hidden)",
            "#coupon is not on the current screen",
        ),
        ("tap @e99", "tap @e99", "@e99 is not on the current screen"),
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
                "\nStopped before line 2 ({shown}): {why}. The remaining 2 commands, from line 2, did not run."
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
    assert!(all.contains("\n2. type (text hidden): failed. "), "{all}");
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
        message.starts_with("run_steps: line 2 (\"now …\") is not a command"),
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

#[tokio::test(start_paused = true)]
async fn after_a_back_the_next_command_needs_its_element_on_the_page_it_returned_to() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    let mut payment = second_page();
    payment.children.push(
        UiElement::new("Button", Rect::new(16., 62., 44., 44.))
            .label("Welcome")
            .identifier("BackButton"),
    );
    phone.set_ui_tree(payment);
    phone.set_tree_after_tap(first_page());
    let output = h
        .call(
            "run_steps",
            json!({"commands": "back\ntap \"Monthly\"\ntap \"Cancel\""}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(!output.is_error, "{all}");
    assert!(
        all.starts_with("1. back: Tapped the navigation bar's back button"),
        "{all}"
    );
    // The page the back button opened is the one the next command was written for.
    assert!(all.contains("\n2. tap \"Monthly\": Tapped"), "{all}");
    // A command for the page that was left stops the run before it.
    assert!(
        all.contains(
            "Stopped before line 3 (tap \"Cancel\"): \"Cancel\" is not on the current screen."
        ),
        "{all}"
    );
    assert_eq!(taps(&h), 2);
}

#[tokio::test(start_paused = true)]
async fn a_wait_for_the_next_page_carries_the_run_onto_it() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(first_page());
    phone.set_tree_after_tap(second_page());
    let output = h
        .call(
            "run_steps",
            json!({"commands": "tap \"Next\"\nwait \"Enter your card.\"\ntap \"Cancel\"\ntap \"Monthly\""}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(!output.is_error, "{all}");
    assert!(all.starts_with("1. tap \"Next\": Tapped"), "{all}");
    assert!(all.contains("\n2. wait \"Enter your card.\": "), "{all}");
    // The wait named the page, so the tap written for it runs there.
    assert!(all.contains("\n3. tap \"Cancel\": Tapped"), "{all}");
    // A tap on that page still needs its element.
    assert!(
        all.contains(
            "\nStopped before line 4 (tap \"Monthly\"): \"Monthly\" is not on the current screen. The remaining 1 command, from line 4, did not run."
        ),
        "{all}"
    );
    assert_eq!(taps(&h), 2);
    assert_eq!(feed_tools(&h), ["run_steps", "tap", "wait_for", "tap"]);
    // The run came to one page and ends on it: the screen it returns is that page.
    assert!(!all.contains("Page left"), "{all}");
}

/// The page the second `Next` opens.
fn third_page() -> UiElement {
    screen(vec![
        navigation("Receipt"),
        text("Order 2048", 140.),
        button("Close", 380.),
    ])
}

#[tokio::test(start_paused = true)]
async fn a_page_the_run_came_to_and_left_is_told_before_the_screen_it_ends_on() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(first_page());
    phone.set_trees_after_touches(vec![second_page(), third_page()]);
    let output = h
        .call(
            "run_steps",
            json!({"commands": "tap \"Next\"\nwait \"Payment\"\ntap \"Next\"\nwait \"Receipt\""}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(!output.is_error, "{all}");
    assert!(!all.contains("Stopped"), "{all}");
    // The second page is one the caller never saw: what it showed, without refs or frames.
    let told = "\n\nPage left by line 3, as it was then (no refs: it is gone):\n";
    let (commands, rest) = all.split_once(told).unwrap_or_else(|| panic!("{all}"));
    assert!(commands.contains("\n4. wait \"Receipt\": "), "{all}");
    let (page, screen_now) = rest.split_once("\n\n").unwrap_or_else(|| panic!("{all}"));
    assert_eq!(
        page,
        "StaticText \"Payment\"\nStaticText \"Enter your card.\"\nButton \"Next\"\nButton \"Cancel\"",
        "{all}"
    );
    // The page the commands were written from is not told again, and the last one comes as
    // the screen, with refs.
    assert!(!all.contains("Choose a plan to continue."), "{all}");
    assert!(screen_now.starts_with("Screen 402×874 points"), "{all}");
    assert!(screen_now.contains("StaticText \"Order 2048\""), "{all}");
    assert!(screen_now.contains("@e"), "{all}");
}

#[tokio::test(start_paused = true)]
async fn a_wait_for_something_to_go_does_not_carry_the_run_on() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(first_page());
    phone.set_tree_after_tap(second_page());
    let output = h
        .call(
            "run_steps",
            json!({"commands": "tap \"Next\"\nwait \"Monthly\" gone\ntap \"Cancel\""}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(!output.is_error, "{all}");
    assert!(
        all.contains("\nStopped before line 2 (wait \"Monthly\" gone): line 1 left the page"),
        "{all}"
    );
    assert_eq!(taps(&h), 1);
    assert_eq!(feed_tools(&h), ["run_steps", "tap"]);
}

#[tokio::test(start_paused = true)]
async fn a_wait_that_times_out_fails_the_run_and_nothing_after_it_runs() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(first_page());
    phone.set_tree_after_tap(second_page());
    let output = h
        .call(
            "run_steps",
            json!({"commands": "tap \"Next\"\nwait \"Receipt\"\ntap \"Cancel\""}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(all.contains("\n2. wait \"Receipt\": failed. "), "{all}");
    assert!(
        all.contains(
            "\nStopped at line 2: it failed, and nothing was sent again. The remaining 1 command, from line 3, did not run."
        ),
        "{all}"
    );
    // The page the tap opened comes back, for the next commands to be written from.
    assert!(all.contains("\"Enter your card.\""), "{all}");
    assert_eq!(taps(&h), 1);
}

#[tokio::test(start_paused = true)]
async fn a_scroll_until_brings_a_row_into_view_and_the_next_tap_lands_on_it() {
    let h = Harness::new(vec![]);
    // 200 rows of 50 points in a table that shows 700 points of them, under a title.
    h.phone()
        .set_scroll(FakeScroll::new(200.0 * 50.0 - 700.0, |offset| {
            let cells = (0..200)
                .map(|n| (n, 100.0 + f64::from(n) * 50.0 - offset))
                .filter(|(_, y)| *y > 0.0 && *y < 850.0)
                .map(|(n, y)| {
                    UiElement::new("Cell", Rect::new(0., y, 402., 50.)).label(format!("Row {n}"))
                })
                .collect();
            screen(vec![
                navigation("Rows"),
                UiElement::new("Table", Rect::new(0., 100., 402., 700.)).children(cells),
            ])
        }));
    let output = h
        .call(
            "run_steps",
            json!({"commands": "scroll down until \"Row 60\"\ntap \"Row 60\"\ntap \"Row 190\""}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(!output.is_error, "{all}");
    assert!(
        all.starts_with("1. scroll down until \"Row 60\": "),
        "{all}"
    );
    // Every row on screen is new after the scroll, and it is still the same page.
    assert!(all.contains("\n2. tap \"Row 60\": Tapped"), "{all}");
    assert!(
        all.contains(
            "\nStopped before line 3 (tap \"Row 190\"): \"Row 190\" is not on the current screen."
        ),
        "{all}"
    );
    assert_eq!(feed_tools(&h), ["run_steps", "scroll", "tap"]);
}

#[tokio::test(start_paused = true)]
async fn an_alert_command_answers_the_prompt_on_screen() {
    let prompts = Arc::new(FakePromptHost::default());
    let host = prompts.clone();
    let h = Harness::with(vec![], move |t| t.prompts = Some(host));
    h.phone().set_ui_tree(first_page());
    let button = |label: &str, role: &str| PromptButton {
        label: label.into(),
        role: role.into(),
        enabled: true,
    };
    prompts.show(
        "FAKE-IPHONE",
        Prompt {
            kind: "permission".into(),
            permission: Some("location".into()),
            app: Some("Example".into()),
            title: Some("Allow “Example” to use your location?".into()),
            message: None,
            buttons: vec![
                button("Allow Once", "allowOnce"),
                button("Don't Allow", "dontAllow"),
            ],
            needs_person: false,
        },
    );
    let output = h
        .call(
            "run_steps",
            json!({"commands": "alert \"Allow Once\"\ntap \"Monthly\""}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(!output.is_error, "{all}");
    assert!(
        all.starts_with("1. alert \"Allow Once\": Answered"),
        "{all}"
    );
    assert!(all.contains("\n2. tap \"Monthly\": Tapped"), "{all}");
    assert_eq!(
        prompts.answers(),
        [("FAKE-IPHONE".into(), "Allow Once".into())]
    );
    assert_eq!(feed_tools(&h), ["run_steps", "handle_alert", "tap"]);
    // With no alert on screen the command fails, and the run stops there.
    let output = h
        .call(
            "run_steps",
            json!({"commands": "alert accept\ntap \"Yearly\""}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(all.starts_with("1. alert accept: failed. "), "{all}");
    assert_eq!(taps(&h), 1);
}

#[tokio::test(start_paused = true)]
async fn the_keyboard_coming_up_is_not_another_page() {
    let form = |keyboard: bool| {
        let mut nodes = vec![
            navigation("Sign In"),
            field("email", 200.),
            field("password", 260.),
            button("Sign In", 400.),
        ];
        if keyboard {
            // An iPhone's tree lists the keys as plain buttons, under no element of their own.
            let key = |label: &str, x: f64, y: f64| {
                UiElement::new("Button", Rect::new(x, y, 36., 50.)).label(label)
            };
            nodes.extend(
                "qwertyuiopasdfghjklzxcvbnm"
                    .chars()
                    .enumerate()
                    .map(|(i, c)| {
                        key(
                            &c.to_string(),
                            4. + 39. * (i % 10) as f64,
                            600. + 54. * (i / 10) as f64,
                        )
                    }),
            );
            nodes.extend([
                key("shift", 4., 708.),
                key("delete", 350., 708.),
                key("space", 100., 762.),
            ]);
        }
        screen(nodes)
    };
    let h = Harness::new(vec![]);
    let phone = h.phone();
    phone.set_ui_tree(form(false));
    phone.set_tree_after_tap(form(true));
    let output = h
        .call(
            "run_steps",
            json!({"commands": "tap #email\ntap \"Sign In\""}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(!output.is_error, "{all}");
    assert!(!all.contains("Stopped"), "{all}");
    assert!(all.contains("\n2. tap \"Sign In\": Tapped"), "{all}");
    assert_eq!(taps(&h), 2);
}

#[tokio::test(start_paused = true)]
async fn a_wait_can_ask_for_the_value_an_element_holds() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(screen(vec![
        navigation("Cabin"),
        button("Save", 200.).identifier("save").value("Saved"),
        button("Reserve", 300.),
    ]));
    let output = h
        .call(
            "run_steps",
            json!({"commands": "wait #save value \"Saved\"\ntap \"Reserve\""}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(!output.is_error, "{all}");
    assert!(all.starts_with("1. wait #save value \"Saved\": "), "{all}");
    assert!(all.contains("\n2. tap \"Reserve\": Tapped"), "{all}");
    // A value it does not hold times out, which fails the run.
    let output = h
        .call(
            "run_steps",
            json!({"commands": "wait #save value \"Removed\"\ntap \"Reserve\""}),
        )
        .await
        .unwrap();
    assert!(output.is_error, "{}", output.joined_text());
    assert_eq!(taps(&h), 1);
}

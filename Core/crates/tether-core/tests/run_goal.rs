//! `run_goal`: a model writes the commands of `run_steps`, a reply at a time, and Tether runs
//! them on the device until the model says the goal is done or needs a person. The model here is
//! a script; the programs that reach real models are tested against their recorded output in
//! `tether_core::goal`.
mod common;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use common::Harness;
use serde_json::json;
use tether_core::goal::{Conversation, ModelError, ModelSetup, ModelSource, ModelStarter, Piece};
use tether_core::model::{Rect, TouchPhase, UiElement};
use tether_core::tools::{Tool, ToolFailure, ToolOutput};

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

fn first_page() -> UiElement {
    screen(vec![
        navigation("Welcome"),
        text("Choose a plan to continue.", 140.),
        button("Monthly", 200.),
        button("Next", 320.),
    ])
}

fn second_page() -> UiElement {
    screen(vec![
        navigation("Payment"),
        text("Order LK-1001 confirmed.", 140.),
        button("Next", 320.),
    ])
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

/// One scripted reply.
#[derive(Clone)]
enum Reply {
    /// The reply's text, in the pieces the model writes it in.
    Pieces(Vec<&'static str>),
    /// The model fails partway, after these pieces.
    FailsAfter(Vec<&'static str>, &'static str),
    /// The model never answers.
    Hangs,
    Streams,
}

#[derive(Default)]
struct Script {
    replies: Mutex<VecDeque<Reply>>,
    /// Every turn sent, in order.
    sent: Mutex<Vec<String>>,
    setups: Mutex<Vec<ModelSetup>>,
    starts: AtomicUsize,
    /// Set when the conversation is dropped: the program would be stopped then.
    ended: Arc<AtomicBool>,
    refuses_to_start: Mutex<Option<String>>,
}

impl Script {
    fn new(replies: Vec<Reply>) -> Arc<Self> {
        Arc::new(Self {
            replies: Mutex::new(replies.into()),
            ..Self::default()
        })
    }

    fn sent(&self) -> Vec<String> {
        self.sent.lock().unwrap().clone()
    }
}

struct Starter(Arc<Script>);

#[async_trait]
impl ModelStarter for Starter {
    async fn start(&self, setup: &ModelSetup) -> Result<Box<dyn Conversation>, ModelError> {
        self.0.starts.fetch_add(1, Ordering::SeqCst);
        self.0.setups.lock().unwrap().push(setup.clone());
        if let Some(why) = self.0.refuses_to_start.lock().unwrap().clone() {
            return Err(ModelError::Start(why));
        }
        Ok(Box::new(Scripted {
            script: self.0.clone(),
            current: VecDeque::new(),
            failure: None,
            hangs: false,
            pieces: 0,
        }))
    }
}

struct Scripted {
    script: Arc<Script>,
    current: VecDeque<&'static str>,
    failure: Option<&'static str>,
    hangs: bool,
    pieces: usize,
}

impl Drop for Scripted {
    fn drop(&mut self) {
        self.script.ended.store(true, Ordering::SeqCst);
    }
}

#[async_trait]
impl Conversation for Scripted {
    async fn send(&mut self, text: &str) -> Result<(), ModelError> {
        self.script.sent.lock().unwrap().push(text.to_owned());
        let reply = self
            .script
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("the script has a reply for every turn");
        match reply {
            Reply::Pieces(pieces) => self.current = pieces.into(),
            Reply::FailsAfter(pieces, why) => {
                self.current = pieces.into();
                self.failure = Some(why);
            }
            Reply::Hangs => self.hangs = true,
            Reply::Streams => self.pieces = 21,
        }
        Ok(())
    }

    async fn next(&mut self) -> Result<Piece, ModelError> {
        if self.pieces > 0 {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            self.pieces -= 1;
            return Ok(Piece::Text(
                if self.pieces == 0 {
                    "tap \"Monthly\"\n"
                } else {
                    " "
                }
                .into(),
            ));
        }
        if self.hangs {
            std::future::pending::<()>().await;
        }
        if let Some(piece) = self.current.pop_front() {
            return Ok(Piece::Text(piece.to_owned()));
        }
        if let Some(why) = self.failure.take() {
            return Err(ModelError::Turn(why.to_owned()));
        }
        Ok(Piece::End)
    }
}

/// A harness whose agent is Claude Code, with `run_goal` on and the model scripted.
fn harness(replies: Vec<Reply>) -> (Harness, Arc<Script>) {
    let h = Harness::new(vec![]);
    let script = Script::new(replies);
    h.host.goals.set_enabled(true);
    h.host
        .goals
        .set_starter(Some(Arc::new(Starter(script.clone()))));
    h.session.identify_software("claude-code");
    (h, script)
}

async fn goal(h: &Harness, arguments: serde_json::Value) -> ToolOutput {
    h.call("run_goal", arguments).await.unwrap()
}

#[tokio::test(start_paused = true)]
async fn the_model_drives_the_device_until_it_says_the_goal_is_done() {
    let (h, script) = harness(vec![
        // The reply arrives in pieces, split inside a line.
        Reply::Pieces(vec!["tap \"Mon", "thly\"\ntap \"Ne", "xt\"\n"]),
        Reply::Pieces(vec!["done \"LK-1001\""]),
    ]);
    let phone = h.phone();
    phone.set_ui_tree(first_page());
    phone.set_tree_after_tap(first_page());
    let output = goal(
        &h,
        json!({"goal": "Choose the monthly plan and report the order number"}),
    )
    .await;
    let all = output.joined_text();
    assert!(!output.is_error, "{all}");
    assert!(all.starts_with("Status: done\nAnswer: LK-1001\n"), "{all}");
    assert!(
        all.contains("Model: Claude Code haiku (medium). 2 replies, 2 commands run"),
        "{all}"
    );
    assert!(
        all.contains("Reply 1:\n1. tap \"Monthly\": Tapped"),
        "{all}"
    );
    assert!(all.contains("\n2. tap \"Next\": Tapped"), "{all}");
    assert!(all.contains("The screen now:\n"), "{all}");
    assert_eq!(output.summary.as_deref(), Some("Goal done in 2 replies"));
    assert_eq!(taps(&h), 2);
    // Each command is a call of its own tool in the feed, after the goal's own entry.
    assert_eq!(feed_tools(&h), ["run_goal", "tap", "tap"]);
    // The first turn names the goal and shows the screen; the second says what ran.
    let sent = script.sent();
    assert!(sent[0].starts_with("Goal: Choose the monthly plan and report the order number\n\nThis is the screen the device shows.\n\nThe screen now:\n"), "{}", sent[0]);
    assert!(
        sent[0].contains("\"Choose a plan to continue.\""),
        "{}",
        sent[0]
    );
    assert!(
        sent[1].starts_with("1. tap \"Monthly\": Tapped"),
        "{}",
        sent[1]
    );
    // The model runs on the program and model of the calling agent.
    let setup = script.setups.lock().unwrap()[0].clone();
    assert_eq!(setup.source, ModelSource::ClaudeCode);
    assert_eq!(
        (setup.model.as_str(), setup.effort.as_deref()),
        ("haiku", Some("medium"))
    );
    assert!(setup.system.contains("done \"<answer>\""));
    assert!(
        script.ended.load(Ordering::SeqCst),
        "the model's program outlived the goal"
    );
}

#[tokio::test(start_paused = true)]
async fn with_an_app_it_is_launched_first_and_the_model_sees_what_launch_said() {
    let (h, script) = harness(vec![Reply::Pieces(vec!["done \"Opened\""])]);
    h.phone().set_ui_tree(first_page());
    let output = goal(
        &h,
        json!({"goal": "Open the app", "app": "com.example.Notes"}),
    )
    .await;
    let all = output.joined_text();
    assert!(!output.is_error, "{all}");
    assert!(
        all.contains("Before the model:\n1. launch \"com.example.Notes\": "),
        "{all}"
    );
    assert!(
        script.sent()[0]
            .contains("Tether launched the app first: 1. launch \"com.example.Notes\": "),
        "{}",
        script.sent()[0]
    );
    assert_eq!(h.phone().launches()[0].0, "com.example.Notes");
    assert_eq!(output.summary.as_deref(), Some("Goal done in 1 reply"));
    // The launch is the first of the commands to do the goal again with.
    assert_eq!(script_of(&all), "launch \"com.example.Notes\"", "{all}");
    // An app that cannot launch ends the goal before the model is asked anything.
    let (h, script) = harness(vec![]);
    h.phone().set_ui_tree(first_page());
    let output = goal(&h, json!({"goal": "Open it", "app": "com.example.Missing"})).await;
    let all = output.joined_text();
    assert!(output.is_error);
    assert!(
        all.starts_with("Status: failed\nWhy: 1. launch \"com.example.Missing\": failed."),
        "{all}"
    );
    assert!(script.sent().is_empty());
    assert!(script.ended.load(Ordering::SeqCst));
}

#[tokio::test(start_paused = true)]
async fn a_handoff_ends_the_goal_with_the_reason_and_runs_what_came_before_it() {
    let (h, _script) = harness(vec![Reply::Pieces(vec![
        "fill #email \"someone@example.com\"\nhandoff \"The password was not given.\"\ntap \"Next\"",
    ])]);
    h.phone().set_ui_tree(screen(vec![
        navigation("Sign In"),
        field("email", 200.),
        field("password", 260.),
        button("Next", 400.),
    ]));
    let output = goal(&h, json!({"goal": "Sign in"})).await;
    let all = output.joined_text();
    assert!(!output.is_error, "{all}");
    assert!(
        all.starts_with("Status: handoff\nA person is needed: The password was not given.\n"),
        "{all}"
    );
    assert!(
        all.contains("1. fill #email \"someone@example.com\": Filled"),
        "{all}"
    );
    assert_eq!(taps(&h), 1, "only the fill's tap into its field");
    assert_eq!(output.summary.as_deref(), Some("Goal handed to a person"));
}

#[tokio::test(start_paused = true)]
async fn the_reply_limit_ends_a_goal_that_does_not_finish() {
    let (h, script) = harness(vec![
        Reply::Pieces(vec!["tap \"Monthly\""]),
        Reply::Pieces(vec!["tap \"Monthly\""]),
    ]);
    h.phone().set_ui_tree(first_page());
    let output = goal(&h, json!({"goal": "Keep tapping", "max_steps": 2})).await;
    let all = output.joined_text();
    assert!(output.is_error);
    assert!(
        all.starts_with("Status: step_limit\nThe model wrote 2 replies, the most this call allowed, without finishing.\n"),
        "{all}"
    );
    assert_eq!(script.sent().len(), 2);
    assert_eq!(taps(&h), 2);
    // The limit is checked before anything runs.
    let refused = h
        .call("run_goal", json!({"goal": "x", "max_steps": 41}))
        .await
        .unwrap_err();
    assert!(matches!(refused, ToolFailure::Invalid(_)), "{refused}");
}

#[tokio::test(start_paused = true)]
async fn a_page_change_stops_the_reply_and_the_model_writes_the_next_from_the_new_page() {
    let (h, script) = harness(vec![
        Reply::Pieces(vec!["tap \"Next\"\ntap \"Next\"\ntap \"Monthly\"\n"]),
        Reply::Pieces(vec!["done \"LK-1001\""]),
    ]);
    let phone = h.phone();
    phone.set_ui_tree(first_page());
    phone.set_tree_after_tap(second_page());
    let output = goal(&h, json!({"goal": "Pay and report the order"})).await;
    let all = output.joined_text();
    assert!(!output.is_error, "{all}");
    // The second Next, on a page the model had not seen, was never touched.
    assert_eq!(taps(&h), 1);
    let second = &script.sent()[1];
    assert!(
        second.contains("Stopped before line 2 (tap \"Next\"): line 1 left the page these commands were written for"),
        "{second}"
    );
    assert!(
        second.contains("The remaining 2 commands, from line 2, did not run."),
        "{second}"
    );
    assert!(second.contains("\"Order LK-1001 confirmed.\""), "{second}");
    assert!(all.starts_with("Status: done\nAnswer: LK-1001"), "{all}");
}

#[tokio::test(start_paused = true)]
async fn a_wait_for_what_the_model_was_never_shown_does_not_run() {
    let (h, script) = harness(vec![
        Reply::Pieces(vec!["tap \"Next\"\nwait #order_total\ntap \"Pay\"\n"]),
        // The same guess again, first in the reply, then a value no screen had.
        Reply::Pieces(vec!["wait #order_total\n"]),
        Reply::Pieces(vec!["wait \"Next\" value \"Paid\"\n"]),
        // A word of the goal in other letters, which is no element's whole label.
        Reply::Pieces(vec!["wait \"Order\" value \"\"\n"]),
        Reply::Pieces(vec!["done \"LK-1001\""]),
    ]);
    let phone = h.phone();
    phone.set_ui_tree(first_page());
    phone.set_tree_after_tap(second_page());
    let output = goal(&h, json!({"goal": "Go on and report the order"})).await;
    let all = output.joined_text();
    assert!(!output.is_error, "{all}");
    // No wait reached the device, so none spent its timeout; the model was told why and given
    // the page the tap opened.
    assert_eq!(feed_tools(&h), ["run_goal", "tap"]);
    let sent = script.sent();
    assert!(
        sent[1].contains("Stopped before line 2 (wait #order_total): neither the goal nor a screen you were given has an element with the identifier \"order_total\", so the wait could only run out of time."),
        "{}",
        sent[1]
    );
    assert!(
        sent[1].contains("The remaining 2 commands, from line 2, did not run."),
        "{}",
        sent[1]
    );
    assert!(
        sent[1].contains("\"Order LK-1001 confirmed.\""),
        "{}",
        sent[1]
    );
    // Being told does not make the guess something the model was shown.
    assert!(
        sent[2].starts_with("Stopped before line 1 (wait #order_total): "),
        "{}",
        sent[2]
    );
    assert!(
        sent[3].contains("has the text \"Paid\", so the wait"),
        "{}",
        sent[3]
    );
    assert!(
        sent[4].contains("has an element whose label is \"Order\", so the wait"),
        "{}",
        sent[4]
    );
    // Replies stopped this way are not replies with nothing to run: the goal went on.
    assert!(all.starts_with("Status: done\nAnswer: LK-1001"), "{all}");
}

#[tokio::test(start_paused = true)]
async fn a_wait_for_what_a_screen_or_the_goal_named_runs() {
    let (h, script) = harness(vec![
        // "Monthly" was on the first screen; "Payment" is only in the goal.
        Reply::Pieces(vec!["wait \"monthly\"\ntap \"Next\"\nwait \"Payment\"\n"]),
        Reply::Pieces(vec!["done \"LK-1001\""]),
    ]);
    let phone = h.phone();
    phone.set_ui_tree(first_page());
    phone.set_tree_after_tap(second_page());
    let output = goal(
        &h,
        json!({"goal": "Go on to the Payment page and report the order"}),
    )
    .await;
    let all = output.joined_text();
    assert!(!output.is_error, "{all}");
    assert_eq!(feed_tools(&h), ["run_goal", "wait_for", "tap", "wait_for"]);
    assert!(
        !script.sent()[1].contains("Stopped"),
        "{}",
        script.sent()[1]
    );
}

fn script_of(text: &str) -> &str {
    let after = text
        .split_once("give run_steps these commands (the run stops where a screen differs from this time):\n")
        .expect("the result has the commands to repeat")
        .1;
    after.split_once("\n\n").map_or(after, |(script, _)| script)
}

/// An empty folder of this test's own; the test removes it.
fn scratch(name: &str) -> std::path::PathBuf {
    let folder =
        std::env::temp_dir().join(format!("tether-run-goal-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    folder
}

#[tokio::test(start_paused = true)]
async fn a_finished_goal_returns_its_commands_for_run_steps_to_repeat() {
    let (h, _) = harness(vec![
        // The first reply ends on the page its second tap opened; the second begins there.
        Reply::Pieces(vec!["tap \"Monthly\"\ntap \"Next\"\n"]),
        Reply::Pieces(vec!["tap \"Next\"\n"]),
        Reply::Pieces(vec!["done \"LK-1001\""]),
    ]);
    let phone = h.phone();
    let pages = || vec![first_page(), second_page(), second_page()];
    phone.set_ui_tree(first_page());
    phone.set_trees_after_touches(pages());
    let folder = scratch("repeat");
    let file = folder.join("flows/pay.steps");
    let output = goal(
        &h,
        json!({"goal": "Pay and report the order", "save": file.to_str().unwrap()}),
    )
    .await;
    let all = output.joined_text();
    assert!(!output.is_error, "{all}");
    assert_eq!(taps(&h), 3, "{all}");
    // A wait stands where the model's second reply began: it names the title of the page the
    // tap before it opened, so run_steps carries on there instead of stopping.
    let script = script_of(&all);
    assert_eq!(
        script, "tap \"Monthly\"\ntap \"Next\"\nwait \"Payment\"\ntap \"Next\"",
        "{all}"
    );
    assert!(
        all.contains(&format!(
            "Saved the commands below to {}. Only its owner can read the file: it holds whatever the commands typed.",
            file.display()
        )),
        "{all}"
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        format!("{script}\n")
    );
    // The commands may hold a password: nobody else on the Mac can read them.
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );

    // run_steps takes them as they are, and runs every line.
    phone.set_ui_tree(first_page());
    phone.set_trees_after_touches(pages());
    let again = h
        .call("run_steps", json!({"commands": script}))
        .await
        .unwrap();
    let text = again.joined_text();
    assert!(!again.is_error, "{text}");
    assert!(!text.contains("Stopped"), "{text}");
    assert_eq!(taps(&h), 6, "{text}");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_reply_that_leaves_for_another_app_waits_for_the_page_before_it() {
    // The first reply ends on the page its tap opened; the second leaves for another app.
    let (h, _) = harness(vec![
        Reply::Pieces(vec!["tap \"Next\"\n"]),
        Reply::Pieces(vec!["launch \"com.example.Notes\"\n"]),
        Reply::Pieces(vec!["done \"Opened\""]),
    ]);
    let phone = h.phone();
    phone.set_ui_tree(first_page());
    phone.set_trees_after_touches(vec![second_page()]);
    let output = goal(&h, json!({"goal": "Go on, then open Notes"})).await;
    let all = output.joined_text();
    assert!(!output.is_error, "{all}");
    // run_steps stops before a launch that follows a command that left its page, as before
    // any command but a wait, so the wait is written here too.
    let script = script_of(&all);
    assert_eq!(
        script, "tap \"Next\"\nwait \"Payment\"\nlaunch \"com.example.Notes\"",
        "{all}"
    );

    phone.set_ui_tree(first_page());
    phone.set_trees_after_touches(vec![second_page()]);
    let again = h
        .call("run_steps", json!({"commands": script}))
        .await
        .unwrap();
    let text = again.joined_text();
    assert!(!again.is_error, "{text}");
    assert!(!text.contains("Stopped"), "{text}");
    assert_eq!(phone.launches().len(), 2, "{text}");
}

#[tokio::test(start_paused = true)]
async fn a_ref_is_returned_as_the_name_of_its_element_or_not_at_all() {
    // One of the two buttons labelled "Next" has an identifier; the switch has neither an
    // identifier nor a label.
    let page = || {
        screen(vec![
            navigation("Welcome"),
            button("Monthly", 200.),
            button("Next", 320.),
            button("Next", 400.).identifier("next-plan"),
            UiElement::new("Switch", Rect::new(25., 480., 60., 30.)).value("0"),
        ])
    };
    // @e3 is Monthly, the only element with that label; @e5 has an identifier of its own.
    let (h, _) = harness(vec![
        Reply::Pieces(vec!["tap @e3\ntap @e5\n"]),
        Reply::Pieces(vec!["done \"Chosen\""]),
    ]);
    h.phone().set_ui_tree(page());
    let output = goal(&h, json!({"goal": "Choose monthly and go on"})).await;
    let all = output.joined_text();
    assert!(!output.is_error, "{all}");
    assert_eq!(script_of(&all), "tap \"Monthly\"\ntap #next-plan", "{all}");

    // @e6 is the switch: no command another run can be given names it.
    let (h, told) = harness(vec![
        Reply::Pieces(vec!["tap @e3\ntap @e6\n"]),
        Reply::Pieces(vec!["done \"Chosen\""]),
    ]);
    h.phone().set_ui_tree(page());
    let file = scratch("ref").join("plan.steps");
    let output = goal(
        &h,
        json!({"goal": "Choose monthly and go on", "save": file.to_str().unwrap()}),
    )
    .await;
    let all = output.joined_text();
    assert!(all.starts_with("Status: done"), "{all}");
    assert_eq!(taps(&h), 2, "{}", told.sent()[1]);
    assert!(!all.contains("give run_steps these commands"), "{all}");
    assert!(
        all.contains("These commands cannot be given to run_steps to do the goal again"),
        "{all}"
    );
    assert!(
        all.contains(&format!(
            "Nothing was saved to {}: the commands cannot be run again as they are.",
            file.display()
        )),
        "{all}"
    );
    assert!(!file.exists());
}

#[tokio::test(start_paused = true)]
async fn a_goal_that_does_not_finish_returns_and_saves_no_commands() {
    let (h, _) = harness(vec![Reply::Pieces(vec![
        "tap \"Monthly\"\nhandoff \"A person must choose\"\n",
    ])]);
    h.phone().set_ui_tree(first_page());
    let file = scratch("unfinished").join("pay.steps");
    let output = goal(
        &h,
        json!({"goal": "Choose monthly", "save": file.to_str().unwrap()}),
    )
    .await;
    let all = output.joined_text();
    assert!(all.starts_with("Status: handoff"), "{all}");
    assert!(!all.contains("give run_steps these commands"), "{all}");
    assert!(
        all.contains(&format!(
            "Nothing was saved to {}: the goal did not end with done.",
            file.display()
        )),
        "{all}"
    );
    assert!(!file.exists());
}

#[tokio::test(start_paused = true)]
async fn a_save_file_others_could_read_is_refused_before_the_model_starts() {
    use std::os::unix::fs::PermissionsExt;
    let folder = scratch("not-private");
    std::fs::create_dir_all(&folder).unwrap();
    let shared = folder.join("shared.steps");
    std::fs::write(&shared, "kept\n").unwrap();
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o644)).unwrap();
    let target = folder.join("target.steps");
    std::fs::write(&target, "kept\n").unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
    let link = folder.join("link.steps");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    for file in [&shared, &link] {
        let (h, script) = harness(vec![Reply::Pieces(vec!["done \"Chosen\""])]);
        h.phone().set_ui_tree(first_page());
        let refused = h
            .call(
                "run_goal",
                json!({"goal": "Choose monthly", "save": file.to_str().unwrap()}),
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(
            refused.contains(&format!(
                "run_goal: cannot save to {}: use a private regular file you own (mode 0600). Nothing was done.",
                file.display()
            )),
            "{refused}"
        );
        assert!(script.sent().is_empty(), "the model was asked");
        assert_eq!(taps(&h), 0);
    }
    assert_eq!(std::fs::read_to_string(&shared).unwrap(), "kept\n");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "kept\n");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_private_save_file_is_replaced() {
    use std::os::unix::fs::PermissionsExt;
    let (h, _) = harness(vec![
        Reply::Pieces(vec!["tap \"Monthly\"\n"]),
        Reply::Pieces(vec!["done \"Chosen\""]),
    ]);
    h.phone().set_ui_tree(first_page());
    let folder = scratch("private");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("plan.steps");
    std::fs::write(&file, "an older run that was longer than this one\n").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let output = goal(
        &h,
        json!({"goal": "Choose monthly", "save": file.to_str().unwrap()}),
    )
    .await;
    let all = output.joined_text();
    assert!(all.starts_with("Status: done"), "{all}");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        format!("{}\n", script_of(&all)),
        "{all}"
    );
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    std::fs::remove_dir_all(&folder).unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_failed_command_is_reported_to_the_model_and_never_sent_again() {
    let (h, script) = harness(vec![
        Reply::Pieces(vec!["alert accept\ntap \"Monthly\"\n"]),
        Reply::Pieces(vec!["tap \"Monthly\""]),
        Reply::Pieces(vec!["done \"Chosen\""]),
    ]);
    h.phone().set_ui_tree(first_page());
    let output = goal(&h, json!({"goal": "Choose monthly"})).await;
    let all = output.joined_text();
    assert!(!output.is_error, "{all}");
    let second = &script.sent()[1];
    assert!(second.starts_with("1. alert accept: failed. "), "{second}");
    assert!(
        second.contains("Stopped at line 1: it failed, and nothing was sent again. The remaining 1 command, from line 2, did not run."),
        "{second}"
    );
    // The tap after the failure did not run in that reply; the model's next reply ran it once.
    assert_eq!(taps(&h), 1);
    assert!(all.contains("Reply 1:\n1. alert accept: failed."), "{all}");
    assert!(
        all.contains("Reply 2:\n1. tap \"Monthly\": Tapped"),
        "{all}"
    );
}

#[tokio::test(start_paused = true)]
async fn prose_stops_the_reply_and_two_replies_with_nothing_to_run_end_the_goal() {
    let (h, script) = harness(vec![
        Reply::Pieces(vec![
            "tap \"Monthly\"\nNow I will press next.\ntap \"Next\"",
        ]),
        Reply::Pieces(vec!["I think the plan is chosen."]),
        Reply::Pieces(vec![""]),
    ]);
    h.phone().set_ui_tree(first_page());
    let output = goal(&h, json!({"goal": "Choose monthly"})).await;
    let all = output.joined_text();
    assert!(output.is_error);
    // The command before the prose ran; the one after it did not.
    assert_eq!(taps(&h), 1);
    let sent = script.sent();
    assert!(
        sent[1].starts_with("Line 2 of your reply (\"Now I will press next.\") is not a command: \"now\" is not one of the commands; it and the lines after it did not run."),
        "{}",
        sent[1]
    );
    assert!(
        sent[2].starts_with("Line 1 of your reply (\"I think the plan is chosen.\")"),
        "{}",
        sent[2]
    );
    assert!(
        all.starts_with(
            "Status: failed\nWhy: The model wrote nothing that could run twice in a row.\n"
        ),
        "{all}"
    );
    assert_eq!(sent.len(), 3);
}

#[tokio::test(start_paused = true)]
async fn done_after_other_commands_runs_them_and_asks_again() {
    let (h, script) = harness(vec![
        Reply::Pieces(vec!["tap \"Monthly\"\ndone \"Chosen\""]),
        Reply::Pieces(vec!["done \"Chosen\""]),
    ]);
    h.phone().set_ui_tree(first_page());
    let output = goal(&h, json!({"goal": "Choose monthly"})).await;
    assert!(!output.is_error);
    assert_eq!(taps(&h), 1);
    assert!(
        script.sent()[1].starts_with("done came after other commands, so it was not taken"),
        "{}",
        script.sent()[1]
    );
}

#[tokio::test(start_paused = true)]
async fn a_model_that_fails_ends_the_goal_with_what_ran() {
    let (h, script) = harness(vec![Reply::FailsAfter(
        vec!["tap \"Monthly\"\n"],
        "Claude Code: the model's turn failed (error): usage limit",
    )]);
    h.phone().set_ui_tree(first_page());
    let output = goal(&h, json!({"goal": "Choose monthly"})).await;
    let all = output.joined_text();
    assert!(output.is_error);
    assert!(
        all.starts_with("Status: model_error\nThe model stopped: Claude Code: the model's turn failed (error): usage limit\n"),
        "{all}"
    );
    assert!(
        all.contains("Reply 1:\n1. tap \"Monthly\": Tapped"),
        "{all}"
    );
    assert_eq!(taps(&h), 1);
    assert!(script.ended.load(Ordering::SeqCst));
    // A model that cannot start: the goal ends before anything runs on the device.
    let (h, script) = harness(vec![]);
    *script.refuses_to_start.lock().unwrap() = Some("Claude Code: not logged in".into());
    h.phone().set_ui_tree(first_page());
    let output = goal(&h, json!({"goal": "Choose monthly"})).await;
    assert!(
        output
            .joined_text()
            .starts_with("Status: model_error\nThe model stopped: Claude Code: not logged in\n"),
        "{}",
        output.joined_text()
    );
    assert_eq!(taps(&h), 0);
}

#[tokio::test(start_paused = true)]
async fn cancelling_the_call_stops_the_model_at_once() {
    let (h, script) = harness(vec![Reply::Hangs]);
    h.phone().set_ui_tree(first_page());
    let token = tokio_util::sync::CancellationToken::new();
    let call = tether_core::device::with_cancellation(token.clone(), async {
        h.call("run_goal", json!({"goal": "Choose monthly"})).await
    });
    let cancel = async {
        while script.sent().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        token.cancel();
    };
    let (result, ()) = tokio::join!(call, cancel);
    assert!(matches!(result, Err(ToolFailure::Cancelled)), "{result:?}");
    assert!(
        script.ended.load(Ordering::SeqCst),
        "the model's program outlived the call"
    );
}

#[tokio::test(start_paused = true)]
async fn run_goal_is_offered_only_when_on_and_only_to_an_agent_it_runs_for() {
    let (h, _script) = harness(vec![]);
    assert!(h.session.offered_tools().await.contains(&Tool::RunGoal));
    // Another agent is not offered it, and its call is refused with what to do instead.
    h.session.identify_software("some-editor");
    assert!(!h.session.offered_tools().await.contains(&Tool::RunGoal));
    let refused = h.call("run_goal", json!({"goal": "x"})).await.unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("this agent (some-editor) is not one of them. Use run_steps"),
        "{refused}"
    );
    // Off, nobody is offered it.
    h.session.identify_software("codex-mcp-client");
    assert!(h.session.offered_tools().await.contains(&Tool::RunGoal));
    h.host.goals.set_enabled(false);
    assert!(!h.host.offers(Tool::RunGoal));
    assert!(!h.session.offered_tools().await.contains(&Tool::RunGoal));
    let off = h.call("run_goal", json!({"goal": "x"})).await.unwrap_err();
    assert!(off.to_string().contains("run_goal is off"), "{off}");
}

#[tokio::test(start_paused = true)]
async fn an_agent_whose_program_cannot_be_found_is_not_offered_it() {
    let h = Harness::new(vec![]);
    h.host.goals.set_enabled(true);
    h.host.goals.set_search_folders(Some(vec![]));
    h.session.identify_software("antigravity-client");
    let missing = std::env::temp_dir().join("tether-no-such-program");
    let folder = common::scratch_dir("goal-config");
    let config = folder.join("run-goal.json");
    std::fs::write(
        &config,
        json!({"antigravity": {"program": missing}}).to_string(),
    )
    .unwrap();
    h.host.goals.set_config_path(Some(config));
    assert!(!h.session.offered_tools().await.contains(&Tool::RunGoal));
    let refused = h.call("run_goal", json!({"goal": "x"})).await.unwrap_err();
    assert!(
        refused
            .to_string()
            .starts_with("run_goal cannot run for Antigravity: the program in the overrides file"),
        "{refused}"
    );
    std::fs::remove_dir_all(folder).unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_goal_expires_during_silence_and_during_one_continuous_reply() {
    use std::time::Duration;
    for reply in [Reply::Hangs, Reply::Streams] {
        let (h, script) = harness(vec![reply]);
        h.phone().set_ui_tree(first_page());
        let token = tokio_util::sync::CancellationToken::new();
        let started = tokio::time::Instant::now();
        let call = tether_core::device::with_cancellation(
            token.clone(),
            h.call("run_goal", json!({"goal":"Choose monthly"})),
        );
        let result = tokio::time::timeout(Duration::from_secs(605), call)
            .await
            .expect("goal still holds the turn");
        assert!(
            matches!(result,Err(ToolFailure::Failed(ref reason)) if reason.starts_with("Status: timeout") && !reason.contains("Monthly"))
        );
        assert!(started.elapsed() >= Duration::from_secs(600));
        assert!(!token.is_cancelled());
        assert!(script.ended.load(Ordering::SeqCst));
        assert_eq!(script.sent().len(), 1);
        assert_eq!(taps(&h), 0);
        let read = tokio::time::timeout(Duration::from_secs(1), h.call("describe_ui", json!({})))
            .await
            .unwrap()
            .unwrap();
        assert!(!read.is_error);
    }
}

#[tokio::test(start_paused = true)]
async fn goal_timeout_finishes_an_inflight_touch_and_never_sends_the_next_one() {
    use std::time::Duration;
    let (h, script) = harness(vec![Reply::Pieces(vec!["tap \"Monthly\"\ntap \"Next\"\n"])]);
    h.phone().set_ui_tree(first_page());
    // Finger down completes at 301s. The deadline arrives while the
    // matching lift is in flight. Retain the turn until the lift settles.
    h.phone().set_touch_delay(Duration::from_secs(301));
    let started = tokio::time::Instant::now();
    let result = tokio::time::timeout(
        Duration::from_secs(610),
        h.call("run_goal", json!({"goal":"Choose monthly then next"})),
    )
    .await
    .unwrap();
    assert!(
        matches!(result,Err(ToolFailure::Failed(ref reason)) if reason.starts_with("Status: timeout"))
    );
    assert!(started.elapsed() >= Duration::from_secs(602));
    assert!(script.ended.load(Ordering::SeqCst));
    assert_eq!(script.sent().len(), 1);
    assert_eq!(
        h.phone()
            .touches()
            .iter()
            .map(|(phase, _)| *phase)
            .collect::<Vec<_>>(),
        [TouchPhase::Began, TouchPhase::Ended]
    );
}

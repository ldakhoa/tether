//! A person takes a device from the agents while a run of theirs goes on: on a Mac that keeps one
//! person per device, someone chooses Take Control on a simulator an agent drives with
//! `run_steps`, `batch` or `run_goal`, or while an agent's call waits for its turn or for the
//! person's approval. The device's holder is asked again before every command and step, after
//! every wait, and before any screen goes back, so the run stops at the next one: nothing more
//! reaches the device, no screen is read for the agents or sent to a model after the refusal, and
//! the result says why, with the holder's sentence and what ran and what did not.

mod common;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use common::Harness;
use serde_json::{Value, json};
use tether_core::device_holds::DeviceHolds;
use tether_core::goal::{Conversation, ModelError, ModelSetup, ModelStarter, Piece};
use tether_core::host::{
    ActivityOutcome, AgentClient, ApprovalDecision, ApprovalProvider, ApprovalRequest,
};
use tether_core::model::{Rect, TouchPhase, UiElement};
use tether_core::testing::{FakeEvent, FakeSession};
use tether_core::tools::{ToolFailure, ToolOutput, ToolSession};
use tokio::time::sleep;

const DEVICE: &str = "FAKE-IPHONE";
const IN_USE: &str = "Fake iPhone is in use by Someone.";
const NOT_SHOWN: &str = "The screen is not shown: the device is no longer the agents'.";

/// What the device had been sent and how often its screen had been read, at one moment.
#[derive(Debug, Clone, Copy)]
struct Seen {
    events: usize,
    reads: usize,
}

impl Seen {
    fn now(phone: &FakeSession) -> Self {
        Self {
            events: phone.events().len(),
            reads: phone.tree_reads(),
        }
    }
}

/// The device's holder on the Mac. It grants the agents' calls until a person takes the device,
/// then refuses every one with the sentence the Mac gives. The person takes it when the agents ask
/// once the device has had `after_touches` touches, right after the agents' ask number
/// `after_asks` is granted, or when [`Holder::take`] is called.
struct Holder {
    phone: OnceLock<Arc<FakeSession>>,
    after_touches: usize,
    after_asks: usize,
    taken: AtomicBool,
    at_take: Mutex<Option<Seen>>,
    at_refusal: Mutex<Option<Seen>>,
    asked: AtomicUsize,
}

impl Holder {
    fn new(after_touches: usize, after_asks: usize) -> Arc<Self> {
        Arc::new(Self {
            phone: OnceLock::new(),
            after_touches,
            after_asks,
            taken: AtomicBool::new(false),
            at_take: Mutex::new(None),
            at_refusal: Mutex::new(None),
            asked: AtomicUsize::new(0),
        })
    }

    fn taken_after_touches(touches: usize) -> Arc<Self> {
        Self::new(touches, usize::MAX)
    }

    /// Grants the first `asks` asks, and the person takes the device right after the last.
    fn taken_after_asks(asks: usize) -> Arc<Self> {
        Self::new(usize::MAX, asks)
    }

    /// Lets the call itself through, and the person takes the device as soon as it began.
    fn taken_after_the_call() -> Arc<Self> {
        Self::taken_after_asks(1)
    }

    /// Taken only by [`Holder::take`].
    fn untaken() -> Arc<Self> {
        Self::new(usize::MAX, usize::MAX)
    }

    fn phone(&self) -> &FakeSession {
        self.phone.get().expect("the harness set the phone")
    }

    fn take(&self) {
        if !self.taken.swap(true, Ordering::SeqCst) {
            *self.at_take.lock().unwrap() = Some(Seen::now(self.phone()));
        }
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    fn assert_nothing_since(&self, at: Seen, when: &str) {
        let phone = self.phone();
        let after = phone.events().split_off(at.events);
        assert!(after.is_empty(), "sent {when}: {after:?}");
        let reads = phone.tree_reads() - at.reads;
        assert_eq!(reads, 0, "the screen was read {reads} times {when}");
    }

    /// Checks that nothing reached the device, and its screen was not read, after the holder
    /// first refused the agents. A command already sent when the person took the device may
    /// finish, and read the screen it left.
    fn assert_nothing_after_refusal(&self) {
        let at = self.at_refusal.lock().unwrap().expect("the holder refused");
        self.assert_nothing_since(at, "after the refusal");
    }

    /// Checks that nothing reached the device, and its screen was not read, once the person took
    /// it: for a device taken between two of the agents' commands.
    fn assert_nothing_once_taken(&self) {
        let at = self.at_take.lock().unwrap().expect("the person took it");
        self.assert_nothing_since(at, "once the person took the device");
    }
}

#[async_trait]
impl DeviceHolds for Holder {
    async fn agent_call(&self, device_id: &str) -> Result<(), String> {
        assert_eq!(device_id, DEVICE);
        let asked = self.asked.fetch_add(1, Ordering::SeqCst) + 1;
        if began(self.phone()) >= self.after_touches {
            self.take();
        }
        if self.taken.load(Ordering::SeqCst) {
            self.at_refusal
                .lock()
                .unwrap()
                .get_or_insert(Seen::now(self.phone()));
            return Err(IN_USE.into());
        }
        if asked >= self.after_asks {
            self.take();
        }
        Ok(())
    }

    async fn release(&self, _device_id: &str) -> bool {
        false
    }
}

fn began(phone: &FakeSession) -> usize {
    phone
        .touches()
        .iter()
        .filter(|(phase, _)| *phase == TouchPhase::Began)
        .count()
}

/// An agent connection on a Mac that keeps one person per device, with `holder` as the device's
/// holder, showing three buttons.
fn agent(holder: &Arc<Holder>) -> Harness {
    agent_asking(holder, None)
}

/// [`agent`], whose approvals come from `approvals` rather than the harness's script.
fn agent_asking(holder: &Arc<Holder>, approvals: Option<Arc<dyn ApprovalProvider>>) -> Harness {
    let holds: Arc<dyn DeviceHolds> = holder.clone();
    let h = Harness::with(vec![], move |t| {
        t.holds = Some(holds);
        if let Some(approvals) = approvals {
            t.approvals = approvals;
        }
    });
    h.session.keep_to_device_holds();
    let _ = holder.phone.set(h.phone());
    h.phone().set_ui_tree(three_buttons());
    h
}

fn screen(nodes: Vec<UiElement>) -> UiElement {
    UiElement::new("Application", Rect::new(0., 0., 402., 874.))
        .label("Example")
        .children(nodes)
}

fn button(label: &str, y: f64) -> UiElement {
    UiElement::new("Button", Rect::new(25., y, 150., 40.)).label(label)
}

fn three_buttons() -> UiElement {
    screen(vec![
        button("One", 200.),
        button("Two", 260.),
        button("Three", 320.),
    ])
}

fn feed(h: &Harness) -> Vec<(String, ActivityOutcome)> {
    h.feed
        .finished()
        .into_iter()
        .map(|activity| (activity.tool, activity.outcome))
        .collect()
}

fn failed(summary: &str) -> ActivityOutcome {
    ActivityOutcome::Failed(summary.into())
}

fn stopped() -> ActivityOutcome {
    failed("Stopped: the device is no longer the agents'")
}

fn tool(name: &str, outcome: ActivityOutcome) -> (String, ActivityOutcome) {
    (name.to_owned(), outcome)
}

/// Takes the device for a person when the person at the Mac is asked, then allows the call: the
/// answer came after someone else took the device.
struct TakenWhileAsked(Arc<Holder>);

#[async_trait]
impl ApprovalProvider for TakenWhileAsked {
    async fn decide(&self, _request: ApprovalRequest) -> ApprovalDecision {
        self.0.take();
        ApprovalDecision::AllowOnce
    }
}

/// [`agent`], whose device a person takes while the person at the Mac is asked to approve a call.
fn agent_taken_while_asked(holder: &Arc<Holder>) -> Harness {
    agent_asking(holder, Some(Arc::new(TakenWhileAsked(holder.clone()))))
}

// MARK: run_steps

#[tokio::test(start_paused = true)]
async fn run_steps_stops_before_the_next_command_once_a_person_takes_the_device() {
    let holder = Holder::taken_after_touches(1);
    let h = agent(&holder);

    let output = h
        .call(
            "run_steps",
            json!({
                "device": DEVICE,
                "commands": "tap \"One\"\ntap \"Two\"\ntype \"example-password\"",
            }),
        )
        .await
        .unwrap();

    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(all.starts_with("1. tap \"One\": Tapped \"One\""), "{all}");
    assert!(
        all.contains(
            "\nStopped before line 2 (tap \"Two\"): the device is no longer the agents' to use. Fake iPhone is in use by Someone. The remaining 2 commands, from line 2, did not run."
        ),
        "{all}"
    );
    // No screen is read for the agents once the device is someone else's.
    assert!(all.ends_with(&format!("\n\n{NOT_SHOWN}")), "{all}");
    assert!(!all.contains("\"Three\""), "{all}");
    assert_eq!(
        output.summary.as_deref(),
        Some("Stopped before line 2: the device is no longer the agents'")
    );

    // Only the first tap reached the device; neither the second tap nor the typed text did.
    assert_eq!(began(&h.phone()), 1);
    holder.assert_nothing_after_refusal();
    assert!(
        !h.phone()
            .events()
            .iter()
            .any(|event| matches!(event, FakeEvent::Key(..))),
        "the typed text reached the device"
    );
    assert_eq!(
        feed(&h),
        [
            tool(
                "run_steps",
                failed("Stopped before line 2: the device is no longer the agents'")
            ),
            tool("tap", ActivityOutcome::Succeeded),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn run_steps_sends_nothing_to_a_device_taken_while_the_run_waited_for_its_turn() {
    let holder = Holder::taken_after_the_call();
    let h = agent(&holder);
    let output = h
        .call(
            "run_steps",
            json!({"device": DEVICE, "commands": "tap \"One\"\ntap \"Two\"\ntap \"Three\""}),
        )
        .await
        .unwrap();
    assert!(output.is_error);
    assert_eq!(
        output.joined_text(),
        format!(
            "Stopped before line 1 (tap \"One\"): the device is no longer the agents' to use. Fake iPhone is in use by Someone. The remaining 3 commands, from line 1, did not run.\n\n{NOT_SHOWN}"
        )
    );
    assert_eq!(began(&h.phone()), 0);
    // Not even the screen the run starts from is read.
    holder.assert_nothing_once_taken();
}

#[tokio::test(start_paused = true)]
async fn run_steps_asks_the_holder_before_every_command_while_the_device_stays_the_agents() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let output = h
        .call(
            "run_steps",
            json!({"device": DEVICE, "commands": "tap \"One\"\ntap \"Two\"\ntap \"Three\""}),
        )
        .await
        .unwrap();
    assert!(!output.is_error, "{}", output.joined_text());
    assert!(output.joined_text().contains("\"Three\""));
    assert_eq!(began(&h.phone()), 3);
    // The call itself, the first read of the screen, each of the three commands, then the
    // screen the run returns.
    assert_eq!(holder.asked(), 6);
}

#[tokio::test(start_paused = true)]
async fn run_steps_returns_no_screen_once_a_person_takes_the_device_after_its_last_command() {
    let holder = Holder::taken_after_touches(1);
    let h = agent(&holder);
    let output = h
        .call(
            "run_steps",
            json!({"device": DEVICE, "commands": "tap \"One\""}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(all.starts_with("1. tap \"One\": Tapped \"One\""), "{all}");
    // The tap read the screen it left, but that screen is not handed back.
    assert!(
        all.ends_with(&format!(
            "\nStopped: the device is no longer the agents' to use. Fake iPhone is in use by Someone.\n\n{NOT_SHOWN}"
        )),
        "{all}"
    );
    assert!(!all.contains("\"Three\""), "{all}");
    assert_eq!(
        output.summary.as_deref(),
        Some("Stopped: the device is no longer the agents'")
    );
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn run_steps_reads_no_screen_after_a_failed_command_once_a_person_takes_the_device() {
    let holder = Holder::taken_after_asks(2);
    let h = agent(&holder);
    let output = h
        .call(
            "run_steps",
            json!({"device": DEVICE, "commands": "launch \"com.example.Missing\""}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(
        all.starts_with("1. launch \"com.example.Missing\": failed. "),
        "{all}"
    );
    assert!(
        all.ends_with(&format!(
            "\nStopped at line 1: it failed, and nothing was sent again. The device is no longer the agents' to use. Fake iPhone is in use by Someone.\n\n{NOT_SHOWN}"
        )),
        "{all}"
    );
    assert_eq!(
        output.summary.as_deref(),
        Some("Failed at line 1; the device is no longer the agents'")
    );
    // The failed launch read nothing, and the run did not read the screen it left.
    holder.assert_nothing_once_taken();
}

// MARK: batch

#[tokio::test(start_paused = true)]
async fn batch_stops_before_the_next_step_once_a_person_takes_the_device() {
    let holder = Holder::taken_after_touches(1);
    let h = agent(&holder);

    let output = h
        .call(
            "batch",
            json!({"device": DEVICE, "return_ui": true, "steps": [
                {"tool": "tap", "label": "One"},
                {"tool": "tap", "label": "Two"},
                {"tool": "type_text", "text": "example-password"},
            ]}),
        )
        .await
        .unwrap();

    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(all.starts_with("Step 1 (tap): Tapped \"One\""), "{all}");
    assert!(
        all.ends_with(
            "Stopped before step 2 of 3 (tap): the device is no longer the agents' to use. Fake iPhone is in use by Someone. Steps 2–3 did not run."
        ),
        "{all}"
    );
    // return_ui asked for the final screen; none is read once the device is someone else's.
    assert!(!all.contains("\"Three\""), "{all}");
    assert_eq!(
        output.summary.as_deref(),
        Some("Batch stopped before step 2 of 3: the device is no longer the agents'")
    );
    assert_eq!(began(&h.phone()), 1);
    holder.assert_nothing_after_refusal();
    // The steps that did not run never show in the feed.
    assert_eq!(
        feed(&h),
        [
            tool(
                "batch",
                failed("Batch stopped before step 2 of 3: the device is no longer the agents'")
            ),
            tool("tap", ActivityOutcome::Succeeded),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn batch_sends_nothing_to_a_device_taken_before_its_first_step() {
    let holder = Holder::taken_after_the_call();
    let h = agent(&holder);
    let output = h
        .call(
            "batch",
            json!({"device": DEVICE, "steps": [
                {"tool": "tap", "label": "One"},
                {"tool": "tap", "label": "Two"},
            ]}),
        )
        .await
        .unwrap();
    assert!(output.is_error);
    assert_eq!(
        output.joined_text(),
        "Stopped before step 1 of 2 (tap): the device is no longer the agents' to use. Fake iPhone is in use by Someone. Steps 1–2 did not run."
    );
    assert_eq!(
        output.summary.as_deref(),
        Some("Batch stopped before step 1 of 2: the device is no longer the agents'")
    );
    assert_eq!(began(&h.phone()), 0);
    holder.assert_nothing_once_taken();
    assert_eq!(
        feed(&h),
        [tool(
            "batch",
            failed("Batch stopped before step 1 of 2: the device is no longer the agents'")
        )]
    );
}

#[tokio::test(start_paused = true)]
async fn a_batch_step_does_not_run_on_a_device_taken_while_it_waited_for_its_condition() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    // The person takes the device 100 ms in; the button the step waits for shows a second in.
    let person = async {
        sleep(Duration::from_millis(100)).await;
        holder.take();
        sleep(Duration::from_millis(900)).await;
        phone.set_ui_tree(screen(vec![button("Later", 400.)]));
    };
    let (output, ()) = tokio::join!(
        h.call(
            "batch",
            json!({"device": DEVICE, "steps": [
                {"tool": "tap", "label": "Later", "when": {"label": "Later", "timeout_ms": 5000}},
                {"tool": "type_text", "text": "example-password"},
            ]}),
        ),
        person,
    );
    let output = output.unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert_eq!(
        all,
        "Stopped before step 1 of 2 (tap): the device is no longer the agents' to use. Fake iPhone is in use by Someone. Steps 1–2 did not run."
    );
    assert_eq!(
        output.summary.as_deref(),
        Some("Batch stopped before step 1 of 2: the device is no longer the agents'")
    );
    assert_eq!(began(&phone), 0);
    holder.assert_nothing_after_refusal();
    assert_eq!(
        feed(&h),
        [
            tool(
                "batch",
                failed("Batch stopped before step 1 of 2: the device is no longer the agents'")
            ),
            tool("tap", stopped()),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_batch_returns_no_screen_read_by_a_wait_that_ran_out_after_a_person_took_the_device() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let person = async {
        sleep(Duration::from_millis(100)).await;
        holder.take();
    };
    let (output, ()) = tokio::join!(
        h.call(
            "batch",
            json!({"device": DEVICE, "return_ui": true, "steps": [
                {"tool": "tap", "label": "Later", "when": {"label": "Later", "timeout_ms": 2000}},
            ]}),
        ),
        person,
    );
    let output = output.unwrap();
    let all = output.joined_text();
    // The step would have been skipped, with the screen its wait read last.
    assert!(output.is_error, "{all}");
    assert_eq!(
        all,
        "Stopped before step 1 of 1 (tap): the device is no longer the agents' to use. Fake iPhone is in use by Someone. Step 1 did not run."
    );
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn a_batch_returns_no_screen_once_a_person_takes_the_device_after_its_last_step() {
    // The call, then the step; the person takes the device as the step goes out.
    let holder = Holder::taken_after_asks(2);
    let h = agent(&holder);
    let output = h
        .call(
            "batch",
            json!({"device": DEVICE, "return_ui": true, "steps": [
                {"tool": "tap", "label": "One"},
            ]}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(all.starts_with("Step 1 (tap): Tapped \"One\""), "{all}");
    assert!(
        all.ends_with(
            "\nThe screen is not shown: the device is no longer the agents' to use. Fake iPhone is in use by Someone."
        ),
        "{all}"
    );
    assert!(!all.contains("\"ui\""), "{all}");
    assert!(!all.contains("\"Three\""), "{all}");
    assert_eq!(
        output.summary.as_deref(),
        Some("Batch ran, but its screen is not shown: the device is no longer the agents'")
    );
    // The tap was on its way; it read the screen it left, which goes back to no one.
    assert_eq!(began(&h.phone()), 1);
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn a_last_step_whose_wait_ran_out_returns_no_screen_once_a_person_takes_the_device() {
    let holder = Holder::taken_after_touches(1);
    let h = agent(&holder);
    let output = h
        .call(
            "batch",
            json!({"device": DEVICE, "return_ui": true, "steps": [
                {"tool": "tap", "label": "One", "wait_for": {"label": "Later", "timeout_ms": 1000}},
            ]}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(
        all.starts_with("Stopped at step 1 of 1 (tap): Tapped \"One\""),
        "{all}"
    );
    // What the wait said, less its word that the screen follows.
    assert!(
        all.contains("The action was delivered: do not repeat it blindly.\n"),
        "{all}"
    );
    assert!(!all.contains("is included"), "{all}");
    assert!(
        all.ends_with(
            "\nThe screen is not shown: the device is no longer the agents' to use. Fake iPhone is in use by Someone."
        ),
        "{all}"
    );
    assert!(!all.contains("\"ui\""), "{all}");
    assert!(!all.contains("\"Three\""), "{all}");
    assert_eq!(
        output.summary.as_deref(),
        Some("Batch stopped at step 1 of 1: the device is no longer the agents'")
    );
    assert_eq!(began(&h.phone()), 1);
    holder.assert_nothing_after_refusal();
}

fn page(number: usize, done: bool) -> UiElement {
    let mut nodes = vec![
        button("Next", 700.),
        UiElement::new("StaticText", Rect::new(25., 600., 300., 30.))
            .label(format!("Page {number}")),
    ];
    if done {
        nodes.push(button("Done", 100.));
    }
    screen(nodes)
}

#[tokio::test(start_paused = true)]
async fn a_repeated_batch_step_stops_between_its_runs_once_a_person_takes_the_device() {
    let holder = Holder::taken_after_touches(2);
    let h = agent(&holder);
    let phone = h.phone();
    phone.set_ui_tree(page(1, false));
    phone.set_trees_after_touches(vec![page(2, false), page(3, false), page(4, true)]);

    let output = h
        .call(
            "batch",
            json!({"device": DEVICE, "steps": [
                {"tool": "tap", "label": "Next", "repeat_until": {"label": "Done", "max_times": 5}},
                {"tool": "tap", "label": "Done"},
            ]}),
        )
        .await
        .unwrap();

    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert_eq!(
        all,
        "Stopped at step 1 of 2 (tap) after 2 runs: the device is no longer the agents' to use. Fake iPhone is in use by Someone. Step 2 did not run."
    );
    assert_eq!(
        output.summary.as_deref(),
        Some("Batch stopped at step 1 of 2: the device is no longer the agents'")
    );
    assert_eq!(began(&phone), 2);
    holder.assert_nothing_after_refusal();
    assert_eq!(
        feed(&h),
        [
            tool(
                "batch",
                failed("Batch stopped at step 1 of 2: the device is no longer the agents'")
            ),
            tool("tap", stopped()),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_repeated_last_step_returns_no_screen_once_a_person_takes_the_device() {
    let holder = Holder::taken_after_touches(2);
    let h = agent(&holder);
    let phone = h.phone();
    phone.set_ui_tree(page(1, false));
    phone.set_trees_after_touches(vec![page(2, false), page(3, true)]);

    let output = h
        .call(
            "batch",
            json!({"device": DEVICE, "return_ui": true, "steps": [
                {"tool": "tap", "label": "Next", "repeat_until": {"label": "Done", "max_times": 5}},
            ]}),
        )
        .await
        .unwrap();

    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(
        all.starts_with("Step 1 (tap): Ran 2 times, until "),
        "{all}"
    );
    assert!(
        all.ends_with(
            "\nThe screen is not shown: the device is no longer the agents' to use. Fake iPhone is in use by Someone."
        ),
        "{all}"
    );
    assert!(!all.contains("Page 3"), "{all}");
    assert_eq!(
        output.summary.as_deref(),
        Some("Batch ran, but its screen is not shown: the device is no longer the agents'")
    );
    assert_eq!(began(&phone), 2);
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn a_step_that_ran_out_of_runs_returns_no_screen_once_a_person_takes_the_device() {
    let holder = Holder::taken_after_touches(2);
    let h = agent(&holder);
    let phone = h.phone();
    phone.set_ui_tree(page(1, false));
    phone.set_trees_after_touches(vec![page(2, false), page(3, false)]);

    let output = h
        .call(
            "batch",
            json!({"device": DEVICE, "return_ui": true, "steps": [
                {"tool": "tap", "label": "Next", "repeat_until": {"label": "Done", "max_times": 2}},
            ]}),
        )
        .await
        .unwrap();

    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(
        all.starts_with("Stopped at step 1 of 1 (tap): Ran 2 times (max_times) and "),
        "{all}"
    );
    assert!(
        all.ends_with(
            "\nThe screen is not shown: the device is no longer the agents' to use. Fake iPhone is in use by Someone."
        ),
        "{all}"
    );
    assert!(!all.contains("Page 3"), "{all}");
    assert_eq!(
        output.summary.as_deref(),
        Some("Batch stopped at step 1 of 1: the device is no longer the agents'")
    );
    assert_eq!(began(&phone), 2);
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn an_allowed_step_does_not_reach_a_device_taken_while_the_person_was_asked() {
    let holder = Holder::untaken();
    let h = agent_taken_while_asked(&holder);

    let output = h
        .call(
            "batch",
            json!({"device": DEVICE, "steps": [
                {"tool": "open_url", "url": "https://example.com/"},
            ]}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert_eq!(
        all,
        "Stopped before step 1 of 1 (open_url): the device is no longer the agents' to use. Fake iPhone is in use by Someone. Step 1 did not run."
    );
    assert_eq!(
        output.summary.as_deref(),
        Some("Batch stopped before step 1 of 1: the device is no longer the agents'")
    );
    holder.assert_nothing_once_taken();
    assert!(
        !h.phone()
            .events()
            .iter()
            .any(|event| matches!(event, FakeEvent::OpenUrl(_))),
        "the URL was opened on the person's device"
    );
    assert_eq!(
        feed(&h),
        [
            tool(
                "batch",
                failed("Batch stopped before step 1 of 1: the device is no longer the agents'")
            ),
            tool("open_url", stopped()),
        ]
    );
}

// MARK: Direct calls

#[tokio::test(start_paused = true)]
async fn an_allowed_call_does_not_reach_a_device_taken_while_the_person_was_asked() {
    let holder = Holder::untaken();
    let h = agent_taken_while_asked(&holder);
    let failure = h
        .call(
            "download_app_data",
            json!({"bundle_id": "com.example.Notes"}),
        )
        .await
        .unwrap_err();
    assert_eq!(failure, ToolFailure::Failed(IN_USE.into()));
    holder.assert_nothing_once_taken();
    assert!(
        !h.phone()
            .events()
            .iter()
            .any(|event| matches!(event, FakeEvent::DownloadAppData(..))),
        "the app's data was downloaded from the person's device"
    );
}

/// Calls `tool` from a second agent connection while the first holds the device's turn with a
/// batch that waits 2 seconds for a button that never shows. The second call is let through 50 ms
/// in and waits for the device's turn; a person takes the device 100 ms in.
async fn queued_call(
    holder: &Arc<Holder>,
    h: &Harness,
    tool: &str,
    arguments: Value,
) -> Result<ToolOutput, ToolFailure> {
    let second = ToolSession::new(h.host.clone(), AgentClient::new("Second Agent"));
    second.keep_to_device_holds();
    let arguments = arguments.as_object().cloned().expect("arguments");
    let (first, queued, ()) = tokio::join!(
        h.call(
            "batch",
            json!({"device": DEVICE, "steps": [
                {"tool": "tap", "label": "Later", "when": {"label": "Later", "timeout_ms": 2000}},
            ]}),
        ),
        async {
            sleep(Duration::from_millis(50)).await;
            second.call(tool, &arguments).await
        },
        async {
            sleep(Duration::from_millis(100)).await;
            holder.take();
        },
    );
    // The first connection's batch stops too, after its wait.
    let first = first.unwrap().joined_text();
    assert!(
        first.starts_with("Stopped before step 1 of 1 (tap): the device is no longer the agents'"),
        "{first}"
    );
    queued
}

#[tokio::test(start_paused = true)]
async fn a_call_that_waited_for_its_turn_does_not_reach_a_device_taken_meanwhile() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let queued = queued_call(
        &holder,
        &h,
        "tap",
        json!({"device": DEVICE, "label": "Three"}),
    )
    .await;
    assert_eq!(queued.unwrap_err(), ToolFailure::Failed(IN_USE.into()));
    assert_eq!(began(&h.phone()), 0);
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn a_restart_that_waited_for_its_turn_does_not_reach_a_device_taken_meanwhile() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let queued = queued_call(&holder, &h, "restart_device", json!({"device": DEVICE})).await;
    assert_eq!(queued.unwrap_err(), ToolFailure::Failed(IN_USE.into()));
    assert!(h.backend.power().is_empty(), "{:?}", h.backend.power());
}

// MARK: run_goal

/// A model that writes the replies it was given, one per turn, and keeps every turn it was sent.
/// With `takes`, a person takes the device as the model is sent that turn.
#[derive(Default)]
struct Model {
    replies: Mutex<VecDeque<&'static str>>,
    sent: Mutex<Vec<String>>,
    takes: Option<(usize, Arc<Holder>)>,
    /// Set when the conversation is dropped: its program would be stopped then.
    ended: Arc<AtomicBool>,
}

impl Model {
    fn writing(replies: Vec<&'static str>) -> Arc<Self> {
        Arc::new(Self {
            replies: Mutex::new(replies.into()),
            ..Self::default()
        })
    }

    fn sent(&self) -> Vec<String> {
        self.sent.lock().unwrap().clone()
    }
}

struct Starter(Arc<Model>);

#[async_trait]
impl ModelStarter for Starter {
    async fn start(&self, _setup: &ModelSetup) -> Result<Box<dyn Conversation>, ModelError> {
        Ok(Box::new(Writing {
            model: self.0.clone(),
            reply: None,
        }))
    }
}

struct Writing {
    model: Arc<Model>,
    reply: Option<&'static str>,
}

impl Drop for Writing {
    fn drop(&mut self) {
        self.model.ended.store(true, Ordering::SeqCst);
    }
}

#[async_trait]
impl Conversation for Writing {
    async fn send(&mut self, text: &str) -> Result<(), ModelError> {
        let turn = {
            let mut sent = self.model.sent.lock().unwrap();
            sent.push(text.to_owned());
            sent.len()
        };
        if let Some((at, holder)) = &self.model.takes
            && *at == turn
        {
            holder.take();
        }
        self.reply = self.model.replies.lock().unwrap().pop_front();
        assert!(
            self.reply.is_some(),
            "the model was sent a turn it has no reply for"
        );
        Ok(())
    }

    async fn next(&mut self) -> Result<Piece, ModelError> {
        Ok(match self.reply.take() {
            Some(reply) => Piece::Text(reply.to_owned()),
            None => Piece::End,
        })
    }
}

/// An agent connection whose `run_goal` model writes `replies`, with `holder` as the holder.
fn goal_agent(holder: &Arc<Holder>, replies: Vec<&'static str>) -> (Harness, Arc<Model>) {
    let model = Model::writing(replies);
    (goal_agent_with(holder, model.clone()), model)
}

fn goal_agent_with(holder: &Arc<Holder>, model: Arc<Model>) -> Harness {
    let h = agent(holder);
    h.host.goals.set_enabled(true);
    h.host.goals.set_starter(Some(Arc::new(Starter(model))));
    h.session.identify_software("claude-code");
    h
}

async fn goal(h: &Harness) -> ToolOutput {
    h.call(
        "run_goal",
        json!({"device": DEVICE, "goal": "Tap the three buttons in order"}),
    )
    .await
    .unwrap()
}

#[tokio::test(start_paused = true)]
async fn run_goal_stops_inside_a_reply_once_a_person_takes_the_device() {
    let holder = Holder::taken_after_touches(1);
    let (h, model) = goal_agent(
        &holder,
        vec![
            "tap \"One\"\ntap \"Two\"\ntap \"Three\"\n",
            "done \"Tapped\"",
        ],
    );

    let output = goal(&h).await;

    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(
        all.starts_with(
            "Status: taken\nWhy: The device is no longer the agents' to use. Fake iPhone is in use by Someone. Nothing more was sent to the device or the model.\n"
        ),
        "{all}"
    );
    assert!(all.contains("Reply 1:\n1. tap \"One\": Tapped"), "{all}");
    assert!(
        all.contains(
            "Stopped before line 2 (tap \"Two\"): the device is no longer the agents' to use. Fake iPhone is in use by Someone. The remaining 2 commands, from line 2, did not run."
        ),
        "{all}"
    );
    assert!(all.ends_with(&format!("\n{NOT_SHOWN}")), "{all}");
    assert!(!all.contains("The screen now"), "{all}");
    assert_eq!(
        output.summary.as_deref(),
        Some("Goal stopped: the device is no longer the agents'")
    );
    assert_eq!(began(&h.phone()), 1);
    holder.assert_nothing_after_refusal();
    // The model was given the first screen only, and its program was stopped.
    assert_eq!(model.sent().len(), 1);
    assert!(model.ended.load(Ordering::SeqCst));
}

#[tokio::test(start_paused = true)]
async fn run_goal_sends_the_model_no_screen_once_a_person_takes_the_device() {
    let holder = Holder::taken_after_touches(1);
    let (h, model) = goal_agent(&holder, vec!["tap \"One\"", "tap \"Two\""]);

    let output = goal(&h).await;

    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(all.starts_with("Status: taken\n"), "{all}");
    assert!(
        all.contains("Model: Claude Code haiku (medium). 1 reply, 1 command run"),
        "{all}"
    );
    assert!(all.contains("Reply 1:\n1. tap \"One\": Tapped"), "{all}");
    // The screen the tap left was read while the device was the agents', but neither the model
    // nor the agent is given it once the device is someone else's.
    assert!(!all.contains("\"Three\""), "{all}");
    assert_eq!(model.sent().len(), 1);
    assert_eq!(began(&h.phone()), 1);
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn run_goal_ends_taken_when_the_model_says_done_after_a_person_took_the_device() {
    let holder = Holder::untaken();
    let model = Arc::new(Model {
        replies: Mutex::new(vec!["tap \"One\"", "done \"Tapped\""].into()),
        takes: Some((2, holder.clone())),
        ..Model::default()
    });
    let h = goal_agent_with(&holder, model.clone());

    let output = goal(&h).await;

    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(
        all.starts_with(
            "Status: taken\nWhy: The device is no longer the agents' to use. Fake iPhone is in use by Someone."
        ),
        "{all}"
    );
    assert!(!all.contains("Answer:"), "{all}");
    assert!(all.ends_with(&format!("\n{NOT_SHOWN}")), "{all}");
    assert_eq!(model.sent().len(), 2);
    assert_eq!(began(&h.phone()), 1);
    holder.assert_nothing_once_taken();
}

#[tokio::test(start_paused = true)]
async fn run_goal_reads_no_screen_of_a_device_taken_before_it_looked() {
    let holder = Holder::taken_after_the_call();
    let (h, model) = goal_agent(&holder, vec![]);
    let output = goal(&h).await;
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(
        all.starts_with(
            "Status: taken\nWhy: The device is no longer the agents' to use. Fake iPhone is in use by Someone."
        ),
        "{all}"
    );
    assert!(all.ends_with(&format!("\n{NOT_SHOWN}")), "{all}");
    assert!(!all.contains("\"Three\""), "{all}");
    holder.assert_nothing_once_taken();
    assert!(model.sent().is_empty());
}

#[tokio::test(start_paused = true)]
async fn run_goal_launches_nothing_on_a_device_taken_before_its_first_command() {
    let holder = Holder::taken_after_the_call();
    let (h, model) = goal_agent(&holder, vec![]);
    let output = h
        .call(
            "run_goal",
            json!({"device": DEVICE, "goal": "Open the app", "app": "com.example.Notes"}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(all.starts_with("Status: taken\n"), "{all}");
    assert!(
        all.contains(
            "Stopped before line 1 (launch \"com.example.Notes\"): the device is no longer the agents' to use."
        ),
        "{all}"
    );
    assert!(all.ends_with(&format!("\n{NOT_SHOWN}")), "{all}");
    assert!(h.phone().launches().is_empty());
    holder.assert_nothing_once_taken();
    assert!(model.sent().is_empty());
}

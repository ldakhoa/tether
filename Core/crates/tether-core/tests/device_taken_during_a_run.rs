//! A person takes a device from the agents while a run of theirs goes on: on a Mac that keeps one
//! person per device, someone chooses Take Control on a simulator an agent drives with
//! `run_steps`, `batch` or `run_goal`, or while an agent's call waits for its turn, for the
//! person's approval, for a build or for the screen. The device's holder is asked again before
//! every command and step, after every wait, after a build, and before a screen read after a wait
//! goes back, so the run or the call stops there: nothing more reaches the device, no screen read
//! after the person took it goes to the agents or to a model, and the result says why, with the
//! holder's sentence and what ran and what did not.

mod common;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use common::Harness;
use serde_json::{Value, json};
use tether_core::build::XcodeBuilder;
use tether_core::device_holds::DeviceHolds;
use tether_core::goal::{Conversation, ModelError, ModelSetup, ModelStarter, Piece};
use tether_core::host::{
    ActivityOutcome, AgentClient, ApprovalDecision, ApprovalProvider, ApprovalRequest,
};
use tether_core::model::{Rect, TouchPhase, UiElement};
use tether_core::settings::{ContentSize, DeviceSetting};
use tether_core::testing::{FakeEvent, FakeSession};
use tether_core::tools::remote::RemoteTools;
use tether_core::tools::{ToolFailure, ToolOutput, ToolSession};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

const DEVICE: &str = "FAKE-IPHONE";
const IN_USE: &str = "Fake iPhone is in use by Someone.";
const NOT_SHOWN: &str = "The screen is not shown: the device is no longer the agents'.";
/// What only the person's own session shows, once they have taken the device.
const SECRET: &str = "PersonSecret";
/// The refusal that follows a screen the agents do not get.
const WITHHELD: &str = "The screen is not shown: the device is no longer the agents' to use. Fake iPhone is in use by Someone.";
/// What a call or step that asked for no screen says in place of how it ended.
const OUTCOME_WITHHELD: &str = "How it ended is not shown: the device is no longer the agents' to use. Fake iPhone is in use by Someone.";

/// The JSON a batch puts first when it withholds what a step read.
fn first_json(all: &str) -> Value {
    serde_json::from_str(all.lines().next().unwrap_or_default()).unwrap_or_default()
}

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

    /// The person gives the device back to the agents.
    fn give_back(&self) {
        self.taken.store(false, Ordering::SeqCst);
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

    async fn claim_work(
        self: Arc<Self>,
        id: &str,
    ) -> Result<Arc<dyn tether_core::device_holds::WorkPermit>, String> {
        self.agent_call(id).await?;
        Ok(Arc::new(common::ScriptedHold(self, id.to_owned())))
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
    agent_on(holder, vec![], move |t| {
        if let Some(approvals) = approvals {
            t.approvals = approvals;
        }
    })
}

/// [`agent`], whose person at the Mac answers with `script` and whose host `configure` changes.
fn agent_on(
    holder: &Arc<Holder>,
    script: Vec<Option<ApprovalDecision>>,
    configure: impl FnOnce(&mut tether_core::tools::ToolHost),
) -> Harness {
    let holds: Arc<dyn DeviceHolds> = holder.clone();
    let h = Harness::with(script, move |t| {
        t.holds = Some(holds);
        configure(t);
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

/// The screen of the person's session: the button an agent waits for, and what only the person
/// should see.
fn persons_screen() -> UiElement {
    screen(vec![button("Wanted", 400.), button(SECRET, 460.)])
}

/// A screen that keeps changing for 4 seconds, so a settle runs until its time is up. A person
/// takes the device once it has had `touches` touches and `not_before` has passed, and what
/// changes from then on is their session.
async fn restless_person(
    holder: &Holder,
    phone: &FakeSession,
    touches: usize,
    not_before: Duration,
) {
    let start = tokio::time::Instant::now();
    for n in 0..80 {
        if began(phone) >= touches && start.elapsed() >= not_before {
            holder.take();
        }
        phone.set_ui_tree(screen(vec![
            button("One", 200.),
            button(&format!("{SECRET} {n}"), 400.),
        ]));
        sleep(Duration::from_millis(50)).await;
    }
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
    // Admission, the initial read, each command and its resolved target, then the final read.
    assert_eq!(holder.asked(), 9);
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
async fn a_batch_rechecks_even_a_first_pass_match_before_the_tap() {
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
    assert!(all.contains("Stopped before step 1 of 1 (tap)"), "{all}");
    assert!(!all.contains("Tapped") && !all.contains("One"), "{all}");
    assert_eq!(began(&h.phone()), 0);
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn a_batch_returns_no_screen_once_a_person_takes_the_device_after_its_last_step() {
    // Admission, step, then the resolved target. The takeover follows that last check.
    let holder = Holder::taken_after_asks(3);
    let h = agent(&holder);
    let output = h
        .call(
            "batch",
            json!({"device": DEVICE, "return_ui": true, "steps": [
                {"tool": "tap", "label": "One", "format": "json"},
            ]}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    // The batch's result would have been JSON, with the screen: so is what stands for it.
    let result = first_json(&all);
    assert!(
        result["action"]
            .as_str()
            .is_some_and(|action| action.starts_with("Tapped \"One\"")),
        "{all}"
    );
    assert_eq!(result["stopped"], "Stopped at step 1 of 1 (tap).", "{all}");
    assert_eq!(result["screen_withheld"], WITHHELD, "{all}");
    assert!(!all.contains("\"ui\""), "{all}");
    assert!(!all.contains("\"Three\""), "{all}");
    assert_eq!(
        output.summary.as_deref(),
        Some("Batch stopped at step 1 of 1: the device is no longer the agents'")
    );
    // The tap was on its way; it read the screen it left, which goes back to no one.
    assert_eq!(began(&h.phone()), 1);
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn a_batch_whose_screen_would_be_text_withholds_it_in_text() {
    let holder = Holder::taken_after_asks(3);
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
    assert!(output.is_error);
    assert_eq!(
        output.joined_text(),
        format!("Stopped at step 1 of 1 (tap): Tapped \"One\" at (100, 220).\n{WITHHELD}")
    );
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
                {"tool": "tap", "label": "One", "wait_for": {"label": "Later", "timeout_ms": 1000}, "format": "json"},
            ]}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    let result = first_json(&all);
    assert!(
        result["action"]
            .as_str()
            .is_some_and(|action| action.starts_with("Tapped \"One\"")),
        "{all}"
    );
    assert_eq!(result["stopped"], "Stopped at step 1 of 1 (tap).", "{all}");
    assert_eq!(result["screen_withheld"], WITHHELD, "{all}");
    // Nothing of how the wait ended: it reads as a wait that did not run out would.
    assert!(!all.contains("Later"), "{all}");
    assert!(!all.contains("repeat it blindly"), "{all}");
    assert!(!all.contains("is included"), "{all}");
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
    assert!(
        all.starts_with("Stopped at step 1 of 2 (tap): Tapped \"Next\""),
        "{all}"
    );
    assert!(
        all.contains("Step 2 did not run.") && all.ends_with(OUTCOME_WITHHELD),
        "{all}"
    );
    assert_eq!(all.matches("Tapped").count(), 1);
    assert!(
        !all.contains("runs") && !all.contains("Done") && !all.contains("Page"),
        "{all}"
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
                {"tool": "tap", "format": "json", "label": "Next", "repeat_until": {"label": "Done", "max_times": 5}},
            ]}),
        )
        .await
        .unwrap();

    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    // Whether the condition came to hold is how the repetition ended.
    let result = first_json(&all);
    assert_eq!(result["stopped"], "Stopped at step 1 of 1 (tap).", "{all}");
    assert_eq!(result["screen_withheld"], WITHHELD, "{all}");
    assert!(!all.contains("Ran 2 times"), "{all}");
    assert!(!all.contains("Page 3"), "{all}");
    assert_eq!(
        output.summary.as_deref(),
        Some("Batch stopped at step 1 of 1: the device is no longer the agents'")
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
                {"tool": "tap", "format": "json", "label": "Next", "repeat_until": {"label": "Done", "max_times": 2}},
            ]}),
        )
        .await
        .unwrap();

    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    // It reads as the repetition that met its condition does above.
    let result = first_json(&all);
    assert_eq!(result["stopped"], "Stopped at step 1 of 1 (tap).", "{all}");
    assert_eq!(result["screen_withheld"], WITHHELD, "{all}");
    assert!(!all.contains("max_times"), "{all}");
    assert!(!all.contains("Page 3"), "{all}");
    assert_eq!(
        output.summary.as_deref(),
        Some("Batch stopped at step 1 of 1: the device is no longer the agents'")
    );
    assert_eq!(began(&phone), 2);
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn a_declined_action_in_a_batch_never_turns_into_a_withheld_result() {
    struct DenyAfterTakeover(Arc<Holder>);
    #[async_trait]
    impl ApprovalProvider for DenyAfterTakeover {
        async fn decide(&self, _: ApprovalRequest) -> ApprovalDecision {
            self.0.take();
            sleep(Duration::from_secs(2)).await;
            ApprovalDecision::Deny
        }
    }
    let holder = Holder::untaken();
    let h = agent_asking(&holder, Some(Arc::new(DenyAfterTakeover(holder.clone()))));
    let output = h
        .call(
            "batch",
            json!({"device":DEVICE,"steps":[
                {"tool":"open_url","url":"https://example.com"},
                {"tool":"tap","label":"One"}
            ]}),
        )
        .await
        .unwrap();
    assert!(output.is_error);
    assert_eq!(
        output.joined_text(),
        "Stopped at step 1 of 2 (open_url): The user declined to open https://example.com."
    );
    assert_eq!(h.feed.finished()[1].outcome, ActivityOutcome::Denied);
    assert!(h.phone().events().is_empty());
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

#[tokio::test(start_paused = true)]
async fn a_middle_step_whose_wait_ran_out_returns_no_screen_once_a_person_takes_the_device() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    let person = async {
        sleep(Duration::from_millis(500)).await;
        holder.take();
        phone.set_ui_tree(persons_screen());
    };
    let (output, ()) = tokio::join!(
        h.call(
            "batch",
            json!({"device": DEVICE, "return_ui": true, "steps": [
                {"tool": "tap", "label": "One", "wait_for": {"label": "Never", "timeout_ms": 3000}},
                {"tool": "tap", "label": "Two"},
            ]}),
        ),
        person,
    );
    let output = output.unwrap();
    let all = output.joined_text();
    // return_ui would stop the batch with the screen the wait read last: the person's.
    assert!(output.is_error, "{all}");
    assert!(!all.contains(SECRET), "{all}");
    let result = first_json(&all);
    assert!(
        result["action"]
            .as_str()
            .is_some_and(|action| action.starts_with("Tapped \"One\"")),
        "{all}"
    );
    assert_eq!(
        result["stopped"], "Stopped at step 1 of 2 (tap). Step 2 did not run.",
        "{all}"
    );
    // The step asked for no screen of its own: what is withheld is how its wait ended.
    assert_eq!(result["outcome_withheld"], OUTCOME_WITHHELD, "{all}");
    assert!(!all.contains("Never"), "{all}");
    assert!(!all.contains("repeat it blindly"), "{all}");
    assert_eq!(
        output.summary.as_deref(),
        Some("Batch stopped at step 1 of 2: the device is no longer the agents'")
    );
    assert_eq!(began(&phone), 1);
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn a_middle_step_returns_no_screen_its_wait_read_after_a_person_took_the_device() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    // The person takes the device half a second in; what the step waits for shows two minutes
    // later, in the person's session.
    let person = async {
        sleep(Duration::from_millis(500)).await;
        holder.take();
        sleep(Duration::from_secs(120)).await;
        phone.set_ui_tree(persons_screen());
    };
    let (output, ()) = tokio::join!(
        h.call(
            "batch",
            json!({"device": DEVICE, "steps": [
                {"tool": "tap", "label": "One", "return_ui": true, "format": "json",
                 "wait_for": {"label": "Wanted", "timeout_ms": 600000}},
                {"tool": "tap", "label": "Two"},
            ]}),
        ),
        person,
    );
    let output = output.unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(!all.contains(SECRET), "{all}");
    let result = first_json(&all);
    assert!(
        result["action"]
            .as_str()
            .is_some_and(|action| action.starts_with("Tapped \"One\"")),
        "{all}"
    );
    assert_eq!(
        result["stopped"], "Stopped at step 1 of 2 (tap). Step 2 did not run.",
        "{all}"
    );
    assert_eq!(result["screen_withheld"], WITHHELD, "{all}");
    // That the element appeared, two minutes on, is the person's screen too.
    assert!(!all.contains("Wanted"), "{all}");
    assert!(!all.contains("appeared"), "{all}");
    assert_eq!(
        output.summary.as_deref(),
        Some("Batch stopped at step 1 of 2: the device is no longer the agents'")
    );
    assert_eq!(began(&phone), 1);
    holder.assert_nothing_after_refusal();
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

#[tokio::test(start_paused = true)]
async fn a_largest_text_audit_that_waited_for_its_turn_does_not_reach_a_device_taken_meanwhile() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let queued = queued_call(
        &holder,
        &h,
        "accessibility_audit",
        json!({"device": DEVICE, "largest_text": true, "contrast": false}),
    )
    .await;
    assert_eq!(queued.unwrap_err(), ToolFailure::Failed(IN_USE.into()));
    assert!(
        !h.phone()
            .events()
            .iter()
            .any(|event| matches!(event, FakeEvent::Setting(..))),
        "the text size changed on the person's device"
    );
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn a_tap_returns_no_screen_its_wait_read_after_a_person_took_the_device() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    let person = async {
        sleep(Duration::from_millis(500)).await;
        holder.take();
        sleep(Duration::from_secs(120)).await;
        phone.set_ui_tree(persons_screen());
    };
    let (output, ()) = tokio::join!(
        h.call(
            "tap",
            json!({"device": DEVICE, "label": "One", "return_ui": true, "format": "json",
                   "wait_for": {"label": "Wanted", "timeout_ms": 600000}}),
        ),
        person,
    );
    let output = output.unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(!all.contains(SECRET), "{all}");
    // What the tap said, and neither how its wait ended nor the screen.
    let result = serde_json::from_str::<Value>(&all).unwrap();
    let said = |key: &str| result[key].as_str().unwrap_or_default().to_owned();
    assert!(said("action").starts_with("Tapped \"One\""), "{all}");
    assert_eq!(said("screen_withheld"), WITHHELD, "{all}");
    assert_eq!(result.as_object().map(|o| o.len()), Some(2), "{all}");
    assert_eq!(
        output.summary.as_deref(),
        Some("Screen not shown: the device is no longer the agents'")
    );
    assert_eq!(began(&phone), 1);
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn wait_for_returns_no_screen_read_after_a_person_took_the_device() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    let person = async {
        sleep(Duration::from_millis(500)).await;
        holder.take();
        sleep(Duration::from_secs(300)).await;
        phone.set_ui_tree(persons_screen());
    };
    let (output, ()) = tokio::join!(
        h.call(
            "wait_for",
            json!({"device": DEVICE, "label": "Wanted", "timeout_ms": 600000, "return_ui": true, "format": "json"}),
        ),
        person,
    );
    let output = output.unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    // Not even that the element appeared, five minutes on.
    let result = serde_json::from_str::<Value>(&all).unwrap();
    assert_eq!(result["screen_withheld"], WITHHELD, "{all}");
    assert_eq!(result.as_object().map(|o| o.len()), Some(1), "{all}");
    assert_eq!(
        output.summary.as_deref(),
        Some("Screen not shown: the device is no longer the agents'")
    );
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn a_session_pinned_to_the_device_returns_no_screen_read_after_a_person_took_it() {
    // A fleet agent's session, whose lease on the device is `holder`.
    let holder = Holder::untaken();
    let h = agent(&holder);
    let lease: Arc<dyn DeviceHolds> = holder.clone();
    let pinned = ToolSession::new(h.host.clone(), AgentClient::new("Fleet Agent"))
        .pin_virtual_device(DEVICE.into(), lease);
    let phone = h.phone();
    let person = async {
        sleep(Duration::from_millis(500)).await;
        holder.take();
        sleep(Duration::from_secs(60)).await;
        phone.set_ui_tree(persons_screen());
    };
    let arguments = json!({"device": DEVICE, "label": "One", "return_ui": true, "format": "json",
                           "wait_for": {"label": "Wanted", "timeout_ms": 600000}});
    let (output, ()) = tokio::join!(pinned.call("tap", arguments.as_object().unwrap()), person,);
    let output = output.unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(!all.contains(SECRET), "{all}");
    assert_eq!(
        serde_json::from_str::<Value>(&all).unwrap()["screen_withheld"],
        WITHHELD,
        "{all}"
    );
    assert_eq!(began(&phone), 1);
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn settle_returns_no_screen_read_after_a_person_took_the_device() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    let (output, ()) = tokio::join!(
        h.call("settle", json!({"device": DEVICE, "timeout_ms": 3000})),
        restless_person(&holder, &phone, 0, Duration::from_millis(200)),
    );
    let output = output.unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert_eq!(all, WITHHELD);
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn a_tap_that_settles_returns_no_screen_read_after_a_person_took_the_device() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    let (output, ()) = tokio::join!(
        h.call(
            "tap",
            json!({"device": DEVICE, "label": "One", "settle": true, "return_ui": true, "format": "json",
                   "timeout_ms": 3000}),
        ),
        restless_person(&holder, &phone, 1, Duration::ZERO),
    );
    let output = output.unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    let result = serde_json::from_str::<Value>(&all).unwrap();
    assert!(
        result["action"]
            .as_str()
            .is_some_and(|action| action.starts_with("Tapped \"One\"")),
        "{all}"
    );
    assert_eq!(result["screen_withheld"], WITHHELD, "{all}");
    assert!(!all.contains(SECRET), "{all}");
    assert_eq!(began(&phone), 1);
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn a_quick_call_asks_nothing_more_before_its_screen() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let output = h
        .call(
            "tap",
            json!({"device": DEVICE, "label": "One", "return_ui": true,
                   "wait_for": {"label": "One", "timeout_ms": 5000}}),
        )
        .await
        .unwrap();
    assert!(!output.is_error, "{}", output.joined_text());
    assert!(output.joined_text().contains("\"Three\""));
    // Admission, the turn and the resolved target. No extra check after an immediate wait.
    assert_eq!(holder.asked(), 3);
}

// MARK: build_and_run

/// A project and an Xcode stand-in, as in tests/build.rs. Its build takes a second, unless there is
/// a `hold` file beside the project: then it leaves a `building` file there and waits, for a while at
/// most, for a `taken` file.
fn slow_build() -> (std::path::PathBuf, XcodeBuilder) {
    let folder = tether_scratch::folder("taken-build");
    let project = folder.join("Notes");
    std::fs::create_dir_all(project.join("Notes.xcodeproj")).unwrap();
    let products = folder.join("Products");
    let app = products.join("Notes.app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(
        app.join("Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>com.example.Notes</string></dict></plist>"#,
    )
    .unwrap();
    let xcodebuild = folder.join("xcodebuild");
    let script = format!(
        r#"#!/bin/sh
case " $* " in
  *" -list "*)
    echo '{{"project":{{"name":"Notes","schemes":["Notes"],"targets":["Notes"]}}}}' ;;
  *" -showBuildSettings "*)
    echo '[{{"target":"Notes","buildSettings":{{"WRAPPER_EXTENSION":"app","TARGET_BUILD_DIR":"{products}","FULL_PRODUCT_NAME":"Notes.app","PRODUCT_BUNDLE_IDENTIFIER":"com.example.Notes"}}}}]' ;;
  *" build "*)
    if [ -e '{folder}/hold' ]; then
      touch '{folder}/building'
      tries=0
      while [ ! -e '{folder}/taken' ] && [ "$tries" -lt 3000 ]; do
        sleep 0.01
        tries=$((tries + 1))
      done
    else
      sleep 1
    fi
    echo "** BUILD SUCCEEDED **" ;;
esac
"#,
        folder = folder.display(),
        products = products.display(),
    );
    std::fs::write(&xcodebuild, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&xcodebuild, std::fs::Permissions::from_mode(0o755)).unwrap();
    (
        project,
        XcodeBuilder {
            xcodebuild,
            derived_data_root: folder.join("Derived"),
        },
    )
}

/// An agent connection whose builds take a second, and whose person at the Mac allows the one
/// call that asks.
fn agent_building(holder: &Arc<Holder>) -> (Harness, std::path::PathBuf) {
    let (project, builder) = slow_build();
    let h = agent_on(holder, vec![Some(ApprovalDecision::AllowOnce)], move |t| {
        t.builder = builder;
    });
    (h, project)
}

/// [`agent_building`], but the build waits for [`take_during_build`].
fn agent_holding_its_build(holder: &Arc<Holder>) -> (Harness, std::path::PathBuf) {
    let (h, project) = agent_building(holder);
    std::fs::write(project.parent().unwrap().join("hold"), "").unwrap();
    (h, project)
}

/// A person takes the device once the build of `project` has started, and then lets it finish.
async fn take_during_build(holder: &Holder, project: &std::path::Path) {
    let folder = project.parent().unwrap();
    let building = folder.join("building");
    for _ in 0..3000 {
        if building.exists() {
            break;
        }
        sleep(Duration::from_millis(10)).await;
    }
    assert!(building.exists(), "the build never started");
    holder.take();
    std::fs::write(folder.join("taken"), "").unwrap();
}

const BUILT_FOR_NO_ONE: &str = "Built Notes, but did not install or launch it: the device is no longer the agents' to use. Fake iPhone is in use by Someone.";

#[tokio::test]
async fn build_and_run_installs_nothing_on_a_device_taken_during_the_build() {
    let holder = Holder::untaken();
    let (h, project) = agent_holding_its_build(&holder);
    let person = take_during_build(&holder, &project);
    let (result, ()) = tokio::join!(
        h.call(
            "build_and_run",
            json!({"device": DEVICE, "project": project}),
        ),
        person,
    );
    assert_eq!(
        result.unwrap_err(),
        ToolFailure::Failed(BUILT_FOR_NO_ONE.into())
    );
    holder.assert_nothing_once_taken();
}

#[tokio::test]
async fn a_batch_installs_nothing_on_a_device_taken_during_its_build() {
    let holder = Holder::untaken();
    let (h, project) = agent_holding_its_build(&holder);
    let person = take_during_build(&holder, &project);
    let (output, ()) = tokio::join!(
        h.call(
            "batch",
            json!({"device": DEVICE, "steps": [
                {"tool": "build_and_run", "project": project},
                {"tool": "tap", "label": "One"},
            ]}),
        ),
        person,
    );
    let output = output.unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert_eq!(
        all,
        format!("Stopped at step 1 of 2 (build_and_run): {BUILT_FOR_NO_ONE}")
    );
    holder.assert_nothing_once_taken();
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
    assert_fresh(&next_diff_after_give_back(&h, &holder).await);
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

// MARK: Nothing read once a person has the device stays for the agents

/// The person gives the device back on the agents' screen, and the agent's next call asks for
/// what changed since the last screen the agents were shown.
async fn next_diff_after_give_back(h: &Harness, holder: &Holder) -> String {
    h.phone().set_ui_tree(three_buttons());
    holder.give_back();
    h.call(
        "tap",
        json!({"device": DEVICE, "label": "One", "return_diff": true}),
    )
    .await
    .unwrap()
    .joined_text()
}

#[tokio::test(start_paused = true)]
async fn a_withheld_settle_leaves_nothing_for_the_next_diff() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    h.call("describe_ui", json!({"device": DEVICE, "refs": true}))
        .await
        .unwrap();
    let (output, ()) = tokio::join!(
        h.call("settle", json!({"device": DEVICE, "timeout_ms": 3000})),
        restless_person(&holder, &phone, 0, Duration::from_millis(200)),
    );
    assert_eq!(output.unwrap().joined_text(), WITHHELD);
    // The settle followed the person's screen as it changed; none of it is a baseline now.
    let next = next_diff_after_give_back(&h, &holder).await;
    assert!(!next.contains(SECRET), "{next}");
}

#[tokio::test(start_paused = true)]
async fn a_withheld_batch_step_leaves_nothing_for_the_next_diff() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    let person = async {
        sleep(Duration::from_millis(500)).await;
        holder.take();
        sleep(Duration::from_secs(120)).await;
        phone.set_ui_tree(persons_screen());
    };
    let (output, ()) = tokio::join!(
        h.call(
            "batch",
            json!({"device": DEVICE, "steps": [
                {"tool": "tap", "label": "One", "return_ui": true,
                 "wait_for": {"label": "Wanted", "timeout_ms": 600000}},
                {"tool": "tap", "label": "Two"},
            ]}),
        ),
        person,
    );
    let all = output.unwrap().joined_text();
    assert!(!all.contains(SECRET), "{all}");
    let next = next_diff_after_give_back(&h, &holder).await;
    assert!(!next.contains(SECRET), "{next}");
    assert!(!next.contains("Wanted"), "{next}");
}

#[tokio::test(start_paused = true)]
async fn a_withheld_run_steps_wait_leaves_nothing_for_the_next_diff() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    let person = async {
        sleep(Duration::from_millis(500)).await;
        holder.take();
        sleep(Duration::from_millis(1500)).await;
        phone.set_ui_tree(persons_screen());
    };
    let (output, ()) = tokio::join!(
        h.call(
            "run_steps",
            json!({"device": DEVICE,
                   "commands": "tap \"One\"\nwait \"Wanted\"\ntap \"Two\""}),
        ),
        person,
    );
    let output = output.unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(!all.contains(SECRET), "{all}");
    // The wait's line says nothing of how it ended, and the stop nothing of the screen the next
    // command would have acted on: the holder is asked before that is judged.
    assert_eq!(
        all,
        format!(
            "1. tap \"One\": Tapped \"One\" at (100, 220).\n\
             2. wait \"Wanted\": how it ended is not shown.\n\
             Stopped before line 3 (tap \"Two\"): the device is no longer the agents' to use. \
             Fake iPhone is in use by Someone. The remaining 1 command, from line 3, did not \
             run.\n\n{NOT_SHOWN}"
        )
    );
    let next = next_diff_after_give_back(&h, &holder).await;
    assert!(!next.contains(SECRET), "{next}");
}

#[tokio::test(start_paused = true)]
async fn a_withheld_tap_leaves_nothing_for_the_next_diff() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    h.call("describe_ui", json!({"device": DEVICE, "refs": true}))
        .await
        .unwrap();
    let person = async {
        sleep(Duration::from_millis(500)).await;
        holder.take();
        sleep(Duration::from_secs(120)).await;
        phone.set_ui_tree(persons_screen());
    };
    let (output, ()) = tokio::join!(
        h.call(
            "tap",
            json!({"device": DEVICE, "label": "One", "return_diff": true,
                   "wait_for": {"label": "Wanted", "timeout_ms": 600000}}),
        ),
        person,
    );
    assert!(output.unwrap().is_error);
    let next = next_diff_after_give_back(&h, &holder).await;
    assert!(!next.contains(SECRET), "{next}");
}

#[tokio::test(start_paused = true)]
async fn a_ref_issued_before_the_device_was_taken_asks_for_a_new_read() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    h.call("describe_ui", json!({"device": DEVICE, "refs": true}))
        .await
        .unwrap();
    let (output, ()) = tokio::join!(
        h.call("settle", json!({"device": DEVICE, "timeout_ms": 3000})),
        restless_person(&holder, &phone, 0, Duration::from_millis(200)),
    );
    assert!(output.unwrap().is_error);
    phone.set_ui_tree(three_buttons());
    holder.give_back();
    let failure = h
        .call("tap", json!({"device": DEVICE, "ref": "@e1"}))
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(
        failure,
        "stale_ref: @e1 was issued before the device changed hands. Call describe_ui with refs enabled to read the screen again."
    );
    assert_eq!(began(&phone), 0);
    // A fresh read gives refs that work. They are numbered on from the dropped ones, so the old
    // ref never comes to mean an element of the new screen.
    let fresh = h
        .call(
            "describe_ui",
            json!({"device": DEVICE, "refs": true, "format": "json"}),
        )
        .await
        .unwrap()
        .joined_text();
    let fresh: Value = serde_json::from_str(&fresh).unwrap();
    let one = fresh["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|element| element["label"] == "One")
        .unwrap()["ref"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(one, "@e1");
    h.call("tap", json!({"device": DEVICE, "ref": one}))
        .await
        .unwrap();
    let old = h
        .call("tap", json!({"device": DEVICE, "ref": "@e1"}))
        .await
        .unwrap_err()
        .to_string();
    assert!(old.starts_with("stale_ref: @e1 "), "{old}");
}

#[tokio::test(start_paused = true)]
async fn a_pinned_session_keeps_nothing_read_after_its_lease_refused() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let lease: Arc<dyn DeviceHolds> = holder.clone();
    let pinned = ToolSession::new(h.host.clone(), AgentClient::new("Fleet Agent"))
        .pin_virtual_device(DEVICE.into(), lease);
    let phone = h.phone();
    let describe = json!({"device": DEVICE, "refs": true});
    pinned
        .call("describe_ui", describe.as_object().unwrap())
        .await
        .unwrap();
    let tap = json!({"device": DEVICE, "label": "One", "settle": true, "return_ui": true,
                     "timeout_ms": 3000});
    let (output, ()) = tokio::join!(
        pinned.call("tap", tap.as_object().unwrap()),
        restless_person(&holder, &phone, 1, Duration::ZERO),
    );
    assert!(output.unwrap().is_error);
    phone.set_ui_tree(three_buttons());
    holder.give_back();
    let diff = json!({"device": DEVICE, "label": "One", "return_diff": true});
    let next = pinned
        .call("tap", diff.as_object().unwrap())
        .await
        .unwrap()
        .joined_text();
    assert!(!next.contains(SECRET), "{next}");
}

#[tokio::test(start_paused = true)]
async fn a_pinned_session_keeps_nothing_a_browser_read_while_the_person_had_the_device() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let lease: Arc<dyn DeviceHolds> = holder.clone();
    let pinned = ToolSession::new(h.host.clone(), AgentClient::new("Fleet Agent"))
        .pin_virtual_device(DEVICE.into(), lease);
    let describe = json!({"device": DEVICE, "refs": true});
    pinned
        .call("describe_ui", describe.as_object().unwrap())
        .await
        .unwrap();
    holder.take();
    h.phone().set_ui_tree(persons_screen());
    browser_reads(&h).await;
    h.phone().set_ui_tree(three_buttons());
    holder.give_back();
    let diff = json!({"device": DEVICE, "label": "One", "return_diff": true});
    let next = pinned
        .call("tap", diff.as_object().unwrap())
        .await
        .unwrap()
        .joined_text();
    assert!(!next.contains(SECRET), "{next}");
}

/// The person reads their screen with refs from a paired browser.
async fn browser_reads(h: &Harness) {
    let read = RemoteTools::new(h.host.clone())
        .call(
            AgentClient::new("Test Browser"),
            DEVICE,
            "describe_ui",
            r#"{"refs": true}"#,
            Duration::from_secs(60),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(read.joined_text().contains(SECRET));
}

#[tokio::test(start_paused = true)]
async fn what_a_persons_browser_read_does_not_become_the_agents_baseline() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    h.call("describe_ui", json!({"device": DEVICE, "refs": true}))
        .await
        .unwrap();
    holder.take();
    h.phone().set_ui_tree(persons_screen());
    browser_reads(&h).await;
    let next = next_diff_after_give_back(&h, &holder).await;
    assert!(!next.contains(SECRET), "{next}");
}

// In real time: the replay runs its step on a blocking thread, where paused time never advances.
#[tokio::test]
async fn what_a_persons_flow_replay_read_does_not_become_the_agents_baseline() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    h.call("describe_ui", json!({"device": DEVICE, "refs": true}))
        .await
        .unwrap();
    holder.take();
    h.phone().set_ui_tree(persons_screen());
    // The person replays a step of their flow from the browser, which reads their screen.
    tether_core::flow::browser::replay(
        h.host.clone(),
        AgentClient::new("Test Browser"),
        DEVICE.into(),
        json!({"mode": "match", "step": {"visible": {"label": SECRET}}}).to_string(),
        CancellationToken::new(),
        || true,
    )
    .await
    .unwrap();
    let next = next_diff_after_give_back(&h, &holder).await;
    assert!(!next.contains(SECRET), "{next}");
}

#[tokio::test(start_paused = true)]
async fn a_largest_text_audit_returns_nothing_read_after_a_person_took_the_device() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    // The person takes the device two seconds in, on a screen whose button runs past the side.
    let person = async {
        sleep(Duration::from_secs(2)).await;
        holder.take();
        phone.set_ui_tree(screen(vec![
            button("One", 200.),
            UiElement::new("Button", Rect::new(300., 460., 150., 40.)).label(SECRET),
        ]));
    };
    let (output, ()) = tokio::join!(
        h.call(
            "accessibility_audit",
            json!({"device": DEVICE, "largest_text": true, "contrast": false}),
        ),
        person,
    );
    let output = output.unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(!all.contains(SECRET), "{all}");
    assert!(
        all.contains("The check at the largest text size is not shown: the device is no longer the agents' to use. Fake iPhone is in use by Someone."),
        "{all}"
    );
    assert_eq!(
        output.summary.as_deref(),
        Some("Largest text size not shown: the device is no longer the agents'")
    );
    // The text size the audit changed was set back all the same: the change was the agents'.
    let at = holder.at_take.lock().unwrap().expect("taken");
    let sizes: Vec<ContentSize> = phone
        .events()
        .split_off(at.events)
        .into_iter()
        .filter_map(|event| match event {
            FakeEvent::Setting(DeviceSetting::ContentSize(size)) => Some(size),
            _ => None,
        })
        .collect();
    assert_eq!(sizes, [ContentSize::Large]);
}

#[tokio::test(start_paused = true)]
async fn wait_for_without_a_screen_says_nothing_of_how_it_ended_after_a_person_took_the_device() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    let person = async {
        sleep(Duration::from_millis(500)).await;
        holder.take();
        sleep(Duration::from_secs(120)).await;
        phone.set_ui_tree(persons_screen());
    };
    let (output, ()) = tokio::join!(
        h.call(
            "wait_for",
            json!({"device": DEVICE, "label": "Wanted", "timeout_ms": 600000}),
        ),
        person,
    );
    let output = output.unwrap();
    assert!(output.is_error);
    assert_eq!(output.joined_text(), OUTCOME_WITHHELD);
    assert_eq!(
        output.summary.as_deref(),
        Some("Outcome not shown: the device is no longer the agents'")
    );
    assert_eq!(holder.asked(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_tap_whose_wait_runs_out_after_the_take_says_only_what_it_did() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    let person = async {
        sleep(Duration::from_millis(500)).await;
        holder.take();
        phone.set_ui_tree(persons_screen());
    };
    let (output, ()) = tokio::join!(
        h.call(
            "tap",
            json!({"device": DEVICE, "label": "One",
                   "wait_for": {"label": "Never", "timeout_ms": 3000}}),
        ),
        person,
    );
    let output = output.unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    let result = serde_json::from_str::<Value>(&all).unwrap();
    assert!(
        result["action"]
            .as_str()
            .is_some_and(|action| action.starts_with("Tapped \"One\"")),
        "{all}"
    );
    assert_eq!(result["outcome_withheld"], OUTCOME_WITHHELD, "{all}");
    assert_eq!(result.as_object().map(|o| o.len()), Some(2), "{all}");
    assert_eq!(began(&phone), 1);
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn a_middle_wait_for_step_that_ran_out_with_its_own_screen_returns_no_screen() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    let person = async {
        sleep(Duration::from_millis(500)).await;
        holder.take();
        phone.set_ui_tree(persons_screen());
    };
    let (output, ()) = tokio::join!(
        h.call(
            "batch",
            json!({"device": DEVICE, "steps": [
                {"tool": "wait_for", "label": "Never", "timeout_ms": 3000, "return_ui": true, "format": "json"},
                {"tool": "tap", "label": "Two"},
            ]}),
        ),
        person,
    );
    let output = output.unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(!all.contains(SECRET), "{all}");
    let result = first_json(&all);
    assert_eq!(
        result["stopped"], "Stopped at step 1 of 2 (wait_for). Step 2 did not run.",
        "{all}"
    );
    assert_eq!(result["screen_withheld"], WITHHELD, "{all}");
    assert_eq!(began(&phone), 0);
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn a_batch_step_whose_observation_fails_late_says_only_what_it_did() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    let person = async {
        sleep(Duration::from_millis(500)).await;
        holder.take();
        phone.set_ui_tree(persons_screen());
    };
    let (output, ()) = tokio::join!(
        h.call(
            "batch",
            json!({"device": DEVICE, "steps": [
                {"tool": "tap", "label": "One", "format": "text",
                 "wait_for": {"label": "Never", "timeout_ms": 3000}},
                {"tool": "tap", "label": "Two"},
            ]}),
        ),
        person,
    );
    let output = output.unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    // In text, as the step asked; nothing of the wait that ran out.
    assert_eq!(
        all,
        format!(
            "Stopped at step 1 of 2 (tap): Tapped \"One\" at (100, 220). Step 2 did not run.\n{OUTCOME_WITHHELD}"
        )
    );
    assert_eq!(began(&phone), 1);
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn run_steps_says_nothing_of_a_failed_wait_once_a_person_takes_the_device() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    let person = async {
        sleep(Duration::from_millis(500)).await;
        holder.take();
        phone.set_ui_tree(persons_screen());
    };
    let (output, ()) = tokio::join!(
        h.call(
            "run_steps",
            json!({"device": DEVICE, "commands": "tap \"One\"\nwait \"Never\"\ntap \"Two\""}),
        ),
        person,
    );
    let output = output.unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(!all.contains(SECRET), "{all}");
    assert!(!all.contains("is included"), "{all}");
    assert!(!all.contains("failed"), "{all}");
    // The stop line must be identical whether or not the target appeared during the wait.
    assert_eq!(
        all,
        format!(
            "1. tap \"One\": Tapped \"One\" at (100, 220).\n\
             2. wait \"Never\": how it ended is not shown.\n\
             Stopped before line 3 (tap \"Two\"): the device is no longer the agents' to use. \
             Fake iPhone is in use by Someone. The remaining 1 command, from line 3, did not \
             run.\n\n{NOT_SHOWN}"
        )
    );
    assert_eq!(began(&phone), 1);
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn a_launch_says_nothing_of_whether_the_app_drew_once_a_person_took_the_device() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    // The launched app stays behind what is on screen, so the launch waits for it to draw.
    phone.set_tree_process_ids(&[77]);
    phone.set_launches_stay_behind(true);
    let person = async {
        sleep(Duration::from_millis(500)).await;
        holder.take();
    };
    let (output, ()) = tokio::join!(
        h.call(
            "launch_app",
            json!({"device": DEVICE, "bundle_id": "com.example.Notes"}),
        ),
        person,
    );
    let output = output.unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert_eq!(
        all,
        format!("Launched com.example.Notes (pid 4242).\n{OUTCOME_WITHHELD}")
    );
}

#[tokio::test(start_paused = true)]
async fn a_scroll_search_says_nothing_of_what_it_found_once_a_person_took_the_device() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    let person = async {
        sleep(Duration::from_millis(500)).await;
        holder.take();
        phone.set_ui_tree(persons_screen());
    };
    let (output, ()) = tokio::join!(
        h.call(
            "scroll",
            json!({"device": DEVICE, "direction": "down", "until": SECRET}),
        ),
        person,
    );
    let output = output.unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert_eq!(
        all,
        format!("Sent a scroll for the search.\n{OUTCOME_WITHHELD}")
    );
}

#[tokio::test(start_paused = true)]
async fn build_and_run_says_nothing_of_whether_the_app_drew_once_a_person_took_the_device() {
    let holder = Holder::untaken();
    let (h, project) = agent_building(&holder);
    let phone = h.phone();
    phone.set_tree_process_ids(&[77]);
    phone.set_launches_stay_behind(true);
    // The person takes the device once the build is installed and launched.
    let person = async {
        while !phone
            .events()
            .iter()
            .any(|event| matches!(event, FakeEvent::Launch(..)))
        {
            sleep(Duration::from_millis(10)).await;
        }
        holder.take();
    };
    let (output, ()) = tokio::join!(
        h.call(
            "build_and_run",
            json!({"device": DEVICE, "project": project}),
        ),
        person,
    );
    let output = output.unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert!(
        all.starts_with("Built Notes and launched com.example.Notes (pid 4242) on Fake iPhone in "),
        "{all}"
    );
    assert!(all.ends_with(&format!(" s.\n{OUTCOME_WITHHELD}")), "{all}");
}

#[tokio::test(start_paused = true)]
async fn a_late_build_keeps_the_launch_in_a_batch_without_a_screen_request() {
    for take in [false, true] {
        let holder = Holder::untaken();
        let (h, project) = agent_building(&holder);
        let phone = h.phone();
        phone.set_tree_process_ids(&[77]);
        phone.set_launches_stay_behind(true);
        let person = async {
            while phone.launches().is_empty() {
                sleep(Duration::from_millis(10)).await;
            }
            if take {
                holder.take();
            }
        };
        let output = h.call(
            "batch",
            json!({"device": DEVICE, "steps":[{"tool":"build_and_run","project":project}]}),
        );
        tokio::pin!(output);
        let output = tokio::select! {
            result = &mut output => panic!("build ended before launch: {result:?}"),
            () = person => output.await,
        };
        let output = output.unwrap();
        let all = output.joined_text();
        assert_eq!(phone.launches().len(), 1, "{all}");
        assert_eq!(output.is_error, take, "{all}");
        assert_eq!(
            all.matches("Built Notes and launched com.example.Notes (pid 4242)")
                .count(),
            1,
            "{all}"
        );
        assert_eq!(all.contains("had not drawn"), !take, "{all}");
        if take {
            assert!(all.ends_with(&format!(" s.\n{OUTCOME_WITHHELD}")), "{all}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_repetition_that_ends_after_the_take_says_nothing_of_how_it_ended() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    // The person takes the device after the first tap, while the repetition waits for the screen
    // to come to rest, which it never does.
    let (output, ()) = tokio::join!(
        h.call(
            "batch",
            json!({"device": DEVICE, "steps": [
                {"tool": "tap", "label": "One", "repeat_until": {"label": "Done", "max_times": 1}},
            ]}),
        ),
        restless_person(&holder, &phone, 1, Duration::ZERO),
    );
    let output = output.unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert_eq!(began(&phone), 1);
    assert_eq!(
        all,
        format!("Stopped at step 1 of 1 (tap): Tapped \"One\" at (100, 220).\n{OUTCOME_WITHHELD}")
    );
    assert!(!all.contains(SECRET) && !all.contains("Done"), "{all}");
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn run_steps_says_nothing_of_a_scroll_search_that_ran_out_after_the_take() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let phone = h.phone();
    let person = async {
        sleep(Duration::from_millis(500)).await;
        holder.take();
        phone.set_ui_tree(persons_screen());
    };
    let (output, ()) = tokio::join!(
        h.call(
            "run_steps",
            json!({"device": DEVICE, "commands": "scroll down until \"Never\"\ntap \"Two\""}),
        ),
        person,
    );
    let output = output.unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    let mut lines = all.lines();
    assert_eq!(
        lines.next(),
        Some(
            "1. scroll down until \"Never\": Sent a scroll for the search. How it ended is not shown."
        ),
        "{all}"
    );
    assert!(
        lines
            .next()
            .is_some_and(|line| line.starts_with("Stopped before line 2")),
        "{all}"
    );
    assert_eq!(
        all.matches("Sent a scroll for the search.").count(),
        1,
        "{all}"
    );
    assert!(
        !all.contains("drag") && !all.contains("max_passes"),
        "{all}"
    );
    assert!(!all.contains(SECRET), "{all}");
}

#[tokio::test(start_paused = true)]
async fn run_steps_keeps_what_a_command_read_before_the_holder_last_let_it_go_on() {
    // The person takes the device once the failed launch on line 2 is to be reported: the wait
    // on line 1 read the device while it was still the agents', as the ask before line 2 showed.
    let holder = Holder::taken_after_asks(4);
    let h = agent(&holder);
    let output = h
        .call(
            "run_steps",
            json!({"device": DEVICE, "commands": "wait \"One\"\nlaunch \"com.example.Missing\""}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    let first = all.lines().next().unwrap();
    assert!(first.starts_with("1. wait \"One\": "), "{all}");
    assert!(!first.contains("not shown"), "{all}");
    assert!(
        all.contains("\n2. launch \"com.example.Missing\": failed. "),
        "{all}"
    );
}

// MARK: Refs belong to whoever read them

/// A fleet session pinned to the device, which asks `lease` before every call.
fn pinned(h: &Harness, lease: &Arc<Holder>, name: &str) -> ToolSession {
    let _ = lease.phone.set(h.phone());
    let lease: Arc<dyn DeviceHolds> = lease.clone();
    ToolSession::new(h.host.clone(), AgentClient::new(name))
        .pin_virtual_device(DEVICE.into(), lease)
}

async fn call(
    session: &ToolSession,
    tool: &str,
    arguments: Value,
) -> Result<ToolOutput, ToolFailure> {
    session.call(tool, arguments.as_object().unwrap()).await
}

/// The ref a fresh read by `session` gives the element labelled `label`.
async fn ref_of(session: &ToolSession, label: &str) -> String {
    let read = call(
        session,
        "describe_ui",
        json!({"device": DEVICE, "refs": true, "format": "json"}),
    )
    .await
    .unwrap()
    .joined_text();
    let read: Value = serde_json::from_str(&read).unwrap();
    read["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|element| element["label"] == label)
        .unwrap_or_else(|| panic!("no {label} in {read}"))["ref"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Taps `reference` for `session`, and says whether the tap reached the device.
async fn taps(session: &ToolSession, reference: &str) -> Result<ToolOutput, ToolFailure> {
    call(session, "tap", json!({"device": DEVICE, "ref": reference})).await
}

/// What changed, for `session`, since the last screen it was shown.
async fn diff_of(session: &ToolSession) -> String {
    call(
        session,
        "tap",
        json!({"device": DEVICE, "label": "One", "return_diff": true}),
    )
    .await
    .unwrap()
    .joined_text()
}

/// A diff in which nothing changed: its baseline is the screen as it is.
fn assert_unchanged(diff: &str) {
    let diff: Value = serde_json::from_str(diff).unwrap();
    assert_eq!(
        diff["diff"],
        json!({"added": [], "changed": [], "removed": []}),
        "{diff}"
    );
}

/// A call the holder refused.
fn assert_refused(result: Result<ToolOutput, ToolFailure>) {
    match result {
        Err(failure) => assert_eq!(failure, ToolFailure::Failed(IN_USE.into())),
        Ok(output) => assert!(output.is_error, "{}", output.joined_text()),
    }
}

/// The screen a fleet session's continuous-integration run drives.
fn fleet_screen() -> UiElement {
    screen(vec![
        button("Fleet Sign In", 200.),
        button("Fleet Build 7", 260.),
    ])
}

#[tokio::test(start_paused = true)]
async fn a_refused_agents_call_leaves_a_pinned_sessions_refs_alone() {
    let agents = Holder::untaken();
    let h = agent(&agents);
    let lease = Holder::untaken();
    let fleet = pinned(&h, &lease, "Fleet Agent");
    let two = ref_of(&fleet, "Two").await;
    // The fleet session holds the device, so the Mac refuses the local agents.
    agents.take();
    assert_refused(
        h.call("tap", json!({"device": DEVICE, "label": "One"}))
            .await,
    );
    let tapped = taps(&fleet, &two).await.unwrap();
    assert!(!tapped.is_error, "{}", tapped.joined_text());
    assert_eq!(began(&h.phone()), 1);
}

#[tokio::test(start_paused = true)]
async fn a_refused_stale_lease_leaves_the_agents_refs_alone() {
    let agents = Holder::untaken();
    let h = agent(&agents);
    let two = ref_of(&h.session, "Two").await;
    let lease = Holder::untaken();
    let stale = pinned(&h, &lease, "Fleet Agent");
    lease.take();
    assert_refused(call(&stale, "tap", json!({"device": DEVICE, "label": "One"})).await);
    let tapped = taps(&h.session, &two).await.unwrap();
    assert!(!tapped.is_error, "{}", tapped.joined_text());
    assert_eq!(began(&h.phone()), 1);
}

#[tokio::test(start_paused = true)]
async fn a_refused_stale_lease_leaves_the_agents_baseline_alone() {
    let agents = Holder::untaken();
    let h = agent(&agents);
    ref_of(&h.session, "Two").await;
    let lease = Holder::untaken();
    let stale = pinned(&h, &lease, "Fleet Agent");
    lease.take();
    assert_refused(call(&stale, "tap", json!({"device": DEVICE, "label": "One"})).await);
    let diff = diff_of(&h.session).await;
    assert_unchanged(&diff);
}

/// A fleet session reads its own screen with refs, and its lease then ends without a refusal.
/// Returns the ref it was given for "Fleet Sign In".
async fn fleet_session_came_and_went(h: &Harness) -> String {
    h.phone().set_ui_tree(fleet_screen());
    let lease = Holder::untaken();
    let fleet = pinned(h, &lease, "Fleet Agent");
    let sign_in = ref_of(&fleet, "Fleet Sign In").await;
    fleet.close().await;
    sign_in
}

#[tokio::test(start_paused = true)]
async fn the_agents_first_diff_shows_nothing_of_a_fleet_sessions_screen() {
    let agents = Holder::untaken();
    let h = agent(&agents);
    fleet_session_came_and_went(&h).await;
    h.phone().set_ui_tree(three_buttons());
    let diff = diff_of(&h.session).await;
    assert!(!diff.contains("Fleet"), "{diff}");
}

#[tokio::test(start_paused = true)]
async fn a_fleet_sessions_refs_do_not_resolve_for_the_agents() {
    let agents = Holder::untaken();
    let h = agent(&agents);
    let sign_in = fleet_session_came_and_went(&h).await;
    assert!(taps(&h.session, &sign_in).await.is_err());
    assert_eq!(began(&h.phone()), 0);
}

#[tokio::test(start_paused = true)]
async fn a_fleet_sessions_refs_do_not_resolve_for_the_next_fleet_session() {
    let agents = Holder::untaken();
    let h = agent(&agents);
    let sign_in = fleet_session_came_and_went(&h).await;
    let lease = Holder::untaken();
    let next = pinned(&h, &lease, "Next Fleet Agent");
    assert!(taps(&next, &sign_in).await.is_err());
    assert_eq!(began(&h.phone()), 0);
    // Its own read gives it refs that were never another session's.
    let own = ref_of(&next, "Fleet Sign In").await;
    assert_ne!(own, sign_in);
    taps(&next, &own).await.unwrap();
    assert_eq!(began(&h.phone()), 1);
}

#[tokio::test(start_paused = true)]
async fn a_fleet_sessions_refs_do_not_resolve_for_the_next_one_while_it_is_still_open() {
    let agents = Holder::untaken();
    let h = agent(&agents);
    h.phone().set_ui_tree(fleet_screen());
    let first = Holder::untaken();
    let fleet = pinned(&h, &first, "Fleet Agent");
    let sign_in = ref_of(&fleet, "Fleet Sign In").await;
    // Its lease ended at the hub, which has not closed its session yet.
    let second = Holder::untaken();
    let next = pinned(&h, &second, "Next Fleet Agent");
    assert!(taps(&next, &sign_in).await.is_err());
    assert_eq!(began(&h.phone()), 0);
    drop(fleet);
}

#[tokio::test(start_paused = true)]
async fn the_agents_refs_last_across_their_calls_and_connections() {
    let agents = Holder::untaken();
    let h = agent(&agents);
    let two = ref_of(&h.session, "Two").await;
    let three = ref_of(&h.session, "Three").await;
    taps(&h.session, &two).await.unwrap();
    let second = ToolSession::new(h.host.clone(), AgentClient::new("Second Agent"));
    second.keep_to_device_holds();
    taps(&second, &three).await.unwrap();
    taps(&h.session, &three).await.unwrap();
    h.session.close().await;
    taps(&second, &two).await.unwrap();
    assert_eq!(began(&h.phone()), 4);
    // The second connection's diff starts from the first one's read: one set of agents.
    let diff = diff_of(&second).await;
    assert_unchanged(&diff);
}

#[tokio::test(start_paused = true)]
async fn a_persons_browser_read_leaves_the_agents_refs_alone() {
    let agents = Holder::untaken();
    let h = agent(&agents);
    let two = ref_of(&h.session, "Two").await;
    h.phone().set_ui_tree(persons_screen());
    browser_reads(&h).await;
    h.phone().set_ui_tree(three_buttons());
    taps(&h.session, &two).await.unwrap();
    assert_eq!(began(&h.phone()), 1);
    let diff = diff_of(&h.session).await;
    assert_unchanged(&diff);
}

#[tokio::test(start_paused = true)]
async fn a_lease_keeps_no_refs_once_its_session_closes() {
    let agents = Holder::untaken();
    let h = agent(&agents);
    let lease = Holder::untaken();
    let fleet = pinned(&h, &lease, "Fleet Agent");
    let two = ref_of(&fleet, "Two").await;
    let client = fleet.client();
    fleet.close().await;
    // Another session of the same client (the hub installs a build through one) starts afresh.
    let lease: Arc<dyn DeviceHolds> = lease.clone();
    let again = ToolSession::new(h.host.clone(), client).pin_virtual_device(DEVICE.into(), lease);
    let failure = taps(&again, &two).await.unwrap_err().to_string();
    assert!(failure.starts_with("stale_ref: "), "{failure}");
    assert_eq!(began(&h.phone()), 0);
}

#[tokio::test(start_paused = true)]
async fn a_device_clear_retires_the_leases_refs_too() {
    let h = agent_on(
        &Holder::untaken(),
        vec![Some(ApprovalDecision::AllowOnce)],
        |_| {},
    );
    let fleet = pinned(&h, &Holder::untaken(), "Fleet Agent");
    let agents_ref = ref_of(&h.session, "Two").await;
    let fleet_ref = ref_of(&fleet, "Two").await;
    call(
        &fleet,
        "clear_app_data",
        json!({"device": DEVICE, "bundle_id": "com.example.Notes"}),
    )
    .await
    .unwrap();
    for (session, old) in [(&fleet, fleet_ref), (&h.session, agents_ref)] {
        let error = taps(session, &old).await.unwrap_err().to_string();
        assert!(error.starts_with("stale_ref:"), "{error}");
        assert_ne!(ref_of(session, "Two").await, old);
    }
    assert_eq!(began(&h.phone()), 0);
}

#[tokio::test(start_paused = true)]
async fn a_leases_reads_and_gestures_leave_the_local_agents_screen_and_refs_alone() {
    for (tool, args) in [
        ("settle", json!({"device": DEVICE, "format":"json"})),
        (
            "tap",
            json!({"device": DEVICE, "label": "Fleet Sign In", "return_diff": true}),
        ),
        (
            "tap",
            json!({"device": DEVICE, "label": "Fleet Sign In", "return_ui": true}),
        ),
    ] {
        let h = agent(&Holder::untaken());
        let local = ref_of(&h.session, "One").await;
        let fleet = pinned(&h, &Holder::untaken(), "Fleet Agent");
        h.phone().set_ui_tree(fleet_screen());
        let output = call(&fleet, tool, args).await.unwrap();
        let text = output.joined_text();
        assert!(
            !output.is_error && text.contains("Fleet Build 7"),
            "{tool}: {text}"
        );
        assert!(!text.contains("Three"), "{tool}: {text}");
        h.phone().set_ui_tree(three_buttons());
        taps(&h.session, &local).await.unwrap();
        assert_unchanged(&diff_of(&h.session).await);
    }
}

#[tokio::test(start_paused = true)]
async fn a_leased_scroll_uses_the_leases_container_ref() {
    let h = agent(&Holder::untaken());
    let fleet = pinned(&h, &Holder::untaken(), "Fleet Agent");
    let list = UiElement::new("ScrollView", Rect::new(0., 100., 402., 600.))
        .label("List")
        .children(vec![button("Visible", 200.)]);
    h.phone().set_ui_tree(screen(vec![list]));
    let local = ref_of(&h.session, "List").await;
    let leased = ref_of(&fleet, "List").await;
    let scroll = |inside: String| json!({"device": DEVICE, "direction": "down", "inside": inside, "until": "Visible"});
    assert!(call(&fleet, "scroll", scroll(local)).await.is_err());
    let result = call(&fleet, "scroll", scroll(leased))
        .await
        .unwrap()
        .joined_text();
    assert!(result.contains("visible after 0 drags"), "{result}");
}

fn assert_fresh(diff: &str) {
    let json: Value = serde_json::from_str(diff).unwrap();
    assert_eq!(json["diff"]["removed"], json!([]), "{diff}");
    assert_eq!(json["diff"]["added"].as_array().unwrap().len(), 3, "{diff}");
}

#[tokio::test(start_paused = true)]
async fn a_quick_read_finishing_after_another_connections_refusal_cannot_restore_refs() {
    for option in ["return_ui", "return_diff", "settle"] {
        let holder = Holder::untaken();
        let h = agent(&holder);
        let second = ToolSession::new(h.host.clone(), AgentClient::new("Second Agent"));
        second.keep_to_device_holds();
        let phone = h.phone();
        let takeover = async {
            for _ in 0..100 {
                if began(&phone) != 0 {
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(began(&phone), 1);
            holder.take();
            phone.set_ui_tree(persons_screen());
            assert_refused(call(&second, "describe_ui", json!({"device":DEVICE})).await);
        };
        let mut args = json!({"device": DEVICE, "label":"One", option: true, "format":"json"});
        if option != "settle" {
            args["wait_for"] = json!({"label":"Wanted"});
        }
        let (output, ()) = tokio::join!(h.call("tap", args), takeover);
        let text = output.unwrap().joined_text();
        let result: Value = serde_json::from_str(&text).unwrap();
        let late = result["ui"]["elements"][0]["ref"]
            .as_str()
            .or_else(|| result["diff"]["added"][0]["ref"].as_str())
            .unwrap();
        holder.give_back();
        assert!(taps(&second, late).await.is_err(), "{option}: {text}");
        phone.set_ui_tree(three_buttons());
        let diff = diff_of(&second).await;
        assert_fresh(&diff);
        assert!(!diff.contains(late), "{diff}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_lease_closed_during_a_read_cannot_restore_its_baseline() {
    let h = agent(&Holder::untaken());
    let lease = Holder::untaken();
    let fleet = pinned(&h, &lease, "Fleet Agent");
    h.phone().set_ui_tree(fleet_screen());
    let close = async {
        sleep(Duration::from_millis(50)).await;
        fleet.close().await;
    };
    let (output, ()) = tokio::join!(call(&fleet, "settle", json!({"device": DEVICE})), close);
    assert!(output.unwrap().joined_text().contains("Fleet Build 7"));
    let again =
        ToolSession::new(h.host.clone(), fleet.client()).pin_virtual_device(DEVICE.into(), lease);
    h.phone().set_ui_tree(three_buttons());
    assert_fresh(&diff_of(&again).await);
}

fn mac_draft(h: &Harness, tree: UiElement, include_elements: bool) -> Value {
    let anchors = h.host.snapshot_review_elements(DEVICE, tree);
    json!({
        "deviceId": DEVICE, "deviceName": "Fake iPhone", "deviceKind":"simulator",
        "context": {"includeElements": include_elements},
        "screens": [{"size":{"width":402,"height":874},"elements":anchors}],
        "notes": [{"text":"Make this bigger", "elements":[anchors[1]]}]
    })
}

#[tokio::test(start_paused = true)]
async fn only_a_submitted_mac_review_with_elements_shares_its_notes_refs() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let original = ref_of(&h.session, "One").await;
    holder.take();
    let discarded = mac_draft(&h, persons_screen(), true);
    let private = discarded["notes"][0]["elements"][0]["reference"]
        .as_str()
        .unwrap();
    holder.give_back();
    h.phone().set_ui_tree(persons_screen());
    assert!(taps(&h.session, private).await.is_err());
    h.phone().set_ui_tree(three_buttons());
    taps(&h.session, &original).await.unwrap();
    assert_unchanged(&diff_of(&h.session).await);

    let excluded = mac_draft(&h, persons_screen(), false);
    let saved = h
        .host
        .reviews
        .save_review_json(&excluded.to_string(), vec![])
        .unwrap();
    assert!(saved.screens[0].elements.is_empty() && saved.notes[0].elements.is_empty());
    assert_unchanged(&diff_of(&h.session).await);

    let draft = mac_draft(&h, three_buttons(), true);
    let two = draft["notes"][0]["elements"][0]["reference"]
        .as_str()
        .unwrap();
    assert!(taps(&h.session, two).await.is_err());
    // An unsuccessful update cannot share the draft, and a retry can still submit it.
    assert!(
        h.host
            .reviews
            .update_review_json("missing", &draft.to_string(), vec![])
            .is_err()
    );
    assert!(taps(&h.session, two).await.is_err());
    let sent = h
        .host
        .reviews
        .save_review_json(&draft.to_string(), vec![])
        .unwrap();
    assert_eq!(sent.notes[0].elements[0].reference.as_deref(), Some(two));
    taps(&h.session, two).await.unwrap();
    assert_eq!(began(&h.phone()), 4);
    assert_unchanged(&diff_of(&h.session).await);
}

#[tokio::test(start_paused = true)]
async fn editing_a_mac_review_shares_only_the_screen_in_that_edit() {
    let h = agent(&Holder::untaken());
    let mut first = mac_draft(&h, three_buttons(), true);
    let saved = h
        .host
        .reviews
        .save_review_json(&first.to_string(), vec![])
        .unwrap();
    let id = saved.id;
    first["expectedRevision"] = json!(saved.revision);
    let mut second = mac_draft(&h, persons_screen(), true);
    let private = second["notes"][0]["elements"][0]["reference"]
        .as_str()
        .unwrap()
        .to_owned();
    let updated = h
        .host
        .reviews
        .update_review_json(&id, &first.to_string(), vec![])
        .unwrap();
    assert_unchanged(&diff_of(&h.session).await);
    h.phone().set_ui_tree(persons_screen());
    assert!(taps(&h.session, &private).await.is_err());
    second["expectedRevision"] = json!(updated.revision);
    let edited = h
        .host
        .reviews
        .update_review_json(&id, &second.to_string(), vec![])
        .unwrap();
    let sent = edited.notes[0].elements[0].reference.as_deref().unwrap();
    assert_eq!(sent, private);
    taps(&h.session, sent).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn submitting_a_mac_review_after_a_refusal_shares_only_the_screen_sent() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let old = ref_of(&h.session, "One").await;
    holder.take();
    let draft = mac_draft(&h, three_buttons(), true);
    assert_refused(taps(&h.session, &old).await);
    let saved = h
        .host
        .reviews
        .save_review_json(&draft.to_string(), vec![])
        .unwrap();
    holder.give_back();
    let shared = saved.notes[0].elements[0].reference.as_deref().unwrap();
    assert!(taps(&h.session, &old).await.is_err());
    taps(&h.session, shared).await.unwrap();
    assert_unchanged(&diff_of(&h.session).await);
}

#[tokio::test(start_paused = true)]
async fn a_mac_screen_frozen_before_a_device_clear_cannot_revive_its_refs() {
    let h = agent_on(
        &Holder::untaken(),
        vec![Some(ApprovalDecision::AllowOnce)],
        |_| {},
    );
    let draft = mac_draft(&h, persons_screen(), true);
    h.text(
        "clear_app_data",
        json!({"device": DEVICE, "bundle_id": "com.example.Notes"}),
    )
    .await;
    h.host
        .reviews
        .save_review_json(&draft.to_string(), vec![])
        .unwrap();
    assert_fresh(&diff_of(&h.session).await);
}

async fn browser_json(h: &Harness, person: &AgentClient, tool: &str, mut args: Value) -> Value {
    if tool == "save_review" {
        args["device_registration"] = json!(h.phone().review_registration());
    }
    args["format"] = json!("json");
    let text = RemoteTools::new(h.host.clone())
        .call(
            person.clone(),
            DEVICE,
            tool,
            &args.to_string(),
            Duration::from_secs(60),
            CancellationToken::new(),
        )
        .await
        .unwrap()
        .joined_text();
    serde_json::from_str(&text).unwrap()
}

#[tokio::test(start_paused = true)]
async fn a_browser_note_gets_the_submitted_screens_ref_only_when_it_still_matches() {
    for sessions in [false, true] {
        let holder = Holder::untaken();
        let h = if sessions {
            agent(&holder)
        } else {
            Harness::new(vec![])
        };
        h.phone().set_ui_tree(three_buttons());
        let person = AgentClient::new("Test Browser");
        let read = browser_json(&h, &person, "describe_ui", json!({"refs":true})).await;
        let mut two = read["elements"][1].clone();
        two["reference"] = two["ref"].clone();
        // A JSON round trip through the browser can shift the last digit.
        two["frame"]["x"] = json!(25.000000000000004);
        let private = two["ref"].as_str().unwrap();
        let mut moved = two.clone();
        moved["frame"]["x"] = json!(100);
        let saved = browser_json(
            &h,
            &person,
            "save_review",
            json!({"notes":[
                {"text":"Make Two bigger","elements":[two,moved]}
            ]}),
        )
        .await;
        let text = h
            .text("get_review", json!({"id":saved["id"], "format":"json"}))
            .await;
        let review: Value = serde_json::from_str(&text).unwrap();
        let note = &review["notes"][0]["elements"];
        let shared = note[0]["reference"].as_str().unwrap();
        assert_eq!(shared, review["screens"][0]["elements"][1]["reference"]);
        assert!(note[1]["reference"].is_null(), "{note}");
        assert_ne!(private, shared);
        assert!(taps(&h.session, private).await.is_err());
        taps(&h.session, shared).await.unwrap();
        assert_eq!(began(&h.phone()), 1);
        assert_unchanged(&diff_of(&h.session).await);
    }
}

#[tokio::test(start_paused = true)]
async fn a_browser_saving_without_elements_shares_no_notes_refs_or_baseline() {
    let holder = Holder::untaken();
    let h = agent(&holder);
    let old = ref_of(&h.session, "One").await;
    holder.take();
    h.phone().set_ui_tree(persons_screen());
    let person = AgentClient::new("Test Browser");
    let read = browser_json(&h, &person, "describe_ui", json!({"refs":true})).await;
    let reads = h.phone().tree_reads();
    let saved = browser_json(
        &h,
        &person,
        "save_review",
        json!({
            "context":{"includeElements": false, "includeScreenshot": false},
            "notes":[{"text":"Change this", "elements":read["elements"]}]
        }),
    )
    .await;
    let persisted = h
        .host
        .reviews
        .get(saved["id"].as_str().unwrap(), None)
        .unwrap();
    assert!(persisted.screens[0].elements.is_empty() && persisted.notes[0].elements.is_empty());
    assert_eq!(h.phone().tree_reads(), reads);
    holder.give_back();
    let private = read["elements"][1]["ref"].as_str().unwrap();
    assert!(taps(&h.session, private).await.is_err());
    h.phone().set_ui_tree(three_buttons());
    taps(&h.session, &old).await.unwrap();
    assert_unchanged(&diff_of(&h.session).await);
}

#[tokio::test(start_paused = true)]
async fn a_late_batch_result_keeps_the_settled_gestures_screen_format() {
    for (tool, touches, action) in [
        ("tap", 1, r#"Tapped "One" at (100, 220)."#),
        ("double_tap", 2, r#"Double-tapped "One" at (100, 220)."#),
        (
            "long_press",
            1,
            r#"Long-pressed "One" at (100, 220) for 300 ms."#,
        ),
    ] {
        for format in [None, Some("text")] {
            for batch in [false, true] {
                let holder = Holder::untaken();
                let h = agent(&holder);
                let phone = h.phone();
                let mut args = json!({"label":"One","settle":true,"timeout_ms":3000});
                if tool == "long_press" {
                    args["duration_ms"] = json!(300);
                }
                if let Some(format) = format {
                    args["format"] = json!(format);
                }
                let (name, mut request) = if batch {
                    ("batch", json!({"steps":[{"tool":tool,"arguments":args}]}))
                } else {
                    (tool, args)
                };
                request["device"] = json!(DEVICE);
                let (output, ()) = tokio::join!(
                    h.call(name, request),
                    restless_person(&holder, &phone, touches, Duration::ZERO),
                );
                let output = output.unwrap();
                let all = output.joined_text();
                assert!(output.is_error, "{all}");
                assert_eq!(began(&phone), touches);
                if format == Some("text") {
                    let prefix = if batch {
                        format!("Stopped at step 1 of 1 ({tool}): ")
                    } else {
                        String::new()
                    };
                    assert_eq!(all, format!("{prefix}{action}\n{WITHHELD}"));
                } else {
                    let mut expected = json!({"action":action,"screen_withheld":WITHHELD});
                    if batch {
                        expected["stopped"] = json!(format!("Stopped at step 1 of 1 ({tool})."));
                    }
                    assert_eq!(first_json(&all), expected, "{name} {tool}: {all}");
                }
                assert!(!all.contains(SECRET), "{all}");
                holder.assert_nothing_after_refusal();
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_repetition_that_needs_no_input_has_no_receipt() {
    // Take the device just after the condition is read, before the final screen check.
    let holder = Holder::taken_after_asks(3);
    let h = agent(&holder);
    let output = h
        .call(
            "batch",
            json!({"device":DEVICE,"return_ui":true,"steps":[
                {"tool":"tap","format":"json","label":"Two","repeat_until":{"label":"One","max_times":1}}
            ]}),
        )
        .await
        .unwrap();
    let all = output.joined_text();
    assert!(output.is_error, "{all}");
    assert_eq!(
        first_json(&all),
        json!({"stopped":"Stopped at step 1 of 1 (tap).","screen_withheld":WITHHELD})
    );
    assert_eq!(began(&h.phone()), 0);
    holder.assert_nothing_after_refusal();
}

#[tokio::test(start_paused = true)]
async fn a_late_batch_result_keeps_the_swipe_but_not_how_the_repetition_ended() {
    for return_ui in [false, true] {
        for met in [false, true] {
            let holder = Holder::untaken();
            let h = agent(&holder);
            let phone = h.phone();
            let person = async {
                sleep(Duration::from_millis(700)).await;
                assert_eq!(began(&phone), 1);
                holder.take();
                phone.set_ui_tree(screen(vec![
                    button(if met { "Done" } else { "Next" }, 300.),
                    button(SECRET, 460.),
                ]));
            };
            let mut step = json!({"tool":"swipe","from_x":80,"from_y":350,"to_x":80,"to_y":170,
                "duration_ms":1500,"repeat_until":{"label":"Done","max_times":1}});
            if return_ui {
                step["format"] = json!("json");
            }
            let (output, ()) = tokio::join!(
                h.call(
                    "batch",
                    json!({"device":DEVICE,"return_ui":return_ui, "steps":[step]})
                ),
                person,
            );
            let output = output.unwrap();
            let all = output.joined_text();
            let action = "Started a swipe from (80, 350) to (80, 170) over 1500 ms, stopped partway when the device was taken.";
            assert_eq!(phone.touches().last().unwrap().0, TouchPhase::Cancelled);
            assert!(output.is_error, "{all}");
            assert_eq!(began(&phone), 1);
            if return_ui {
                assert_eq!(
                    first_json(&all),
                    json!({
                        "stopped":"Stopped at step 1 of 1 (swipe).",
                        "action":action, "screen_withheld":WITHHELD
                    })
                );
            } else {
                assert_eq!(
                    all,
                    format!("Stopped at step 1 of 1 (swipe): {action}\n{OUTCOME_WITHHELD}")
                );
            }
            assert!(!all.contains(SECRET), "{all}");
            // The only event after refusal must lift the active touch. In particular
            // there can be no final movement, repeated attempt or condition read.
            let at = holder
                .at_refusal
                .lock()
                .unwrap()
                .expect("the holder refused");
            let after = phone.events().split_off(at.events);
            assert!(
                matches!(
                    after.as_slice(),
                    [FakeEvent::Touch(TouchPhase::Cancelled, _)]
                ),
                "{after:?}"
            );
            assert_eq!(phone.tree_reads(), at.reads);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_repetition_withheld_between_runs_keeps_one_receipt_and_no_count_or_match() {
    for count in [1, 2] {
        let holder = Holder::taken_after_touches(count);
        let h = agent(&holder);
        let phone = h.phone();
        phone.set_ui_tree(page(1, false));
        phone.set_trees_after_touches(vec![page(2, false), page(3, false), page(4, true)]);
        let out = h
            .call(
                "batch",
                json!({"device":DEVICE, "return_ui":true, "steps":[
                    {"tool":"tap","format":"json","label":"Next","repeat_until":{"label":"Done","max_times":5}}
                ]}),
            )
            .await
            .unwrap();
        let text = out.joined_text();
        assert!(out.is_error, "{text}");
        assert_eq!(began(&phone), count);
        holder.assert_nothing_after_refusal();
        let value = first_json(&text);
        assert_eq!(value["screen_withheld"], WITHHELD, "{text}");
        assert_eq!(value["stopped"], "Stopped at step 1 of 1 (tap).");
        assert!(
            value["action"]
                .as_str()
                .unwrap()
                .starts_with("Tapped \"Next\"")
        );
        assert_eq!(text.matches("Tapped").count(), 1);
        assert!(
            !text.contains("run") && !text.contains("Page") && !text.contains("Done"),
            "{text}"
        );
    }
}

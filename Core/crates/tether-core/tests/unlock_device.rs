//! `unlock_device`: which passcode unlocks the device, who is asked first, and that no passcode
//! shows up anywhere.

mod common;

use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use async_trait::async_trait;
use common::*;
use serde_json::{Value, json};
use tether_core::host::{
    ActivityOutcome, AgentClient, ApprovalDecision, FixedHandoff, HandoffOutcome, HandoffProvider,
    HandoffReason, HandoffRequest, Passcode, RememberPasscode, SavedPasscode, UnlockOutcome,
    UnlockProvider, UnlockStatus,
};
use tether_core::terminal::{CallerTerminal, NOBODY_HERE_PREFIX, PasscodeReply, Question, Reply};
use tether_core::tools::catalog::{Asking, parse_allow};
use tether_core::tools::remote::{REMOTE_HOST_TOOLS, REMOTE_TOOLS};
use tether_core::tools::{Tool, ToolFailure};

const CODE: &str = "482913";
const PHONE: &str = "FAKE-IPHONE";

/// Locked, with a passcode saved without Touch ID.
const SAVED: UnlockStatus = UnlockStatus {
    can_unlock: true,
    locked: Some(true),
    saved: SavedPasscode::WithoutTouchId,
    touch_id_available: true,
    allowed_for_agents: false,
    asks_for_passcode: false,
};
const NOT_SAVED: UnlockStatus = UnlockStatus {
    saved: SavedPasscode::None,
    ..SAVED
};
const OPEN: UnlockStatus = UnlockStatus {
    locked: Some(false),
    ..SAVED
};
/// Not locked, with a prompt for its passcode on screen.
const ASKS: UnlockStatus = UnlockStatus {
    asks_for_passcode: true,
    ..OPEN
};

/// A host that keeps what it was asked to do.
struct FakeUnlock {
    /// What the next status reads say; the last one repeats.
    statuses: Mutex<Vec<UnlockStatus>>,
    outcome: UnlockOutcome,
    done: Mutex<Vec<String>>,
}

impl FakeUnlock {
    fn new(statuses: &[UnlockStatus], outcome: UnlockOutcome) -> Arc<Self> {
        Arc::new(Self {
            statuses: Mutex::new(statuses.to_vec()),
            outcome,
            done: Mutex::default(),
        })
    }

    fn did(&self, what: String) -> UnlockOutcome {
        self.done.lock().unwrap().push(what);
        self.outcome.clone()
    }

    fn done(&self) -> Vec<String> {
        self.done.lock().unwrap().clone()
    }
}

#[async_trait]
impl UnlockProvider for FakeUnlock {
    async fn unlock_status(&self, device_id: &str) -> UnlockStatus {
        assert_eq!(device_id, PHONE);
        let mut statuses = self.statuses.lock().unwrap();
        if statuses.len() > 1 {
            statuses.remove(0)
        } else {
            statuses[0]
        }
    }

    async fn use_saved_passcode(
        &self,
        device_id: &str,
        client: AgentClient,
        allow_without_touch_id: bool,
    ) -> UnlockOutcome {
        self.did(format!(
            "use saved on {device_id} for {}, without Touch ID: {allow_without_touch_id}",
            client.name
        ))
    }

    async fn enter_passcode(
        &self,
        device_id: &str,
        passcode: Passcode,
        remember: RememberPasscode,
    ) -> UnlockOutcome {
        self.did(format!(
            "enter {} on {device_id}, remember {remember:?}",
            passcode.reveal()
        ))
    }

    async fn forget_passcode(&self, device_id: &str) -> UnlockOutcome {
        self.did(format!("forget on {device_id}"))
    }
}

/// A caller's terminal where the person types `passcode`, declines, or is not there.
struct Typing {
    passcode: Option<PasscodeReply>,
    asked: Mutex<Vec<Question>>,
}

impl Typing {
    fn new(passcode: Option<PasscodeReply>) -> Arc<Self> {
        Arc::new(Self {
            passcode,
            asked: Mutex::default(),
        })
    }

    fn code() -> Arc<Self> {
        Self::new(Some(PasscodeReply::Typed(Passcode::new(CODE).unwrap())))
    }

    fn asked(&self) -> Vec<Question> {
        self.asked.lock().unwrap().clone()
    }
}

#[async_trait]
impl CallerTerminal for Typing {
    async fn ask(&self, question: Question) -> Option<Reply> {
        self.asked.lock().unwrap().push(question);
        Some(Reply::Yes)
    }

    async fn ask_passcode(&self, client: String, device: String) -> Option<PasscodeReply> {
        let question = Question::Passcode { client, device };
        self.asked.lock().unwrap().push(question);
        self.passcode.clone()
    }
}

/// The person at the Mac, who keeps the requests they got.
struct Handed(HandoffOutcome, Mutex<Vec<HandoffRequest>>);

#[async_trait]
impl HandoffProvider for Handed {
    async fn request_user(&self, request: HandoffRequest) -> HandoffOutcome {
        self.1.lock().unwrap().push(request);
        self.0
    }
}

fn harness(unlock: &Arc<FakeUnlock>, answers: &[ApprovalDecision]) -> Harness {
    let script = answers.iter().copied().map(Some).collect();
    let unlock = unlock.clone();
    Harness::with(script, move |host| {
        host.unlock = Some(unlock);
        // Like a daemon in the background: nobody to hand over to.
        host.handoff = Some(Arc::new(FixedHandoff(HandoffOutcome::NobodyThere)));
    })
}

/// Calls the tool on the fake phone, and checks that the passcode is in nothing the caller or the
/// person at the activity list can read.
async fn unlock(h: &Harness, arguments: Value) -> Result<String, ToolFailure> {
    let mut arguments = arguments;
    arguments["device"] = json!(PHONE);
    let result = h.call("unlock_device", arguments).await;
    let mut activities = h.feed.activities.lock().unwrap().clone();
    let mut approvals = h.approvals.asked.lock().unwrap().clone();
    // Times and random identifiers can hold the same digits by chance.
    for activity in &mut activities {
        activity.id.clear();
        activity.client.id.clear();
        activity.started_at = SystemTime::UNIX_EPOCH;
        activity.finished_at = None;
    }
    for approval in &mut approvals {
        approval.id.clear();
        approval.client.id.clear();
    }
    let seen = format!("{result:?} {activities:?} {approvals:?}");
    assert!(!seen.contains(CODE), "{seen}");
    result.map(|output| output.joined_text())
}

fn failed(result: Result<String, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Failed(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

fn denied(result: Result<String, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Denied(message)) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn a_passcode_saved_without_touch_id_is_used_after_a_yes_each_time() {
    let host = FakeUnlock::new(&[SAVED], UnlockOutcome::Done);
    // "For this session" and "always" are not kept.
    let h = harness(
        &host,
        &[
            ApprovalDecision::AllowForSession,
            ApprovalDecision::AllowAlways,
            ApprovalDecision::Deny,
        ],
    );
    let used = "use saved on FAKE-IPHONE for Test Agent, without Touch ID: true";
    assert!(
        unlock(&h, json!({}))
            .await
            .unwrap()
            .ends_with("is unlocked.")
    );
    unlock(&h, json!({"action": "unlock"})).await.unwrap();
    assert_eq!(host.done(), [used, used]);
    assert!(denied(unlock(&h, json!({})).await).contains("declined to unlock"));
    assert_eq!(host.done().len(), 2, "a no uses nothing");

    let asked = h.approvals.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 3);
    for request in &asked {
        assert_eq!(request.tool, "unlock_device");
        assert_eq!(request.action_key, "unlock_device");
        assert_eq!(request.device_id.as_deref(), Some(PHONE));
        assert!(request.asked_every_time && !request.can_stop_asking && !request.erases_data);
        assert!(request.title.contains("saved passcode"));
    }
}

#[tokio::test]
async fn touch_id_or_the_setting_is_a_yes_already() {
    for status in [
        UnlockStatus {
            saved: SavedPasscode::TouchId,
            ..SAVED
        },
        UnlockStatus {
            allowed_for_agents: true,
            ..SAVED
        },
        // The host cannot tell whether it is locked: the passcode is still used.
        UnlockStatus {
            saved: SavedPasscode::TouchId,
            locked: None,
            ..SAVED
        },
    ] {
        let host = FakeUnlock::new(&[status], UnlockOutcome::Done);
        let h = harness(&host, &[]);
        unlock(&h, json!({})).await.unwrap();
        // Nobody agreed to a copy without Touch ID where the status said it has one.
        let agreed = status.saved == SavedPasscode::WithoutTouchId;
        let used = format!("use saved on FAKE-IPHONE for Test Agent, without Touch ID: {agreed}");
        assert_eq!(host.done(), [used]);
        assert!(h.approvals.asked_titles().is_empty());
    }
}

/// The copy behind Touch ID is replaced by one without it after the first look. The host learns
/// that nobody agreed to that one, and refuses it.
#[tokio::test]
async fn a_copy_replaced_after_the_first_look_is_not_agreed_to() {
    let touch_id = UnlockStatus {
        saved: SavedPasscode::TouchId,
        ..SAVED
    };
    let refused = UnlockOutcome::Failed("The saved passcode changed.".into());
    let host = FakeUnlock::new(&[touch_id, SAVED], refused);
    let h = harness(&host, &[]);
    assert_eq!(
        failed(unlock(&h, json!({})).await),
        "The saved passcode changed."
    );
    assert_eq!(
        host.done(),
        ["use saved on FAKE-IPHONE for Test Agent, without Touch ID: false"]
    );
}

/// The person turns the setting off while the call waits for the device's turn: nobody has said yes
/// to this use. A yes given to the call itself still counts.
#[tokio::test]
async fn a_setting_turned_off_meanwhile_is_no_yes() {
    let allowed = UnlockStatus {
        allowed_for_agents: true,
        ..SAVED
    };
    let host = FakeUnlock::new(&[allowed, SAVED], UnlockOutcome::Done);
    let h = harness(&host, &[ApprovalDecision::AllowOnce]);
    let message = failed(unlock(&h, json!({})).await);
    assert!(message.contains("no longer let agents"), "{message}");
    assert!(host.done().is_empty() && h.approvals.asked_titles().is_empty());

    unlock(&h, json!({})).await.unwrap();
    assert_eq!(host.done().len(), 1);
    assert_eq!(h.approvals.asked_titles().len(), 1);
}

#[tokio::test]
async fn a_saved_passcode_is_sent_once_whatever_comes_of_it() {
    let touch_id = UnlockStatus {
        saved: SavedPasscode::TouchId,
        ..SAVED
    };
    for (outcome, says) in [
        (UnlockOutcome::StillLocked, "not tried again"),
        (UnlockOutcome::Cancelled, "dismissed Touch ID"),
        (
            UnlockOutcome::Failed("The mirror stopped.".into()),
            "The mirror stopped.",
        ),
    ] {
        let host = FakeUnlock::new(&[touch_id], outcome);
        let h = harness(&host, &[]);
        let terminal = Typing::code();
        h.session.attach_terminal(terminal.clone());
        let failure = unlock(&h, json!({})).await.unwrap_err().to_string();
        assert!(failure.contains(says), "{failure}");
        assert_eq!(host.done().len(), 1);
        assert!(terminal.asked().is_empty(), "and nobody is asked for one");
    }
}

#[tokio::test]
async fn an_unlocked_device_is_left_alone() {
    let host = FakeUnlock::new(&[OPEN], UnlockOutcome::Done);
    let h = harness(&host, &[]);
    let terminal = Typing::code();
    h.session.attach_terminal(terminal.clone());
    for action in ["unlock", "enter"] {
        let text = unlock(&h, json!({"action": action})).await.unwrap();
        assert!(text.ends_with("is not locked."), "{text}");
    }
    assert!(host.done().is_empty() && terminal.asked().is_empty());

    // Unlocked by hand while the question was open: no digits go into the app on screen.
    let host = FakeUnlock::new(&[SAVED, OPEN], UnlockOutcome::Done);
    let h = harness(&host, &[ApprovalDecision::AllowOnce]);
    let text = unlock(&h, json!({})).await.unwrap();
    assert!(text.ends_with("is not locked."), "{text}");
    let host_typed = FakeUnlock::new(&[NOT_SAVED, OPEN], UnlockOutcome::Done);
    let h = harness(&host_typed, &[]);
    h.session.attach_terminal(Typing::code());
    unlock(&h, json!({"action": "enter"})).await.unwrap();
    assert!(host.done().is_empty() && host_typed.done().is_empty());
}

#[tokio::test]
async fn a_device_that_asks_for_its_passcode_gets_it_though_it_is_not_locked() {
    let host = FakeUnlock::new(&[ASKS], UnlockOutcome::Done);
    let h = harness(&host, &[ApprovalDecision::AllowOnce]);
    let text = unlock(&h, json!({"action": "status"})).await.unwrap();
    assert!(text.contains("shows a prompt for its passcode"), "{text}");
    let text = unlock(&h, json!({})).await.unwrap();
    assert!(text.ends_with("took its passcode."), "{text}");
    assert!(h.approvals.asked_titles()[0].starts_with("Enter the saved passcode of"));
    h.session.attach_terminal(Typing::code());
    let text = unlock(&h, json!({"action": "enter"})).await.unwrap();
    assert!(text.ends_with("took its passcode."), "{text}");
    assert_eq!(host.done().len(), 2);

    // The prompt went while the person typed: no digits go into the app on screen.
    let host = FakeUnlock::new(&[ASKS, OPEN], UnlockOutcome::Done);
    let h = harness(&host, &[]);
    h.session.attach_terminal(Typing::code());
    let text = unlock(&h, json!({"action": "enter"})).await.unwrap();
    assert!(text.ends_with("is not locked."), "{text}");
    assert!(host.done().is_empty());

    // Without a saved passcode the person is asked for it, not to unlock the device.
    let asks = UnlockStatus {
        saved: SavedPasscode::None,
        ..ASKS
    };
    let host = FakeUnlock::new(&[asks], UnlockOutcome::Done);
    let person = Arc::new(Handed(HandoffOutcome::Done, Mutex::default()));
    let h = Harness::with(vec![], |tools| {
        tools.unlock = Some(host.clone());
        tools.handoff = Some(person.clone());
    });
    unlock(&h, json!({})).await.unwrap();
    let requests = person.1.lock().unwrap();
    assert_eq!(requests[0].reason, HandoffReason::Authentication);
    assert!(requests[0].message.contains("passcode"));
}

/// Another call has the device's turn, and may be waiting for exactly this passcode.
#[tokio::test]
async fn a_prompt_for_the_passcode_does_not_wait_for_the_devices_turn() {
    let host = FakeUnlock::new(&[ASKS], UnlockOutcome::Done);
    let h = Harness::with(vec![], |tools| tools.unlock = Some(host.clone()));
    h.session.attach_terminal(Typing::code());
    let _turn = h.host.locks.lock(PHONE).await;
    let call = unlock(&h, json!({"action": "enter"}));
    let text = tokio::time::timeout(std::time::Duration::from_secs(5), call)
        .await
        .expect("it waited for the turn")
        .unwrap();
    assert!(text.ends_with("took its passcode."), "{text}");
}

#[tokio::test]
async fn without_a_saved_passcode_the_person_is_asked_as_request_user_asks() {
    let cannot = UnlockStatus {
        can_unlock: false,
        ..SAVED
    };
    let unavailable = UnlockStatus {
        saved: SavedPasscode::Unavailable,
        ..SAVED
    };
    for status in [Some(NOT_SAVED), Some(cannot), Some(unavailable), None] {
        let host = status.map(|status| FakeUnlock::new(&[status], UnlockOutcome::Done));
        for outcome in [HandoffOutcome::Done, HandoffOutcome::Declined] {
            let person = Arc::new(Handed(outcome, Mutex::default()));
            let h = Harness::with(vec![], |tools| {
                tools.unlock = host.clone().map(|host| host as _);
                tools.handoff = Some(person.clone());
            });
            let terminal = Typing::code();
            h.session.attach_terminal(terminal.clone());
            let result = unlock(&h, json!({})).await;
            if outcome == HandoffOutcome::Done {
                assert!(result.unwrap().starts_with("The user says it is done."));
            } else {
                denied(result);
            }
            let requests = person.1.lock().unwrap();
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].reason, HandoffReason::DeviceLocked);
            assert_eq!(requests[0].device_id.as_deref(), Some(PHONE));
            assert!(terminal.asked().is_empty());
        }
        assert!(host.is_none_or(|host| host.done().is_empty()));
    }
}

#[tokio::test]
async fn with_nobody_at_the_mac_the_callers_terminal_is_asked_for_the_passcode() {
    let host = FakeUnlock::new(&[NOT_SAVED], UnlockOutcome::Done);
    let h = harness(&host, &[]);
    let terminal = Typing::code();
    h.session.attach_terminal(terminal.clone());
    unlock(&h, json!({})).await.unwrap();
    assert_eq!(host.done(), ["enter 482913 on FAKE-IPHONE, remember No"]);
    assert!(matches!(
        &terminal.asked()[..],
        [Question::Passcode { client, .. }] if client == "Test Agent"
    ));

    // A host that cannot type on the device: the person is asked to unlock it by hand.
    let cannot = UnlockStatus {
        can_unlock: false,
        ..NOT_SAVED
    };
    let host = FakeUnlock::new(&[cannot], UnlockOutcome::Done);
    let h = harness(&host, &[]);
    let terminal = Typing::code();
    h.session.attach_terminal(terminal.clone());
    unlock(&h, json!({})).await.unwrap();
    assert!(matches!(&terminal.asked()[..], [Question::HandOver { .. }]));
    assert!(host.done().is_empty());

    // No terminal either.
    let host = FakeUnlock::new(&[NOT_SAVED], UnlockOutcome::Done);
    let h = harness(&host, &[]);
    assert!(failed(unlock(&h, json!({})).await).starts_with(NOBODY_HERE_PREFIX));
}

#[tokio::test]
async fn enter_asks_only_in_the_callers_terminal_and_passes_on_what_to_remember() {
    // An agent has no terminal, whoever sits at the Mac.
    let host = FakeUnlock::new(&[SAVED], UnlockOutcome::Done);
    let person = Arc::new(Handed(HandoffOutcome::Done, Mutex::default()));
    let h = Harness::with(vec![], |tools| {
        tools.unlock = Some(host.clone());
        tools.handoff = Some(person.clone());
    });
    let message = failed(unlock(&h, json!({"action": "enter", "remember": "touch_id"})).await);
    assert!(message.starts_with(NOBODY_HERE_PREFIX), "{message}");
    assert!(person.1.lock().unwrap().is_empty() && host.done().is_empty());

    for (remember, kept) in [
        (None, "No"),
        (Some("touch_id"), "TouchId"),
        (Some("without_touch_id"), "WithoutTouchId"),
    ] {
        let host = FakeUnlock::new(&[SAVED], UnlockOutcome::Done);
        let h = harness(&host, &[]);
        h.session.attach_terminal(Typing::code());
        let mut arguments = json!({"action": "enter"});
        if let Some(remember) = remember {
            arguments["remember"] = json!(remember);
        }
        let text = unlock(&h, arguments).await.unwrap();
        assert_eq!(text.contains("saved"), remember.is_some(), "{text}");
        assert_eq!(
            host.done(),
            [format!("enter 482913 on FAKE-IPHONE, remember {kept}")]
        );
        assert!(h.approvals.asked_titles().is_empty(), "typing it is a yes");
    }

    // Nothing is asked when it could not be saved as wanted.
    let no_touch_id = UnlockStatus {
        touch_id_available: false,
        ..SAVED
    };
    let host = FakeUnlock::new(&[no_touch_id], UnlockOutcome::Done);
    let h = harness(&host, &[]);
    let terminal = Typing::code();
    h.session.attach_terminal(terminal.clone());
    failed(unlock(&h, json!({"action": "enter", "remember": "touch_id"})).await);
    assert!(terminal.asked().is_empty() && host.done().is_empty());
}

#[tokio::test]
async fn a_typed_passcode_is_sent_once_and_never_repeated_in_words() {
    for (outcome, says) in [
        (UnlockOutcome::StillLocked, "still locked"),
        (
            UnlockOutcome::Failed(format!("Could not type {CODE}.")),
            "could not be unlocked",
        ),
        (
            UnlockOutcome::Failed("The mirror stopped.".into()),
            "The mirror stopped.",
        ),
    ] {
        let host = FakeUnlock::new(&[SAVED], outcome);
        let h = harness(&host, &[]);
        h.session.attach_terminal(Typing::code());
        let message = failed(unlock(&h, json!({"action": "enter"})).await);
        assert!(message.contains(says), "{message}");
        assert_eq!(host.done().len(), 1);
    }
    let host = FakeUnlock::new(&[SAVED], UnlockOutcome::DoneNotSaved);
    let h = harness(&host, &[]);
    h.session.attach_terminal(Typing::code());
    let text = unlock(&h, json!({"action": "enter", "remember": "touch_id"}))
        .await
        .unwrap();
    assert!(text.contains("unlocked") && text.contains("was not saved"));

    // Declined, and a terminal that cannot take one.
    let host = FakeUnlock::new(&[SAVED], UnlockOutcome::Done);
    let h = harness(&host, &[]);
    h.session
        .attach_terminal(Typing::new(Some(PasscodeReply::Declined)));
    denied(unlock(&h, json!({"action": "enter"})).await);
    h.session.attach_terminal(Typing::new(None));
    let message = failed(unlock(&h, json!({"action": "enter"})).await);
    assert!(message.starts_with(NOBODY_HERE_PREFIX), "{message}");
    assert!(host.done().is_empty());
}

#[tokio::test]
async fn forgetting_asks_each_time_and_status_never_does() {
    let host = FakeUnlock::new(&[SAVED], UnlockOutcome::Done);
    let h = harness(
        &host,
        &[ApprovalDecision::AllowForSession, ApprovalDecision::Deny],
    );
    let text = unlock(&h, json!({"action": "status"})).await.unwrap();
    assert!(text.contains("is locked.") && text.contains("without Touch ID"));
    assert!(h.approvals.asked_titles().is_empty() && host.done().is_empty());

    unlock(&h, json!({"action": "forget"})).await.unwrap();
    denied(unlock(&h, json!({"action": "forget"})).await);
    assert_eq!(host.done(), ["forget on FAKE-IPHONE"]);
    assert_eq!(h.approvals.asked_titles().len(), 2);

    let host = FakeUnlock::new(&[NOT_SAVED], UnlockOutcome::Done);
    let h = harness(&host, &[]);
    let text = unlock(&h, json!({"action": "forget"})).await.unwrap();
    assert!(text.contains("No passcode is saved"));
    assert!(host.done().is_empty() && h.approvals.asked_titles().is_empty());
}

#[tokio::test]
async fn a_tether_that_cannot_unlock_says_so() {
    let h = Harness::new(vec![]);
    h.session.attach_terminal(Typing::code());
    for action in ["status", "enter", "forget"] {
        let message = failed(unlock(&h, json!({"action": action})).await);
        assert!(message.starts_with("This Tether cannot"), "{message}");
    }
}

#[tokio::test]
async fn a_passcode_argument_is_refused_and_not_repeated() {
    let host = FakeUnlock::new(&[SAVED], UnlockOutcome::Done);
    let h = harness(&host, &[]);
    for arguments in [
        json!({"passcode": CODE}),
        json!({"action": "enter", "code": CODE}),
        json!({CODE: true}),
        json!({"action": CODE}),
    ] {
        // `unlock` checks the answer and the activity list for the digits.
        let failure = unlock(&h, arguments).await.unwrap_err();
        assert!(matches!(failure, ToolFailure::Invalid(_)), "{failure:?}");
    }
    assert!(host.done().is_empty());
    let last = h.feed.finished().pop().unwrap();
    assert!(matches!(last.outcome, ActivityOutcome::Failed(_)));
}

#[test]
fn only_its_name_allows_it_ahead_of_time() {
    let tool = Tool::UnlockDevice;
    assert_eq!(tool.asking(false), Asking::EveryTimeUnlessNamed);
    assert!(tool.needs_approval() && !tool.erases_data());
    let all = parse_allow("all").unwrap();
    assert!(!all.tools.contains(&tool) && all.left_out.contains(&tool));
    assert_eq!(parse_allow("unlock_device").unwrap().tools, [tool]);
}

#[tokio::test]
async fn with_nobody_to_approve_the_refusal_names_the_option() {
    let host = FakeUnlock::new(&[SAVED], UnlockOutcome::Done);
    let h = harness(&host, &[ApprovalDecision::NobodyToAsk]);
    let message = failed(unlock(&h, json!({})).await);
    assert!(message.starts_with(NOBODY_HERE_PREFIX), "{message}");
    assert!(message.contains("--allow unlock_device"), "{message}");
    assert!(host.done().is_empty());
}

#[tokio::test]
async fn it_is_not_offered_to_browsers_and_is_not_a_step() {
    let tool = Tool::UnlockDevice;
    assert!(
        REMOTE_TOOLS
            .iter()
            .chain(REMOTE_HOST_TOOLS.iter())
            .all(|listed| listed.tool != tool)
    );
    let host = FakeUnlock::new(&[SAVED], UnlockOutcome::Done);
    let h = harness(&host, &[]);
    let refused = h
        .call(
            "batch",
            json!({"device": PHONE, "steps": [{"tool": "unlock_device", "passcode": CODE}]}),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("cannot run inside a batch"), "{refused}");
    assert!(!refused.contains(CODE));
    let steps = json!({"device": PHONE, "commands": "unlock_device"});
    assert!(h.call("run_steps", steps).await.is_err());
    assert!(host.done().is_empty() && h.approvals.asked_titles().is_empty());
}

#[test]
fn a_passcode_is_what_a_us_keyboard_types_and_its_debug_text_hides_it() {
    let longest = "4".repeat(Passcode::LONGEST);
    let too_long = format!("{longest}4");
    for wrong in ["", "４８２９", "pässword", "48\t29", "48\n29", &too_long] {
        assert_eq!(Passcode::new(wrong), None, "{wrong}");
    }
    for right in ["4829", "4829131", "Lake side-7!", &longest] {
        assert!(Passcode::new(right).is_some(), "{right}");
    }
    let passcode = Passcode::new(CODE).unwrap();
    assert_eq!(passcode.reveal(), CODE);
    assert!(!format!("{passcode:?} {:?}", Some(&passcode)).contains(CODE));
}

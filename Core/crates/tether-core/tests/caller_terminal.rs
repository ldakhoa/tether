//! Calls that need a person when the host has nobody to ask (a standalone daemon with no
//! terminal): the caller's own terminal is asked when it has one, and otherwise the call fails
//! saying nobody was there, never that the person declined.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use common::*;
use serde_json::json;
use tether_core::host::{
    ActivityOutcome, AgentClient, ApprovalDecision, FixedHandoff, HandoffOutcome,
};
use tether_core::terminal::{CallerTerminal, NOBODY_HERE_PREFIX, Question, Reply};
use tether_core::testing::FakeEvent;
use tether_core::tools::ToolFailure;
use tether_core::tools::remote::RemoteTools;
use tokio_util::sync::CancellationToken;

/// A caller's terminal that answers from a script (`None`: nobody answered after all) and keeps
/// every question it was shown.
#[derive(Default)]
struct FakeTerminal {
    replies: Mutex<Vec<Option<Reply>>>,
    asked: Mutex<Vec<Question>>,
}

impl FakeTerminal {
    fn answering(replies: Vec<Option<Reply>>) -> Arc<Self> {
        let mut replies = replies;
        replies.reverse();
        Arc::new(Self {
            replies: Mutex::new(replies),
            asked: Mutex::new(Vec::new()),
        })
    }

    fn questions(&self) -> Vec<Question> {
        self.asked.lock().unwrap().clone()
    }
}

#[async_trait]
impl CallerTerminal for FakeTerminal {
    async fn ask(&self, question: Question) -> Option<Reply> {
        self.asked.lock().unwrap().push(question);
        self.replies.lock().unwrap().pop().flatten()
    }
}

/// A host like a detached daemon: nobody to ask, and nobody to hand over to.
fn detached(times: usize) -> Harness {
    Harness::with(vec![Some(ApprovalDecision::NobodyToAsk); times], |host| {
        host.handoff = Some(Arc::new(FixedHandoff(HandoffOutcome::NobodyThere)));
    })
}

fn opened(h: &Harness) -> Vec<String> {
    h.phone()
        .events()
        .into_iter()
        .filter_map(|event| match event {
            FakeEvent::OpenUrl(url) => Some(url),
            _ => None,
        })
        .collect()
}

fn failure_text(result: Result<tether_core::tools::ToolOutput, ToolFailure>) -> ToolFailure {
    match result {
        Ok(output) => panic!("expected a failure, got {}", output.joined_text()),
        Err(failure) => failure,
    }
}

#[tokio::test]
async fn a_yes_in_the_callers_terminal_runs_the_call() {
    let h = detached(1);
    let terminal = FakeTerminal::answering(vec![Some(Reply::Yes)]);
    h.session.attach_terminal(terminal.clone());

    let text = h
        .text("open_url", json!({"url": "https://example.com"}))
        .await;
    assert_eq!(text, "Opened https://example.com.");
    assert_eq!(opened(&h), ["https://example.com"]);
    // The terminal is shown what the app's sheet shows.
    let host_question = h.approvals.asked.lock().unwrap()[0].clone();
    assert_eq!(
        terminal.questions(),
        [Question::Approve {
            client: "Test Agent".into(),
            tool: "open_url".into(),
            title: host_question.title,
            detail: host_question.detail,
            erases_data: false,
        }]
    );
    assert_eq!(
        h.feed.finished().last().unwrap().outcome,
        ActivityOutcome::Succeeded
    );
}

#[tokio::test]
async fn a_no_in_the_callers_terminal_is_a_decline() {
    let h = detached(1);
    h.session
        .attach_terminal(FakeTerminal::answering(vec![Some(Reply::No)]));
    let failure = failure_text(
        h.call("open_url", json!({"url": "https://example.com"}))
            .await,
    );
    assert_eq!(
        failure,
        ToolFailure::Denied("The user declined to open https://example.com.".into())
    );
    assert!(opened(&h).is_empty());
    assert_eq!(
        h.feed.finished().last().unwrap().outcome,
        ActivityOutcome::Denied
    );
}

#[tokio::test]
async fn with_nobody_anywhere_the_call_fails_without_saying_anyone_declined() {
    let h = detached(2);
    let ToolFailure::Failed(message) = failure_text(
        h.call("open_url", json!({"url": "https://example.com"}))
            .await,
    ) else {
        panic!("not a plain failure");
    };
    assert!(message.starts_with(NOBODY_HERE_PREFIX), "{message}");
    assert!(
        message.starts_with("Nobody is here to approve the request to open https://example.com:"),
        "{message}"
    );
    assert!(
        message.contains("--allow open_url (or --allow all)"),
        "{message}"
    );
    assert!(!message.contains("declined"), "{message}");
    assert!(opened(&h).is_empty());

    // A terminal that could not be asked after all (it went away) is the same as none.
    h.session
        .attach_terminal(FakeTerminal::answering(vec![None]));
    let ToolFailure::Failed(message) = failure_text(
        h.call("open_url", json!({"url": "https://example.com"}))
            .await,
    ) else {
        panic!("not a plain failure");
    };
    assert!(message.starts_with(NOBODY_HERE_PREFIX), "{message}");
}

#[tokio::test]
async fn a_pre_approved_call_does_not_ask_the_terminal() {
    // `--allow open_url` on the daemon: its policy answers before anyone is asked.
    let h = Harness::new(vec![Some(ApprovalDecision::AllowedEarlier)]);
    let terminal = FakeTerminal::answering(vec![]);
    h.session.attach_terminal(terminal.clone());
    h.text("open_url", json!({"url": "https://example.com"}))
        .await;
    assert!(terminal.questions().is_empty());

    // A host whose person said no: the terminal does not get a second say.
    let h = Harness::new(vec![Some(ApprovalDecision::Deny)]);
    let terminal = FakeTerminal::answering(vec![Some(Reply::Yes)]);
    h.session.attach_terminal(terminal.clone());
    assert!(matches!(
        h.call("open_url", json!({"url": "https://example.com"}))
            .await,
        Err(ToolFailure::Denied(_))
    ));
    assert!(terminal.questions().is_empty());
}

#[tokio::test]
async fn a_yes_in_the_terminal_is_not_remembered() {
    let h = detached(2);
    let terminal = FakeTerminal::answering(vec![Some(Reply::Yes), Some(Reply::Yes)]);
    h.session.attach_terminal(terminal.clone());
    h.text("open_url", json!({"url": "https://example.com"}))
        .await;
    h.text("open_url", json!({"url": "https://example.org"}))
        .await;
    assert_eq!(terminal.questions().len(), 2);
    assert_eq!(h.approvals.asked.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn an_erasing_call_is_asked_every_time_and_never_pre_approvable() {
    let h = detached(3);
    let terminal = FakeTerminal::answering(vec![Some(Reply::Yes), Some(Reply::No)]);
    h.session.attach_terminal(terminal.clone());
    h.text("uninstall_app", json!({"bundle_id": "com.example.Notes"}))
        .await;
    assert!(matches!(
        h.call("uninstall_app", json!({"bundle_id": "com.example.Notes"}))
            .await,
        Err(ToolFailure::Denied(_))
    ));
    let questions = terminal.questions();
    assert_eq!(questions.len(), 2);
    assert!(questions.iter().all(|q| matches!(
        q,
        Question::Approve {
            erases_data: true,
            ..
        }
    )));

    // With nobody: refused, and the message offers no launch option that would allow it.
    let h = detached(1);
    let ToolFailure::Failed(message) = failure_text(
        h.call("uninstall_app", json!({"bundle_id": "com.example.Notes"}))
            .await,
    ) else {
        panic!("not a plain failure");
    };
    assert!(message.starts_with(NOBODY_HERE_PREFIX), "{message}");
    assert!(
        message.contains("Only a person can allow this, each time"),
        "{message}"
    );
    assert!(!message.contains("--allow"), "{message}");
}

#[tokio::test]
async fn request_user_goes_to_the_callers_terminal() {
    // Done.
    let h = detached(0);
    let terminal = FakeTerminal::answering(vec![Some(Reply::Yes)]);
    h.session.attach_terminal(terminal.clone());
    let text = h
        .text(
            "request_user",
            json!({"message": "Sign in", "device": "FAKE-IPHONE"}),
        )
        .await;
    assert!(text.starts_with("The user says it is done."), "{text}");
    assert_eq!(
        terminal.questions(),
        [Question::HandOver {
            client: "Test Agent".into(),
            device: Some(fake_iphone_name()),
            message: "Sign in".into(),
        }]
    );

    // Declined.
    let h = detached(0);
    h.session
        .attach_terminal(FakeTerminal::answering(vec![Some(Reply::No)]));
    assert!(matches!(
        h.call("request_user", json!({"message": "Sign in"})).await,
        Err(ToolFailure::Denied(_))
    ));

    // No handoff provider at all, and no terminal: an honest failure.
    let h = Harness::with(vec![], |host| host.handoff = None);
    let ToolFailure::Failed(message) =
        failure_text(h.call("request_user", json!({"message": "Sign in"})).await)
    else {
        panic!("not a plain failure");
    };
    assert!(
        message.starts_with("Nobody is here to take over:"),
        "{message}"
    );

    // A host with someone watching answers itself; the terminal is not asked.
    let h = Harness::new(vec![]);
    let terminal = FakeTerminal::answering(vec![Some(Reply::No)]);
    h.session.attach_terminal(terminal.clone());
    h.text("request_user", json!({"message": "Sign in"})).await;
    assert!(terminal.questions().is_empty());
}

#[tokio::test]
async fn a_question_in_the_terminal_ends_with_the_call() {
    struct Silent;
    #[async_trait]
    impl CallerTerminal for Silent {
        async fn ask(&self, _question: Question) -> Option<Reply> {
            std::future::pending().await
        }
    }
    let h = Harness::with(vec![Some(ApprovalDecision::NobodyToAsk)], |host| {
        host.approval_timeout = Duration::from_millis(50);
    });
    h.session.attach_terminal(Arc::new(Silent));
    let ToolFailure::Failed(message) = failure_text(
        h.call("open_url", json!({"url": "https://example.com"}))
            .await,
    ) else {
        panic!("not a plain failure");
    };
    assert!(
        message.starts_with("Nobody answered in the terminal"),
        "{message}"
    );
}

/// A paired browser's calls never reach the caller-terminal path: a remote session has no
/// terminal, `open_url` runs without asking for it, `uninstall_app` is refused when the host has
/// nobody to ask, and the other tools that ask are not offered to it.
#[tokio::test]
async fn a_browser_never_reaches_the_terminal() {
    let h = detached(4);
    let remote = RemoteTools::new(h.host.clone());
    let unanswered = remote
        .call(
            AgentClient::new("Test Browser"),
            "FAKE-IPHONE",
            "uninstall_app",
            r#"{"bundle_id":"com.example.Notes"}"#,
            Duration::from_secs(5),
            CancellationToken::new(),
        )
        .await;
    assert!(
        matches!(&unanswered, Err(ToolFailure::Failed(m)) if m.starts_with(NOBODY_HERE_PREFIX)),
        "{unanswered:?}"
    );
    assert!(h.phone().events().is_empty(), "{:?}", h.phone().events());
    // Put to the host, which had nobody.
    h.approvals.asked.lock().unwrap().clear();
    for (tool, arguments) in [
        ("request_user", r#"{"message":"Sign in"}"#),
        ("install_app", r#"{"path":"/Users/someone/Notes.app"}"#),
    ] {
        let result = remote
            .call(
                AgentClient::new("Test Browser"),
                "FAKE-IPHONE",
                tool,
                arguments,
                Duration::from_secs(5),
                CancellationToken::new(),
            )
            .await;
        assert!(
            matches!(&result, Err(ToolFailure::Invalid(_))),
            "{tool}: {result:?}"
        );
    }
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    assert!(opened(&h).is_empty());
    let linked = remote
        .call(
            AgentClient::new("Test Browser"),
            "FAKE-IPHONE",
            "open_url",
            r#"{"url":"https://example.com"}"#,
            Duration::from_secs(5),
            CancellationToken::new(),
        )
        .await;
    assert!(linked.is_ok(), "{linked:?}");
    assert!(h.approvals.asked.lock().unwrap().is_empty());
    assert!(
        remote
            .tools()
            .iter()
            .all(|spec| spec.tool.name() != "request_user")
    );
}

fn fake_iphone_name() -> String {
    tether_core::testing::sample_devices("fake")
        .into_iter()
        .find(|device| device.id == "FAKE-IPHONE")
        .unwrap()
        .name
}

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};

use super::*;
use crate::device::DeviceRegistry;
use crate::device_holds::DeviceHolds;
use crate::host::{
    AgentClient, ApprovalDecision, ApprovalProvider, ApprovalRequest, FixedApprovals, NoObserver,
};
use crate::testing::FakeBackend;
use crate::tools::{ToolFailure, ToolHost, ToolSession};

/// Never answers.
struct Silent(tokio::sync::Notify);

#[async_trait]
impl ApprovalProvider for Silent {
    async fn decide(&self, _: ApprovalRequest) -> ApprovalDecision {
        self.0.notify_one();
        std::future::pending().await
    }
}

const ID: &str = "FAKE-IPHONE";

struct Held;

#[async_trait]
impl DeviceHolds for Held {
    async fn agent_call(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    async fn release(&self, _: &str) -> bool {
        false
    }
}

/// Keeps what it was asked.
struct Asked(ApprovalDecision, Mutex<Vec<ApprovalRequest>>);

#[async_trait]
impl ApprovalProvider for Asked {
    async fn decide(&self, request: ApprovalRequest) -> ApprovalDecision {
        self.1.lock().unwrap().push(request);
        self.0
    }
}

fn session(approvals: Arc<dyn ApprovalProvider>) -> ToolSession {
    session_on(Arc::new(FakeBackend::new()), approvals)
}

fn session_on(backend: Arc<FakeBackend>, approvals: Arc<dyn ApprovalProvider>) -> ToolSession {
    let host = ToolHost::new(
        DeviceRegistry::new(vec![backend]),
        approvals,
        Arc::new(NoObserver),
    );
    ToolSession::new(Arc::new(host), AgentClient::new("Fleet agent"))
        .pin_virtual_device(ID.into(), Arc::new(Held))
}

async fn call(session: &ToolSession, tool: &str, mut arguments: Value) -> Result<(), ToolFailure> {
    arguments["device"] = json!(ID);
    session
        .call(tool, arguments.as_object().unwrap())
        .await
        .map(|_| ())
}

#[tokio::test]
async fn only_a_session_of_the_fleet_circuit_takes_the_steps() {
    let allow = || Arc::new(FixedApprovals(ApprovalDecision::AllowOnce));
    let plain = session(allow());
    let fleet = session(allow()).with_guest_steps();
    for (tool, arguments) in [
        ("list_apps", json!({})),
        ("get_device_settings", json!({})),
        (
            "set_device_setting",
            json!({"setting": "appearance", "value": "dark"}),
        ),
        ("clear_location", json!({})),
        ("simulate_memory_warning", json!({})),
        ("read_logs", json!({})),
        ("list_crash_reports", json!({})),
        ("reset_keychain", json!({})),
    ] {
        assert!(
            matches!(
                call(&plain, tool, arguments.clone()).await,
                Err(ToolFailure::Denied(_))
            ),
            "{tool}"
        );
        assert_eq!(call(&fleet, tool, arguments).await, Ok(()), "{tool}");
    }
    for (tool, arguments) in [
        ("get_clipboard", json!({})),
        (
            "download_app_data",
            json!({"bundle_id": "com.example.Notes"}),
        ),
        ("erase_simulator", json!({})),
        ("start_recording", json!({})),
    ] {
        assert!(
            matches!(
                call(&fleet, tool, arguments).await,
                Err(ToolFailure::Denied(_) | ToolFailure::Invalid(_))
            ),
            "{tool}"
        );
    }
}

#[tokio::test]
async fn commands_in_the_emulator_are_a_question_of_their_own() {
    let asked = Arc::new(Asked(ApprovalDecision::AllowAlways, Mutex::default()));
    let fleet = session(asked.clone());
    let device = fleet.pinned_device(ID).await.unwrap();
    assert_eq!(fleet.approve_guest_commands(&device).await, Ok(()));
    let request = asked.1.lock().unwrap().pop().unwrap();
    assert_eq!(
        (request.tool.as_str(), request.action_key.as_str()),
        (RUN_IN_GUEST, RUN_IN_GUEST)
    );
    assert!(request.title.contains("Fleet agent") && request.title.contains("Fake iPhone"));
    // "Always" would cover every later caller: they all have this one name.
    assert!(request.asked_every_time && !request.can_stop_asking && !request.erases_data);

    let declined = session(Arc::new(FixedApprovals(ApprovalDecision::Deny)));
    assert!(matches!(
        declined.approve_guest_commands(&device).await,
        Err(ToolFailure::Denied(_))
    ));
    let nobody = session(Arc::new(FixedApprovals(ApprovalDecision::NobodyToAsk)));
    let Err(ToolFailure::Failed(sentence)) = nobody.approve_guest_commands(&device).await else {
        panic!("a Mac without a person must refuse");
    };
    assert!(sentence.contains("--allow run_in_guest"), "{sentence}");
}

#[tokio::test]
async fn a_step_withdrawn_at_its_question_never_reaches_the_device() {
    let backend = Arc::new(FakeBackend::new());
    let silent = Arc::new(Silent(tokio::sync::Notify::new()));
    let session = session_on(backend.clone(), silent.clone()).with_guest_steps();
    let cancel = CancellationToken::new();
    let arguments = json!({"device": ID}).as_object().unwrap().clone();
    let step = run_to_its_end(
        session,
        Duration::from_secs(60),
        "reset_keychain",
        &arguments,
        cancel.clone(),
    );
    let leave = async {
        silent.0.notified().await;
        cancel.cancel();
    };
    let (result, ()) = tokio::join!(step, leave);
    assert_eq!(result.err(), Some(ToolFailure::Cancelled));
    assert_eq!(backend.fake_session(ID).unwrap().events(), []);
}

#[tokio::test]
async fn a_step_whose_client_left_early_answers_what_the_device_did() {
    let backend = Arc::new(FakeBackend::new());
    let allow = Arc::new(FixedApprovals(ApprovalDecision::AllowOnce));
    let session = session_on(backend.clone(), allow).with_guest_steps();
    // Whether the step was already on its way decides, and the answer says which it was.
    let cancel = CancellationToken::new();
    cancel.cancel();
    let arguments = json!({"device": ID, "setting": "appearance", "value": "dark"});
    let result = run_to_its_end(
        session,
        Duration::from_secs(60),
        "set_device_setting",
        arguments.as_object().unwrap(),
        cancel,
    )
    .await;
    let events = backend.fake_session(ID).unwrap().events();
    assert_eq!(result.is_ok(), !events.is_empty());
}

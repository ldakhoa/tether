//! Who may run a command. What the shell does with it is tested with the shell itself.

use std::sync::atomic::AtomicUsize;

use serde_json::json;
use tether_core::host::ApprovalDecision;
use tether_core::tools::guest::RUN_IN_GUEST;
use tether_hub_link::agent::{Reply, Request, SAVE_BASELINE, SAVE_COMMANDS};
use tether_hub_link::lease::ports::broker::Socket;

use super::*;
use crate::guest::tests::{EMULATOR, Mac, SIMULATOR};

/// An emulator whose adb daemon does not answer. Counts how often a command got this far.
#[derive(Default)]
struct NoDaemon(AtomicUsize);

#[async_trait]
impl DevicePorts for NoDaemon {
    async fn simulator_owns(&self, _: String, _: Socket) -> bool {
        false
    }
    fn reserves_port(&self, _: u16) -> bool {
        false
    }
    async fn adb_port(&self, device: String) -> Option<u16> {
        assert_eq!(device, EMULATOR);
        self.0.fetch_add(1, Ordering::SeqCst);
        None
    }
    async fn adb_sign(&self, _: String, _: Vec<u8>) -> Option<Vec<u8>> {
        None
    }
}

/// A held device's shell, and how often a command reached it.
async fn shell(mac: &Mac) -> (Arc<dyn CommandDevice>, Arc<NoDaemon>) {
    let daemon = Arc::new(NoDaemon::default());
    let agent = mac.open(Some(daemon.clone()));
    agent.claim().await.unwrap();
    let device = agent.lease_device().unwrap();
    (device.commands().unwrap(), daemon)
}

async fn run(shell: &Arc<dyn CommandDevice>) -> Result<u8, Code> {
    let command = Command {
        words: vec!["id".into()],
        input: Vec::new(),
        limit: Duration::from_secs(60),
    };
    let (output, _printed) = mpsc::channel(4);
    shell.run(command, output, CancellationToken::new()).await
}

/// An emulator that Tether deletes when the hold ends.
fn disposable(answer: ApprovalDecision) -> Mac {
    Mac::with(EMULATOR, Some(answer), true)
}

#[tokio::test]
async fn a_yes_covers_the_hold_and_nothing_is_noted_down() {
    let mac = disposable(ApprovalDecision::AllowOnce);
    let (shell, daemon) = shell(&mac).await;
    for _ in 0..2 {
        assert_eq!(run(&shell).await, Err(Code::DeviceFailed));
    }
    assert!(daemon.0.load(Ordering::SeqCst) >= 2);
    let asked = mac.asked.1.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].tool, RUN_IN_GUEST);
    // "Always" would cover the holds of every other caller too.
    assert!(!asked[0].can_stop_asking);
    // The question and the Mac's list never show what the command is.
    assert!(!asked[0].detail.as_deref().unwrap().contains("'id'"));
    // The emulator goes away with the hold.
    assert!(mac.sessions.restores.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_device_that_ran_commands_cannot_be_saved() {
    let mac = disposable(ApprovalDecision::AllowOnce);
    let agent = mac.open(Some(Arc::new(NoDaemon::default())));
    agent.claim().await.unwrap();
    let shell = agent.lease_device().unwrap().commands().unwrap();
    assert_eq!(run(&shell).await, Err(Code::DeviceFailed));
    let arguments = json!({"name": "shop@1", "save": "5f2a"});
    let request = Request {
        tool: SAVE_BASELINE.into(),
        arguments: arguments.as_object().unwrap().clone(),
    };
    let reply = agent.call(request, CancellationToken::new()).await;
    assert!(matches!(reply, Reply::Failed { message } if message == SAVE_COMMANDS));
    assert!(mac.sessions.saves.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_emulator_that_stays_takes_no_command_and_asks_nobody() {
    let mac = Mac::new(EMULATOR, Some(ApprovalDecision::AllowOnce));
    let (shell, daemon) = shell(&mac).await;
    assert_eq!(run(&shell).await, Err(Code::OnlyDisposable));
    assert_eq!(daemon.0.load(Ordering::SeqCst), 0);
    assert!(mac.asked.1.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_short_disk_refuses_a_command_before_anyone_is_asked() {
    let mac = disposable(ApprovalDecision::AllowOnce);
    let (shell, daemon) = shell(&mac).await;
    let short = "insufficient_disk: This Mac has 2 GB free.".to_owned();
    // It is asked again for each command.
    *mac.backend.disk_shortages.lock().unwrap() = vec![Some(short.clone()), None, Some(short)];
    assert_eq!(run(&shell).await, Err(Code::InsufficientDisk));
    assert_eq!(daemon.0.load(Ordering::SeqCst), 0);
    assert!(mac.asked.1.lock().unwrap().is_empty());
    assert_eq!(run(&shell).await, Err(Code::DeviceFailed));
    let reached = daemon.0.load(Ordering::SeqCst);
    assert!(reached > 0);
    assert_eq!(run(&shell).await, Err(Code::InsufficientDisk));
    assert_eq!(daemon.0.load(Ordering::SeqCst), reached);
}

#[tokio::test]
async fn a_command_without_a_yes_reaches_nothing() {
    for (answer, code) in [
        (ApprovalDecision::Deny, Code::Declined),
        (ApprovalDecision::NobodyToAsk, Code::NeedsApproval),
    ] {
        let mac = disposable(answer);
        let (shell, daemon) = shell(&mac).await;
        assert_eq!(run(&shell).await, Err(code));
        assert_eq!(daemon.0.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test]
async fn a_simulator_has_no_shell_and_asks_nobody() {
    let mac = Mac::new(SIMULATOR, Some(ApprovalDecision::AllowOnce));
    let (shell, daemon) = shell(&mac).await;
    assert_eq!(run(&shell).await, Err(Code::Unsupported));
    assert_eq!(daemon.0.load(Ordering::SeqCst), 0);
    assert!(mac.asked.1.lock().unwrap().is_empty());
}

#[test]
fn the_owner_s_limit_shortens_a_command_and_never_lengthens_it() {
    let seconds = Duration::from_secs;
    assert_eq!(limit(seconds(60), None), seconds(60));
    assert_eq!(limit(seconds(60), Some(seconds(20))), seconds(20));
    assert_eq!(limit(seconds(60), Some(seconds(600))), seconds(60));
}

//! Restarting a held simulator with the build its hold installed: one question to the person at
//! the Mac covers the restart, the install and the clear; a failed step is named and nothing is
//! repeated; a hold that ends midway stops the steps that follow.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use serde_json::{Map, json};
use tether_core::device_holds::DeviceHolds;
use tether_core::device_holds::fake::FakeDeviceHolds;
use tether_core::host::ApprovalDecision;
use tether_core::model::DeviceError;
use tether_core::testing::FakeEvent;
use tether_core::tools::ToolFailure;
use tether_core::tools::ToolSession;
use tether_core::tools::lease_operation::DeviceEnd;
use tether_core::tools::session::{BuildRestartFailure, BuildRestartStep};

const PHONE: &str = "FAKE-IPHONE";
const APP: &str = "com.example.lakeside";

fn pinned(host: &Harness, holds: &Arc<FakeDeviceHolds>) -> ToolSession {
    ToolSession::new(
        host.host.clone(),
        tether_core::host::AgentClient::new("Fleet agent"),
    )
    .pin_virtual_device(PHONE.to_owned(), holds.clone())
}

/// A staged build file the fake simulator installs as `com.example.lakeside`.
fn staged(host: &Harness) -> String {
    let path = host.home.join("lakeside.app");
    std::fs::create_dir_all(&path).unwrap();
    path.to_string_lossy().into_owned()
}

fn step(result: Result<tether_core::tools::ToolOutput, BuildRestartFailure>) -> BuildRestartStep {
    match result {
        Ok(output) => panic!("expected a failed step, got {}", output.joined_text()),
        Err(failure) => failure.step,
    }
}

fn installs(host: &Harness) -> usize {
    host.phone()
        .events()
        .iter()
        .filter(|event| matches!(event, FakeEvent::Install(_)))
        .count()
}

fn clears(host: &Harness) -> usize {
    host.phone()
        .events()
        .iter()
        .filter(|event| matches!(event, FakeEvent::ClearAppData(_)))
        .count()
}

#[tokio::test]
async fn one_approval_covers_the_restart_the_install_the_clear_and_the_launch() {
    let host = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    let holds = Arc::new(FakeDeviceHolds::default());
    let session = pinned(&host, &holds);
    let path = staged(&host);
    let output = session
        .restart_with_build(&path, APP, &Map::new())
        .await
        .unwrap();
    assert!(!output.is_error);
    assert!(output.joined_text().starts_with("Restarted "));
    assert_eq!(host.approvals.asked_titles().len(), 1);
    assert!(host.approvals.asked_titles()[0].starts_with("Restart "));
    assert_eq!(
        host.backend.power(),
        ["shutdown FAKE-IPHONE", "boot FAKE-IPHONE"]
    );
    let events = host.phone().events();
    let order: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            FakeEvent::Install(_) => Some("install"),
            FakeEvent::ClearAppData(app) if app == APP => Some("clear"),
            FakeEvent::Launch(app) if app == APP => Some("launch"),
            _ => None,
        })
        .collect();
    assert_eq!(order, ["install", "clear", "launch"]);

    // The approval was for that one action: a plain install or clear still asks, and is refused
    // by the scripted person, who now says no.
    for (tool, arguments) in [
        (
            "install_app",
            serde_json::json!({"device":PHONE,"path":path}),
        ),
        (
            "clear_app_data",
            serde_json::json!({"device":PHONE,"bundle_id":APP}),
        ),
    ] {
        assert!(
            session
                .call(tool, arguments.as_object().unwrap())
                .await
                .is_err()
        );
    }
    assert_eq!(installs(&host), 1);
    assert_eq!(clears(&host), 1);
}

/// Launch settings as a hub with launch defaults sends them.
fn settings() -> Map<String, serde_json::Value> {
    Map::from_iter([
        ("arguments".into(), json!({"mode": "demo"})),
        ("environment".into(), json!({"APP_SERVER": "made-up-value"})),
    ])
}

#[tokio::test]
async fn launch_variables_of_a_restart_are_asked_about_before_anything_changes() {
    let host = Harness::new(vec![
        Some(ApprovalDecision::AllowOnce),
        Some(ApprovalDecision::AllowOnce),
    ]);
    let holds = Arc::new(FakeDeviceHolds::default());
    let session = pinned(&host, &holds);
    let path = staged(&host);
    let output = session
        .restart_with_build(&path, APP, &settings())
        .await
        .unwrap();
    assert!(!output.is_error && !output.joined_text().contains("made-up-value"));
    assert_eq!(host.approvals.asked_titles().len(), 2);
    let launches = host.phone().launches();
    let (app, options) = launches.last().unwrap();
    assert_eq!(app, APP);
    assert!(format!("{options:?}").contains("made-up-value"));

    // Refusing the variables refuses the whole restart.
    let host = Harness::new(vec![
        Some(ApprovalDecision::AllowOnce),
        Some(ApprovalDecision::Deny),
    ]);
    let path = staged(&host);
    assert_eq!(
        step(
            pinned(&host, &holds)
                .restart_with_build(&path, APP, &settings())
                .await
        ),
        BuildRestartStep::Approval
    );
    assert!(host.backend.power().is_empty());
    assert_eq!(clears(&host), 0);
    assert!(host.phone().launches().is_empty());
}

#[tokio::test]
async fn a_refusal_comes_before_the_restart() {
    // Declined at the Mac.
    let host = Harness::new(vec![Some(ApprovalDecision::Deny)]);
    let holds = Arc::new(FakeDeviceHolds::default());
    let path = staged(&host);
    let result = pinned(&host, &holds)
        .restart_with_build(&path, APP, &Map::new())
        .await;
    assert!(matches!(
        &result,
        Err(BuildRestartFailure {
            step: BuildRestartStep::Approval,
            failure: ToolFailure::Denied(_),
            ..
        })
    ));
    // Another person holds the device, the app ID is not exact, or the file is for Android.
    let taken = Arc::new(FakeDeviceHolds::default());
    taken.hold_for_person(PHONE);
    assert_eq!(
        step(
            pinned(&host, &taken)
                .restart_with_build(&path, APP, &Map::new())
                .await
        ),
        BuildRestartStep::Approval
    );
    assert_eq!(
        step(
            pinned(&host, &holds)
                .restart_with_build(&path, "lakeside", &Map::new())
                .await
        ),
        BuildRestartStep::Approval
    );
    let apk = host.home.join("lakeside.apk");
    std::fs::write(&apk, b"not an app").unwrap();
    assert_eq!(
        step(
            pinned(&host, &holds)
                .restart_with_build(&apk.to_string_lossy(), APP, &Map::new())
                .await
        ),
        BuildRestartStep::Approval
    );
    // A session without a held device cannot do it at all.
    assert_eq!(
        step(
            host.session
                .restart_with_build(&path, APP, &Map::new())
                .await
        ),
        BuildRestartStep::Approval
    );
    assert_eq!(host.approvals.asked_titles().len(), 1);
    assert!(host.backend.power().is_empty());
    assert_eq!(installs(&host), 0);
}

#[tokio::test]
async fn a_failed_restart_is_named_and_nothing_after_it_runs() {
    let host = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    let holds = Arc::new(FakeDeviceHolds::default());
    host.backend.fail_power("boot", "unavailable");
    let path = staged(&host);
    assert_eq!(
        step(
            pinned(&host, &holds)
                .restart_with_build(&path, APP, &Map::new())
                .await
        ),
        BuildRestartStep::Restart
    );
    // Asked to start once, not again.
    assert_eq!(
        host.backend.power(),
        ["shutdown FAKE-IPHONE", "boot FAKE-IPHONE"]
    );
    assert_eq!(installs(&host), 0);
}

/// A lease that ends after it answered once: the hold is lost while the person thinks.
struct EndsWhileAsked(std::sync::atomic::AtomicBool);

#[async_trait::async_trait]
impl DeviceHolds for EndsWhileAsked {
    async fn agent_call(&self, _: &str) -> Result<(), String> {
        if self.0.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return Err("The device is in use by Someone.".into());
        }
        Ok(())
    }

    async fn release(&self, _: &str) -> bool {
        false
    }
}

#[tokio::test]
async fn a_hold_that_ends_during_the_question_restarts_nothing_and_says_so() {
    let host = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    let path = staged(&host);
    let session = ToolSession::new(
        host.host.clone(),
        tether_core::host::AgentClient::new("Fleet agent"),
    )
    .pin_virtual_device(PHONE.to_owned(), Arc::new(EndsWhileAsked(false.into())));
    let failure = session
        .restart_with_build(&path, APP, &Map::new())
        .await
        .unwrap_err();
    assert_eq!(host.approvals.asked_titles().len(), 1);
    assert_eq!(failure.step, BuildRestartStep::Restart);
    assert!(matches!(failure.failure, ToolFailure::Denied(_)));
    assert!(!failure.changed);
    assert!(host.backend.power().is_empty());
}

#[tokio::test]
async fn a_failed_install_is_named_after_one_restart() {
    let host = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    let holds = Arc::new(FakeDeviceHolds::default());
    host.phone()
        .set_install_failure(Some(DeviceError::OperationFailed("no space left".into())));
    let path = staged(&host);
    assert_eq!(
        step(
            pinned(&host, &holds)
                .restart_with_build(&path, APP, &Map::new())
                .await
        ),
        BuildRestartStep::Install
    );
    assert_eq!(host.backend.power().len(), 2);
    assert_eq!(clears(&host), 0);
}

#[tokio::test]
async fn a_failed_clear_is_named_and_the_app_is_not_launched() {
    let host = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    let holds = Arc::new(FakeDeviceHolds::default());
    let path = staged(&host);
    // The build installs another app than the one the hub named.
    let other = "com.example.other";
    assert_eq!(
        step(
            pinned(&host, &holds)
                .restart_with_build(&path, other, &Map::new())
                .await
        ),
        BuildRestartStep::Clear
    );
    assert_eq!(installs(&host), 1);
    assert!(
        !host
            .phone()
            .events()
            .iter()
            .any(|event| matches!(event, FakeEvent::Launch(_)))
    );
}

#[tokio::test]
async fn a_hold_taken_over_during_the_restart_stops_before_the_install() {
    let host = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    let holds = Arc::new(FakeDeviceHolds::default());
    let gate = host.backend.hold_boots();
    let path = staged(&host);
    let session = pinned(&host, &holds);
    let settings = Map::new();
    let run = session.restart_with_build(&path, APP, &settings);
    let take_over = async {
        while host.backend.power().len() < 2 {
            tokio::task::yield_now().await;
        }
        holds.hold_for_person(PHONE);
        gate.add_permits(1);
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(run, take_over)
    })
    .await
    .unwrap();
    let failure = result.unwrap_err();
    assert_eq!(failure.step, BuildRestartStep::Install);
    assert!(matches!(failure.failure, ToolFailure::Denied(_)));
    assert_eq!(installs(&host), 0);
    assert_eq!(clears(&host), 0);
}

#[tokio::test]
async fn a_start_the_mac_would_refuse_is_refused_before_anyone_is_asked() {
    let host = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    let holds = Arc::new(FakeDeviceHolds::default());
    *holds.refused_checks.lock().unwrap() = Some("Not now.".into());
    let path = staged(&host);
    let failure = pinned(&host, &holds)
        .restart_with_build(&path, APP, &Map::new())
        .await
        .unwrap_err();
    assert_eq!(failure.step, BuildRestartStep::Turn);
    assert!(!failure.changed);
    assert!(host.approvals.asked_titles().is_empty());
    assert!(host.backend.power().is_empty());
    // Only a check: no turn was taken, so none is left to end.
    assert_eq!(*holds.starts.lock().unwrap(), [("check", PHONE.to_owned())]);
}

#[tokio::test]
async fn a_turn_refused_after_the_question_restarts_nothing_and_says_so() {
    let host = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    let holds = Arc::new(FakeDeviceHolds::default());
    *holds.refuse_starts.lock().unwrap() = Some("Another device is starting.".into());
    let path = staged(&host);
    let failure = pinned(&host, &holds)
        .restart_with_build(&path, APP, &Map::new())
        .await
        .unwrap_err();
    assert_eq!(failure.step, BuildRestartStep::Turn);
    assert!(!failure.changed, "the device was not touched");
    assert_eq!(host.approvals.asked_titles().len(), 1);
    assert!(host.backend.power().is_empty());
    assert_eq!(installs(&host), 0);
}

#[tokio::test]
async fn a_decline_changes_nothing_and_a_failed_step_does() {
    let host = Harness::new(vec![Some(ApprovalDecision::Deny)]);
    let holds = Arc::new(FakeDeviceHolds::default());
    let path = staged(&host);
    let failure = pinned(&host, &holds)
        .restart_with_build(&path, APP, &Map::new())
        .await
        .unwrap_err();
    assert_eq!(failure.step, BuildRestartStep::Approval);
    assert!(!failure.changed);

    let host = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    host.backend.fail_power("boot", "unavailable");
    let path = staged(&host);
    let failure = pinned(&host, &holds)
        .restart_with_build(&path, APP, &Map::new())
        .await
        .unwrap_err();
    assert_eq!(failure.step, BuildRestartStep::Restart);
    assert!(failure.changed, "the device was shut down");
}

#[tokio::test(start_paused = true)]
async fn a_failed_install_says_whether_the_device_may_still_work_on_it() {
    let refused = DeviceError::OperationFailed("no space left".into());
    let late = DeviceError::TimedOut("the install".into());
    for (takes, failure, end) in [
        (Duration::ZERO, Some(refused), DeviceEnd::Known),
        (Duration::ZERO, Some(late), DeviceEnd::TimedOut),
        // Cut off at the limit of the install step.
        (Duration::from_secs(600), None, DeviceEnd::Stopped),
    ] {
        let host = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
        let holds = Arc::new(FakeDeviceHolds::default());
        host.phone().set_install_time(takes);
        host.phone().set_install_failure(failure);
        let path = staged(&host);
        let failed = pinned(&host, &holds)
            .restart_with_build(&path, APP, &Map::new())
            .await
            .unwrap_err();
        assert_eq!(failed.step, BuildRestartStep::Install);
        assert!(failed.changed);
        assert_eq!(failed.end, end);
    }
}

#[tokio::test]
async fn a_cancel_during_the_restart_never_reaches_the_install() {
    let host = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    let holds = Arc::new(FakeDeviceHolds::default());
    let gate = host.backend.hold_boots();
    let path = staged(&host);
    let session = pinned(&host, &holds);
    let cancel = tokio_util::sync::CancellationToken::new();
    let settings = Map::new();
    let run = tether_core::device::with_cancellation(
        cancel.clone(),
        session.restart_with_build(&path, APP, &settings),
    );
    let cancelling = async {
        while host.backend.power().len() < 2 {
            tokio::task::yield_now().await;
        }
        cancel.cancel();
        gate.add_permits(1);
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(run, cancelling)
    })
    .await
    .unwrap();
    let failed = result.unwrap_err();
    assert!(failed.changed);
    assert_eq!(installs(&host), 0);
    // Only a restart that was itself cut off may still go on.
    let cut_off = failed.step == BuildRestartStep::Restart;
    assert_eq!(failed.end == DeviceEnd::Stopped, cut_off);
}

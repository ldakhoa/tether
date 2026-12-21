//! A queued operation belongs to the session that requested it, even if another agent
//! takes the same device before a pending approval or recording finishes.
mod common;

use common::*;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tether_core::device::with_cancellation;
use tether_core::device_holds::DeviceHolds;
use tether_core::device_holds::fake::FakeDeviceHolds;
use tether_core::host::{ApprovalDecision, ApprovalProvider, ApprovalRequest};
use tether_core::network::NetworkHost;
use tether_core::network::fake::FakeNetworkHost;

use tether_core::host::{AgentClient, RecordingService};
use tether_core::model::Recording;
use tether_core::tools::remote::RemoteTools;
use tokio::sync::Notify;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

const PHONE: &str = "FAKE-IPHONE";
fn phone() -> serde_json::Value {
    json!({"device": PHONE})
}

// The first start pauses before the service reserves a movie, equivalent to a
// delayed Swift callback or session acquisition in RecordingAdapter.
#[derive(Default)]
struct PausedRecorder {
    active: FakeRecorder,
    calls: AtomicUsize,
    entered: Notify,
    resume: Notify,
}

#[async_trait::async_trait]
impl RecordingService for PausedRecorder {
    async fn start_recording(&self, id: &str, path: Option<PathBuf>) -> Result<Recording, String> {
        assert_eq!(id, PHONE);
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            self.entered.notify_one();
            self.resume.notified().await;
        }
        self.active.start_recording(id, path).await
    }
    async fn stop_recording(&self, id: &str) -> Result<PathBuf, String> {
        assert_eq!(id, PHONE);
        self.active.stop_recording(id).await
    }
    async fn recording_status(&self, id: &str) -> Result<bool, String> {
        assert_eq!(id, PHONE);
        Ok(self.active.recording.lock().unwrap().is_some())
    }
}

#[tokio::test]
async fn a_queued_agent_stop_cannot_take_the_next_holders_movie() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let recorder = Arc::new(PausedRecorder::default());
    let h = Harness::with(vec![], |t| {
        t.holds = Some(holds.clone());
        t.recording = Some(recorder.clone());
    });
    h.session.keep_to_device_holds();
    let token = CancellationToken::new();
    let first = with_cancellation(
        token.clone(),
        h.call(
            "start_recording",
            json!({"device":PHONE,"path":"/tmp/agent.mov"}),
        ),
    );
    tokio::pin!(first);
    tokio::select! {
        _ = recorder.entered.notified() => {},
        _ = &mut first => panic!("first was not paused"),
    }
    token.cancel();
    assert!(first.await.err().unwrap().to_string().contains("Cancelled"));

    // This stop is admitted before the takeover and is now behind the cancelled start.
    let stop = h.call("stop_recording", phone());
    tokio::pin!(stop);
    assert!(timeout(Duration::from_millis(25), &mut stop).await.is_err());

    assert!(holds.running.lock().unwrap().is_empty());
    assert!(holds.release(PHONE).await);
    holds.hold_for_person(PHONE);
    holds.stops_at_once.store(true, Ordering::SeqCst);
    let refused = h.call("stop_recording", phone()).await.err().unwrap();
    assert!(refused.to_string().contains("in use"));

    // Same Rust runner a browser uses after the remote host admits its call.
    let person = RemoteTools::new(h.host.clone());
    let started = person
        .call(
            AgentClient::new("Person"),
            PHONE,
            "start_recording",
            "{}",
            Duration::from_secs(1),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(!started.is_error);
    assert_eq!(started.joined_text(), "Recording Fake iPhone.");
    recorder.resume.notify_one();
    // The agent's first start loses to the person's recording, which is already up.
    let denied = timeout(Duration::from_secs(1), stop)
        .await
        .unwrap()
        .err()
        .unwrap();
    assert!(denied.to_string().contains("session"), "{denied}");
    assert!(!denied.to_string().contains(".mov"));
    assert!(recorder.active.recording.lock().unwrap().is_some());
    assert_eq!(recorder.calls.load(Ordering::SeqCst), 2);
    assert!(holds.running.lock().unwrap().is_empty());
}

#[tokio::test]
async fn cancellation_before_unlock_never_dispatches_a_start_or_stop() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let recorder = Arc::new(FakeRecorder::default());
    let h = Harness::with(vec![], |t| {
        t.holds = Some(holds.clone());
        t.recording = Some(recorder.clone());
    });
    h.session.keep_to_device_holds();
    for tool in ["start_recording", "stop_recording"] {
        if tool == "stop_recording" {
            recorder.start_recording(PHONE, None).await.unwrap();
        }
        for _ in 0..48 {
            let turn = h.host.locks.work_turn(PHONE, "recording").await;
            let token = CancellationToken::new();
            let queued = with_cancellation(token.clone(), h.call(tool, phone()));
            tokio::pin!(queued);
            tokio::select! {
                biased;
                _ = &mut queued => panic!("the recording turn is still held"),
                () = tokio::task::yield_now() => {}
            }
            // Cancel before unlock. Both are ready at the next poll of the call.
            token.cancel();
            drop(turn);
            assert!(queued.await.is_err());
            let _done = h.host.locks.work_turn(PHONE, "recording").await;
            assert_eq!(
                recorder.recording.lock().unwrap().is_some(),
                tool == "stop_recording"
            );
            assert!(holds.running.lock().unwrap().is_empty());
        }
    }
}

#[tokio::test]
async fn a_queued_start_cannot_follow_the_same_agent_into_its_next_hold() {
    for batch in [false, true] {
        let holds = Arc::new(FakeDeviceHolds::default());
        let recorder = Arc::new(FakeRecorder::default());
        let h = Harness::with(vec![], |t| {
            t.holds = Some(holds.clone());
            t.recording = Some(recorder.clone());
        });
        h.session.keep_to_device_holds();
        let screen = h
            .text(
                "describe_ui",
                json!({"device":PHONE, "refs":true, "interactive_only":true}),
            )
            .await;
        assert!(screen.contains("@e1"), "{screen}");
        let turn = h.host.locks.work_turn(PHONE, "recording").await;
        let (tool, args) = if batch {
            (
                "batch",
                json!({"device": PHONE, "steps": [{"tool":"start_recording"}]}),
            )
        } else {
            ("start_recording", phone())
        };
        let queued = h.call(tool, args);
        tokio::pin!(queued);
        assert!(
            timeout(Duration::from_millis(25), &mut queued)
                .await
                .is_err()
        );
        assert!(holds.release(PHONE).await);
        holds.agent_call(PHONE).await.unwrap();
        drop(turn);
        match timeout(Duration::from_secs(1), queued).await.unwrap() {
            Ok(output) => assert!(batch && output.is_error, "{}", output.joined_text()),
            Err(error) => assert!(error.to_string().contains("session"), "{error}"),
        }
        assert!(recorder.recording.lock().unwrap().is_none());
        assert!(holds.running.lock().unwrap().is_empty());
        let old = h
            .call("tap", json!({"device":PHONE,"ref":"@e1"}))
            .await
            .unwrap_err()
            .to_string();
        assert!(old.starts_with("stale_ref:"), "{old}");
        assert!(h.phone().touches().is_empty());
    }
}

#[derive(Default)]
struct Ask {
    asked: Notify,
    answer: Notify,
}
#[async_trait::async_trait]
impl ApprovalProvider for Ask {
    async fn decide(&self, request: ApprovalRequest) -> ApprovalDecision {
        assert_eq!(request.device_id.as_deref(), Some(PHONE));
        assert_eq!(request.tool, "network_start");
        self.asked.notify_one();
        self.answer.notified().await;
        ApprovalDecision::AllowForSession
    }
}

#[tokio::test]
async fn approval_after_takeover_cannot_start_or_adopt_a_persons_capture() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let network = Arc::new(FakeNetworkHost::default());
    let approval = Arc::new(Ask::default());
    let h = Harness::with(vec![], |t| {
        t.holds = Some(holds.clone());
        t.network = Some(network.clone());
        t.approvals = approval.clone();
    });
    h.session.keep_to_device_holds();
    let pending = h.call("network_start", phone());
    tokio::pin!(pending);
    tokio::select! {
        _ = approval.asked.notified() => {},
        _ = &mut pending => panic!("approval did not wait"),
    }
    assert!(network.calls().is_empty());
    assert!(holds.release(PHONE).await);
    holds.hold_for_person(PHONE);
    holds.stops_at_once.store(true, Ordering::SeqCst);
    let person = RemoteTools::new(h.host.clone()).with_network_capture(true);
    let started = person
        .call(
            AgentClient::new("Person"),
            PHONE,
            "network_start",
            "{}",
            Duration::from_secs(1),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(!started.is_error);
    assert!(network.status(PHONE).await.unwrap().is_capturing);
    assert!(holds.running.lock().unwrap().is_empty());
    approval.answer.notify_one();
    assert!(pending.await.is_err());
    let starts = network
        .calls()
        .iter()
        .filter(|s| s.starts_with("start "))
        .count();
    assert_eq!(starts, 1);
    assert!(holds.running.lock().unwrap().is_empty());
    assert!(network.status(PHONE).await.unwrap().is_capturing);
}

#[tokio::test]
async fn late_approval_does_not_reclaim_a_released_device() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let network = Arc::new(FakeNetworkHost::default());
    let approval = Arc::new(Ask::default());
    let h = Harness::with(vec![], |t| {
        t.holds = Some(holds.clone());
        t.network = Some(network.clone());
        t.approvals = approval.clone();
    });
    h.session.keep_to_device_holds();
    let pending = h.call("network_start", phone());
    tokio::pin!(pending);
    tokio::select! {
        _ = approval.asked.notified() => {},
        _ = &mut pending => panic!("approval did not wait"),
    }
    assert!(holds.release(PHONE).await);
    approval.answer.notify_one();
    assert!(pending.await.is_err());
    assert!(!holds.held_by_agents.lock().unwrap().contains(PHONE));
    assert!(network.calls().is_empty());
}

#[tokio::test]
async fn a_batch_approved_after_release_cannot_reclaim_the_device_or_tap() {
    let holds = Arc::new(FakeDeviceHolds::default());
    let network = Arc::new(FakeNetworkHost::default());
    let approval = Arc::new(Ask::default());
    let h = Harness::with(vec![], |t| {
        t.holds = Some(holds.clone());
        t.network = Some(network.clone());
        t.approvals = approval.clone();
    });
    h.session.keep_to_device_holds();
    let pending = h.call(
        "batch",
        json!({"device":PHONE,"steps":[
            {"tool":"network_start"}, {"tool":"tap","x":20,"y":30}
        ]}),
    );
    tokio::pin!(pending);
    tokio::select! {
        _ = approval.asked.notified() => {},
        result = &mut pending => panic!("approval did not wait: {result:?}"),
    }
    assert!(holds.release(PHONE).await);
    approval.answer.notify_one();
    let out = pending.await.unwrap();
    assert!(out.is_error);
    assert!(!holds.held_by_agents.lock().unwrap().contains(PHONE));
    assert!(network.calls().is_empty());
    assert!(h.phone().touches().is_empty());
    assert!(
        out.joined_text()
            .contains("Stopped before step 1 of 2 (network_start)"),
        "{}",
        out.joined_text()
    );
}

#[tokio::test]
async fn input_in_a_queued_batch_belongs_to_the_session_that_admitted_its_recording() {
    for renewed in [false, true] {
        let holds = Arc::new(FakeDeviceHolds::default());
        let recorder = Arc::new(FakeRecorder::default());
        let h = Harness::with(vec![], |t| {
            t.holds = Some(holds.clone());
            t.recording = Some(recorder.clone());
        });
        h.session.keep_to_device_holds();
        let turn = h.host.locks.lock(PHONE).await;
        let queued = h.call(
            "batch",
            json!({"device":PHONE,"steps":[
                {"tool":"tap","x":20,"y":30}, {"tool":"start_recording"}
            ]}),
        );
        tokio::pin!(queued);
        tokio::select! {
            biased;
            result = &mut queued => panic!("the device turn is still held: {result:?}"),
            () = tokio::task::yield_now() => {}
        }
        assert!(holds.held_by_agents.lock().unwrap().contains(PHONE));
        if renewed {
            assert!(holds.release(PHONE).await);
            holds.agent_call(PHONE).await.unwrap();
        }
        drop(turn);
        let out = queued.await.unwrap();
        assert_eq!(out.is_error, renewed, "{}", out.joined_text());
        assert_eq!(h.phone().touches().is_empty(), renewed);
        assert_eq!(recorder.recording.lock().unwrap().is_none(), renewed);
        if renewed {
            assert!(
                out.joined_text()
                    .contains("Stopped before step 1 of 2 (tap)"),
                "{}",
                out.joined_text()
            );
        }
    }
}

/// The Swift service can finish a start after the browser has stopped waiting. Ending
/// the call's work ticket early would let another session use the device in that gap.
#[tokio::test(start_paused = true)]
async fn a_timed_out_browser_start_still_waits_for_the_recorder() {
    let recorder = Arc::new(PausedRecorder::default());
    let h = Harness::with(vec![], |t| t.recording = Some(recorder.clone()));
    let tools = RemoteTools::new(h.host.clone());
    let cancel = CancellationToken::new();
    let receipt = Arc::new(tether_core::tools::remote::RemoteWork::default());
    let call = tools.call_tracking(
        AgentClient::new("Person"),
        PHONE,
        "start_recording",
        "{}",
        Duration::from_secs(1),
        cancel.clone(),
        receipt.clone(),
    );
    tokio::pin!(call);
    tokio::select! {
        _ = recorder.entered.notified() => {},
        _ = &mut call => panic!("the start did not reach the recorder"),
    }
    tokio::time::advance(Duration::from_secs(2)).await;
    assert!(
        timeout(Duration::from_millis(10), &mut call).await.is_err(),
        "the browser returned its work ticket before the recorder answered"
    );
    assert!(cancel.is_cancelled());
    recorder.resume.notify_one();
    let result = timeout(Duration::from_secs(1), call).await.unwrap();
    assert!(result.is_err());
    assert_eq!(
        receipt.recording().as_deref(),
        Some("/tmp/Fake Recording.mov")
    );
    assert_eq!(recorder.calls.load(Ordering::SeqCst), 1);
    assert!(recorder.active.recording.lock().unwrap().is_some());
}

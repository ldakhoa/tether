//! An agent's starts and stops of work that runs on after its call (a recording, a network
//! capture, a rolling frame buffer), each seen through with its report to the agents' session on
//! the device ([`WorkPermit`]), even when the call is cancelled.
//!
//! The device's side of a start or a stop runs in Swift, and dropping the Rust future that waits
//! for it does not stop it. A task of its own reserves the current session, dispatches the work and
//! reports its result on that same ticket. A cancelled caller stops waiting. The next holder
//! cannot use the device while the operation or its cleanup is outstanding.
//!
//! Each unit holds the device's turn for its kind of work ([`DeviceLocks::work_turn`]) from
//! before the start or stop until its report is in. The agents' starts and stops of one kind on a
//! device, with their reports, so happen one at a time once approved, and a
//! stop's report never takes off what a later start left running.
//!
//! [`DeviceLocks::work_turn`]: super::locks::DeviceLocks::work_turn

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use super::exec::CallReport;
use super::session::unless_cancelled;
use super::{ToolFailure, ToolHost, ToolOutput};
use crate::ax_refs::RefOwner;
use crate::device::current_cancellation;
use crate::device_holds::{LeftRunning, WorkChange, WorkPermit};
use crate::host::RecordingService;
use crate::model::Recording;

/// The kinds of work, for [`DeviceLocks::work_turn`](super::locks::DeviceLocks::work_turn).
pub(super) const RECORDING: &str = "recording";
pub(super) const NETWORK_CAPTURE: &str = "network capture";
pub(super) const ROLLING_BUFFER: &str = "rolling buffer";

pub(super) const SESSION_ENDED: &str =
    "Your session on the device ended before the call could run.";

/// Recheck the original grant. A fresh agent call would claim a released device.
/// A permit may reserve a ticket to check the hold. Return it even if the
/// caller disappears during the check. Actual operations take their own tickets.
pub(super) async fn still_held(
    permit: &Arc<dyn WorkPermit>,
) -> Result<Result<(), String>, ToolFailure> {
    let permit = permit.clone();
    let check = tokio::spawn(async move { permit.renew().await });
    unless_cancelled(check)
        .await?
        .map_err(|_| ToolFailure::Failed("Could not confirm the device session.".into()))
}

/// The network capture the agents last started or took over with `network_start` on each
/// device, by its id ([`crate::network::NetworkCaptureStatus::capture_id`]). It is the capture
/// their session stops when it ends, so it is the only one whose conditions an agent may set:
/// conditions on any other capture would outlive the session. Written under the network turn.
#[derive(Default)]
pub(crate) struct AgentCaptures(Mutex<HashMap<String, Option<u64>>>);

impl AgentCaptures {
    fn locked(&self) -> std::sync::MutexGuard<'_, HashMap<String, Option<u64>>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(super) fn started(&self, device_id: &str, capture: Option<u64>) {
        self.locked().insert(device_id.to_owned(), capture);
    }

    pub(super) fn stopped(&self, device_id: &str) {
        self.locked().remove(device_id);
    }

    /// Whether `capture`, running on the device, is the agents'. From a host that cannot tell
    /// captures apart (no ids), any capture the agents started and have not stopped is.
    pub(super) fn owns(&self, device_id: &str, capture: Option<u64>) -> bool {
        self.locked().get(device_id) == Some(&capture)
    }
}

/// Take the per-kind turn before asking for a ticket. A call that was waiting for an earlier
/// start must not run if the device was handed over meanwhile. Once dispatched, the operation
/// and its report outlive the caller, and the turn lasts through the report.
pub(super) async fn seen_through<T: Send + 'static>(
    host: &ToolHost,
    holds: &Arc<dyn WorkPermit>,
    device_id: &str,
    work: &'static str,
    unit: impl Future<Output = (T, WorkChange)> + Send + 'static,
) -> Result<(T, bool), ToolFailure> {
    let cancelled = current_cancellation().unwrap_or_default();
    if cancelled.is_cancelled() {
        return Err(ToolFailure::Cancelled);
    }
    let turn = unless_cancelled(host.locks.work_turn(device_id, work)).await?;
    let permit = holds.clone();
    let refs = host.ax_refs.clone();
    let device = device_id.to_owned();
    // The caller may be dropped while Swift is reserving the work, even if no explicit
    // cancellation was sent. Return the ticket without dispatch in that case.
    let token = cancelled.child_token();
    let _on_drop = token.clone().drop_guard();
    let mut task = tokio::spawn(async move {
        let _turn = turn;
        let Some(ticket) = permit.begin().await else {
            // Only the local agents hold work permits. A refusal after the per-kind wait
            // retires their refs just as a refusal at the start of the call does.
            refs.forget(&device, &RefOwner::Agents);
            return Err(ToolFailure::Denied(SESSION_ENDED.into()));
        };
        if token.is_cancelled() {
            ticket.finish(WorkChange::Unchanged).await;
            return Err(ToolFailure::Cancelled);
        }
        let (outcome, report) = unit.await;
        let runs_on = ticket.finish(report).await;
        Ok((outcome, runs_on))
    });
    tokio::select! {
        biased;
        answer = &mut task => answer.map_err(|_| ToolFailure::Failed("The task ended without an answer.".into()))?,
        // Dropping the JoinHandle detaches the task. It never aborts a dispatched action.
        () = cancelled.cancelled() => Err(ToolFailure::Cancelled),
    }
}

/// Returns the start's outcome and whether the work can stay with the agents.
pub(super) async fn start<T: Send + 'static>(
    host: &ToolHost,
    holds: &Arc<dyn WorkPermit>,
    device_id: &str,
    work: &'static str,
    start: impl Future<Output = (T, Option<LeftRunning>)> + Send + 'static,
) -> Result<(T, bool), ToolFailure> {
    seen_through(host, holds, device_id, work, async move {
        let (outcome, started) = start.await;
        (
            outcome,
            started.map_or(WorkChange::Unchanged, WorkChange::Started),
        )
    })
    .await
}

/// Only a successful stop takes the corresponding cleanup off the session.
pub(super) async fn stop<T: Send + 'static>(
    host: &ToolHost,
    holds: &Arc<dyn WorkPermit>,
    device_id: &str,
    work: &'static str,
    stop: impl Future<Output = (T, Option<LeftRunning>)> + Send + 'static,
) -> Result<T, ToolFailure> {
    let (outcome, _) = seen_through(host, holds, device_id, work, async move {
        let (outcome, stopped) = stop.await;
        (
            outcome,
            stopped.map_or(WorkChange::Unchanged, WorkChange::Stopped),
        )
    })
    .await?;
    Ok(outcome)
}

/// Starts recording the device for a call, the agents' when it keeps to `holds` (see [`start`]).
/// Returns the start's outcome and whether the recording runs on.
pub(super) async fn start_recording(
    host: &ToolHost,
    service: &Arc<dyn RecordingService>,
    holds: Option<&Arc<dyn WorkPermit>>,
    device_id: &str,
    path: Option<PathBuf>,
    write_index: bool,
) -> Result<(Result<Recording, String>, bool), ToolFailure> {
    let Some(holds) = holds else {
        let started = service.start_recording_with_index(device_id, path, write_index);
        return Ok((started.await, true));
    };
    let (recorder, id) = (service.clone(), device_id.to_owned());
    let recording = async move {
        let started = recorder
            .start_recording_with_index(&id, path, write_index)
            .await;
        let left = started
            .as_ref()
            .ok()
            .map(|recording| LeftRunning::Recording {
                path: recording.path.clone(),
            });
        (started, left)
    };
    start(host, holds, device_id, RECORDING, recording).await
}

/// Stops recording the device for a call, the agents' when it keeps to `holds` (see [`stop`]).
/// Returns the movie and its index, if it wrote one.
pub(super) async fn stop_recording(
    host: &ToolHost,
    service: &Arc<dyn RecordingService>,
    holds: Option<&Arc<dyn WorkPermit>>,
    device_id: &str,
) -> Result<Result<(PathBuf, Option<PathBuf>), String>, ToolFailure> {
    let Some(holds) = holds else {
        return Ok(service.stop_recording_with_index(device_id).await);
    };
    let (recorder, id) = (service.clone(), device_id.to_owned());
    let stopping = async move {
        let stopped = recorder.stop_recording_with_index(&id).await;
        let work = stopped
            .as_ref()
            .ok()
            .map(|(path, _)| LeftRunning::Recording {
                path: path.to_string_lossy().into_owned(),
            });
        (stopped, work)
    };
    stop(host, holds, device_id, RECORDING, stopping).await
}

/// The answer to a start whose session ended before it returned. Cleanup can still fail: all we
/// know is that the Mac has taken responsibility for stopping it.
///
/// Nothing in it was read from the device, so `report` notes that the session's end refused the
/// call. Without that, a start that took a second or more would only say that its outcome is not
/// shown, and not that the Mac stops what it started.
pub(super) fn cleanup_pending(report: &CallReport, what: &str, device_name: &str) -> ToolOutput {
    ToolOutput::text(report.refuse(format!(
        "{what} on {device_name} is scheduled to stop because your session on the device had ended."
    )))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::device::{DeviceRegistry, with_cancellation};
    use crate::device_holds::{DeviceHolds, fake::FakeDeviceHolds};
    use crate::host::{ApprovalDecision, FixedApprovals, NoObserver};

    fn host() -> ToolHost {
        ToolHost::new(
            DeviceRegistry::new(Vec::new()),
            Arc::new(FixedApprovals(ApprovalDecision::Deny)),
            Arc::new(NoObserver),
        )
    }

    /// A start or stop of a rolling buffer that notes in `ran` that it ran.
    fn noted(ran: &Arc<AtomicBool>) -> impl Future<Output = ((), Option<LeftRunning>)> + use<> {
        let ran = ran.clone();
        async move {
            ran.store(true, Ordering::SeqCst);
            ((), Some(LeftRunning::RollingBuffer))
        }
    }

    #[tokio::test]
    async fn a_call_cancelled_before_it_starts_or_stops_does_neither() {
        let host = host();
        let fake = Arc::new(FakeDeviceHolds::default());
        let holds = fake.clone().claim_work("FAKE-IPHONE").await.unwrap();
        // The turn is free, so only the check of the call's token keeps the unit from running:
        // waiting for the turn alone picks either way.
        for _ in 0..32 {
            let (token, ran) = (CancellationToken::new(), Arc::new(AtomicBool::new(false)));
            token.cancel();
            let started = start(&host, &holds, "FAKE-IPHONE", ROLLING_BUFFER, noted(&ran));
            let started = with_cancellation(token.clone(), started).await;
            assert!(matches!(started, Err(ToolFailure::Cancelled)));
            let stopped = stop(&host, &holds, "FAKE-IPHONE", ROLLING_BUFFER, noted(&ran));
            let stopped = with_cancellation(token, stopped).await;
            assert!(matches!(stopped, Err(ToolFailure::Cancelled)));
            tokio::task::yield_now().await;
            assert!(!ran.load(Ordering::SeqCst));
        }
        assert!(fake.running.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_call_cancelled_while_it_waits_for_the_turn_starts_nothing() {
        let host = Arc::new(host());
        let fake = Arc::new(FakeDeviceHolds::default());
        let holds = fake.clone().claim_work("FAKE-IPHONE").await.unwrap();
        let turn = host.locks.work_turn("FAKE-IPHONE", ROLLING_BUFFER).await;
        let (token, ran) = (CancellationToken::new(), Arc::new(AtomicBool::new(false)));
        let (waiting, unit) = (host.clone(), noted(&ran));
        let call = tokio::spawn(with_cancellation(token.clone(), async move {
            start(&waiting, &holds, "FAKE-IPHONE", ROLLING_BUFFER, unit).await
        }));
        tokio::time::sleep(Duration::from_millis(20)).await;
        token.cancel();
        let started = tokio::time::timeout(Duration::from_secs(1), call).await;
        assert!(matches!(started, Ok(Ok(Err(ToolFailure::Cancelled)))));
        drop(turn);
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!ran.load(Ordering::SeqCst));
        assert!(fake.running.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn leaving_while_the_ticket_is_on_its_way_returns_it_without_dispatch() {
        use crate::device_holds::AgentWork;
        use tokio::sync::Notify;
        struct Gate {
            entered: Notify,
            ready: Notify,
            returned: Arc<AtomicBool>,
        }
        struct Ticket(Arc<AtomicBool>);
        #[async_trait::async_trait]
        impl WorkPermit for Gate {
            async fn begin(&self) -> Option<Box<dyn AgentWork>> {
                self.entered.notify_one();
                self.ready.notified().await;
                Some(Box::new(Ticket(self.returned.clone())))
            }
        }
        #[async_trait::async_trait]
        impl AgentWork for Ticket {
            async fn finish(self: Box<Self>, change: WorkChange) -> bool {
                assert!(matches!(change, WorkChange::Unchanged));
                assert!(!self.0.swap(true, Ordering::SeqCst));
                true
            }
        }
        for (drop_caller, check_only) in
            [(true, false), (false, false), (true, true), (false, true)]
        {
            let host = Arc::new(host());
            let gate = Arc::new(Gate {
                entered: Notify::new(),
                ready: Notify::new(),
                returned: Arc::new(AtomicBool::new(false)),
            });
            let (token, ran) = (CancellationToken::new(), Arc::new(AtomicBool::new(false)));
            let (waiting, unit) = (host.clone(), noted(&ran));
            let permit: Arc<dyn WorkPermit> = gate.clone();
            let call = tokio::spawn(with_cancellation(token.clone(), async move {
                if check_only {
                    still_held(&permit).await.map(|_| ())
                } else {
                    start(&waiting, &permit, "FAKE-IPHONE", ROLLING_BUFFER, unit)
                        .await
                        .map(|_| ())
                }
            }));
            tokio::time::timeout(Duration::from_secs(2), gate.entered.notified())
                .await
                .unwrap();
            if drop_caller {
                call.abort();
                assert!(call.await.unwrap_err().is_cancelled());
                assert!(!token.is_cancelled());
            } else {
                token.cancel();
                assert!(matches!(call.await, Ok(Err(ToolFailure::Cancelled))));
            }
            gate.ready.notify_one();
            tokio::time::timeout(Duration::from_secs(2), async {
                if check_only {
                    // A check returns a ticket without taking the operation's turn.
                    while !gate.returned.load(Ordering::SeqCst) {
                        tokio::task::yield_now().await;
                    }
                } else {
                    let _turn = host.locks.work_turn("FAKE-IPHONE", ROLLING_BUFFER).await;
                }
            })
            .await
            .unwrap();
            assert!(!ran.load(Ordering::SeqCst));
            assert!(gate.returned.load(Ordering::SeqCst));
        }
    }

    #[tokio::test]
    async fn a_call_cancelled_after_its_start_began_answers_at_once_and_the_start_is_reported() {
        let host = host();
        let fake = Arc::new(FakeDeviceHolds::default());
        let holds = fake.clone().claim_work("FAKE-IPHONE").await.unwrap();
        let token = CancellationToken::new();
        let slow = async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            ((), Some(LeftRunning::RollingBuffer))
        };
        let canceller = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            canceller.cancel();
        });
        let call = start(&host, &holds, "FAKE-IPHONE", ROLLING_BUFFER, slow);
        let call = with_cancellation(token, call);
        let answered = tokio::time::timeout(Duration::from_millis(100), call).await;
        assert!(matches!(answered, Ok(Err(ToolFailure::Cancelled))));
        assert!(fake.running.lock().unwrap().is_empty());
        // The start goes on, and what it left running is the agents' session's.
        let _turn = host.locks.work_turn("FAKE-IPHONE", ROLLING_BUFFER).await;
        let left = fake.running.lock().unwrap().clone();
        let device = "FAKE-IPHONE".to_owned();
        assert_eq!(left, vec![("left", device, LeftRunning::RollingBuffer)]);
    }
}

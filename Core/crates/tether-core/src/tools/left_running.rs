//! An agent's starts and stops of work that runs on after its call (a recording, a network
//! capture, a rolling frame buffer), each seen through with its report to the agents' session on
//! the device ([`DeviceHolds`]), even when the call is cancelled.
//!
//! The device's side of a start or a stop runs in Swift, and dropping the Rust future that waits
//! for it does not stop it: the work comes up, or stops, anyway. So the start and its report of
//! what it left running ([`DeviceHolds::left_running`]), or the stop and its report of what it
//! stopped ([`DeviceHolds::stopped_running`]), run as one unit in a task of their own, and a
//! cancelled call only stops waiting for it. What a cancelled start brings up therefore stays with
//! the agents' session, which stops it when it ends; the agents can also stop it themselves.
//!
//! Each unit holds the device's turn for its kind of work ([`DeviceLocks::work_turn`]) from
//! before the start or stop until its report is in. The agents' starts and stops of one kind on a
//! device, with their reports, so happen one at a time in the order they were asked for, and a
//! stop's report never takes off what a later start left running.
//!
//! [`DeviceLocks::work_turn`]: super::locks::DeviceLocks::work_turn

use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use super::session::unless_cancelled;
use super::{ToolFailure, ToolHost};
use crate::device::current_cancellation;
use crate::device_holds::{DeviceHolds, LeftRunning};
use crate::host::RecordingService;
use crate::model::Recording;

/// The kinds of work, for [`DeviceLocks::work_turn`](super::locks::DeviceLocks::work_turn).
pub(super) const RECORDING: &str = "recording";
pub(super) const NETWORK_CAPTURE: &str = "network capture";
pub(super) const ROLLING_BUFFER: &str = "rolling buffer";

/// Runs `unit`, an agent's start or stop of `work` on the device with `device_id` together with
/// its report, in a task of its own that holds the device's turn for `work` until `unit` is over.
/// The call waits for that turn, and then for `unit`, unless it is cancelled: a call cancelled
/// before it has the turn starts or stops nothing, and one cancelled later answers `Cancelled`
/// at once while `unit` goes on to the end.
async fn seen_through<T: Send + 'static>(
    host: &ToolHost,
    device_id: &str,
    work: &'static str,
    unit: impl Future<Output = T> + Send + 'static,
) -> Result<T, ToolFailure> {
    let cancelled = current_cancellation().unwrap_or_default();
    if cancelled.is_cancelled() {
        return Err(ToolFailure::Cancelled);
    }
    let turn = unless_cancelled(host.locks.work_turn(device_id, work)).await?;
    let (answer, mut waiting) = tokio::sync::oneshot::channel();
    // The tools run on a Tokio runtime: the FFI's own, the daemon's or a test's.
    tokio::spawn(async move {
        let outcome = unit.await;
        drop(turn);
        // Nobody waits when the call was cancelled: what the unit did stays reported.
        let _ = answer.send(outcome);
    });
    tokio::select! {
        biased;
        answer = &mut waiting => {
            let ended = || ToolFailure::Failed("The task ended without an answer.".into());
            return answer.map_err(|_| ended());
        }
        () = cancelled.cancelled() => {}
    }
    // An outcome already there is still the call's answer.
    waiting.close();
    waiting.try_recv().map_err(|_| ToolFailure::Cancelled)
}

/// Runs `start` for an agent's call and tells `holds` what it left running on the device with
/// `device_id` (see [`seen_through`]). `start` gives the call's outcome and the work it left
/// running, if any.
///
/// Returns the outcome and whether the work runs on: `false` when the agents' session on the
/// device had ended by the time the work was up, so the Mac stopped it at once.
pub(super) async fn start<T: Send + 'static>(
    host: &ToolHost,
    holds: &Arc<dyn DeviceHolds>,
    device_id: &str,
    work: &'static str,
    start: impl Future<Output = (T, Option<LeftRunning>)> + Send + 'static,
) -> Result<(T, bool), ToolFailure> {
    let (holds, id) = (holds.clone(), device_id.to_owned());
    let unit = async move {
        let (outcome, left) = start.await;
        let runs_on = match left {
            Some(work) => holds.left_running(&id, work).await,
            None => true,
        };
        (outcome, runs_on)
    };
    seen_through(host, device_id, work, unit).await
}

/// Runs `stop` for an agent's call and tells `holds` what it stopped on the device with
/// `device_id` (see [`seen_through`]). `stop` gives the call's outcome and the work it stopped,
/// if it stopped any.
pub(super) async fn stop<T: Send + 'static>(
    host: &ToolHost,
    holds: &Arc<dyn DeviceHolds>,
    device_id: &str,
    work: &'static str,
    stop: impl Future<Output = (T, Option<LeftRunning>)> + Send + 'static,
) -> Result<T, ToolFailure> {
    let (holds, id) = (holds.clone(), device_id.to_owned());
    let unit = async move {
        let (outcome, stopped) = stop.await;
        if let Some(work) = stopped {
            holds.stopped_running(&id, work).await;
        }
        outcome
    };
    seen_through(host, device_id, work, unit).await
}

/// Starts recording the device for a call, the agents' when it keeps to `holds` (see [`start`]).
/// Returns the start's outcome and whether the recording runs on.
pub(super) async fn start_recording(
    host: &ToolHost,
    service: &Arc<dyn RecordingService>,
    holds: Option<&Arc<dyn DeviceHolds>>,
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
    holds: Option<&Arc<dyn DeviceHolds>>,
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

/// The answer to a start whose work the Mac stopped at once, `what` being "The recording" or the
/// like.
pub(super) fn stopped_at_once(what: &str, device_name: &str) -> String {
    format!(
        "{what} on {device_name} was stopped as soon as it started: your session on the device \
         had ended by then."
    )
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::device::{DeviceRegistry, with_cancellation};
    use crate::device_holds::fake::FakeDeviceHolds;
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
        let holds: Arc<dyn DeviceHolds> = fake.clone();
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
        let holds: Arc<dyn DeviceHolds> = fake.clone();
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
    async fn a_call_cancelled_after_its_start_began_answers_at_once_and_the_start_is_reported() {
        let host = host();
        let fake = Arc::new(FakeDeviceHolds::default());
        let holds: Arc<dyn DeviceHolds> = fake.clone();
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

//! Starts of work that runs on after an agent's call (a recording, a network capture, a rolling
//! frame buffer), seen through to the end even when the call is cancelled.
//!
//! The device's side of a start runs in Swift, and dropping the Rust future that waits for it
//! does not stop it: the work comes up anyway. So that it still reaches the agents' session on
//! the device ([`DeviceHolds::left_running`]), the start and that report run in a task of their
//! own, and a cancelled call only stops waiting for them. Work that comes up after its call
//! stopped waiting is stopped again at once: the agent was told the call was cancelled, never
//! that the work runs.

use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use super::ToolFailure;
use crate::device::current_cancellation;
use crate::device_holds::{DeviceHolds, LeftRunning};
use crate::host::RecordingService;
use crate::model::Recording;

/// Runs `start` for an agent's call and tells `holds` what it left running on the device with
/// `device_id`. `start` gives the call's outcome and the work it left running, if any. When the
/// call stopped waiting before the start was over, `stop` stops that work again (saying whether
/// it did); if it cannot, the work stays with the agents' session, which stops it when it ends.
///
/// Returns the outcome and whether the work runs on: `false` when the agents' session on the
/// device had ended by the time the work was up, so the Mac stopped it at once.
pub(super) async fn start<T, Start, Stop, Stopping>(
    holds: &Arc<dyn DeviceHolds>,
    device_id: &str,
    start: Start,
    stop: Stop,
) -> Result<(T, bool), ToolFailure>
where
    T: Send + 'static,
    Start: Future<Output = (T, Option<LeftRunning>)> + Send + 'static,
    Stop: FnOnce() -> Stopping + Send + 'static,
    Stopping: Future<Output = bool> + Send,
{
    let (answer, mut waiting) = tokio::sync::oneshot::channel();
    let holds = holds.clone();
    let device_id = device_id.to_owned();
    let task = async move {
        let (outcome, left) = start.await;
        let runs_on = match &left {
            Some(work) => holds.left_running(&device_id, work.clone()).await,
            None => true,
        };
        // Nobody waits for the outcome: the call was cancelled, or the agent went away.
        if answer.send((outcome, runs_on)).is_err()
            && let Some(work) = left
            && runs_on
            && stop().await
        {
            holds.stopped_running(&device_id, work).await;
        }
    };
    match tokio::runtime::Handle::try_current() {
        Ok(runtime) => drop(runtime.spawn(task)),
        // Without a runtime nothing drops the call before it is over either.
        Err(_) => task.await,
    }
    let cancelled = current_cancellation().unwrap_or_default();
    tokio::select! {
        biased;
        answer = &mut waiting => {
            let ended = || ToolFailure::Failed("The start ended without an answer.".into());
            return answer.map_err(|_| ended());
        }
        () = cancelled.cancelled() => {}
    }
    // An outcome already there is the call's answer, and its work stays with the session; any
    // later one finds nobody waiting, and the task stops its work.
    waiting.close();
    waiting.try_recv().map_err(|_| ToolFailure::Cancelled)
}

/// Starts recording the device for a call, the agents' when it keeps to `holds` (see [`start`]).
/// Returns the start's outcome and whether the recording runs on.
pub(super) async fn start_recording(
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
    let (stopper, stopping) = (service.clone(), device_id.to_owned());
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
    let stop = move || async move { stopper.stop_recording_with_index(&stopping).await.is_ok() };
    start(holds, device_id, recording, stop).await
}

/// The answer to a start whose work the Mac stopped at once, `what` being "The recording" or the
/// like.
pub(super) fn stopped_at_once(what: &str, device_name: &str) -> String {
    format!(
        "{what} on {device_name} was stopped as soon as it started: your session on the device \
         had ended by then."
    )
}

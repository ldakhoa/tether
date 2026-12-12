//! `restart_device`: turning a device off and on again as one operation.
//!
//! It runs as a task of its own once it has the device's turn. A caller who stops waiting (a
//! closed browser tab, a client that gave up, a time limit) then cannot leave the device turned
//! off halfway: what was started is finished.

use std::sync::Arc;

use tokio::sync::OwnedMutexGuard;

use crate::ax_refs;
use crate::model::{DeviceDescriptor, DeviceError, DeviceKind, DeviceState};

use super::session::unless_cancelled;
use super::{ToolFailure, ToolHost, ToolOutput};

/// Why this device cannot be restarted, before anything is touched.
pub(super) fn check_restart(device: &DeviceDescriptor) -> Result<(), ToolFailure> {
    let name = &device.name;
    if device.kind == DeviceKind::Physical {
        return Err(ToolFailure::Failed(format!(
            "{name} is a real device, and Tether cannot restart one. Restart it on the device itself."
        )));
    }
    match device.state {
        DeviceState::Booted => Ok(()),
        DeviceState::Shutdown => Err(ToolFailure::Failed(format!(
            "{name} is not running, so there is nothing to restart; boot_device starts it."
        ))),
        DeviceState::Booting => Err(ToolFailure::Failed(format!(
            "{name} is still starting. Restart it once it is running."
        ))),
        DeviceState::ShuttingDown => Err(ToolFailure::Failed(format!(
            "{name} is shutting down; boot_device starts it once it has stopped."
        ))),
        DeviceState::Unavailable => Err(ToolFailure::Failed(format!("{name} is unavailable."))),
    }
}

/// Shuts the running device `id` down and starts it again. An Android emulator starts cold:
/// resuming the state it saved on the way down would bring back everything that was running.
pub(super) async fn restart(
    host: Arc<ToolHost>,
    id: String,
    turn: Option<OwnedMutexGuard<()>>,
) -> Result<ToolOutput, ToolFailure> {
    finish(async move {
        let _turn = turn;
        // Read again with the turn held: another call may have stopped it meanwhile.
        let device = host.registry.resolve(Some(&id)).await?;
        check_restart(&device)?;
        let name = &device.name;
        host.registry.shutdown(&id).await.map_err(|error| {
            failed(
                format!("{name} was not restarted: it did not shut down."),
                error,
            )
        })?;
        retire_refs(&host, &id);
        let started = if device.kind == DeviceKind::Emulator {
            host.registry.cold_boot(&id).await
        } else {
            host.registry.boot(&id).await
        };
        started.map_err(|error| {
            failed(
                format!("{name} was not restarted: it shut down and did not start again."),
                error,
            )
        })?;
        Ok(
            ToolOutput::text(format!("Restarted {name}. It is running again."))
                .with_summary(format!("Restart {name}")),
        )
    })
    .await
}

/// Runs `work` as a task of its own: a cancelled call stops waiting for it at once, and the task
/// goes on to the end.
async fn finish(
    work: impl Future<Output = Result<ToolOutput, ToolFailure>> + Send + 'static,
) -> Result<ToolOutput, ToolFailure> {
    // Dropping the handle leaves the task running.
    unless_cancelled(tokio::spawn(work))
        .await?
        .map_err(|error| ToolFailure::Failed(format!("The device operation stopped: {error}")))?
}

fn failed(what: String, error: DeviceError) -> ToolFailure {
    ToolFailure::Failed(format!("{what} {error}"))
}

/// Element refs read before the device stopped mean nothing on the screen it starts with.
fn retire_refs(host: &ToolHost, id: &str) {
    if let Some(state) = ax_refs::lock(&host.ax_refs).get_mut(id) {
        state.retire();
    }
}

//! `restart_device` and `erase_device`: turning a device off and on again as one operation.
//!
//! Each runs as a task of its own once it has the device's turn. A caller who stops waiting (a
//! closed browser tab, a client that gave up, a time limit) then cannot leave the device turned
//! off halfway: what was started is finished.

use std::sync::Arc;

use tokio::sync::OwnedMutexGuard;

use crate::device_holds::StartTurn;
use crate::model::{DeviceDescriptor, DeviceError, DeviceKind, DevicePlatform, DeviceState};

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

/// Why this device cannot be erased, before anything is touched.
pub(super) fn check_erase(device: &DeviceDescriptor) -> Result<(), ToolFailure> {
    let name = &device.name;
    let refused = |why: &str| {
        Err(ToolFailure::Failed(format!(
            "{name} {why} Nothing was erased."
        )))
    };
    match device.kind {
        DeviceKind::Physical => {
            return refused("is a real device, and Tether never erases one.");
        }
        DeviceKind::Emulator if device.platform != DevicePlatform::Android => {
            return refused("is not a simulator or an Android emulator.");
        }
        DeviceKind::Emulator | DeviceKind::Simulator => {}
    }
    match device.state {
        DeviceState::Booted | DeviceState::Shutdown => Ok(()),
        DeviceState::Booting => refused("is still starting; erase it once it is running."),
        DeviceState::ShuttingDown => refused("is shutting down; erase it once it has stopped."),
        DeviceState::Unavailable => refused("is unavailable."),
    }
}

/// What erasing `device` removes, for the question that is asked first.
pub(super) fn erase_approval(
    client: &str,
    device: &DeviceDescriptor,
) -> Result<(String, String, String), ToolFailure> {
    check_erase(device)?;
    let name = &device.name;
    let id = &device.id;
    let then = if device.state == DeviceState::Booted {
        " It is running, so it is shut down, erased and started again."
    } else {
        ""
    };
    Ok((
        format!("Erase all content and settings of {name}?"),
        format!(
            "{client} wants to erase {name} ({id}). Every app and all the data on it are removed, and it cannot be undone.{then}"
        ),
        format!("erase {name}"),
    ))
}

pub(super) async fn start_with_services(
    host: Arc<ToolHost>,
    id: String,
    profile: String,
    restart: bool,
    turn: OwnedMutexGuard<()>,
    start: StartTurn,
) -> Result<ToolOutput, ToolFailure> {
    finish(async move {
        let _turn = turn;
        let _start = start;
        if restart {
            host.registry.shutdown(&id).await?;
        }
        retire_refs(&host, &id);
        host.registry.boot_with_services(&id, &profile).await?;
        if !host.registry.services_match(&id, &profile, true).await? {
            return Err(ToolFailure::Failed(
                "The device did not confirm its service tier.".into(),
            ));
        }
        Ok(ToolOutput::text(
            "Started the device with the requested services.",
        ))
    })
    .await
}

/// Shuts the running device `id` down and starts it again. An Android emulator starts cold:
/// resuming the state it saved on the way down would bring back everything that was running.
pub(super) async fn restart(
    host: Arc<ToolHost>,
    id: String,
    slim: Option<bool>,
    remember: bool,
    turn: Option<OwnedMutexGuard<()>>,
    start: Option<StartTurn>,
) -> Result<ToolOutput, ToolFailure> {
    finish(async move {
        let _turn = turn;
        // An agent's turn to start a device on this Mac, held until the device is running again.
        let note = start.as_ref().and_then(|start| start.note.clone());
        let _start = start;
        // Read again with the turn held: another call may have stopped it meanwhile.
        let device = host.registry.resolve(Some(&id)).await?;
        host.registry.check_recipient(&device).await?;
        check_restart(&device)?;
        check_slim_choice(&device, slim)?;
        if device.kind == DeviceKind::Simulator {
            host.registry.check_boot_as(&id, slim).await?;
        }
        let name = &device.name;
        host.registry.shutdown(&id).await.map_err(|error| {
            failed(
                format!("{name} was not restarted: it did not shut down."),
                error,
            )
        })?;
        retire_refs(&host, &id);
        // A simulator starts again the way it ran (slim or full, its service tier) unless the
        // call chose; `boot` alone would start every simulator full.
        let started = match device.kind {
            DeviceKind::Emulator => host.registry.cold_boot(&id).await,
            DeviceKind::Simulator => host.registry.boot_as(&id, slim, remember).await,
            DeviceKind::Physical => host.registry.boot(&id).await,
        };
        started.map_err(|error| {
            failed(
                format!("{name} was not restarted: it shut down and did not start again."),
                error,
            )
        })?;
        let how = match slim {
            Some(true) => " as a slim simulator",
            Some(false) => " as a full simulator",
            None => "",
        };
        Ok(ToolOutput::text(noted(
            format!("Restarted {name}{how}. It is running again."),
            note.as_deref(),
        ))
        .with_summary(format!("Restart {name}")))
    })
    .await
}

/// `slim` is for Apple simulators, and starting slim only where the host offers it. Checked
/// before anything stops.
fn check_slim_choice(device: &DeviceDescriptor, slim: Option<bool>) -> Result<(), ToolFailure> {
    let Some(slim) = slim else {
        return Ok(());
    };
    let name = &device.name;
    if device.kind != DeviceKind::Simulator || device.platform == DevicePlatform::Android {
        return Err(ToolFailure::Invalid(format!(
            "restart_device: slim is for Apple simulators, and {name} is not one. Nothing was restarted."
        )));
    }
    if slim && !device.simulator.can_start_slim {
        return Err(ToolFailure::Failed(format!(
            "{name} cannot start slim: its runtime does not offer it. Nothing was restarted."
        )));
    }
    Ok(())
}

/// Erases the simulator or Android emulator `id`. A running one is shut down first and started
/// again afterwards; a shut-down one stays shut down.
pub(super) async fn erase(
    host: Arc<ToolHost>,
    id: String,
    turn: Option<OwnedMutexGuard<()>>,
    start: Option<StartTurn>,
) -> Result<ToolOutput, ToolFailure> {
    finish(async move {
        let _turn = turn;
        // An agent's turn to start a device on this Mac, held until the device is running again.
        let note = start.as_ref().and_then(|start| start.note.clone());
        let _start = start;
        let device = host.registry.resolve(Some(&id)).await?;
        host.registry.check_recipient(&device).await?;
        check_erase(&device)?;
        let name = &device.name;
        let running = device.state == DeviceState::Booted;
        if running {
            host.registry.shutdown(&id).await.map_err(|error| {
                failed(
                    format!("{name} was not erased: it did not shut down. Nothing was removed."),
                    error,
                )
            })?;
            retire_refs(&host, &id);
        }
        if let Err(error) = host.registry.wipe_device_data(&id).await {
            // Do not leave a device that was running turned off because erasing it failed.
            let after = match running {
                true if host.registry.boot(&id).await.is_ok() => " It was started again.",
                true => " It is shut down.",
                false => "",
            };
            return Err(ToolFailure::Failed(format!(
                "{name} was not erased: {error}{after}"
            )));
        }
        if running {
            let started = if device.kind == DeviceKind::Emulator {
                host.registry.cold_boot(&id).await
            } else {
                host.registry.boot(&id).await
            };
            started.map_err(|error| {
                failed(
                    format!("{name} was erased, but did not start again."),
                    error,
                )
            })?;
        }
        let now = if running {
            "It is running again."
        } else {
            "It is shut down; boot_device starts it."
        };
        Ok(ToolOutput::text(noted(
            format!("Erased {name} ({id}): every app and all the data on it are gone. {now}"),
            note.as_deref(),
        ))
        .with_summary(format!("Erase {name}")))
    })
    .await
}

/// `text`, followed by what the Mac said about the wait for its turn to start the device.
pub(super) fn noted(text: String, note: Option<&str>) -> String {
    match note {
        Some(note) if !note.is_empty() => format!("{text} {note}"),
        _ => text,
    }
}

/// Runs `work` as a task of its own: a cancelled call stops waiting for it at once, and the task
/// goes on to the end.
pub(super) async fn finish(
    work: impl Future<Output = Result<ToolOutput, ToolFailure>> + Send + 'static,
) -> Result<ToolOutput, ToolFailure> {
    // Dropping the handle leaves the task running. A new task does not inherit
    // task locals. Carry the selected recipient, but not caller cancellation.
    let task =
        match crate::device::recipient() {
            Some((id, registration)) => tokio::spawn(async move {
                crate::device::with_registration(&id, &registration, work).await
            }),
            None => tokio::spawn(work),
        };
    unless_cancelled(task)
        .await?
        .map_err(|error| ToolFailure::Failed(format!("The device operation stopped: {error}")))?
}

fn failed(what: String, error: DeviceError) -> ToolFailure {
    ToolFailure::Failed(format!("{what} {error}"))
}

/// Element refs read before the device stopped mean nothing on the screen it starts with.
pub(super) fn retire_refs(host: &ToolHost, id: &str) {
    host.ax_refs.retire(id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::{DeviceRegistry, with_registration};
    use crate::host::{ApprovalDecision, FixedApprovals, NoObserver};
    use crate::testing::FakeBackend;

    #[tokio::test]
    async fn queued_power_work_keeps_the_recipient_even_on_its_own_task() {
        let id = "FAKE-IPAD";
        for replaced in [false, true] {
            let backend = Arc::new(FakeBackend::new());
            let registry = DeviceRegistry::new(vec![backend.clone()]);
            let registration = registry.selection_registration(id).await.unwrap();
            let guest = backend.fake_session(id).unwrap();
            let selected = registry.resolve(Some(id)).await.unwrap();
            let host = ToolHost::new(
                registry,
                Arc::new(FixedApprovals(ApprovalDecision::Deny)),
                Arc::new(NoObserver),
            );
            let result = with_registration(
                id,
                &registration,
                finish(async move {
                    // The separate task can start after another guest has acquired this ID.
                    if replaced {
                        guest.set_emulator_generation("replacement");
                    }
                    super::super::exec::boot(&host, &selected, false).await
                }),
            )
            .await;
            assert_eq!(result.is_ok(), !replaced);
            assert_eq!(backend.power().len(), usize::from(!replaced));
        }
    }
}

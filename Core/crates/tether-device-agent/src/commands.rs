//! Commands inside a held Android emulator (`run_in_guest`).
//!
//! [`Shell`] runs them in the guest. This decides whether one may run: the hold stands, the
//! device is an emulator that Tether deletes when the hold ends, the Mac has the free disk space
//! its owner keeps, and a person at the Mac (or its `--allow run_in_guest`) said yes once in this
//! hold. Nothing can list what a command changes, so none runs on a device that stays.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use async_trait::async_trait;
use tether_core::device::with_cancellation;
use tether_core::model::{DeviceDescriptor, DeviceKind, DevicePlatform};
use tether_core::tools::{ToolOutput, ToolSession};
use tether_hub_link::lease::Code;
use tether_hub_link::lease::commands::{Command, CommandDevice, Output};
use tether_hub_link::lease::ports::emulator::shell::Shell;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::guest::Guest;
use crate::lease_files;
use crate::ports::{Device, DevicePorts};

/// The shell of one hold's emulator.
pub(crate) struct Commands {
    hold: Arc<Guest>,
    shell: Shell,
}

/// How long a command may run: what its caller asked for, and never longer than the Mac's owner
/// allows one command (`command-timeout`).
fn limit(asked: Duration, most: Option<Duration>) -> Duration {
    most.map_or(asked, |most| asked.min(most))
}

impl Commands {
    pub(crate) fn new(hold: Arc<Guest>, ports: Arc<dyn DevicePorts>) -> Arc<Self> {
        let id = hold.device.clone();
        Arc::new(Self {
            shell: Shell::new(Arc::new(Device { ports, id })),
            hold,
        })
    }

    /// The held device, when it is an emulator that goes away with the hold. The hub offers no
    /// other one for commands, and this does not rely on it.
    async fn emulator(&self) -> Result<DeviceDescriptor, Code> {
        let devices = self.hold.tools.registry.devices(false).await;
        let device = devices
            .into_iter()
            .find(|device| device.id == self.hold.device)
            .ok_or(Code::DeviceFailed)?;
        if device.kind != DeviceKind::Emulator || device.platform != DevicePlatform::Android {
            return Err(Code::Unsupported);
        }
        if !self.hold.host.single_use() {
            return Err(Code::OnlyDisposable);
        }
        Ok(device)
    }

    /// Asks the person at the Mac, once for each hold that gets a yes.
    async fn allowed(
        &self,
        device: &DeviceDescriptor,
        cancel: &CancellationToken,
    ) -> Result<(), Code> {
        if self.hold.commands_allowed.load(Ordering::SeqCst) {
            return Ok(());
        }
        let session = ToolSession::new(self.hold.tools.clone(), self.hold.client.clone())
            .pin_virtual_device(self.hold.device.clone(), self.hold.lease.clone());
        let asked = session.approve_guest_commands(device);
        with_cancellation(cancel.clone(), asked)
            .await
            .map_err(|failure| lease_files::code(Err::<ToolOutput, _>(failure)))?;
        self.hold.commands_allowed.store(true, Ordering::SeqCst);
        Ok(())
    }
}

#[async_trait]
impl CommandDevice for Commands {
    async fn run(
        &self,
        mut command: Command,
        output: mpsc::Sender<Output>,
        cancel: CancellationToken,
    ) -> Result<u8, Code> {
        if !self.hold.is_on_and_held().await {
            return Err(Code::DeviceFailed);
        }
        let device = self.emulator().await?;
        // A command can write as much as the emulator's disk image takes.
        if self.hold.tools.registry.disk_shortage().await.is_some() {
            return Err(Code::InsufficientDisk);
        }
        self.allowed(&device, &cancel).await?;
        command.limit = limit(command.limit, self.hold.tools.command_timeout);
        let running = self.shell.start(command, &cancel).await?;
        // Nobody to hear it is also nobody to wait for: `finish` ends the command then.
        let _ = output.send(Output::Started).await;
        running.finish(&output, &cancel).await
    }
}

#[cfg(test)]
mod tests;

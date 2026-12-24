//! adb of a held emulator. The core decides which services pass
//! (`tether_hub_link::lease::adb`); the machine gives the way to the emulator's adb daemon.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use async_trait::async_trait;
use tether_hub_link::lease::adb::AdbDevice;
use tether_hub_link::lease::ports::emulator::EmulatorAdb;
use tether_hub_link::lease::scope::Io;
use tether_hub_link::lease::{AdbAbout, Code};
use tokio::sync::OnceCell;

use crate::guest::Guest;
use crate::ports::{Device, DevicePorts};

/// How this machine reaches the adb daemons of its emulators.
pub trait AdbHost: Send + Sync {
    /// The way to emulator `id` for one hold. Asks nothing yet.
    fn emulator(&self, id: String) -> Arc<dyn AdbDevice>;
}

/// The way of a machine that knows its emulators' ports: Tether's own connection to the one
/// daemon, signed with the key that daemon knows. The machine's adb server has no part in it.
pub struct DirectAdb(pub Arc<dyn DevicePorts>);

impl AdbHost for DirectAdb {
    fn emulator(&self, id: String) -> Arc<dyn AdbDevice> {
        let ports = self.0.clone();
        Arc::new(EmulatorAdb::new(Arc::new(Device { ports, id })))
    }
}

/// adb of one held device. Whether the device may have it is read when a service is first asked
/// for.
pub(crate) struct HeldAdb {
    hold: Arc<Guest>,
    host: Arc<dyn AdbHost>,
    /// None once the hold ended before a service was asked for.
    way: OnceCell<Option<Arc<dyn AdbDevice>>>,
}

/// Whether `service` copies a file or an app into the device, which can fill the disk image of
/// the emulator. A shell can do the same and is not told apart from one that does not.
fn writes(service: &str) -> bool {
    let name = service.split(':').next().unwrap_or_default();
    matches!(name, "sync" | "abb" | "abb_exec")
}

impl HeldAdb {
    pub(crate) fn new(hold: Arc<Guest>, host: Arc<dyn AdbHost>) -> Self {
        Self {
            hold,
            host,
            way: OnceCell::new(),
        }
    }

    async fn way(&self) -> Result<&Arc<dyn AdbDevice>, Code> {
        let find = || async {
            let device = self.hold.disposable_emulator().await?;
            Ok(Some(self.host.emulator(device.id)))
        };
        let way = self.way.get_or_try_init(find).await?;
        way.as_ref().ok_or(Code::Ended)
    }
}

#[async_trait]
impl AdbDevice for HeldAdb {
    async fn about(&self) -> Result<AdbAbout, Code> {
        self.way().await?.about().await
    }

    async fn admit(&self, service: &str) -> Result<(), Code> {
        let way = self.way().await?;
        if writes(service) && self.hold.tools.registry.disk_shortage().await.is_some() {
            return Err(Code::InsufficientDisk);
        }
        way.admit(service).await
    }

    async fn open(&self, service: &str) -> Result<Box<dyn Io>, Code> {
        let way = self.way().await?;
        // Said before the device hears it: an answer that is lost says nothing.
        self.hold.adb_used.store(true, Ordering::SeqCst);
        way.open(service).await
    }

    async fn close(&self) {
        // A request that still runs finds no way to the device after this.
        if let Some(way) = self.way.get_or_init(|| async { None }).await {
            way.close().await;
        }
    }
}

#[cfg(test)]
mod tests;

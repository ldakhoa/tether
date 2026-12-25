//! adb of the worker's emulator for the agent that holds it, through the worker's own adb
//! server. Nothing here is offered without `--fleet-agent-adb`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use tether_android_host::services::DeviceServices;
use tether_android_host::{AndroidHost, ContainerHost, HostError};
use tether_device_agent::AdbHost;
use tether_hub_link::lease::adb::AdbDevice;
use tether_hub_link::lease::scope::Io;
use tether_hub_link::lease::{AdbAbout, Code};

/// Whose adb daemon an agent may reach.
pub trait Services: Send + Sync + 'static {
    /// Those of the device `id` while it runs.
    fn services(&self, id: &str) -> Option<DeviceServices>;
}

impl Services for AndroidHost {
    fn services(&self, id: &str) -> Option<DeviceServices> {
        AndroidHost::services(self, id)
    }
}

impl Services for ContainerHost {
    /// None, whatever the options say: its shell runs on this machine's own kernel.
    fn services(&self, _: &str) -> Option<DeviceServices> {
        None
    }
}

/// The devices of one worker.
pub struct WorkerAdb(pub Arc<dyn Services>);

impl AdbHost for WorkerAdb {
    fn emulator(&self, id: String) -> Arc<dyn AdbDevice> {
        Arc::new(WorkerDevice {
            host: self.0.clone(),
            id,
            closed: AtomicBool::new(false),
        })
    }
}

/// One hold's way to the emulator, which looks the session up for each request: the device may
/// restart while it is held.
struct WorkerDevice {
    host: Arc<dyn Services>,
    id: String,
    /// The hold ended.
    closed: AtomicBool,
}

impl WorkerDevice {
    fn services(&self) -> Result<DeviceServices, Code> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(Code::Ended);
        }
        self.host.services(&self.id).ok_or(Code::DeviceFailed)
    }
}

/// What an error means for the client. Its text stays on this machine.
fn code(error: HostError) -> Code {
    match error {
        HostError::Ended | HostError::Gone => Code::Ended,
        _ => Code::DeviceFailed,
    }
}

#[async_trait]
impl AdbDevice for WorkerDevice {
    async fn about(&self) -> Result<AdbAbout, Code> {
        let about = self.services()?.about().await.map_err(code)?;
        Ok(AdbAbout {
            product: about.product,
            model: about.model,
            device: about.device,
            features: about.features,
        }
        .clean())
    }

    async fn open(&self, service: &str) -> Result<Box<dyn Io>, Code> {
        let stream = self.services()?.open(service).await.map_err(code)?;
        // The hold may have ended while the service opened. Dropping the stream ends it.
        self.services()?;
        Ok(Box::new(stream))
    }

    /// What still ran ended with its stream of the channel.
    async fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

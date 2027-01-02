//! One external iOS simulator per Fleet worker. Never acquire, reset or release a
//! member of another pool. A failed ownership check leaves the slot occupied.
mod cli;
mod session;

use std::fs::File;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use serde::Deserialize;
use tether_core::device::{DeviceBackend, DeviceSession};
use tether_core::model::{
    Capabilities, DeviceDescriptor, DeviceError, DeviceKind, DevicePlatform, DeviceResult,
    DeviceState, DisplayInfo,
};
use tether_device_agent::device_capabilities;
use tether_hub_link::device_traits::{DeviceTraits, ModelSource, RETENTION_DISCARDED, model_key};
use tether_hub_link::protocol::DeviceSummary;
use tokio::sync::Mutex;

use super::hold::Guest;
use crate::workers::store;
use cli::path_text;

pub const RECORD: &str = "X86SimDevice";
const WRONG: &str = "Cannot verify the identity of this worker's simulator.";
const UNCERTAIN: &str =
    "Cannot confirm simulator deletion. Inspect X86SimDevice and the occupied pool slot.";

fn failure(message: &str) -> DeviceError {
    DeviceError::OperationFailed(message.into())
}

fn version(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 20
        && text
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    program: PathBuf,
    #[cfg(test)]
    fixture: Option<PathBuf>,
    model: String,
    os: Option<String>,
}

impl Config {
    pub fn new(program: PathBuf, model: &str, os: Option<&str>) -> Result<Self, String> {
        if !model.starts_with("iPhone ")
            || model.trim() != model
            || model.len() > 80
            || !model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b" ()-.".contains(&b))
        {
            return Err("--x86sim-model requires an iPhone model name.".into());
        }
        if os.is_some_and(|s| !version(s)) {
            return Err("--x86sim-os requires an iOS version, such as 27.2.".into());
        }
        Ok(Self {
            program,
            #[cfg(test)]
            fixture: None,
            model: model.into(),
            os: os.map(str::to_owned),
        })
    }
}

#[derive(Deserialize)]
struct Inventory {
    schema: u32,
    phones: Vec<Phone>,
}

#[derive(Deserialize)]
struct Phone {
    id: String,
    name: String,
    path: PathBuf,
    kind: String,
    model: String,
    os: String,
    state: String,
    hung: bool,
    #[serde(default)]
    paused: bool,
    responsive: Option<bool>,
    input: Option<String>,
}

struct Owned {
    path: PathBuf,
    // Keeping the directory open prevents inode reuse while this worker lives.
    directory: File,
}

pub struct Simulator {
    config: Config,
    state: PathBuf,
    name: String,
    folder: String,
    descriptor: OnceLock<DeviceDescriptor>,
    owned: OnceLock<Owned>,
    recorded: AtomicBool,
    create_rejected: AtomicBool,
    ready: AtomicBool,
    ended: tokio_util::sync::CancellationToken,
    gate: Mutex<()>,
    display: OnceLock<DisplayInfo>,
}

fn capabilities() -> Capabilities {
    use Capabilities as C;
    C::DISPLAY | C::TOUCH | C::KEYBOARD | C::UI_TREE | C::APPS
}

impl Simulator {
    pub fn new(config: Config, state: &Path) -> Result<Self, String> {
        if !config
            .program
            .metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        {
            return Err("--x86sim requires the path to an installed executable.".into());
        }
        // x86sim lowercases and truncates the folder slug to 24 characters.
        let name = format!(
            "TetherTest-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..13]
        );
        Ok(Self {
            config,
            state: state.to_owned(),
            folder: format!("device-a64-{}", name.to_ascii_lowercase()),
            name,
            descriptor: OnceLock::new(),
            owned: OnceLock::new(),
            recorded: AtomicBool::new(false),
            create_rejected: AtomicBool::new(false),
            ready: AtomicBool::new(false),
            ended: Default::default(),
            gate: Mutex::new(()),
            display: OnceLock::new(),
        })
    }

    async fn inventory(&self) -> DeviceResult<Option<Phone>> {
        let bytes = self.run(&["device", "list", "--json"], 20).await?;
        let inventory: Inventory =
            serde_json::from_slice(&bytes).map_err(|_| failure("Invalid simulator inventory."))?;
        if inventory.schema != 1 {
            return Err(failure("Unsupported simulator inventory version."));
        }
        let mut matches = inventory.phones.into_iter().filter(|p| {
            p.id == self.folder
                || p.name.eq_ignore_ascii_case(&self.name)
                || p.path.file_name() == Some(self.folder.as_ref())
        });
        let first = matches.next();
        if matches.next().is_some() {
            return Err(failure(WRONG));
        }
        Ok(first)
    }

    fn owned_path(&self) -> DeviceResult<&Path> {
        let owned = self.owned.get().ok_or_else(|| failure(WRONG))?;
        let now = owned.path.symlink_metadata().map_err(|_| failure(WRONG))?;
        let original = owned.directory.metadata().map_err(|_| failure(WRONG))?;
        if !now.is_dir()
            || now.dev() != original.dev()
            || now.ino() != original.ino()
            || store::read_private(&self.state.join(RECORD), 128)
                .ok()
                .flatten()
                .as_deref()
                != Some(self.name.as_bytes())
        {
            return Err(failure(WRONG));
        }
        Ok(&owned.path)
    }

    async fn inspect(&self) -> DeviceResult<Phone> {
        let p = self.inventory().await?.ok_or_else(|| failure(WRONG))?;
        if p.id != self.folder
            || p.name != self.name
            || p.path != self.owned_path()?
            || p.kind != "simulator"
            || p.model != self.config.model
            || self
                .descriptor
                .get()
                .is_some_and(|device| p.os.strip_prefix("iOS ") != Some(device.os_version.as_str()))
        {
            return Err(failure(WRONG));
        }
        Ok(p)
    }

    pub async fn create(&self) -> Result<(), String> {
        self.provision().await.map_err(|e| e.to_string())
    }

    async fn provision(&self) -> DeviceResult<()> {
        if self.inventory().await?.is_some() {
            return Err(failure(WRONG));
        }
        store::write_private(&self.state.join(RECORD), self.name.as_bytes())
            .map_err(DeviceError::OperationFailed)?;
        self.recorded.store(true, Ordering::Release);
        let mut args = vec!["device", "create", "--model", &self.config.model];
        if let Some(version) = &self.config.os {
            args.extend(["--os", version]);
        }
        args.push(&self.name);
        let output = self.run(&args, 180).await?;
        let path = PathBuf::from(
            std::str::from_utf8(&output)
                .map_err(|_| failure(WRONG))?
                .trim(),
        );
        if !path.is_absolute() || path.file_name() != Some(self.folder.as_ref()) {
            return Err(failure(WRONG));
        }
        let directory = File::open(&path).map_err(|_| failure(WRONG))?;
        self.owned
            .set(Owned { path, directory })
            .map_err(|_| failure(WRONG))?;
        let p = self.inspect().await?;
        let os =
            p.os.strip_prefix("iOS ")
                .filter(|s| version(s))
                .ok_or_else(|| failure("Expected an iOS runtime."))?;
        if p.state != "off" || self.config.os.as_deref().is_some_and(|v| v != os) {
            return Err(failure(
                "Expected a new stopped simulator with the requested iOS version.",
            ));
        }
        self.descriptor
            .set(DeviceDescriptor {
                id: uuid::Uuid::new_v4().to_string(),
                name: self.name.clone(),
                kind: DeviceKind::Simulator,
                platform: DevicePlatform::Ios,
                os_version: os.into(),
                model_name: p.model,
                model_identifier: None,
                state: DeviceState::Booted,
                backend_id: "x86sim".into(),
                unavailability_reason: None,
                simulator: Default::default(),
            })
            .map_err(|_| failure(WRONG))
    }

    pub fn device(&self) -> &DeviceDescriptor {
        self.descriptor
            .get()
            .expect("only a provisioned simulator can start")
    }

    pub async fn start(&self) -> Result<DeviceSummary, String> {
        self.boot_phone().await.map_err(|e| e.to_string())?;
        let device = self.device();
        self.ready.store(true, Ordering::Release);
        Ok(DeviceSummary {
            id: device.id.clone(),
            name: device.name.clone(),
            kind: device.kind.as_str().into(),
            platform: device.platform.as_str().into(),
            os_version: Some(device.os_version.clone()),
            service_tier: None,
            worker_image: None,
            capabilities: device_capabilities(capabilities()),
            state: device.state.as_str().into(),
            session: None,
            start: None,
            model: Some(device.model_name.clone()),
            unavailable_reason: None,
            lab: None,
            tags: vec!["x86sim".into()],
            traits: DeviceTraits {
                form: Some("phone".into()),
                model_key: model_key(ModelSource::AppleName(&device.model_name)),
                retention: Some(RETENTION_DISCARDED.into()),
                ..Default::default()
            },
        })
    }

    async fn boot_phone(&self) -> DeviceResult<()> {
        self.phone(&["start"], 180).await?;
        self.phone(&["wait", "home", "150"], 165).await?;
        let p = self.inspect().await?;
        if p.state != "running"
            || p.hung
            || p.paused
            || p.responsive == Some(false)
            || p.input.as_deref().is_some_and(|s| s != "ready")
        {
            return Err(failure("Simulator did not become ready for input."));
        }
        self.measure().await
    }

    /// An external launcher can exit while its directory is still present. Do not
    /// keep offering a dead phone until the idle timeout, or restart it mid-lease.
    pub async fn wait_for_loss(&self, interval: std::time::Duration) {
        let mut failed = false;
        loop {
            tokio::time::sleep(interval).await;
            if self.inspect().await.is_ok_and(|p| {
                p.state == "running" && !p.hung && !p.paused && p.responsive != Some(false)
            }) {
                failed = false;
            } else if failed {
                return;
            } else {
                failed = true;
            }
        }
    }

    pub async fn retire(&self) -> Result<(), String> {
        self.end_access();
        let _guard = self.gate.lock().await;
        if !self.recorded.load(Ordering::Acquire) {
            return Ok(());
        }
        if self.create_rejected.load(Ordering::Acquire) {
            if self.owned.get().is_some() || !matches!(self.inventory().await, Ok(None)) {
                return Err(UNCERTAIN.to_owned());
            }
        } else {
            self.delete()
                .await
                .map_err(|e| format!("{UNCERTAIN} {e}"))?;
        }
        let record = self.state.join(RECORD);
        if store::read_private(&record, 128)?.as_deref() != Some(self.name.as_bytes()) {
            return Err(UNCERTAIN.to_owned());
        }
        std::fs::remove_file(record).map_err(|_| UNCERTAIN.to_owned())?;
        self.recorded.store(false, Ordering::Release);
        Ok(())
    }

    async fn delete(&self) -> DeviceResult<()> {
        self.inspect().await?;
        let path = self.owned_path()?;
        self.run(&["device", "delete", path_text(path)?, "--stop"], 120)
            .await?;
        if self.inventory().await?.is_some()
            || !matches!(path.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
        {
            return Err(failure("Simulator still present after deletion."));
        }
        Ok(())
    }
}

impl Guest for Simulator {
    fn runs(&self, id: &str) -> bool {
        self.ready.load(Ordering::Acquire) && id == self.device().id && self.owned_path().is_ok()
    }

    fn is_off(&self, _: &str) -> bool {
        false
    }

    fn restart_refusal(&self) -> &'static str {
        "This single-use simulator does not support a flow restart."
    }

    fn end_access(&self) {
        self.ready.store(false, Ordering::Release);
        self.ended.cancel();
    }
}

pub struct Backend(pub Arc<Simulator>);

#[async_trait]
impl DeviceBackend for Backend {
    async fn devices(&self, _: bool) -> DeviceResult<Vec<DeviceDescriptor>> {
        Ok(if self.0.runs(&self.0.device().id) {
            vec![self.0.device().clone()]
        } else {
            vec![]
        })
    }

    async fn open_session(&self, id: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
        if !self.0.runs(id) {
            return Err(DeviceError::DeviceNotFound(id.into()));
        }
        Ok(self.0.clone())
    }
}

#[cfg(test)]
mod tests;

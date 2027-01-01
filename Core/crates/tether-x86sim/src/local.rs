//! The iPhone and iPad simulators a person keeps on this machine. Tether lists, starts and
//! stops them, controls the running ones, and makes, copies and removes them ([`crate::manage`])
//! when it is asked to.
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tether_core::device::{DeviceBackend, DeviceSession};
use tether_core::model::{
    Capabilities, DeviceDescriptor, DeviceError, DeviceKind, DevicePlatform, DeviceResult,
    DeviceState, SimulatorCatalog,
};
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::control::Control;
use crate::launcher::{Launcher, Listed, path_text};
use crate::live::Live;
use crate::ring::Ring;
use crate::session::{Phone, Session, SessionState};
use crate::{failure, is_worker_name};

/// How old a list may be that answers a caller who did not ask for a fresh one. Listing starts a
/// program, and one tool call can need the list several times.
const FRESH: Duration = Duration::from_secs(2);

pub struct LocalSimulators {
    pub(crate) launcher: Launcher,
    listed: Mutex<Option<(Instant, Vec<Listed>)>>,
    sessions: Mutex<HashMap<String, Arc<LocalPhone>>>,
}

impl LocalSimulators {
    /// `scratch` is a private folder for screenshots and command output on their way.
    pub fn new(program: PathBuf, scratch: PathBuf) -> Self {
        Self {
            launcher: Launcher::new(program, scratch),
            listed: Mutex::default(),
            sessions: Mutex::default(),
        }
    }

    pub(crate) async fn phones(&self, refresh: bool) -> DeviceResult<Vec<Listed>> {
        let mut listed = self.listed.lock().await;
        if !refresh
            && let Some((at, phones)) = listed.as_ref()
            && at.elapsed() < FRESH
        {
            return Ok(phones.clone());
        }
        let mut phones = self.launcher.inventory().await?;
        phones.retain(is_offered);
        let mut seen = HashSet::new();
        if !phones.iter().all(|phone| seen.insert(phone.id.clone())) {
            return Err(failure("The simulator inventory names a device twice."));
        }
        *listed = Some((Instant::now(), phones.clone()));
        Ok(phones)
    }

    pub(crate) async fn find(&self, id: &str, refresh: bool) -> DeviceResult<Listed> {
        self.phones(refresh)
            .await?
            .into_iter()
            .find(|phone| phone.id == id)
            .ok_or_else(|| DeviceError::DeviceNotFound(id.into()))
    }

    /// Forgets what is known of a phone that is not what it was.
    pub(crate) async fn changed(&self, id: &str) {
        self.sessions.lock().await.remove(id);
        self.listed.lock().await.take();
    }

    /// The pictures of a phone somebody opened a session with, if it says where they are.
    pub async fn screen(&self, id: &str) -> Option<Arc<Ring>> {
        self.sessions.lock().await.get(id)?.live.ring().cloned()
    }
}

/// iPhones and iPads only: the launcher's other devices have screens and input that a session
/// does not handle. A Fleet worker's phone belongs to whoever holds its lease.
fn is_offered(phone: &Listed) -> bool {
    phone.kind == "simulator"
        && phone.path.is_absolute()
        && platform(phone).is_some()
        && !is_worker_name(&phone.name)
}

/// The platform and version, from text such as `iOS 27.2`.
fn platform(phone: &Listed) -> Option<(DevicePlatform, &str)> {
    let (system, version) = phone.os.split_once(' ')?;
    match system {
        "iOS" if phone.model.starts_with("iPad") => Some((DevicePlatform::IpadOs, version)),
        "iOS" => Some((DevicePlatform::Ios, version)),
        "iPadOS" => Some((DevicePlatform::IpadOs, version)),
        _ => None,
    }
}

fn describe(phone: &Listed) -> Option<DeviceDescriptor> {
    let (platform, version) = platform(phone)?;
    let stuck = "x86sim reports that this simulator is paused or not responding.";
    let (state, reason) = match phone.state.as_str() {
        "off" => (DeviceState::Shutdown, None),
        "running" if phone.is_ready() => (DeviceState::Booted, None),
        "running" if phone.is_alive() => (DeviceState::Booting, None),
        "running" => (DeviceState::Unavailable, Some(stuck.to_owned())),
        "starting" => (DeviceState::Booting, None),
        "stopping" => (DeviceState::ShuttingDown, None),
        "unresponsive" => (DeviceState::Unavailable, Some(stuck.to_owned())),
        other => (
            DeviceState::Unavailable,
            Some(format!("x86sim reports the state \"{other}\".")),
        ),
    };
    Some(DeviceDescriptor {
        id: phone.id.clone(),
        name: phone.name.clone(),
        kind: DeviceKind::Simulator,
        platform,
        os_version: version.into(),
        model_name: phone.model.clone(),
        model_identifier: None,
        state,
        backend_id: "x86sim".into(),
        unavailability_reason: reason,
        simulator: Default::default(),
    })
}

struct LocalPhone {
    launcher: Launcher,
    descriptor: DeviceDescriptor,
    path: PathBuf,
    /// Keeping the folder open keeps its inode from naming another phone made at the same path.
    folder: File,
    state: SessionState,
    live: Live,
    control: Control,
}

impl LocalPhone {
    fn new(launcher: &Launcher, listed: &Listed) -> DeviceResult<Self> {
        Ok(Self {
            launcher: launcher.clone(),
            descriptor: describe(listed)
                .ok_or_else(|| DeviceError::DeviceNotFound(listed.id.clone()))?,
            path: listed.path.clone(),
            folder: File::open(&listed.path)
                .map_err(|_| failure("Cannot open the simulator's folder."))?,
            state: SessionState::default(),
            live: Live::new(&listed.path),
            control: Control::new(launcher, &listed.path),
        })
    }
}

#[async_trait]
impl Phone for LocalPhone {
    fn name(&self) -> &str {
        &self.descriptor.name
    }

    fn descriptor(&self) -> DeviceDescriptor {
        self.descriptor.clone()
    }

    fn available(&self) -> bool {
        let (Ok(now), Ok(opened)) = (self.path.symlink_metadata(), self.folder.metadata()) else {
            return false;
        };
        now.is_dir() && (now.dev(), now.ino()) == (opened.dev(), opened.ino())
    }

    fn scratch(&self) -> &Path {
        self.launcher.scratch()
    }

    fn state(&self) -> &SessionState {
        &self.state
    }

    fn capabilities(&self) -> Capabilities {
        use Capabilities as C;
        crate::capabilities()
            | C::MULTI_TOUCH
            | C::ROTATION
            | C::SYSTEM_ACTIONS
            | C::OPEN_URL
            | C::SETTINGS
            | C::LOCATION
            | C::LOGS
            | C::APP_DATA
            | C::DIAGNOSTIC_REPORTS
    }

    fn live(&self) -> Option<&Live> {
        Some(&self.live)
    }

    fn control(&self) -> Option<&Control> {
        Some(&self.control)
    }

    async fn phone(&self, args: &[&str], seconds: u64) -> DeviceResult<Vec<u8>> {
        let mut command = vec!["--phone", path_text(&self.path)?];
        command.extend_from_slice(args);
        self.launcher.run(&command, seconds, None).await
    }
}

#[async_trait]
impl DeviceBackend for LocalSimulators {
    async fn devices(&self, refresh: bool) -> DeviceResult<Vec<DeviceDescriptor>> {
        let phones = self.phones(refresh).await?;
        Ok(phones.iter().filter_map(describe).collect())
    }

    async fn boot(&self, id: &str) -> DeviceResult<()> {
        let listed = self.find(id, true).await?;
        let phone = LocalPhone::new(&self.launcher, &listed)?;
        if !listed.is_ready() {
            // The launcher returns before the home screen is there.
            phone.phone(&["start"], 180).await?;
            phone.phone(&["wait", "home", "150"], 165).await?;
        }
        if !self.find(id, true).await?.is_ready() {
            return Err(failure("The simulator did not become ready for input."));
        }
        Ok(())
    }

    async fn shutdown(&self, id: &str) -> DeviceResult<()> {
        let listed = self.find(id, true).await?;
        if listed.state != "off" {
            let phone = LocalPhone::new(&self.launcher, &listed)?;
            phone.phone(&["stop"], 60).await?;
        }
        // The next list says that it is off.
        self.changed(id).await;
        Ok(())
    }

    async fn simulator_catalog(&self) -> DeviceResult<SimulatorCatalog> {
        self.catalog().await
    }

    async fn create_simulator(
        &self,
        name: &str,
        model: &str,
        version: Option<&str>,
        _temporary: bool,
    ) -> DeviceResult<DeviceDescriptor> {
        self.create(name, model, version).await
    }

    async fn rename_device(&self, id: &str, name: &str) -> DeviceResult<()> {
        self.rename(id, name).await
    }

    async fn clone_simulator(&self, id: &str, name: &str) -> DeviceResult<DeviceDescriptor> {
        self.clone(id, name).await
    }

    async fn erase_simulator(&self, id: &str) -> DeviceResult<()> {
        self.erase(id).await
    }

    async fn delete_device(&self, id: &str) -> DeviceResult<()> {
        self.delete(id).await
    }

    async fn open_session(&self, id: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
        let listed = self.find(id, false).await?;
        if !listed.is_alive() {
            return Err(DeviceError::NotBooted(listed.name));
        }
        let mut sessions = self.sessions.lock().await;
        if let Some(phone) = sessions.get(id)
            && phone.available()
            && phone.name() == listed.name
            && phone.path == listed.path
        {
            return Ok(Arc::new(Session(phone.clone())));
        }
        let phone = Arc::new(LocalPhone::new(&self.launcher, &listed)?);
        let session = Session(phone.clone());
        session.measure().await?;
        sessions.insert(id.into(), phone);
        Ok(Arc::new(session))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;

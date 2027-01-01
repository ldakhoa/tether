//! The iPhone and iPad simulators a person keeps on this machine. Tether lists, starts and
//! stops them and controls the running ones. It never creates or deletes any.
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tether_core::device::{DeviceBackend, DeviceSession};
use tether_core::model::{
    DeviceDescriptor, DeviceError, DeviceKind, DevicePlatform, DeviceResult, DeviceState,
};
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::launcher::{Launcher, Listed, path_text};
use crate::session::{Phone, Session, SessionState};
use crate::{failure, is_worker_name};

/// How old a list may be that answers a caller who did not ask for a fresh one. Listing starts a
/// program, and one tool call can need the list several times.
const FRESH: Duration = Duration::from_secs(2);

pub struct LocalSimulators {
    launcher: Launcher,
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

    async fn phones(&self, refresh: bool) -> DeviceResult<Vec<Listed>> {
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
        self.sessions.lock().await.retain(|id, phone| {
            let Some(row) = phones
                .iter()
                .find(|row| &row.id == id && phone.matches(row))
            else {
                return false;
            };
            // A launcher waiting for home keeps a reference to the starting
            // phone. Publish a fresh descriptor without invalidating that owner.
            if row.state == "off" && phone.descriptor.state != DeviceState::Shutdown {
                *phone = Arc::new(phone.transition(DeviceState::Shutdown));
            } else if row.is_ready() && phone.descriptor.state != DeviceState::Booted {
                *phone = Arc::new(phone.transition(DeviceState::Booted));
            }
            matches!(row.state.as_str(), "off" | "starting" | "stopping") || row.is_alive()
        });
        *listed = Some((Instant::now(), phones.clone()));
        Ok(phones)
    }

    // Opening the directory pins its inode. Do not measure the display until a
    // caller actually opens a session on this device.
    async fn registered(
        &self,
        id: &str,
        expected: Option<&str>,
        measure: bool,
    ) -> DeviceResult<Arc<LocalPhone>> {
        let listed = self.find(id, false).await?;
        if !listed.is_alive() && (measure || listed.state != "off") {
            return Err(DeviceError::NotBooted(listed.name));
        }
        let mut sessions = self.sessions.lock().await;
        let phone = match sessions.get(id).filter(|phone| phone.matches(&listed)) {
            Some(phone) if expected.is_none_or(|token| token == phone.registration) => {
                phone.clone()
            }
            _ if expected.is_some() => return Err(DeviceError::DeviceNotFound(id.into())),
            _ => {
                let phone = Arc::new(LocalPhone::new(&self.launcher, &listed)?);
                if !phone.available() {
                    return Err(DeviceError::DeviceNotFound(id.into()));
                }
                sessions.insert(id.to_owned(), phone.clone());
                phone
            }
        };
        if measure {
            let session = Session(phone.clone());
            if session.display_info().is_none() {
                session.measure().await?;
            }
        }
        Ok(phone)
    }

    async fn find(&self, id: &str, refresh: bool) -> DeviceResult<Listed> {
        self.phones(refresh)
            .await?
            .into_iter()
            .find(|phone| phone.id == id)
            .ok_or_else(|| DeviceError::DeviceNotFound(id.into()))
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
    registration: String,
    launcher: Launcher,
    descriptor: DeviceDescriptor,
    path: PathBuf,
    /// Keeping the folder open keeps its inode from naming another phone made at the same path.
    folder: Arc<File>,
    state: SessionState,
}

impl LocalPhone {
    fn matches(&self, row: &Listed) -> bool {
        self.available() && self.path == row.path && self.name() == row.name
    }

    /// Only a continuous listing of the same open directory can share this
    /// handle. Stopping invalidates old session state, including failure receipts.
    fn transition(&self, state: DeviceState) -> Self {
        let registration = if state == DeviceState::Shutdown {
            uuid::Uuid::new_v4().to_string()
        } else {
            self.registration.clone()
        };
        Self {
            registration,
            launcher: self.launcher.clone(),
            descriptor: DeviceDescriptor {
                state,
                ..self.descriptor.clone()
            },
            path: self.path.clone(),
            folder: self.folder.clone(),
            state: SessionState::default(),
        }
    }

    fn new(launcher: &Launcher, listed: &Listed) -> DeviceResult<Self> {
        Ok(Self {
            registration: uuid::Uuid::new_v4().to_string(),
            launcher: launcher.clone(),
            descriptor: describe(listed)
                .ok_or_else(|| DeviceError::DeviceNotFound(listed.id.clone()))?,
            path: listed.path.clone(),
            folder: Arc::new(
                File::open(&listed.path)
                    .map_err(|_| failure("Cannot open the simulator's folder."))?,
            ),
            state: SessionState::default(),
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

    async fn phone(&self, args: &[&str], seconds: u64) -> DeviceResult<Vec<u8>> {
        if !self.available() {
            return Err(DeviceError::DeviceNotFound(self.descriptor.id.clone()));
        }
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
        let token = tether_core::device::expected_registration(id)?;
        let phone = self.registered(id, token.as_deref(), false).await?;
        if !listed.is_ready() {
            // The launcher returns before the home screen is there.
            phone.phone(&["start"], 180).await?;
            phone.phone(&["wait", "home", "150"], 165).await?;
        }
        let ready = self.find(id, true).await?;
        if !ready.is_ready() {
            return Err(failure("The simulator did not become ready for input."));
        }
        if !phone.matches(&ready)
            || !self
                .sessions
                .lock()
                .await
                .get(id)
                .is_some_and(|now| now.registration == phone.registration)
        {
            return Err(DeviceError::DeviceNotFound(id.into()));
        }
        Ok(())
    }

    async fn shutdown(&self, id: &str) -> DeviceResult<()> {
        let listed = self.find(id, true).await?;
        let token = tether_core::device::expected_registration(id)?;
        let phone = self.registered(id, token.as_deref(), false).await?;
        if listed.state == "off" {
            return Ok(());
        }
        phone.phone(&["stop"], 60).await?;
        let stopped = self.find(id, true).await?;
        // Even if another client already refreshed the inventory, only the
        // same still-open directory can supply this operation's next token.
        let sessions = self.sessions.lock().await;
        let next = sessions
            .get(id)
            .filter(|next| {
                stopped.state == "off"
                    && phone.matches(&stopped)
                    && Arc::ptr_eq(&phone.folder, &next.folder)
            })
            .ok_or_else(|| DeviceError::DeviceNotFound(id.into()))?;
        tether_core::device::stopped_registration(
            id,
            &phone.registration,
            next.registration.clone(),
        )
    }

    async fn device_registration(&self, id: &str) -> DeviceResult<Option<String>> {
        Ok(Some(
            self.registered(id, None, false).await?.registration.clone(),
        ))
    }

    async fn open_registered_session(
        &self,
        id: &str,
        registration: &str,
    ) -> DeviceResult<Arc<dyn DeviceSession>> {
        Ok(Arc::new(Session(
            self.registered(id, Some(registration), true).await?,
        )))
    }

    async fn open_session(&self, id: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
        Ok(Arc::new(Session(self.registered(id, None, true).await?)))
    }
}

#[cfg(test)]
mod tests;

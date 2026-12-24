//! Puts a device back the way it was before a fleet hold changed it, before the next owner gets
//! it.
//!
//! [`tether_core::tools::restore`] says what to put back. This keeps that list for one hold: on
//! disk before anything changes, so that a Mac that was stopped in the middle finishes the work
//! when its link starts again, and behind a lock that each changing step holds to its end, so
//! that nothing is put back while a step may still change it. The machine's device sessions
//! decide when: they keep the device from everyone until [`HoldRestore::run`] says it is done.

use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value};
use tether_core::model::DeviceKind;
use tether_core::tools::ToolHost;
use tether_core::tools::restore::{self, Changes, Undo, Unreadable};
use tether_hub_link::agent::guest;
use tokio::sync::{Mutex, MutexGuard};

use crate::host::AgentHost;
use crate::screen::Fingers;

/// What a claim hears while the device's list of an earlier hold is not done.
pub(crate) const STILL_RESTORING: &str =
    "The Mac is still putting this device back the way it was. Try again shortly.";
/// More than the longest list a hold can write, one line for each change.
const RECORD_LIMIT: u64 = 4 * 1024 * 1024;

/// The lists of the holds that share a lease folder, beside it: the lease folder itself is
/// emptied at each start.
fn folder(lease: &Path) -> PathBuf {
    let name = lease.file_name().unwrap_or_default().to_string_lossy();
    lease.with_file_name(format!("{name}-restore"))
}

/// The file of `device`, by a digest: a device id says nothing in a folder listing.
fn path(lease: &Path, device: &str) -> PathBuf {
    folder(lease).join(format!("{}.json", guest::report_id(device)))
}

/// Whether a hold on `device` left something that is not put back yet, in this run or an
/// earlier one.
pub(crate) fn is_pending(lease: &Path, device: &str) -> bool {
    path(lease, device)
        .try_exists()
        // A folder that cannot be read says nothing about the device.
        .unwrap_or(true)
}

/// The list on disk, locked as long as it is open. Each line is the whole list; the last whole
/// line counts. A line cut off by a crash was being written before its change, so that change
/// never happened.
struct Record {
    file: File,
    path: PathBuf,
    /// How much of the file is whole lines.
    length: u64,
    written: Option<Changes>,
}

impl Record {
    /// A new list for a device without one.
    fn create(lease: &Path, device: &str) -> io::Result<Self> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder(lease))?;
        let path = path(lease, device);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        lock(&file)?;
        Ok(Self {
            file,
            path,
            length: 0,
            written: None,
        })
    }

    /// The list at `path` of a hold whose process ended, or None when it is in use or gone.
    fn left_behind(path: PathBuf) -> Option<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
            .open(&path)
            .ok()?;
        lock(&file).ok()?;
        // Its owner may have finished between the two calls.
        if !file.metadata().is_ok_and(|data| data.nlink() > 0) {
            return None;
        }
        let mut record = Self {
            file,
            path,
            length: 0,
            written: None,
        };
        let mut text = Vec::new();
        (&record.file)
            .take(RECORD_LIMIT)
            .read_to_end(&mut text)
            .ok()?;
        let whole = text
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |at| at + 1);
        record.length = whole as u64;
        let last = text[..whole]
            .split(|byte| *byte == b'\n')
            .rfind(|line| !line.is_empty());
        let Some(last) = last else {
            // Nothing was changed yet.
            let _ = record.remove();
            return None;
        };
        // A list this version cannot read stays, and keeps the device from agents.
        record.written = Some(serde_json::from_slice(last).ok()?);
        Some(record)
    }

    fn write(&mut self, changes: &Changes) -> io::Result<()> {
        if self.written.as_ref() == Some(changes) {
            return Ok(());
        }
        let mut line = serde_json::to_vec(changes)?;
        line.push(b'\n');
        let end = self.length + line.len() as u64;
        if end > RECORD_LIMIT {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        // Without what a failed write may have left.
        self.file.set_len(self.length)?;
        self.file.seek(SeekFrom::Start(self.length))?;
        self.file.write_all(&line)?;
        self.file.sync_data()?;
        self.length = end;
        self.written = Some(changes.clone());
        Ok(())
    }

    fn remove(&self) -> io::Result<()> {
        match std::fs::remove_file(&self.path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }
}

fn lock(file: &File) -> io::Result<()> {
    rustix::fs::flock(file, rustix::fs::FlockOperation::NonBlockingLockExclusive)?;
    Ok(())
}

/// What one hold has to put back.
pub(crate) struct Restore {
    tools: Arc<ToolHost>,
    host: Arc<dyn AgentHost>,
    device: String,
    owner: String,
    lease: PathBuf,
    state: Mutex<State>,
}

struct State {
    changes: Changes,
    record: Option<Record>,
    /// The device sessions know that this has to run when the hold ends.
    registered: bool,
    /// It ran, so the hold is over.
    closed: bool,
}

impl Restore {
    pub(crate) fn new(
        tools: Arc<ToolHost>,
        host: Arc<dyn AgentHost>,
        device: String,
        owner: String,
        lease: PathBuf,
    ) -> Arc<Self> {
        let state = Mutex::new(State {
            changes: Changes::new(device.clone()),
            record: None,
            registered: false,
            closed: false,
        });
        Arc::new(Self {
            tools,
            host,
            device,
            owner,
            lease,
            state,
        })
    }

    /// The hold's turn to change something. Whoever has it keeps the device from its next owner
    /// until the change is over. None once the hold ended.
    pub(crate) async fn turn(self: &Arc<Self>) -> Option<Turn<'_>> {
        let mut state = self.state.lock().await;
        if state.closed {
            return None;
        }
        if !state.registered {
            state.registered = self
                .host
                .restore_after_hold(
                    self.device.clone(),
                    self.owner.clone(),
                    HoldRestore(Work::Changes(self.clone())),
                )
                .await;
        }
        state.registered.then(|| Turn {
            restore: self.as_ref(),
            state,
        })
    }

    async fn run(&self) -> bool {
        let mut state = self.state.lock().await;
        state.closed = true;
        let State {
            changes, record, ..
        } = &mut *state;
        if !changes.put_back(&self.tools.registry).await {
            if let Some(record) = record {
                // A list that cannot be written keeps the longer one from before.
                let _ = record.write(changes);
            }
            return false;
        }
        if let Some(done) = record {
            if done.remove().is_err() {
                return false;
            }
            *record = None;
        }
        true
    }
}

/// See [`Restore::turn`].
pub(crate) struct Turn<'a> {
    restore: &'a Restore,
    state: MutexGuard<'a, State>,
}

impl Turn<'_> {
    /// Reads and writes down what `tool` is about to change. The step must not run after an
    /// error, which says why.
    pub(crate) async fn before(
        &mut self,
        tool: &str,
        arguments: &Map<String, Value>,
    ) -> Result<(), &'static str> {
        let registry = &self.restore.tools.registry;
        let session = registry
            .session(&self.restore.device)
            .await
            .map_err(|_| guest::FAILED)?;
        let undo = restore::before(&self.state.changes, session.as_ref(), tool, arguments)
            .await
            .map_err(|why| match why {
                Unreadable::NotThisDevice => guest::NOT_THIS_DEVICE,
                Unreadable::Now => guest::CANNOT_PUT_BACK,
                Unreadable::LocationUnavailable => guest::LOCATION_UNAVAILABLE,
            })?;
        if session.device().kind == DeviceKind::Emulator
            && matches!(undo.as_slice(), [Undo::Location { .. }])
        {
            // Persist the switch first. If a provider never responds, no location was
            // changed and restoring the switch is enough to free the emulator.
            self.remember(vec![Undo::LocationSwitch])?;
            restore::probe_location(session.as_ref())
                .await
                .map_err(|_| guest::LOCATION_UNAVAILABLE)?;
        }
        self.remember(undo)
    }

    fn remember(&mut self, undo: Vec<Undo>) -> Result<(), &'static str> {
        let mut changes = self.state.changes.clone();
        if !changes.add(undo) {
            return Err(guest::TOO_MANY_CHANGES);
        }
        if changes == self.state.changes {
            return Ok(());
        }
        if self.state.record.is_none() {
            let record = Record::create(&self.restore.lease, &self.restore.device);
            self.state.record = Some(record.map_err(|_| guest::NO_RECORD)?);
        }
        if let Some(record) = &mut self.state.record {
            record.write(&changes).map_err(|_| guest::NO_RECORD)?;
        }
        self.state.changes = changes;
        Ok(())
    }

    pub(crate) async fn confirm_location(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<(), &'static str> {
        let session = self
            .restore
            .tools
            .registry
            .session(&self.restore.device)
            .await
            .map_err(|_| guest::FAILED)?;
        restore::confirm_location(session.as_ref(), arguments)
            .await
            .map_err(|_| guest::FAILED)
    }

    /// The hold ended the call from `number` itself.
    pub(crate) fn call_ended(&mut self, number: &str) {
        let state = &mut *self.state;
        state.changes.call_ended(number);
        if let Some(record) = &mut state.record {
            // Ending a call twice does no harm.
            let _ = record.write(&state.changes);
        }
    }
}

/// What has to happen on a hold's device before the next owner gets it.
#[derive(Clone)]
pub struct HoldRestore(Work);

#[derive(Clone)]
enum Work {
    /// What the hold changed is put back.
    Changes(Arc<Restore>),
    /// The fingers its screen socket left down are lifted.
    Touches(Arc<Fingers>),
}

impl HoldRestore {
    pub(crate) fn touches(fingers: Arc<Fingers>) -> Self {
        Self(Work::Touches(fingers))
    }

    /// A name for the kind of work. A hold has at most one of each, and the device sessions keep
    /// them apart by it.
    pub fn kind(&self) -> &'static str {
        match self.0 {
            Work::Changes(_) => "holdChanges",
            Work::Touches(_) => "holdTouches",
        }
    }

    /// Waits for a step that is still on its way, puts everything back and says whether all of it
    /// is. After false it can be called again and goes on with what is left. Run it to its end:
    /// a dropped call stops in the middle.
    pub async fn run(&self) -> bool {
        match &self.0 {
            Work::Changes(changes) => changes.run().await,
            Work::Touches(fingers) => fingers.end().await,
        }
    }
}

/// Every list that an ended run of this machine left beside `lease`, with its device. The files
/// are locked before this returns, and the device's agents wait until each one has run
/// ([`is_pending`]). For a machine whose devices stay.
pub fn take_leftovers(
    lease: &Path,
    tools: &Arc<ToolHost>,
    host: &Arc<dyn AgentHost>,
) -> Vec<(String, HoldRestore)> {
    let Ok(entries) = std::fs::read_dir(folder(lease)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|kind| kind == "json"))
        .filter_map(|entry| {
            let record = Record::left_behind(entry.path())?;
            let changes = record.written.clone()?;
            // The name is made from the device's id; another one is not ours.
            if path(lease, &changes.device) != entry.path() {
                return None;
            }
            let device = changes.device.clone();
            let restore = Restore {
                tools: tools.clone(),
                host: host.clone(),
                device: device.clone(),
                owner: String::new(),
                lease: lease.to_owned(),
                state: Mutex::new(State {
                    changes,
                    record: Some(record),
                    registered: true,
                    closed: true,
                }),
            };
            Some((device, HoldRestore(Work::Changes(Arc::new(restore)))))
        })
        .collect()
}

#[cfg(test)]
mod tests;

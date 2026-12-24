//! What the Mac must still know about a hold after Tether ended without cleaning up.
//!
//! Each hold leaves small marker files beside its folder, named after the hold and the digest of
//! its device's id: one from its start until its files are deleted, and one while an operation of
//! the hold may be running on the device. A Tether that starts again reads the markers of ended
//! runs, and keeps a device out whose files it cannot delete or whose operation may still go on:
//! a tool that Tether started outlives a Tether that crashed.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::server::End;
use super::{DeviceOperation, WORKING_INTERVAL};

const HOLD: &str = "hold";
const RUNNING: &str = "running";
const PORTS: &str = "ports";
/// What a marker says when only a shutdown of the device ends the wait.
const UNTIL_SHUTDOWN: &str = "shutdown";
/// What a marker starts with when the operation restarts the device.
const RESTARTS: &str = "restart ";
/// The most of a marker that is read.
const MAX_MARKER: u64 = 64;

/// How long a device stays out after an operation whose end is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Until {
    /// Until this time, in seconds since 1970, or until the device was shut down.
    Time(u64),
    /// Until the device was shut down.
    Shutdown,
}

impl Until {
    fn after(limit: Duration) -> Self {
        Self::Time(now() + limit.as_secs())
    }

    pub(super) fn passed(self) -> bool {
        matches!(self, Self::Time(time) if time <= now())
    }
}

/// What a device stays out for: an operation that may still go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Wait {
    pub(super) until: Until,
    /// The operation shuts the device down and starts it again, so a device seen shut down says
    /// nothing about the operation's end: it may be the restart's own.
    pub(super) restarts: bool,
}

impl Wait {
    fn write(self, path: &Path) -> io::Result<()> {
        let until = match self.until {
            Until::Time(time) => time.to_string(),
            Until::Shutdown => UNTIL_SHUTDOWN.to_owned(),
        };
        let restarts = if self.restarts { RESTARTS } else { "" };
        std::fs::write(path, format!("{restarts}{until}"))
    }

    /// What the marker at `path` says. One that cannot be read, or was cut short, may be any
    /// operation's and waits for a shutdown; a time further ahead than any operation takes (the
    /// clock was set back) is brought within the longest one.
    fn read(path: &Path) -> Self {
        use std::io::Read;
        let mut text = String::new();
        let read = std::fs::File::open(path)
            .and_then(|file| file.take(MAX_MARKER).read_to_string(&mut text));
        let (restarts, until) = match text.strip_prefix(RESTARTS) {
            Some(until) => (true, until),
            None => (false, text.as_str()),
        };
        match (read, until.parse()) {
            (Ok(_), Ok(time)) => Self {
                until: Until::Time(time).min(Until::after(
                    DeviceOperation::LONGEST_LIMIT + WORKING_INTERVAL,
                )),
                restarts,
            },
            _ => Self {
                until: Until::Shutdown,
                restarts: restarts || until != UNTIL_SHUTDOWN,
            },
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// How markers name a device.
pub(super) fn digest(device: &str) -> String {
    use ring::digest::{SHA256, digest};
    digest(&SHA256, device.as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Whether an operation of an earlier hold on `device` may still go on, by the markers that every
/// run, this one or an ended one, left in the lease folder `folder`. What cannot be read says that
/// it may.
///
/// `checked_at`, in seconds since 1970, is when a person last made sure of a device that nothing
/// here shuts down, such as a lab phone. A marker from before it that would wait for a shutdown is
/// removed.
pub fn may_still_run(folder: &Path, device: &str, checked_at: i64) -> bool {
    let entries = |folder: &Path| match std::fs::read_dir(folder) {
        Ok(entries) => entries.collect::<io::Result<Vec<_>>>(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    };
    let device = digest(device);
    let Ok(sessions) = entries(folder) else {
        return true;
    };
    for session in sessions {
        if session.file_type().is_ok_and(|kind| !kind.is_dir()) {
            continue;
        }
        let Ok(markers) = entries(&session.path()) else {
            return true;
        };
        for leftover in markers
            .iter()
            .filter_map(|marker| Leftover::read(marker.path()))
        {
            let LeftoverKind::Operation(wait) = leftover.kind else {
                continue;
            };
            if leftover.device != device || wait.until.passed() {
                continue;
            }
            let checked = wait.until == Until::Shutdown
                && written(&leftover.marker).is_some_and(|written| written < checked_at);
            if checked {
                let _ = super::store::remove_any(&leftover.marker);
            }
            // The hold may have removed it itself since the folder was listed.
            if leftover.marker.exists() {
                return true;
            }
        }
    }
    false
}

/// When the file at `path` was last written, in seconds since 1970.
fn written(path: &Path) -> Option<i64> {
    let written = std::fs::metadata(path).ok()?.modified().ok()?;
    i64::try_from(written.duration_since(UNIX_EPOCH).ok()?.as_secs()).ok()
}

/// The markers of one hold.
pub struct HoldMarkers {
    hold: PathBuf,
    running: PathBuf,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// An operation started and has not said how it ended.
    started: bool,
    /// The longest wait an ended operation of this hold left.
    left: Option<Until>,
    /// The operation under way, or one that left the wait, restarts the device.
    restarts: bool,
}

impl State {
    fn wait(&mut self, until: Until) {
        self.left = self.left.max(Some(until));
    }

    fn marked(&self, until: Until) -> Wait {
        Wait {
            until,
            restarts: self.restarts,
        }
    }
}

impl HoldMarkers {
    /// Mark that a hold on `device`, whose files are in `folder`, begins.
    pub fn begin(folder: &Path, device: &str) -> io::Result<Arc<Self>> {
        let path = |kind: &str| {
            let hold = folder.file_name().unwrap_or_default().to_string_lossy();
            folder.with_file_name(format!("{hold}-{}.{kind}", digest(device)))
        };
        let markers = Self {
            hold: path(HOLD),
            running: path(RUNNING),
            state: Mutex::default(),
        };
        std::fs::write(&markers.hold, b"")?;
        Ok(Arc::new(markers))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The operation about to be marked restarts the device. Called before [`Self::running`].
    pub(super) fn restarts(&self) {
        self.state().restarts = true;
    }

    /// Mark that an operation which takes at most `limit` runs on the device. Called before it
    /// starts and again at least every [`WORKING_INTERVAL`] while it runs, since the question to
    /// the person at the Mac comes before the operation's own limit begins.
    pub(super) fn running(&self, limit: Duration, starts: bool) -> io::Result<()> {
        let mut state = self.state();
        if starts && std::mem::replace(&mut state.started, true) {
            // The last one never said how it ended.
            state.wait(Until::Shutdown);
        }
        let until = Until::after(limit + WORKING_INTERVAL);
        let written = state.left.max(Some(until)).unwrap_or(until);
        let result = state.marked(written).write(&self.running);
        if starts && result.is_err() {
            state.started = false;
        }
        result
    }

    /// Wait for `work`, the operation [`Self::running`] marked, and keep its marker current.
    pub(super) async fn while_running<T>(
        &self,
        limit: Duration,
        work: impl Future<Output = T>,
    ) -> T {
        let mut work = std::pin::pin!(work);
        loop {
            match tokio::time::timeout(WORKING_INTERVAL, &mut work).await {
                Ok(done) => return done,
                // A marker that cannot be written keeps the earlier time.
                Err(_) => drop(self.running(limit, false)),
            }
        }
    }

    /// The operation is over, as far as `end` can say.
    pub(super) fn ended(&self, end: End, limit: Duration) {
        let mut state = self.state();
        state.started = false;
        match end {
            End::Known => {}
            End::Stopped => state.wait(Until::after(limit)),
            End::TimedOut => state.wait(Until::Shutdown),
        }
        // A later operation of the hold is judged for itself once this one left nothing.
        state.restarts &= state.left.is_some();
        self.write_left(&state);
    }

    /// Whether an operation of the hold may still go on, once none of them runs in this process.
    pub(super) fn left(&self) -> Option<Wait> {
        let mut state = self.state();
        if std::mem::take(&mut state.started) {
            state.wait(Until::Shutdown);
            self.write_left(&state);
        }
        let until = state.left.filter(|until| !until.passed())?;
        Some(state.marked(until))
    }

    fn write_left(&self, state: &State) {
        // A marker that cannot be written keeps what it said while the operation ran.
        let _ = match state.left.filter(|until| !until.passed()) {
            Some(until) => state.marked(until).write(&self.running),
            None => super::store::remove_any(&self.running),
        };
    }

    /// The hold's files are deleted.
    pub(super) fn files_deleted(&self) {
        let _ = super::store::remove_any(&self.hold);
    }

    pub(super) fn hold_marker(&self) -> &Path {
        &self.hold
    }

    pub(super) fn running_marker(&self) -> &Path {
        &self.running
    }

    /// Names the hold's port rules among the reasons to keep a device. No file is written for
    /// it: a rule ends with the process that opened it.
    pub(super) fn ports_marker(&self) -> PathBuf {
        self.hold.with_extension(PORTS)
    }
}

/// A marker an ended run left.
pub(super) struct Leftover {
    pub(super) marker: PathBuf,
    /// The [`digest`] of the device's id.
    pub(super) device: String,
    pub(super) kind: LeftoverKind,
}

pub(super) enum LeftoverKind {
    /// The hold's files are, or were, in this folder.
    Files(PathBuf),
    /// An operation may still go on.
    Operation(Wait),
}

impl Leftover {
    /// The marker at `path`, or None for any other file.
    pub(super) fn read(path: PathBuf) -> Option<Self> {
        let hex = |text: &str, length| {
            text.len() == length && text.bytes().all(|byte| byte.is_ascii_hexdigit())
        };
        let (name, kind) = path.file_name()?.to_str()?.rsplit_once('.')?;
        let (hold, device) = name.split_once('-')?;
        if !hex(hold, 32) || !hex(device, 64) {
            return None;
        }
        let kind = match kind {
            HOLD => LeftoverKind::Files(path.with_file_name(hold)),
            RUNNING => LeftoverKind::Operation(Wait::read(&path)),
            _ => return None,
        };
        Some(Self {
            device: device.to_owned(),
            kind,
            marker: path,
        })
    }
}

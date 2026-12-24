//! The update folder: what an update has done so far, the lock its processes hold, what the
//! Mac's hub links know, and the copy of the previous version.

use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::os::fd::AsFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rustix::fs::{FlockOperation, flock};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tether_service::{Home, Identity, Kind, Platform, Service, files};

use crate::package::Package;
use crate::{Outcome, Progress, Reason, Stage, Version, valid_id};

const FORMAT: u32 = 1;
const FILE_LIMIT: u64 = 64 << 10;
/// Notes of hub links read at once: a Mac has one or two, and one for each of its workers.
const LINKS: usize = 64;
const OUTPUT_LIMIT: u64 = 1 << 20;

/// Seconds since 1970.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_secs()).unwrap_or(0))
}

/// One service that runs from the package.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Managed {
    /// `hub`, `mac` or `workers`.
    kind: String,
    #[serde(default)]
    suffix: Option<String>,
    /// The program's name: `tether`, or `tether-fleet` for the workers.
    pub program: String,
    /// Whether it ran when the update began. One a person stopped stays stopped.
    pub on: bool,
    /// Whether it was connected to its hub just before it was stopped.
    #[serde(default)]
    pub joined: bool,
    /// The targets of a supervisor that had a worker connected to the hub just before it was
    /// stopped: with the new version each has to have one again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answering: Vec<String>,
}

impl Managed {
    pub fn new(service: &Service, program: String, on: bool) -> Self {
        Self {
            kind: service.kind.word().to_owned(),
            suffix: service.suffix.clone(),
            program,
            on,
            joined: false,
            answering: Vec::new(),
        }
    }

    pub fn service(&self) -> Option<Service> {
        Some(Service::new(Kind::parse(&self.kind)?, self.suffix.clone()))
    }
}

/// An update, from the moment it was accepted until the next one replaces it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    format: u32,
    #[serde(flatten)]
    pub progress: Progress,
    pub now: bool,
    /// The folder a person named for the hub's backup, and the backup once it is there.
    #[serde(default)]
    pub backup: Option<PathBuf>,
    #[serde(default)]
    pub backed_up: Option<PathBuf>,
    pub package: Package,
    pub services: Vec<Managed>,
    /// The copy of the previous version, once it is complete.
    #[serde(default)]
    pub copy: Option<PathBuf>,
    /// Whether the services ran from the copy already, after an update that went back.
    #[serde(default)]
    pub from_copy: bool,
    /// Whether the package manager was started: after a crash the installation is looked at, not
    /// repeated.
    #[serde(default)]
    pub installer: bool,
    /// How often the present stage was begun.
    #[serde(default)]
    pub tries: u32,
    /// What went wrong in the words of this machine: paths, a service's last lines. It is shown
    /// to the person here and never sent anywhere.
    #[serde(default)]
    pub detail: Option<String>,
    /// The process that does the work, for people who look for it.
    #[serde(default)]
    pub worker: Option<u32>,
}

impl State {
    pub fn new(progress: Progress, package: Package, services: Vec<Managed>) -> Self {
        Self {
            format: FORMAT,
            progress,
            now: false,
            backup: None,
            backed_up: None,
            package,
            services,
            copy: None,
            from_copy: false,
            installer: false,
            tries: 0,
            detail: None,
            worker: None,
        }
    }

    pub fn finished(&self) -> bool {
        self.progress.outcome.is_some()
    }

    pub fn go(&mut self, stage: Stage) {
        self.progress.stage = stage;
        self.tries = 0;
    }

    pub fn finish(&mut self, outcome: Outcome) {
        self.progress.outcome = Some(outcome);
        self.progress.finished_at = Some(now());
    }

    /// Remembers the first thing that went wrong.
    pub fn failed(&mut self, reason: Reason, detail: Option<String>) {
        if self.progress.reason.is_none() {
            self.progress.failed_at = Some(self.progress.stage);
            self.progress.reason = Some(reason);
            self.detail = detail;
        }
    }

    pub fn has(&self, kind: Kind) -> bool {
        self.services
            .iter()
            .any(|service| service.kind == kind.word())
    }
}

/// What a hub link of this Mac knows, in a file per process.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkNote {
    pub pid: u32,
    pub connected: bool,
    /// Since when it is connected, or not.
    pub since: i64,
    /// Whether the hub can keep this Mac's devices back during an update.
    pub pauses: bool,
    /// What the hub said about the running update.
    #[serde(default)]
    pub noted: Option<crate::Noted>,
    /// Whether it is the link of a supervisor's worker.
    #[serde(default)]
    pub worker: bool,
}

#[derive(Serialize, Deserialize)]
struct Newest {
    version: Version,
    at: i64,
}

/// The lock, held for as long as this file, or a copy another process inherited, is open.
#[derive(Debug)]
pub struct Lock(pub File);

/// The private folder of one build's updates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    root: PathBuf,
}

impl Folder {
    pub fn at(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn of(home: &Home, identity: &Identity, platform: Platform) -> Self {
        Self::at(match platform {
            Platform::Launchd => home
                .home
                .join("Library/Application Support")
                .join(identity.display_name())
                .join("Update"),
            Platform::Systemd => home
                .state_home
                .clone()
                .unwrap_or_else(|| home.home.join(".local/state"))
                .join(match identity.variant() {
                    Some(variant) => format!("tether-update-{variant}"),
                    None => "tether-update".to_owned(),
                }),
        })
    }

    pub fn path(&self) -> &Path {
        &self.root
    }

    /// Makes the folder, or checks that it is this user's own.
    pub fn open(&self) -> Result<(), String> {
        files::private_folder(&self.root)?;
        if let Some(problem) = files::inspect(&self.root, true) {
            match problem {
                files::Problem::Loose { .. } => files::tighten(&self.root, true)?,
                other => return Err(format!("{} {other}.", self.root.display())),
            }
        }
        files::private_folder(&self.links_folder())
    }

    /// Where the copy of the previous version is, in a folder named after the version.
    pub fn previous(&self) -> PathBuf {
        self.root.join("Previous")
    }

    /// What the package manager printed last.
    pub fn output(&self) -> PathBuf {
        self.root.join("output.log")
    }

    fn links_folder(&self) -> PathBuf {
        self.root.join("Links")
    }

    fn read<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>, String> {
        let path = self.root.join(name);
        match files::read_own(&path, FILE_LIMIT)? {
            None => Ok(None),
            Some(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|error| format!("{} cannot be read: {error}", path.display())),
        }
    }

    fn write<T: Serialize>(&self, path: &Path, value: &T) -> Result<(), String> {
        let text = serde_json::to_string(value).map_err(|error| error.to_string())?;
        files::write_private(path, &text)
    }

    /// The last update, finished or not.
    pub fn state(&self) -> Result<Option<State>, String> {
        self.read::<State>("state.json")
            .map(|state| state.filter(|state| valid_id(&state.progress.id)))
    }

    pub fn write_state(&self, state: &State) -> Result<(), String> {
        self.write(&self.root.join("state.json"), state)
    }

    /// Takes the lock, or says that another update has it.
    pub fn lock(&self) -> Result<Option<Lock>, String> {
        let file = self.open_lock("lock")?;
        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(Some(Lock(file))),
            Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
            Err(error) => Err(format!("Could not lock {}: {error}", self.root.display())),
        }
    }

    fn open_lock(&self, name: &str) -> Result<File, String> {
        let path = self.root.join(name);
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)
            .map_err(|error| format!("Could not open {}: {error}", path.display()))
    }

    /// The lock a process was given: `file` is the lock file, and it has the lock.
    pub fn given(&self, file: File) -> Option<Lock> {
        let own = std::fs::symlink_metadata(self.root.join("lock")).ok()?;
        let given = file.metadata().ok()?;
        let same = (own.dev(), own.ino()) == (given.dev(), given.ino());
        (same && flock(&file, FlockOperation::NonBlockingLockExclusive).is_ok())
            .then_some(Lock(file))
    }

    /// The lock the package manager inherits, so that one a killed updater left behind is
    /// noticed. Waits for it with `sleep` for at most `within`.
    pub fn installer_lock(
        &self,
        within: Duration,
        sleep: &dyn Fn(Duration),
    ) -> Result<Option<File>, String> {
        const POLL: Duration = Duration::from_millis(500);
        let file = self.open_lock("installer.lock")?;
        let mut waited = Duration::ZERO;
        loop {
            match flock(&file, FlockOperation::NonBlockingLockExclusive) {
                Ok(()) => return Ok(Some(file)),
                Err(rustix::io::Errno::WOULDBLOCK) if waited < within => {
                    sleep(POLL);
                    waited += POLL;
                }
                Err(rustix::io::Errno::WOULDBLOCK) => return Ok(None),
                Err(error) => return Err(format!("Could not lock the installer: {error}")),
            }
        }
    }

    /// Whether a process works on the update in `state.json`.
    pub fn is_locked(&self) -> bool {
        let Ok(file) = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(self.root.join("lock"))
        else {
            return false;
        };
        // Shared, so that two that look at once do not see each other. The file closes at the
        // end, and the lock goes with it.
        matches!(
            flock(file.as_fd(), FlockOperation::NonBlockingLockShared),
            Err(rustix::io::Errno::WOULDBLOCK)
        )
    }

    /// The last update as it stands: one that did not finish and that no process works on was
    /// interrupted.
    pub fn progress(&self) -> Option<Progress> {
        let mut state = self.state().ok()??;
        if !state.finished() && !self.is_locked() {
            // It may have finished between the two looks.
            state = self.state().ok()??;
            if !state.finished() {
                state.failed(Reason::Interrupted, None);
                state.progress.outcome = Some(Outcome::Failed);
                state.progress.finished_at = None;
            }
        }
        let mut progress = state.progress;
        progress.noted =
            progress.outcome.is_some() && self.noted().as_deref() == Some(&progress.id);
        Some(progress)
    }

    /// Whether `program` belongs to the package that is being updated, or to the copy of it.
    pub fn concerns(&self, program: &Path) -> bool {
        crate::copy::version_of(self, program).is_some()
            || self
                .state()
                .ok()
                .flatten()
                .is_some_and(|state| state.package.holds(program))
    }

    /// The id of the update whose end a hub noted.
    fn noted(&self) -> Option<String> {
        files::read_own(&self.root.join("noted"), 128)
            .ok()?
            .map(|id| id.trim().to_owned())
    }

    pub fn note(&self, id: &str) -> Result<(), String> {
        files::write_private(&self.root.join("noted"), id)
    }

    pub fn newest(&self) -> Option<Version> {
        self.read::<Newest>("newest.json")
            .ok()?
            .map(|newest| newest.version)
    }

    pub fn write_newest(&self, version: Version) -> Result<(), String> {
        let newest = Newest { version, at: now() };
        self.write(&self.root.join("newest.json"), &newest)
    }

    pub fn write_link(&self, note: &LinkNote) -> Result<(), String> {
        let path = self.links_folder().join(format!("{}.json", note.pid));
        self.write(&path, note)
    }

    pub fn remove_link(&self, pid: u32) {
        let _ = files::remove(&self.links_folder().join(format!("{pid}.json")));
    }

    /// The notes of the links whose process is `alive`; the others are removed.
    pub fn links(&self, alive: &dyn Fn(u32) -> bool) -> Vec<LinkNote> {
        let mut notes = Vec::new();
        for entry in std::fs::read_dir(self.links_folder())
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = entry.file_name();
            let Some(pid) = name
                .to_str()
                .and_then(|name| name.strip_suffix(".json"))
                .and_then(|pid| pid.parse::<u32>().ok())
            else {
                continue;
            };
            if !alive(pid) {
                self.remove_link(pid);
                continue;
            }
            let note = files::read_own(&entry.path(), FILE_LIMIT).ok().flatten();
            if let Some(note) = note.and_then(|text| serde_json::from_str::<LinkNote>(&text).ok())
                && note.pid == pid
                && notes.len() < LINKS
            {
                notes.push(note);
            }
        }
        notes
    }

    /// A fresh file for what the package manager prints, which stops growing at its limit.
    pub fn fresh_output(&self) -> Output {
        let _ = files::remove(&self.output());
        Output {
            file: OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(self.output())
                .ok(),
            left: OUTPUT_LIMIT,
        }
    }
}

pub struct Output {
    file: Option<File>,
    left: u64,
}

impl Output {
    pub fn add(&mut self, text: &str) {
        let room = usize::try_from(self.left)
            .unwrap_or(usize::MAX)
            .min(text.len());
        if let Some(file) = &mut self.file
            && file.write_all(&text.as_bytes()[..room]).is_ok()
        {
            self.left -= room as u64;
        }
    }
}

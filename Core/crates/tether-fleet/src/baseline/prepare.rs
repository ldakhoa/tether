//! One guest that a person sets up and then saves as a baseline.
//!
//! A preparation is one private folder in the pool, `.tether-preparations/<name@version>`: a
//! record, the state folder of the one `tether serve` that runs the guest, its log and its local
//! socket. That process takes no numbered pool slot and never joins a hub, so nothing can lease
//! the guest. `save` has it shut down, seals its files and then removes the preparation;
//! `discard` only removes it. Both act only on the device the process said it created, in the
//! folder that was there when it said so.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rustix::process::Signal;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tether_android_host::world::{AVD_PREFIX, is_worker_avd_name};
use tether_fleet_client::worker::image::Step;
use tether_fleet_client::worker::installed::Installed;
use tether_fleet_client::worker::{Baseline, Platform, auto, changing, hold, private_dir, version};

use super::seal::{self, Machine, Stopped, device_files};
use crate::workers::child::{self, Reader};
use crate::workers::recover::{self, Guest, Place, Storage};
use crate::workers::store::{self, DirLock};
use crate::workers::{SOCKET_LIMIT, now_ms};

const STORE: &str = ".tether-preparations";
const MAX_ENTRIES: usize = 256;
const DRAIN: &str = ".tether-drain";
const RECORD: &str = "prep.json";
const STATE: &str = "state";
const LOG: &str = "log";
const ERRORS: &str = "err";
const SOCKET: &str = "s";
/// A cold first start, with the wait for the guest to become quiet.
const START_WAIT: Duration = Duration::from_secs(20 * 60);
/// The wait for quiet and the shutdown.
const STOP_WAIT: Duration = Duration::from_secs(10 * 60);
const KEPT: &str =
    "The prepared device is kept. Try again, or remove it with baseline prepare --discard.";

const NOT_REMOVED: &str = "Cannot remove the preparation's folder.";
const UNCONFIRMED_IMAGE: &str =
    "Cannot confirm system.img and Pkg.Revision of the prepared Android system image.";
const UNCONFIRMED_RUNTIME: &str =
    "Cannot confirm the installed simulator runtime build. Check the runtime in Xcode.";
const UNCONFIRMED_DEVICE: &str =
    "Cannot confirm that the preparation started the device it created.";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    version: u32,
    /// The version this becomes.
    pub id: String,
    /// The pin of the baseline it was made from.
    pub from: String,
    /// The installed build when the guest was made. Older preparations omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    build: Option<String>,
    /// Milliseconds since 1970.
    pub created_at: u64,
    /// Device and inode of the state folder.
    state: [u64; 2],
    #[serde(default)]
    pid: Option<i32>,
    /// Written before the process starts, to tell it from a later one with the same number.
    #[serde(default)]
    spawned_at: Option<u64>,
    #[serde(default)]
    pub device: Option<String>,
    /// Device and inode of the guest's folder when its process said it had created it.
    #[serde(default)]
    files: Option<[u64; 2]>,
    /// The guest started and could be set up.
    #[serde(default)]
    pub ready: bool,
}

/// What the log of a preparation's process says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Told {
    device: Option<String>,
    started: bool,
    inconsistent: bool,
    /// The guest was shut down in order: all its writes are in its files.
    whole: bool,
    /// Shut down for a save, after waiting for it to become quiet.
    quiet: bool,
    error: Option<String>,
}

impl Told {
    fn line(&mut self, line: &[u8]) {
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let text = |key: &str| value[key].as_str();
        match text("event") {
            Some("provisioned") => {
                self.whole = false;
                self.quiet = false;
                // A private daemon makes exactly one guest. Never replace the first
                // ID (also used to check ownership on discard) with a later report.
                if self.device.is_some() || self.started {
                    self.inconsistent = true;
                    return;
                }
                self.device = text("device")
                    .filter(|device| {
                        (1..=64).contains(&device.len())
                            && device
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
                    .map(str::to_owned);
                self.inconsistent |= self.device.is_none();
            }
            Some("warmed" | "started") => {
                // Boot and startup both name the one device that was provisioned.
                self.started |= text("event") == Some("started");
                self.inconsistent |=
                    self.device.is_none() || text("device") != self.device.as_deref();
            }
            Some("prepared") => {
                // A running guest emits a settling result before its disks are flushed. A
                // device already off when the process got the save signal has no such result.
                self.whole = self.device.is_some()
                    && text("device") == self.device.as_deref()
                    && matches!(text("quiet"), Some("true" | "false"));
                self.quiet = self.whole && text("quiet") == Some("true");
            }
            Some("kept") => {
                self.whole = false;
                self.quiet = false;
            }
            Some("error") => {
                self.whole = false;
                self.quiet = false;
                self.error = text("message").map(|text| {
                    text.chars()
                        .filter(|c| !c.is_control())
                        .take(500)
                        .collect::<String>()
                });
            }
            _ => {}
        }
    }

    fn ready_device(&self, record: &Record, platform: Platform) -> Result<&str, &'static str> {
        let device = self.device.as_deref().ok_or(UNCONFIRMED_DEVICE)?;
        let valid = match platform {
            Platform::Ios => recover::is_uuid(device),
            Platform::Android => {
                is_worker_avd_name(device)
                    && (cfg!(debug_assertions) || device.starts_with(AVD_PREFIX))
            }
        };
        if !valid
            || !self.started
            || self.inconsistent
            || record.device != self.device
            || record.files.is_none()
        {
            return Err(UNCONFIRMED_DEVICE);
        }
        Ok(device)
    }
}

fn identity(path: &Path) -> Option<[u64; 2]> {
    use std::os::unix::fs::MetadataExt;
    let info = std::fs::symlink_metadata(path).ok()?;
    info.is_dir().then(|| [info.dev(), info.ino()])
}

fn place() -> Place {
    Place {
        name: "The preparation".into(),
        kept: "The preparation stays.".into(),
    }
}

pub struct Preparation {
    pool: PathBuf,
    dir: PathBuf,
    pub record: Record,
    _lock: DirLock,
}

fn folder(pool: &Path, id: &str) -> PathBuf {
    pool.join(STORE).join(id)
}

/// The record in one preparation's folder. `Ok(None)` when it has none: its creation was killed.
fn read(dir: &Path, id: &str) -> Result<Option<Record>, String> {
    let damaged = || "This preparation's record is damaged. Inspect its folder by hand.".to_owned();
    let Some(bytes) = store::read_private(&dir.join(RECORD), 8 << 10).map_err(|_| damaged())?
    else {
        return Ok(None);
    };
    serde_json::from_slice::<Record>(&bytes)
        .ok()
        .filter(|record| record.version == 1 && record.id == id)
        .map(Some)
        .ok_or_else(damaged)
}

/// The preparations of a pool, in the order of their names, with whether each one's guest runs.
/// Removal relies on this list even for a stopped preparation, so never return a partial scan.
pub fn list(pool: &Path) -> Result<Vec<(Record, bool)>, String> {
    const UNREADABLE: &str =
        "Cannot read all preparations. Inspect the pool's preparations folder.";
    let dir = pool.join(STORE);
    match std::fs::symlink_metadata(&dir) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(UNREADABLE.into()),
        Ok(_) => {}
    }
    let root = private_dir(rustix::fs::CWD, &dir)
        .map_err(|_| "The pool's preparations are not private to this account.")?;
    let names = std::fs::read_dir(&dir).map_err(|_| UNREADABLE)?;
    let mut found = Vec::new();
    for (index, name) in names.enumerate() {
        if index >= MAX_ENTRIES {
            return Err(format!(
                "The preparations folder has more than {MAX_ENTRIES} entries. Save or discard individual preparations first."
            ));
        }
        let name = name.map_err(|_| UNREADABLE)?.file_name();
        let Some(id) = name.to_str().filter(|id| version(id).is_ok()) else {
            continue;
        };
        // Only a missing record in a real private folder can mean creation was interrupted.
        private_dir(&root, Path::new(id))
            .map_err(|_| "A preparation is not a private folder owned by this account.")?;
        if let Some(record) = read(&dir.join(id), id)? {
            let runs = child::process(record.pid, record.spawned_at).is_some();
            found.push((record, runs));
        }
    }
    found.sort_by(|a, b| version(&a.0.id).cmp(&version(&b.0.id)));
    Ok(found)
}

#[derive(Clone, Copy)]
pub enum Source<'a> {
    Version(&'a str),
    Kind {
        platform: Platform,
        model: &'a str,
        os: &'a str,
        image_tag: Option<&'a str>,
    },
}

/// What a new preparation starts.
pub struct Start<'a> {
    pub pool: &'a Path,
    pub id: &'a str,
    pub from: Source<'a>,
    pub installed: &'a Installed,
    /// The `tether` command that runs the guest.
    pub program: &'a Path,
}

fn arguments(pool: &Path, dir: &Path, from: &str) -> Vec<String> {
    let text = |path: PathBuf| path.to_string_lossy().into_owned();
    [
        "serve",
        "--json",
        "--no-web",
        "--detached",
        // The person who prepares the device is the one who runs these commands, and there is
        // nobody else to ask: the socket is private to this account.
        "--allow",
        "all",
        "--socket",
        &text(dir.join(SOCKET)),
        "--state-dir",
        &text(dir.join(STATE)),
        "--fleet-worker-pool",
        &text(pool.to_owned()),
        "--fleet-baseline",
        from,
        "--fleet-prepare",
    ]
    .map(str::to_owned)
    .to_vec()
}

impl Preparation {
    /// Opens the preparation of `id` for one command at a time.
    pub fn open(pool: &Path, id: &str) -> Result<Self, String> {
        version(id)?;
        let dir = folder(pool, id);
        if std::fs::symlink_metadata(&dir).is_err() {
            return Err(format!(
                "There is no preparation of {id} in this pool. Start one with tether-fleet baseline prepare."
            ));
        }
        let lock = Self::lock(&dir)?;
        let record = read(&dir, id)?
            .ok_or("This preparation never started. Remove it with baseline prepare --discard.")?;
        Ok(Self {
            pool: pool.to_owned(),
            dir,
            record,
            _lock: lock,
        })
    }

    fn lock(dir: &Path) -> Result<DirLock, String> {
        DirLock::try_take(dir)?
            .ok_or_else(|| "Another command works on this preparation. Wait for it.".into())
    }

    /// Creates the folder and starts the process that makes and starts the guest.
    pub fn start(start: &Start<'_>) -> Result<Self, String> {
        let Start {
            pool,
            id,
            from,
            installed,
            program,
        } = *start;
        version(id)?;
        let baselines = Baseline::list(pool)?;
        if baselines.iter().any(|one| one.id() == id) {
            return Err("This version already exists. Choose a new version.".into());
        }
        if std::fs::symlink_metadata(pool.join(DRAIN)).is_ok() {
            return Err("This pool is drained, so no device is prepared in it. Run tether-fleet pool resume first.".into());
        }
        let dir = folder(pool, id);
        if dir.join(SOCKET).as_os_str().len() > SOCKET_LIMIT {
            return Err("The path of this pool is too long for the preparation's local socket. Use a pool with a shorter path or a shorter name.".into());
        }
        if !program.is_file() {
            return Err("The tether command was not found. Name it with --daemon.".into());
        }
        let from = match from {
            Source::Version(pin) => hold(pool, pin)?,
            Source::Kind {
                platform,
                model,
                os,
                image_tag,
            } => {
                let recipe =
                    auto::for_preparation(pool, id, platform, model, os, image_tag, installed)?;
                hold(pool, &recipe.pin())?
            }
        };
        let source = &from.baseline;
        if source.container().is_some() || source.model_and_image().0 == "phone-live" {
            return Err("Choose a Mac simulator or native emulator recipe for preparation.".into());
        }
        // A recipe has no saved build to compare against. Record what it will start with,
        // even for an explicit --from that did not go through the installed model catalog.
        let build = installed
            .preparation_build(source)
            .filter(|build| !build.trim().is_empty())
            .ok_or(match source.platform() {
                Platform::Ios => UNCONFIRMED_RUNTIME,
                Platform::Android => UNCONFIRMED_IMAGE,
            })?;
        if source.image().is_some() {
            if let Some(stale) = installed.stale(source, None, now_ms() / 1000) {
                return Err(stale.sentence().into());
            }
            from.verify()?;
        }
        store::ensure_dir(&pool.join(STORE))?;
        if !store::ensure_dir(&dir)? {
            return Err(format!(
                "There is already a preparation of {id}. Save it, or remove it with baseline prepare --discard."
            ));
        }
        let lock = Self::lock(&dir)?;
        store::ensure_dir(&dir.join(STATE))?;
        let mut one = Self {
            pool: pool.to_owned(),
            record: Record {
                version: 1,
                id: id.to_owned(),
                from: from.baseline.pin(),
                build: Some(build),
                created_at: now_ms(),
                state: identity(&dir.join(STATE)).ok_or("Cannot read the new state folder.")?,
                pid: None,
                spawned_at: Some(now_ms()),
                device: None,
                files: None,
                ready: false,
            },
            dir,
            _lock: lock,
        };
        if let Err(error) = one.launch(program) {
            // Nothing runs, so there is no guest: only the empty folder and its files go.
            let _ = std::fs::remove_dir(one.state());
            let _ = one.remove_files();
            return Err(error);
        }
        Ok(one)
    }

    /// Publish the pinned source under the same lock as removal. Keep the source hold
    /// from start until launch, but release the pool lock before touching the daemon.
    fn publish_record(&self) -> Result<(), String> {
        let _change = changing(&self.pool)?;
        Baseline::load(&self.pool, &self.record.from)?;
        self.write()
    }

    fn launch(&mut self, program: &Path) -> Result<(), String> {
        self.publish_record()?;
        let log = |name: &str| {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .append(true)
                .create_new(true)
                .mode(0o600)
                .open(self.dir.join(name))
                .map_err(|_| "Cannot create the preparation's log.".to_owned())
        };
        let mut command = Command::new(program);
        command
            .args(arguments(&self.pool, &self.dir, &self.record.from))
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .stdout(log(LOG)?)
            .stderr(log(ERRORS)?);
        for name in child::PASSED {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        {
            // Its own process group: Ctrl-C ends this command and not the guest.
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut process = command
            .spawn()
            .map_err(|_| "Cannot start tether for the preparation.".to_owned())?;
        self.record.pid = i32::try_from(process.id()).ok();
        if let Err(error) = self.write() {
            // Nobody could find it again. It has had no time to make a guest.
            let _ = process.kill();
            let _ = process.wait();
            return Err(error);
        }
        // Reaped here while this command lives, so that `running` sees its end.
        std::thread::spawn(move || process.wait());
        Ok(())
    }

    fn write(&self) -> Result<(), String> {
        let bytes = serde_json::to_vec(&self.record).map_err(|_| "Cannot encode the record.")?;
        store::write_private(&self.dir.join(RECORD), &bytes)
    }

    fn state(&self) -> PathBuf {
        self.dir.join(STATE)
    }

    pub fn socket(&self) -> PathBuf {
        self.dir.join(SOCKET)
    }

    /// The process that runs the guest, while it runs.
    fn process(&self) -> Option<i32> {
        child::process(self.record.pid, self.record.spawned_at)
    }

    /// True while the process runs or anything holds the state folder's lock.
    fn running(&self) -> bool {
        self.process().is_some()
            || (self.state().exists() && DirLock::held(&self.state()).unwrap_or(true))
    }

    fn told(&self) -> Told {
        let mut told = Told::default();
        let _ = Reader::top().scan(&self.dir.join(LOG), |line| {
            if let Some(line) = line {
                told.line(line);
            }
        });
        told
    }

    /// Waits until the guest can be set up. The device its process names is written down with
    /// the identity of its folder as soon as it is there.
    pub fn wait_until_ready(&mut self) -> Result<String, String> {
        let platform = Baseline::load(&self.pool, &self.record.from)?.platform();
        let began = Instant::now();
        loop {
            // Looked at before the log, so that nothing it wrote last is missed.
            let ended = !self.running();
            let told = self.told();
            if self.record.device.is_none()
                && let Some(device) = told.device.clone()
            {
                self.record.files = identity(&device_files(&self.state(), platform, &device));
                self.record.device = Some(device);
                self.write()?;
            }
            if told.started && !ended {
                let device = told.ready_device(&self.record, platform)?;
                if identity(&self.state()) != Some(self.record.state)
                    || identity(&device_files(&self.state(), platform, device)) != self.record.files
                {
                    return Err(UNCONFIRMED_DEVICE.into());
                }
                self.record.ready = true;
                self.write()?;
                return Ok(device.to_owned());
            }
            if ended {
                return Err(told
                    .error
                    .unwrap_or_else(|| "The device did not start.".into()));
            }
            if began.elapsed() > START_WAIT {
                return Err("The device did not start in time.".into());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn stop(&self, signal: Signal, wait: Duration) -> Result<(), String> {
        if !self.running() {
            return Ok(());
        }
        let Some(pid) = self.process() else {
            // The process may have ended since the look above, and its lock goes a moment later.
            if recover::wait_until(Duration::from_secs(2), || !self.running()) {
                return Ok(());
            }
            return Err("Another process holds the preparation's state. Stop it first.".into());
        };
        child::signal(pid, signal);
        if recover::wait_until(wait, || !self.running()) {
            Ok(())
        } else {
            Err("The preparation did not stop in time. It was left running.".into())
        }
    }

    /// The one guest of this preparation, checked against its record.
    fn storage(&self, machine: &dyn Machine) -> Result<Storage, String> {
        if self.state().exists() && identity(&self.state()) != Some(self.record.state) {
            return Err("The preparation's state folder was replaced. Inspect it by hand.".into());
        }
        let told = self.told();
        let device = self.record.device.clone().or(told.device);
        let found = recover::storage(&self.state(), &place(), device.as_deref(), false, machine)?;
        let files = match &found.guest {
            Guest::Simulator(udid) => Some(device_files(&self.state(), Platform::Ios, udid)),
            Guest::Emulator {
                name, avd: true, ..
            } => Some(device_files(&self.state(), Platform::Android, name)),
            _ => None,
        };
        if let (Some(files), Some(expected)) = (files, self.record.files)
            && identity(&files) != Some(expected)
        {
            return Err("The prepared device's folder was replaced. Inspect it by hand.".into());
        }
        Ok(found)
    }

    /// Shuts the guest down and seals its files as the version. After an error there is no such
    /// version and the preparation can be saved again.
    pub fn save(
        &mut self,
        machine: &dyn Machine,
        step: &mut dyn FnMut(Step) -> Result<(), &'static str>,
    ) -> Result<Baseline, String> {
        let like = Baseline::load(&self.pool, &self.record.from)?;
        if Baseline::list(&self.pool)?
            .iter()
            .any(|one| one.id() == self.record.id)
        {
            return Err("This version already exists. Choose a new version.".into());
        }
        if !self.record.ready && self.running() {
            // The command that prepared it was interrupted, but its device goes on.
            self.wait_until_ready()?;
        }
        if !self.record.ready {
            return Err("This device never finished starting, so there is nothing to save.".into());
        }
        // An older command may have recorded readiness on a bare started event.
        self.told().ready_device(&self.record, like.platform())?;
        // The process waits until the guest is quiet, shuts it down and leaves its files.
        self.stop(Signal::USR1, STOP_WAIT)?;
        let told = self.told();
        told.ready_device(&self.record, like.platform())?;
        let found = self.storage(machine)?;
        let android = if like.platform() == Platform::Android {
            let build = machine
                .prepared_android_build(&like)
                .ok_or(UNCONFIRMED_IMAGE)?;
            if self
                .record
                .build
                .as_ref()
                .is_some_and(|expected| expected != &build)
            {
                return Err("The Android system image changed. Prepare a new device.".into());
            }
            Some(build)
        } else {
            None
        };
        let stopped = Stopped {
            state: &self.state(),
            storage: &found,
            expected_build: self.record.build.as_deref().or(android.as_deref()),
            whole: told.whole && self.record.device == told.device,
            quiet: told.quiet && self.record.device == told.device,
        };
        // The disk or package can disappear during a long copy. Check once more under
        // the publication lock, before a worker can see the new version.
        let mut checked = |stage| {
            step(stage)?;
            if stage == Step::Publishing
                && let Some(build) = &android
                && machine.prepared_android_build(&like).as_ref() != Some(build)
            {
                return Err(UNCONFIRMED_IMAGE);
            }
            Ok(())
        };
        seal::seal(
            &self.pool,
            &self.record.id,
            &like,
            &stopped,
            machine,
            &mut checked,
        )
        .map_err(|refused| refused.sentence)
    }

    /// Stops the guest and removes it with everything else in this preparation's folder.
    pub fn remove(self, machine: &dyn Machine) -> Result<(), String> {
        self.stop(Signal::TERM, STOP_WAIT)?;
        let found = self.storage(machine)?;
        recover::remove_guest(&self.state(), &place(), &found, machine)?;
        if self.state().exists() {
            // Nothing of a guest is left: only what the process kept beside it, in the folder
            // this preparation created.
            std::fs::remove_dir_all(self.state()).map_err(|_| NOT_REMOVED)?;
        }
        self.remove_files()
    }

    fn remove_files(&self) -> Result<(), String> {
        // A stopped daemon keeps its socket state and lock for the next start.
        // This preparation has ended, so the socket will never be used again.
        let state = format!("{SOCKET}.state");
        let lock = format!("{SOCKET}.lock");
        for name in [SOCKET, &state, &lock, LOG, ERRORS, RECORD] {
            match std::fs::remove_file(self.dir.join(name)) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(NOT_REMOVED.into()),
            }
        }
        std::fs::remove_dir(&self.dir).map_err(|_| {
            "The preparation's folder holds something else. Inspect it by hand.".to_owned()
        })
    }
}

/// `baseline prepare --discard`.
pub fn discard(pool: &Path, id: &str, machine: &dyn Machine) -> Result<(), String> {
    version(id)?;
    let dir = folder(pool, id);
    if dir.is_dir() && read(&dir, id)?.is_none() {
        // Killed before its record was written, so before any guest: only empty folders go.
        let _lock = Preparation::lock(&dir)?;
        let _ = std::fs::remove_dir(dir.join(STATE));
        return std::fs::remove_dir(&dir).map_err(|_| {
            "This preparation has no record but is not empty. Inspect its folder by hand.".into()
        });
    }
    Preparation::open(pool, id)?.remove(machine)
}

/// The sentence for a save that failed and left the device.
pub fn kept(error: &str) -> String {
    format!("{error} {KEPT}")
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[path = "prepare_tests.rs"]
mod tests;

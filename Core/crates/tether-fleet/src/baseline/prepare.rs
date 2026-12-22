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
use tether_fleet_client::worker::image::{self, Facts, Step};
use tether_fleet_client::worker::installed::Installed;
use tether_fleet_client::worker::{Baseline, Platform, hold, private_dir, report, version};

use crate::workers::child::{self, Reader};
use crate::workers::recover::{self, EMULATORS, Guest, Guests, Place, SIMULATORS, Storage};
use crate::workers::store::{self, DirLock};
use crate::workers::{SOCKET_LIMIT, now_ms};

const STORE: &str = ".tether-preparations";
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

/// How a preparation looks at and ends its guest. Tests replace it.
pub trait Machine: Guests {
    /// True when the simulator in this private set is anything but shut down.
    fn simulator_runs(&self, set: &Path, udid: &str) -> Result<bool, String>;
    fn shut_down_simulator(&self, set: &Path, udid: &str) -> Result<(), String>;
    /// The build of the baseline's runtime or system image, as installed now.
    fn build_of(&self, baseline: &Baseline) -> Option<String>;
}

impl Machine for recover::System {
    fn simulator_runs(&self, set: &Path, udid: &str) -> Result<bool, String> {
        let unknown = || "macOS did not say whether the simulator is shut down.".to_owned();
        let (done, text) = crate::probe::read(
            crate::probe::command("/usr/bin/xcrun")
                .args(["simctl", "--set"])
                .arg(set)
                .args(["list", "-j", "devices"]),
            Duration::from_secs(60),
            1 << 20,
        )
        .ok_or_else(unknown)?;
        let list = serde_json::from_str::<Value>(&text).map_err(|_| unknown())?;
        let state = list["devices"]
            .as_object()
            .into_iter()
            .flat_map(|runtimes| runtimes.values())
            .filter_map(Value::as_array)
            .flatten()
            .find(|device| {
                device["udid"]
                    .as_str()
                    .is_some_and(|id| id.eq_ignore_ascii_case(udid))
            })
            .and_then(|device| device["state"].as_str());
        match state {
            Some(state) if done => Ok(state != "Shutdown"),
            _ => Err(unknown()),
        }
    }

    fn shut_down_simulator(&self, set: &Path, udid: &str) -> Result<(), String> {
        let done = crate::probe::read(
            crate::probe::command("/usr/bin/xcrun")
                .args(["simctl", "--set"])
                .arg(set)
                .args(["shutdown", udid]),
            Duration::from_secs(120),
            1 << 16,
        );
        match done {
            Some((true, _)) => Ok(()),
            _ => Err("macOS did not shut the simulator down.".into()),
        }
    }

    fn build_of(&self, baseline: &Baseline) -> Option<String> {
        Installed::read(report::android_sdk()).build_of(baseline)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    version: u32,
    /// The version this becomes.
    pub id: String,
    /// The pin of the baseline it was made from.
    pub from: String,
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
                self.device = text("device")
                    .filter(|device| {
                        (1..=64).contains(&device.len())
                            && device
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
                    .map(str::to_owned);
            }
            Some("started") => self.started = true,
            Some("prepared") => {
                self.whole = true;
                self.quiet = text("quiet") == Some("true");
            }
            Some("kept") => self.whole = true,
            Some("error") => {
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
pub fn list(pool: &Path) -> Result<Vec<(Record, bool)>, String> {
    let dir = pool.join(STORE);
    let mut found = Vec::new();
    if let Ok(names) = std::fs::read_dir(&dir) {
        private_dir(rustix::fs::CWD, &dir)
            .map_err(|_| "The pool's preparations are not private to this account.")?;
        for name in names.take(256).flatten() {
            let Some(id) = name.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if version(&id).is_err() {
                continue;
            }
            if let Some(record) = read(&dir.join(&id), &id)? {
                let runs = child::process(record.pid, record.spawned_at).is_some();
                found.push((record, runs));
            }
        }
    }
    found.sort_by(|a, b| version(&a.0.id).cmp(&version(&b.0.id)));
    Ok(found)
}

/// What a new preparation starts.
pub struct Start<'a> {
    pub pool: &'a Path,
    pub id: &'a str,
    pub from: &'a str,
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
        let from = hold(pool, from)?;
        let dir = folder(pool, id);
        if dir.join(SOCKET).as_os_str().len() > SOCKET_LIMIT {
            return Err("The path of this pool is too long for the preparation's local socket. Use a pool with a shorter path or a shorter name.".into());
        }
        if !program.is_file() {
            return Err("The tether command was not found. Name it with --daemon.".into());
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

    fn launch(&mut self, program: &Path) -> Result<(), String> {
        self.write()?;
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

    fn device_files(&self, platform: Platform, device: &str) -> PathBuf {
        match platform {
            Platform::Ios => self.state().join(SIMULATORS).join(device),
            Platform::Android => self.state().join(EMULATORS).join(format!("{device}.avd")),
        }
    }

    /// Waits until the guest can be set up. The device its process names is written down with
    /// the identity of its folder as soon as it is there.
    pub fn wait_until_ready(&mut self) -> Result<(), String> {
        let platform = Baseline::load(&self.pool, &self.record.from)?.platform();
        let began = Instant::now();
        loop {
            // Looked at before the log, so that nothing it wrote last is missed.
            let ended = !self.running();
            let told = self.told();
            if self.record.device.is_none()
                && let Some(device) = told.device.clone()
            {
                self.record.files = identity(&self.device_files(platform, &device));
                self.record.device = Some(device);
                self.write()?;
            }
            if told.started && !ended {
                self.record.ready = true;
                return self.write();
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
            Guest::Simulator(udid) => Some(self.device_files(Platform::Ios, udid)),
            Guest::Emulator {
                name, avd: true, ..
            } => Some(self.device_files(Platform::Android, name)),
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
        // The process waits until the guest is quiet, shuts it down and leaves its files.
        self.stop(Signal::USR1, STOP_WAIT)?;
        let told = self.told();
        let found = self.storage(machine)?;
        let device = match (&found.guest, like.platform()) {
            (Guest::Simulator(udid), Platform::Ios) => {
                let set = self.state().join(SIMULATORS);
                if machine.simulator_runs(&set, udid)? {
                    // Its process was killed. A shutdown now is as complete as any other.
                    machine.shut_down_simulator(&set, udid)?;
                    if machine.simulator_runs(&set, udid)? {
                        return Err("The simulator did not shut down.".into());
                    }
                }
                udid
            }
            (
                Guest::Emulator {
                    name,
                    ini: true,
                    avd: true,
                    pid: None,
                },
                Platform::Android,
            ) => {
                // An emulator that was not told to write its disks may have lost the last of it.
                if !told.whole {
                    return Err("The emulator ended without shutting down in order, so its files may not be complete. Discard this preparation and start again.".into());
                }
                name
            }
            (Guest::Emulator { pid: Some(_), .. }, _) => {
                return Err("The emulator still runs.".into());
            }
            _ => {
                return Err(
                    "The preparation no longer has its device. Discard it and start again.".into(),
                );
            }
        };
        let build = machine
            .build_of(&like)
            .ok_or("The runtime or system image of this device is not installed any more.")?;
        let files = self.device_files(like.platform(), device);
        let facts = Facts {
            source: device.clone(),
            build,
            // Workers and preparations start the full set of services.
            tier: None,
            quiet: told.quiet,
            tether: env!("CARGO_PKG_VERSION").to_owned(),
        };
        let sealed = image::seal_with(
            &self.pool,
            &self.record.id,
            &like,
            &files,
            facts,
            true,
            step,
        )?;
        Ok(sealed)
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
        for name in [SOCKET, LOG, ERRORS, RECORD] {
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

#[cfg(all(test, target_os = "macos"))]
#[path = "prepare_tests.rs"]
mod tests;

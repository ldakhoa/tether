//! The worker's private world: one folder that holds everything the host's emulators and its adb
//! server read and write, so that neither sees nor changes anything of the machine's other users
//! of the Android SDK.
//!
//! ```text
//! <root>/            0700, owned by the user running the worker
//!   worker.lock      held (flock) while a worker uses the folder
//!   .tether-requires-owner-<name>  requires the prepared AVD's identity even after HOME is lost
//!   home/            HOME of the adb server and the emulators: the adb key, the console token
//!   home/.android/   ANDROID_USER_HOME and ANDROID_EMULATOR_HOME
//!   avd/             ANDROID_AVD_HOME: only the worker's own virtual devices
//!   tmp/  run/       TMPDIR and XDG_RUNTIME_DIR: the emulators' discovery files
//!   adb.sock         the worker's own adb server, reachable only through this folder
//!   logs/            the output of the adb server and of the last few emulators
//!   markers/         one file per process the worker starts, written before it starts
//! ```
//!
//! A marker is the only thing that lets crash recovery stop a process: recovery stops a process
//! only when its start time is later than the marker and its command line is the one the marker
//! describes, so a process id that another program has taken since is left alone.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

mod ownership;
use crate::HostError;
use crate::process::ProcessIdentity;
pub(crate) use ownership::AvdFiles;

/// The prefix of every virtual device a worker creates. Test runs on a shared machine use the
/// `TetherTest-` form, which the repository's emulator scripts accept.
pub const AVD_PREFIX: &str = "Fleet-CI-";
pub const TEST_AVD_PREFIX: &str = "TetherTest-Fleet-CI-";

/// Whether `name` is one a worker could have made: a prefix above and a UUID, nothing else. This
/// keeps a marker (or anything else) from naming a path outside the AVD folder.
pub fn is_worker_avd_name(name: &str) -> bool {
    let rest = name
        .strip_prefix(TEST_AVD_PREFIX)
        .or_else(|| name.strip_prefix(AVD_PREFIX));
    rest.is_some_and(|uuid| uuid::Uuid::parse_str(uuid).is_ok() && uuid.len() == 36)
}

/// A private, empty file at the world root. Its presence requires ownership
/// evidence for this AVD. It never grants permission to delete anything.
pub fn owner_requirement(name: &str) -> String {
    format!(".tether-requires-owner-{name}")
}

/// What a worker starts and must be able to stop after a crash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MarkerKind {
    Emulator,
    AdbServer,
}

/// One process the worker starts, as written down before it started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    pub kind: MarkerKind,
    /// The AVD name for an emulator; `localfilesystem:<socket>` for the adb server.
    pub name: String,
    /// The folder the program lives in. An emulator replaces its own program with QEMU from a
    /// folder below its own, keeping its process id.
    pub program_folder: PathBuf,
    /// [`ProcessIdentity::clock_now`] just before the start.
    pub written: u64,
    /// The process, once it has started.
    pub process: Option<ProcessIdentity>,
    /// [`ProcessIdentity::boot`] when the marker was written: on Linux start times count from
    /// boot, so a marker from an earlier boot proves nothing.
    #[serde(default)]
    pub boot: Option<String>,
}

impl Marker {
    pub fn new(kind: MarkerKind, name: impl Into<String>, program_folder: &Path) -> Self {
        Self {
            kind,
            name: name.into(),
            program_folder: program_folder.to_owned(),
            written: ProcessIdentity::clock_now().unwrap_or(0),
            process: None,
            boot: ProcessIdentity::boot(),
        }
    }

    /// Whether `process` is the one this marker describes: started after the marker was
    /// written, from the marker's program folder, with the marker's name in its arguments.
    pub fn proves(&self, process: &ProcessIdentity) -> bool {
        let Some(program) = process.command.first() else {
            return false;
        };
        let from_folder = Path::new(program).starts_with(&self.program_folder);
        let named = match self.kind {
            MarkerKind::Emulator => process.argument("-avd") == Some(self.name.as_str()),
            MarkerKind::AdbServer => {
                process.argument("-L") == Some(self.name.as_str())
                    && process
                        .command
                        .iter()
                        .any(|argument| argument == "nodaemon")
            }
        };
        let same_boot = self.boot.is_some() && self.boot == ProcessIdentity::boot();
        same_boot && self.written > 0 && process.started >= self.written && from_folder && named
    }

    fn file_name(&self) -> String {
        match self.kind {
            MarkerKind::Emulator => format!("emulator-{}.json", self.name),
            MarkerKind::AdbServer => "adb-server.json".into(),
        }
    }
}

/// What crash recovery did when a worker opened its folder.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Recovery {
    /// Processes it stopped, each proven to be one the worker started.
    pub stopped: Vec<String>,
    /// Virtual devices it deleted.
    pub deleted: Vec<String>,
    /// Markers it kept for the next attempt: a process it could not stop, a process it cannot
    /// prove that uses the device, or files it could not delete.
    pub kept: Vec<String>,
}

/// What [`World::retire`] did with one virtual device.
#[derive(Debug)]
pub struct Retired {
    /// Whether it stopped a process the worker had started.
    pub stopped: bool,
    /// Whether the device is gone; when not, its files and its marker stay.
    pub result: Result<(), HostError>,
}

/// The worker's folder, locked for as long as this value lives.
#[derive(Debug)]
pub struct World {
    root: PathBuf,
    /// Holds the `flock`.
    lock: File,
    // Retain the open files through ending, stuck and retried cleanup.
    prepared: std::sync::Mutex<Option<std::sync::Arc<AvdFiles>>>,
}

impl Drop for World {
    /// Gives the folder up at once. Closing the file is not enough: a program that is being
    /// started at this moment has a copy of it until it runs.
    fn drop(&mut self) {
        // SAFETY: `flock` takes the descriptor of a file this value owns.
        unsafe { libc::flock(self.lock.as_raw_fd(), libc::LOCK_UN) };
    }
}

impl World {
    /// Opens (creating if needed) the folder at `root`, takes its lock and recovers from a
    /// worker that ended without cleaning up.
    pub fn open(root: &Path) -> Result<(Self, Recovery), HostError> {
        Self::open_if(root, || true)
    }

    /// Recheck a recovery plan under the world lock and again after waiting for processes.
    pub fn open_if(
        root: &Path,
        still_owned: impl Fn() -> bool,
    ) -> Result<(Self, Recovery), HostError> {
        if !root.is_absolute() {
            return Err(HostError::Setup(
                "The worker folder must be an absolute path.".into(),
            ));
        }
        // The path is written into the emulator's `key=value` files, one line each.
        if root
            .to_str()
            .is_none_or(|path| path.contains(char::is_control))
        {
            return Err(HostError::Setup(
                "The worker folder's path must be plain text without line breaks.".into(),
            ));
        }
        let socket = root.join(ADB_SOCKET).as_os_str().len();
        if socket >= SOCKET_PATH_LIMIT {
            return Err(HostError::Setup(format!(
                "The worker folder's path is too long for the adb socket inside it: {} bytes, at \
                 most {} here. Choose a folder whose path is {} bytes shorter.",
                root.as_os_str().len(),
                SOCKET_PATH_LIMIT - 1 - (socket - root.as_os_str().len()),
                socket + 1 - SOCKET_PATH_LIMIT
            )));
        }
        if let Some(parent) = root.parent()
            && !parent.is_dir()
        {
            return Err(HostError::Setup(format!(
                "The folder {} does not exist. Create it, or choose a worker folder inside one \
                 that does.",
                parent.display()
            )));
        }
        private_folder(root)?;
        let lock = lock(&root.join("worker.lock"))?;
        let world = Self {
            root: root.to_owned(),
            lock,
            prepared: Default::default(),
        };
        let check = || {
            if !still_owned() {
                return Err(HostError::Setup(
                    "The worker folder changed since inspection.".into(),
                ));
            }
            Ok(())
        };
        check()?;
        for folder in [
            world.home(),
            world.user_home(),
            world.avd_home(),
            world.tmp(),
            world.run(),
            world.logs(),
            world.markers(),
        ] {
            private_folder(&folder)?;
        }
        let recovery = world.recover(&check)?;
        Ok((world, recovery))
    }

    pub fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    pub fn user_home(&self) -> PathBuf {
        self.home().join(".android")
    }

    pub fn avd_home(&self) -> PathBuf {
        self.root.join("avd")
    }

    pub fn tmp(&self) -> PathBuf {
        self.root.join("tmp")
    }

    pub fn run(&self) -> PathBuf {
        self.root.join("run")
    }

    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }

    pub fn markers(&self) -> PathBuf {
        self.root.join("markers")
    }

    /// The adb server's socket.
    pub fn adb_socket(&self) -> PathBuf {
        self.root.join(ADB_SOCKET)
    }

    /// A new, empty log for `name`, keeping the last [`KEPT_LOGS`] older ones as
    /// `<name>.1.log`, `<name>.2.log`, ….
    pub fn new_log(&self, name: &str) -> Result<(File, PathBuf), HostError> {
        let logs = self.logs();
        let numbered = |n: usize| logs.join(format!("{name}.{n}.log"));
        let current = logs.join(format!("{name}.log"));
        for n in (1..KEPT_LOGS).rev() {
            let _ = fs::rename(numbered(n), numbered(n + 1));
        }
        let _ = fs::rename(&current, numbered(1));
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&current)?;
        Ok((file, current))
    }

    /// The console token the emulators write into their HOME.
    pub fn console_token(&self) -> Option<String> {
        let token = fs::read_to_string(self.home().join(".emulator_console_auth_token")).ok()?;
        let token = token.trim();
        (!token.is_empty()).then(|| token.to_owned())
    }

    /// Where the emulators announce themselves (`pid_<n>.ini`): under TMPDIR, XDG_RUNTIME_DIR or
    /// HOME depending on the platform and emulator version, all of them inside this folder.
    pub fn discovery_folders(&self) -> Vec<PathBuf> {
        vec![
            self.tmp().join("avd/running"),
            self.run().join("avd/running"),
            self.home()
                .join("Library/Caches/TemporaryItems/avd/running"),
            self.home().join(".android/avd/running"),
        ]
    }

    /// Writes `marker` so that it is on disk before the process it names starts.
    pub fn write_marker(&self, marker: &Marker) -> Result<(), HostError> {
        let path = self.markers().join(marker.file_name());
        let temporary = self.markers().join(format!(".{}.tmp", marker.file_name()));
        let data = serde_json::to_vec_pretty(marker)
            .map_err(|error| HostError::Setup(format!("Could not write a marker: {error}")))?;
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(&data)?;
        file.sync_all()?;
        fs::rename(&temporary, &path)?;
        File::open(self.markers())?.sync_all()?;
        Ok(())
    }

    pub fn remove_marker(&self, marker: &Marker) -> Result<(), HostError> {
        match fs::remove_file(self.markers().join(marker.file_name())) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }

    pub fn read_markers(&self) -> Vec<Marker> {
        let Ok(entries) = fs::read_dir(self.markers()) else {
            return Vec::new();
        };
        let mut markers = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') || !name.ends_with(".json") {
                continue;
            }
            if let Ok(data) = fs::read(entry.path())
                && let Ok(marker) = serde_json::from_slice::<Marker>(&data)
            {
                markers.push(marker);
            }
        }
        markers
    }

    /// The emulators that announce themselves in this folder: process id and file contents.
    pub fn announcements(&self) -> Vec<Announcement> {
        read_announcements(&self.discovery_folders())
    }

    /// Stops what markers prove the worker started, deletes their virtual devices and forgets
    /// the markers. Anything not proven is left running.
    ///
    /// Every process of this user is searched, not only the one a marker recorded: a worker can
    /// end after starting an emulator and before writing down its process or before the
    /// emulator announced itself, and that emulator is still using the device's files.
    fn recover(&self, check: &dyn Fn() -> Result<(), HostError>) -> Result<Recovery, HostError> {
        let mut recovery = Recovery::default();
        let mut devices = std::collections::BTreeSet::new();
        for marker in self.read_markers() {
            if marker.kind == MarkerKind::Emulator && is_worker_avd_name(&marker.name) {
                devices.insert(marker.name.clone());
                continue;
            }
            let mut keep = false;
            for process in ProcessIdentity::all()
                .iter()
                .filter(|process| marker.proves(process))
            {
                if stop_process(process, Duration::from_secs(20)) {
                    recovery.stopped.push(marker.name.clone());
                } else {
                    keep = true;
                }
            }
            if keep {
                recovery.kept.push(marker.name.clone());
                continue;
            }
            if marker.kind == MarkerKind::AdbServer {
                let _ = fs::remove_file(self.adb_socket());
            }
            let _ = self.remove_marker(&marker);
        }
        // With the devices that have no marker: a worker that ended between making the device
        // and writing the marker, or a marker that could not be read.
        devices.extend(self.worker_avds());
        // Stopping adb can take seconds. Reject a changed set before touching any AVD in it.
        check()?;
        for name in devices {
            let retired = self.retire_if(&name, check);
            if retired.stopped {
                recovery.stopped.push(name.clone());
            }
            match retired.result {
                Ok(()) => recovery.deleted.push(name),
                Err(_) => recovery.kept.push(name),
            }
        }
        if recovery.kept.is_empty() {
            self.stop_leftovers();
        }
        for announcement in self.announcements() {
            // Announcements of processes that no longer run would otherwise pile up.
            if ProcessIdentity::of(announcement.pid).is_none() {
                for folder in self.discovery_folders() {
                    let _ = fs::remove_file(folder.join(format!("pid_{}.ini", announcement.pid)));
                }
            }
        }
        Ok(recovery)
    }

    /// Removes the virtual device `name`: stops the processes its marker proves the worker
    /// started, and deletes the files and the marker once no process uses the device. A process
    /// the marker does not prove is left running, and then the files and the marker stay. Waits
    /// for processes to end, so call it off the async threads.
    pub fn retire(&self, name: &str) -> Retired {
        self.retire_if(name, &|| Ok(()))
    }

    fn retire_if(&self, name: &str, check: &dyn Fn() -> Result<(), HostError>) -> Retired {
        let marker = self
            .read_markers()
            .into_iter()
            .find(|marker| marker.kind == MarkerKind::Emulator && marker.name == name);
        let mut stopped = false;
        let mut used = false;
        for process in ProcessIdentity::all() {
            if process.argument("-avd") != Some(name) {
                continue;
            }
            if marker
                .as_ref()
                .is_some_and(|marker| marker.proves(&process))
                && stop_process(&process, Duration::from_secs(20))
            {
                stopped = true;
            } else if process.is_alive() {
                used = true;
            }
        }
        let result = if used {
            Err(HostError::Setup(format!(
                "A process still uses the virtual device {name}."
            )))
        } else {
            let folder = self.avd_home().join(format!("{name}.avd"));
            self.owner(name)
                .and_then(|owner| {
                    // A prepared emulator cannot become a container while we wait.
                    if owner.is_none() {
                        crate::container::remove_left(&folder, name, check)?;
                    }
                    check()?;
                    self.delete_owned(name, owner)
                })
                .and_then(|()| match &marker {
                    Some(marker) => self.remove_marker(marker),
                    None => {
                        // One that could not be read.
                        let _ =
                            fs::remove_file(self.markers().join(format!("emulator-{name}.json")));
                        Ok(())
                    }
                })
        };
        Retired { stopped, result }
    }

    /// Stops what the emulator and the adb server started and left behind, once both are gone.
    /// The emulator's radio simulator (`netsimd`) outlives it by some seconds and writes its last
    /// files into this folder, also when the folder has been removed meanwhile. Such a process is
    /// known by its home, which no other program has. Waits for processes to end, so call it off
    /// the async threads.
    pub fn stop_leftovers(&self) {
        let home = self.home().to_string_lossy().into_owned();
        for process in ProcessIdentity::all() {
            if process.variable("HOME").as_ref() == Some(&home) {
                stop_process(&process, Duration::from_secs(3));
            }
        }
    }

    /// The names of the worker devices in the AVD folder.
    pub fn worker_avds(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(self.avd_home()) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|entry| {
                let file = entry.file_name().to_str()?.to_owned();
                let name = file
                    .strip_suffix(".ini")
                    .or_else(|| file.strip_suffix(".avd"))?;
                is_worker_avd_name(name).then(|| name.to_owned())
            })
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// Deletes a virtual device the worker made: its pointer file and its folder, both directly
    /// inside the AVD folder. Refuses any other name, and a link where a folder should be.
    pub fn delete_avd(&self, name: &str) -> Result<(), HostError> {
        if !is_worker_avd_name(name) {
            return Err(HostError::Setup(format!(
                "{name} is not a virtual device a worker made."
            )));
        }
        self.delete_owned(name, self.owner(name)?)
    }

    fn delete_owned(&self, name: &str, owner: Option<ownership::Owner>) -> Result<(), HostError> {
        let folder = self.avd_home().join(format!("{name}.avd"));
        let pointer = folder.with_extension("ini");
        if let Some(expected) = &owner {
            // Check both before touching either and check the pointer again
            // after removing a potentially large disk image.
            expected.check_pointer(&pointer)?;
        }
        match fs::symlink_metadata(&folder) {
            Ok(meta) => {
                if let Some(expected) = &owner {
                    expected.check_folder(&folder)?;
                }
                if meta.is_dir() {
                    fs::remove_dir_all(&folder)?;
                } else {
                    // A legacy symlink is unlinked without following it.
                    fs::remove_file(&folder)?;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        if let Some(expected) = &owner {
            expected.check_pointer(&pointer)?;
        }
        match fs::remove_file(&pointer) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        if owner.is_some() {
            self.forget_avd(name)?;
        }
        for log in fs::read_dir(self.logs()).into_iter().flatten().flatten() {
            if log
                .file_name()
                .to_string_lossy()
                .starts_with(&format!("{name}."))
            {
                let _ = fs::remove_file(log.path());
            }
        }
        Ok(())
    }
}

/// The announcements (`pid_<n>.ini`) in `folders`.
pub fn read_announcements(folders: &[PathBuf]) -> Vec<Announcement> {
    let mut found = Vec::new();
    for folder in folders {
        let Ok(entries) = fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(pid) = name
                .to_str()
                .and_then(|name| name.strip_prefix("pid_"))
                .and_then(|rest| rest.strip_suffix(".ini"))
                .and_then(|pid| pid.parse::<i32>().ok())
            else {
                continue;
            };
            if let Ok(text) = fs::read_to_string(entry.path()) {
                found.push(Announcement::parse(pid, &text));
            }
        }
    }
    found
}

/// One `pid_<n>.ini` an emulator writes while it runs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Announcement {
    pub pid: i32,
    pub avd_name: Option<String>,
    pub console_port: Option<u16>,
    pub adb_port: Option<u16>,
    pub grpc_port: Option<u16>,
    pub grpc_token: Option<String>,
    /// Whether the emulator shows a window (its command line lacks `-no-window`).
    pub has_window: bool,
}

impl Announcement {
    pub fn parse(pid: i32, text: &str) -> Self {
        let properties = crate::parse::properties(text);
        let port = |key: &str| properties.get(key).and_then(|value| value.parse().ok());
        Self {
            pid,
            avd_name: properties.get("avd.name").cloned(),
            console_port: port("port.serial"),
            adb_port: port("port.adb"),
            grpc_port: port("grpc.port"),
            grpc_token: properties
                .get("grpc.token")
                .filter(|token| !token.is_empty())
                .cloned(),
            has_window: properties
                .get("cmdline")
                .is_none_or(|line| !line.contains("-no-window")),
        }
    }
}

/// The adb server's socket, in the worker folder.
pub const ADB_SOCKET: &str = "adb.sock";
/// The longest Unix socket path, its closing zero included.
pub const SOCKET_PATH_LIMIT: usize = if cfg!(target_os = "linux") { 108 } else { 104 };
/// How many older logs of each kind stay.
pub const KEPT_LOGS: usize = 3;

/// What a log says went wrong, for an error message: the program's own last errors, each with the
/// line that explains it, else its last lines. An emulator ends its errors with links to general
/// advice, which would hide them. Every absolute path outside `/dev` is cut to its last part, so
/// the message names nothing of the machine.
pub fn log_tail(path: &Path) -> String {
    let text = fs::read(path)
        .map(|data| {
            String::from_utf8_lossy(&data[data.len().saturating_sub(16 * 1024)..]).into_owned()
        })
        .unwrap_or_default();
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let errors: Vec<usize> = (0..lines.len()).filter(|at| is_error(lines[*at])).collect();
    let tail = if errors.is_empty() {
        lines[lines.len().saturating_sub(3)..].join(" ")
    } else {
        errors[errors.len().saturating_sub(2)..]
            .iter()
            .flat_map(|at| {
                let explained = lines.get(at + 1).filter(|line| !has_level(line));
                [Some(&lines[*at]), explained]
            })
            .flatten()
            .copied()
            .collect::<Vec<_>>()
            .join(" ")
    };
    if tail.is_empty() {
        return "it wrote nothing.".into();
    }
    tail.split(' ')
        .map(|word| match word.find('/') {
            Some(start)
                if word[start..].len() > 1
                    && !word[start..].starts_with("/dev/")
                    && (start == 0 || !word[..start].contains(':')) =>
            {
                let (head, path) = word.split_at(start);
                let last = path.trim_end_matches(['\'', '"', ',', '.', ')']);
                let rest = &path[last.len()..];
                let name = last.rsplit('/').next().unwrap_or(last);
                format!("{head}…/{name}{rest}")
            }
            _ => word.to_owned(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether a program wrote this line as an error. Every emulator complains that it finds no adb
/// server on port 1, where a worker points it on purpose, so that line explains nothing.
fn is_error(line: &str) -> bool {
    ["ERROR", "FATAL", "PANIC"]
        .iter()
        .any(|level| line.starts_with(level))
        && !line.ends_with("Unable to connect to adb daemon on port: 1")
}

/// Whether the line starts with a level of its own, and so does not continue the one before it.
fn has_level(line: &str) -> bool {
    [
        "VERBOSE", "DEBUG", "INFO", "WARNING", "ERROR", "FATAL", "PANIC",
    ]
    .iter()
    .any(|level| line.starts_with(level))
}

/// Asks the process to end, then ends it, as long as it is still the recorded one. Says whether
/// it is gone.
pub fn stop_process(process: &ProcessIdentity, grace: Duration) -> bool {
    if !process.is_alive() {
        return true;
    }
    process.signal(libc::SIGTERM);
    if wait_gone(process, grace) {
        return true;
    }
    process.signal(libc::SIGKILL);
    wait_gone(process, Duration::from_secs(5))
}

fn wait_gone(process: &ProcessIdentity, limit: Duration) -> bool {
    let deadline = std::time::Instant::now() + limit;
    loop {
        if !process.is_alive() {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Creates `path` with mode 0700, or checks that the existing one is a real folder of this user
/// that no one else can enter.
pub(crate) fn private_folder(path: &Path) -> Result<(), HostError> {
    match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() {
        return Err(HostError::NotPrivate(format!(
            "{} is not a folder.",
            path.display()
        )));
    }
    // SAFETY: `geteuid` reads a process attribute.
    let user = unsafe { libc::geteuid() };
    if metadata.uid() != user {
        return Err(HostError::NotPrivate(format!(
            "{} belongs to another user.",
            path.display()
        )));
    }
    if metadata.mode() & 0o077 != 0 {
        return Err(HostError::NotPrivate(format!(
            "Other users can open {}. Run `chmod 700 {}` or choose another folder.",
            path.display(),
            path.display()
        )));
    }
    Ok(())
}

fn lock(path: &Path) -> Result<File, HostError> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    // SAFETY: `flock` takes the descriptor of a file this function owns.
    let status = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if status != 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::EWOULDBLOCK) {
            return Err(HostError::Busy);
        }
        return Err(error.into());
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn root() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("worker");
        (dir, root)
    }

    #[test]
    fn creates_a_private_folder_tree() {
        let (_dir, root) = root();
        let (world, recovery) = World::open(&root).unwrap();
        assert_eq!(recovery, Recovery::default());
        for folder in [root.clone(), world.avd_home(), world.user_home()] {
            let mode = fs::metadata(&folder).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{}", folder.display());
        }
    }

    #[test]
    fn refuses_a_folder_others_can_open() {
        let (_dir, root) = root();
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
        let error = World::open(&root).unwrap_err();
        assert!(matches!(error, HostError::NotPrivate(_)), "{error}");
        let error = error.to_string();
        assert!(error.contains("chmod 700"), "{error}");
    }

    #[test]
    fn refuses_a_link_in_place_of_the_folder() {
        let (dir, root) = root();
        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &root).unwrap();
        assert!(World::open(&root).is_err());
    }

    #[test]
    fn a_second_worker_cannot_open_the_same_folder() {
        let (_dir, root) = root();
        let (first, _) = World::open(&root).unwrap();
        assert!(matches!(World::open(&root), Err(HostError::Busy)));
        drop(first);
        assert!(World::open(&root).is_ok());
    }

    #[test]
    fn worker_names_are_a_prefix_and_a_uuid_only() {
        assert!(is_worker_avd_name(
            "TetherTest-Fleet-CI-00000000-0000-0000-0000-00000000A001"
        ));
        assert!(is_worker_avd_name(
            "Fleet-CI-00000000-0000-0000-0000-00000000A001"
        ));
        for name in [
            "Pixel_9_Pro_Fold",
            "Fleet-CI-../../etc",
            "Fleet-CI-00000000-0000-0000-0000-00000000A001/../x",
            "TetherTest-Android",
        ] {
            assert!(!is_worker_avd_name(name), "{name}");
        }
    }

    #[test]
    fn a_recovery_plan_is_confirmed_while_locked_before_any_device_is_removed() {
        let (_dir, root) = root();
        let (world, _) = World::open(&root).unwrap();
        let name = "Fleet-CI-00000000-0000-0000-0000-00000000A005";
        let folder = world.avd_home().join(format!("{name}.avd"));
        fs::create_dir(&folder).unwrap();
        drop(world);
        let refused = World::open_if(&root, || {
            assert!(matches!(World::open(&root), Err(HostError::Busy)));
            assert!(folder.exists());
            false
        });
        assert!(matches!(refused, Err(HostError::Setup(_))));
        assert!(folder.exists());
        let (_world, recovery) = World::open_if(&root, || folder.exists()).unwrap();
        assert_eq!(recovery.deleted, [name]);
        assert!(!folder.exists());
    }

    #[test]
    fn checked_recovery_does_not_adopt_another_guest_after_inspection() {
        let (_dir, root) = root();
        let (world, _) = World::open(&root).unwrap();
        let first = "Fleet-CI-00000000-0000-0000-0000-00000000A001";
        let second = "Fleet-CI-00000000-0000-0000-0000-00000000A002";
        let reviewed = world.avd_home().join(format!("{first}.avd"));
        let added = world.avd_home().join(format!("{second}.avd"));
        fs::create_dir(&reviewed).unwrap();
        drop(world);

        let result = World::open_if(&root, || {
            let approved = reviewed.exists() && !added.exists();
            if approved {
                // Publish the second device just after the first check, without a race.
                fs::create_dir(&added).unwrap();
            }
            approved
        });
        assert!(matches!(result, Err(HostError::Setup(_))));
        assert!(reviewed.exists() && added.exists());

        // Startup without a one-device recovery plan still handles all its own devices.
        let (_world, recovery) = World::open(&root).unwrap();
        assert_eq!(recovery.deleted, [first, second]);
        assert!(!reviewed.exists() && !added.exists());
    }

    #[test]
    fn deletes_only_its_own_virtual_devices() {
        let (_dir, root) = root();
        let (world, _) = World::open(&root).unwrap();
        let other = world.avd_home().join("Pixel_9_Pro_Fold.avd");
        fs::create_dir(&other).unwrap();
        assert!(world.delete_avd("Pixel_9_Pro_Fold").is_err());
        assert!(other.exists());
        let name = "Fleet-CI-00000000-0000-0000-0000-00000000A001";
        fs::create_dir(world.avd_home().join(format!("{name}.avd"))).unwrap();
        fs::write(world.avd_home().join(format!("{name}.ini")), "path=x").unwrap();
        world.delete_avd(name).unwrap();
        assert!(!world.avd_home().join(format!("{name}.avd")).exists());
        assert!(!world.avd_home().join(format!("{name}.ini")).exists());
    }

    #[test]
    fn deleting_a_linked_device_folder_leaves_its_target() {
        let (dir, root) = root();
        let (world, _) = World::open(&root).unwrap();
        let target = dir.path().join("target");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("userdata.img"), "data").unwrap();
        let name = "Fleet-CI-00000000-0000-0000-0000-00000000A002";
        std::os::unix::fs::symlink(&target, world.avd_home().join(format!("{name}.avd"))).unwrap();
        world.delete_avd(name).unwrap();
        assert!(target.join("userdata.img").exists());
    }

    #[test]
    fn refuses_a_folder_too_long_for_the_adb_socket() {
        let (dir, _) = root();
        let long = dir.path().join("x".repeat(SOCKET_PATH_LIMIT));
        let error = World::open(&long).unwrap_err().to_string();
        assert!(error.contains("too long for the adb socket"), "{error}");
        assert!(!long.exists());
    }

    #[test]
    fn refuses_a_folder_whose_path_breaks_a_line() {
        let (dir, _) = root();
        let root = dir.path().join("a\nhw.gpu.mode=host");
        assert!(
            World::open(&root)
                .unwrap_err()
                .to_string()
                .contains("line breaks")
        );
        assert!(!root.exists());
    }

    #[test]
    fn a_missing_parent_folder_is_named() {
        let (dir, _) = root();
        let root = dir.path().join("missing/worker");
        let error = World::open(&root).unwrap_err().to_string();
        assert!(error.contains("does not exist"), "{error}");
    }

    #[test]
    fn keeps_the_last_logs_and_tells_their_end_without_paths() {
        let (_dir, root) = root();
        let (world, _) = World::open(&root).unwrap();
        for run in 0..6 {
            let (mut file, _) = world.new_log("adb").unwrap();
            writeln!(file, "run {run}").unwrap();
        }
        let logs: Vec<String> = fs::read_dir(world.logs())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(logs.len(), KEPT_LOGS + 1, "{logs:?}");
        let (mut file, path) = world.new_log("emulator").unwrap();
        writeln!(
            file,
            "one\ntwo\nERROR | Not enough space at /Users/someone/worker/avd/x.avd.\nPANIC: cannot open '/Users/someone/sdk/system-images'"
        )
        .unwrap();
        let tail = log_tail(&path);
        assert!(!tail.contains("someone"), "{tail}");
        assert!(tail.contains("…/x.avd."), "{tail}");
        assert!(tail.starts_with("ERROR "), "{tail}");
        let (mut file, path) = world.new_log("emulator").unwrap();
        writeln!(file, "one\ntwo\nthree\nfour").unwrap();
        assert_eq!(log_tail(&path), "two three four");
    }

    #[test]
    fn an_emulators_own_error_is_told_instead_of_the_links_after_it() {
        let (_dir, root) = root();
        let (world, _) = World::open(&root).unwrap();
        let (mut file, path) = world.new_log("emulator").unwrap();
        file.write_all(include_bytes!("../tests/fixtures/emulator-no-kvm.log"))
            .unwrap();
        assert_eq!(
            log_tail(&path),
            "ERROR        | x86_64 emulation currently requires hardware acceleration! \
             CPU acceleration status: This user doesn't have permissions to use KVM (/dev/kvm)."
        );
    }

    #[test]
    fn a_marker_from_another_boot_proves_nothing() {
        let me = ProcessIdentity::of(std::process::id() as i32).unwrap();
        let folder = Path::new(&me.command[0]).parent().unwrap();
        let mut marker = Marker::new(MarkerKind::AdbServer, "x", folder);
        marker.written = 1;
        let mut process = me.clone();
        process.command = vec![
            me.command[0].clone(),
            "-L".into(),
            "x".into(),
            "nodaemon".into(),
        ];
        assert!(marker.proves(&process));
        marker.boot = Some("an earlier boot".into());
        assert!(!marker.proves(&process));
        marker.boot = None;
        assert!(!marker.proves(&process));
    }

    #[test]
    fn recovery_deletes_a_worker_device_without_a_marker_and_leaves_one_in_use() {
        let (_dir, root) = root();
        let (world, _) = World::open(&root).unwrap();
        let unused = "Fleet-CI-00000000-0000-0000-0000-00000000A003";
        let used = "Fleet-CI-00000000-0000-0000-0000-00000000A004";
        for name in [unused, used] {
            fs::create_dir(world.avd_home().join(format!("{name}.avd"))).unwrap();
            fs::write(world.avd_home().join(format!("{name}.ini")), "path=x").unwrap();
        }
        fs::create_dir(world.avd_home().join("Pixel_9_Pro_Fold.avd")).unwrap();
        // Bash itself: `/bin/sh` on macOS turns into it just after it starts, and for a moment
        // nobody can read its arguments.
        let mut user = std::process::Command::new("/bin/bash")
            .args(["-c", "sleep 30; :", "sh", "-avd", used])
            .spawn()
            .unwrap();
        while ProcessIdentity::of(user.id() as i32)
            .is_none_or(|process| process.argument("-avd") != Some(used))
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(world);
        let (world, recovery) = World::open(&root).unwrap();
        assert_eq!(recovery.deleted, vec![unused.to_owned()]);
        // Said, not only left: the worker reports what still waits for the next recovery.
        assert_eq!(recovery.kept, vec![used.to_owned()]);
        assert!(world.avd_home().join(format!("{used}.avd")).exists());
        assert!(world.avd_home().join("Pixel_9_Pro_Fold.avd").exists());
        let _ = user.kill();
        let _ = user.wait();
    }

    /// macOS hides the environment of its own programs, so there is nothing to test it with.
    #[cfg(target_os = "linux")]
    #[test]
    fn recovery_stops_what_an_emulator_left_running_and_nothing_else() {
        let (_dir, root) = root();
        let (world, _) = World::open(&root).unwrap();
        let start = |home: &Path| {
            let child = std::process::Command::new("/bin/bash")
                .args(["-c", "read line"])
                .env("HOME", home)
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            while ProcessIdentity::of(child.id() as i32)
                .and_then(|process| process.variable("HOME"))
                .is_none_or(|it| Path::new(&it) != home)
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            child
        };
        let mut left = start(&world.home());
        let mut other = start(&root);
        drop(world);
        let (_world, _) = World::open(&root).unwrap();
        // A process that ends has no arguments any more a moment before its parent is told.
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let left_ended = loop {
            let ended = left.try_wait().unwrap();
            if ended.is_some() || std::time::Instant::now() >= deadline {
                break ended;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let other_ended = other.try_wait().unwrap();
        other.kill().unwrap();
        other.wait().unwrap();
        assert!(left_ended.is_some(), "what the emulator left still runs");
        assert!(other_ended.is_none(), "it stopped another program");
    }

    #[test]
    fn recovery_keeps_the_marker_when_the_device_cannot_be_deleted() {
        let (_dir, root) = root();
        let (world, _) = World::open(&root).unwrap();
        let name = "Fleet-CI-00000000-0000-0000-0000-00000000A005";
        let folder = world.avd_home().join(format!("{name}.avd"));
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("userdata.img"), "data").unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o500)).unwrap();
        world
            .write_marker(&Marker::new(
                MarkerKind::Emulator,
                name,
                Path::new("/nowhere"),
            ))
            .unwrap();
        drop(world);
        let (world, recovery) = World::open(&root).unwrap();
        assert_eq!(recovery.kept, vec![name.to_owned()]);
        assert_eq!(world.read_markers().len(), 1);
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
        drop(world);
        let (world, recovery) = World::open(&root).unwrap();
        assert_eq!(recovery.deleted, vec![name.to_owned()]);
        assert!(world.read_markers().is_empty());
    }

    #[test]
    fn a_marker_proves_only_a_later_process_with_its_command_line() {
        let folder = PathBuf::from("/sdk/emulator");
        let mut marker = Marker::new(MarkerKind::Emulator, "Fleet-CI-x", &folder);
        marker.written = 1_000;
        let process = ProcessIdentity {
            pid: 7,
            started: 2_000,
            command: vec![
                "/sdk/emulator/qemu/linux-x86_64/qemu-system-x86_64-headless".into(),
                "-avd".into(),
                "Fleet-CI-x".into(),
            ],
        };
        assert!(marker.proves(&process));
        let mut earlier = process.clone();
        earlier.started = 999;
        assert!(!marker.proves(&earlier), "started before the marker");
        let mut other_avd = process.clone();
        other_avd.command[2] = "Pixel_9_Pro_Fold".into();
        assert!(!marker.proves(&other_avd), "another AVD");
        let mut other_program = process.clone();
        other_program.command[0] = "/usr/bin/sleep".into();
        assert!(!marker.proves(&other_program), "another program");
        let mut unwritten = marker.clone();
        unwritten.written = 0;
        assert!(!unwritten.proves(&process), "a marker without a time");
    }
}

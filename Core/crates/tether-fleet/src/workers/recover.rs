//! `worker recover` and `worker empty`. Recovery touches one parked slot: the one guest its
//! generation created in the slot's private storage and that generation's pool record. Anything
//! it does not expect stops it, and it says what to inspect.
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustix::fs::{AtFlags, Mode, mkdirat, unlinkat};
use rustix::io::Errno;
use rustix::process::Signal;
use tether_android_host::container;
use tether_android_host::world::{
    ADB_SOCKET, Marker as AndroidMarker, MarkerKind, TEST_AVD_PREFIX, World as AndroidWorld,
    is_worker_avd_name, owner_requirement,
};
use tether_fleet_client::worker::{Platform, private_dir};
use tether_hub_link::protocol::{HostEvent, HostEventKind};

use super::child;
use super::config::WorkersFile;
use super::marker::{self, Record};
use super::run::{
    EMPTY_REQUEST_MS, RECORD_DAMAGED, beyond_total_sentence, load_slot, save_slot,
    slots_beyond_total, supervisor_running, take_locks_patiently, worker_running,
};
use super::serve::WORLD;
use super::slots::{PastEvent, SlotRecord, State};
use super::store::{self, DirLock};
use super::{now_ms, paths, saving, tell};

pub const SIMULATORS: &str = "FleetDevices";
pub const EMULATORS: &str = "FleetAVDs";
/// The files of a saved device while a worker makes its own simulator from them. Never started.
pub const SEED: &str = "FleetSeed";
const PENDING: &str = ".tether-pending";
const DELETE_WAIT: Duration = Duration::from_secs(120);
const STOP_WAIT: Duration = Duration::from_secs(60);
const EMPTY_WAIT: Duration = Duration::from_secs(600);
const STAYS_DRAINED: &str =
    "The pool stays drained. Run tether-fleet pool resume to accept workers again.";
const STATE_LEFT: &str = "state_left";

/// How recovery removes a guest. Tests replace it; the real one asks macOS and the emulator.
pub trait Guests {
    /// Shuts down and deletes one simulator in a private device set, once.
    fn delete_simulator(&self, set: &Path, udid: &str) -> Result<(), String>;
    /// The process of a running emulator for this AVD name.
    fn emulator_process(&self, avd: &str) -> Result<Option<i32>, String>;
    /// Every simulator and Android device that runs for this account, by its ID.
    fn running(&self) -> Result<Vec<String>, String> {
        Err("Cannot list processes.".into())
    }
    /// Removes the whole folder of a `tether-fleet worker serve`: it stops the processes that
    /// worker started and deletes its device, both proven by what the worker wrote down first.
    fn remove_world(&self, world: &Path, expected: &WorldIdentity) -> Result<(), String> {
        let (open, recovery) = AndroidWorld::open_if(world, || {
            world_device(world, "worker").is_ok_and(|current| current.as_ref() == Some(expected))
        })
        .map_err(|error| error.to_string())?;
        if !recovery.kept.is_empty()
            || !open.worker_avds().is_empty()
            || world_device(world, "worker")? != Some((None, None))
        {
            return Err("The Android device or a process of its worker is still there.".into());
        }
        // The lock inside goes last, with the folder.
        std::fs::remove_dir_all(world)
            .map_err(|_| "Cannot remove the files of the Android device.".into())
    }
}

pub struct System;

impl Guests for System {
    fn delete_simulator(&self, set: &Path, udid: &str) -> Result<(), String> {
        delete_with(Path::new("/usr/bin/xcrun"), SIMCTL_LIMIT, set, udid)
    }

    fn emulator_process(&self, avd: &str) -> Result<Option<i32>, String> {
        emulator_with(Path::new("/bin/ps"), avd)
    }

    fn running(&self) -> Result<Vec<String>, String> {
        running_with(Path::new("/bin/ps"))
    }
}

/// One column of this account's processes, by process ID.
fn processes(ps: &Path, field: &str) -> Result<Vec<(i32, String)>, String> {
    // Without -a, `ps` lists this account's processes only.
    Command::new(ps)
        .args(["-x", "-ww", "-o", field])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success() && !output.stdout.is_empty())
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter_map(|line| {
                    let (pid, rest) = line.trim_start().split_once(' ')?;
                    Some((pid.parse::<i32>().ok()?, rest.trim().to_owned()))
                })
                .collect()
        })
        .ok_or_else(|| "Cannot list processes.".to_string())
}

fn is_emulator(program: &str) -> bool {
    Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name == "emulator" || name.starts_with("qemu-system-"))
}

fn avd_arguments(command: &str) -> impl Iterator<Item = &str> {
    let words = command.split_whitespace();
    words
        .clone()
        .zip(words.skip(1))
        .filter_map(|(option, value)| (option == "-avd").then_some(value))
}

/// The devices that run: a simulator has a `launchd_sim` whose arguments name a file in the
/// simulator's own folder, and an emulator is started with the name of its AVD.
fn running_with(ps: &Path) -> Result<Vec<String>, String> {
    let commands = processes(ps, "pid=,command=")?;
    let programs = processes(ps, "pid=,comm=")?;
    let mut running = programs
        .iter()
        .filter_map(|(pid, program)| {
            let command = &commands.iter().find(|(other, _)| other == pid)?.1;
            if is_emulator(program) {
                return avd_arguments(command).next().map(str::to_owned);
            }
            if Path::new(program).file_name()? != "launchd_sim" {
                return None;
            }
            let (folder, _) = command.rsplit_once("/data/var/run/")?;
            let (_, device) = folder.rsplit_once('/')?;
            is_uuid(device).then(|| device.to_owned())
        })
        .collect::<Vec<_>>();
    running.sort_unstable();
    running.dedup();
    Ok(running)
}

/// The devices in one slot's storage, by their IDs, whoever made them.
pub fn devices(file: &WorkersFile, slot: u8) -> Result<Vec<String>, String> {
    let state = file.daemon_state(slot);
    let list = |folder: std::path::PathBuf| Ok::<_, String>(entries(&folder)?.unwrap_or_default());
    let mut found = list(state.join(SIMULATORS))?
        .into_iter()
        .filter(|(name, dir)| *dir && is_uuid(name))
        .map(|(name, _)| name)
        .collect::<Vec<_>>();
    for home in [state.join(EMULATORS), state.join(WORLD).join("avd")] {
        found.extend(list(home)?.into_iter().filter_map(|(name, dir)| {
            let name = name.strip_suffix(".avd").filter(|_| dir)?;
            // Anything else is no device of ours, and may have any name.
            let made =
                is_worker_avd_name(name) || name.strip_prefix("Fleet-CI-").is_some_and(is_uuid);
            made.then(|| name.to_owned())
        }));
    }
    Ok(found)
}

/// Finds the emulator of this account that runs this AVD name: its arguments say so and its
/// program is `emulator` or `qemu-system-*`, so a shell or a viewer that only mentions the name is
/// left alone. A listing that failed is an error, never "no emulator": recovery would remove the
/// files of one that still runs.
fn emulator_with(ps: &Path, avd: &str) -> Result<Option<i32>, String> {
    let commands = processes(ps, "pid=,command=")?;
    // The program's own column: in a command line, a path with spaces looks like arguments.
    let programs = processes(ps, "pid=,comm=")?;
    let mut found = None;
    for (pid, command) in commands {
        let names = avd_arguments(&command).collect::<Vec<_>>();
        if !names.contains(&avd)
            || !programs
                .iter()
                .any(|(other, program)| *other == pid && is_emulator(program))
        {
            continue;
        }
        if pid <= 1 || names.len() != 1 || found.is_some() {
            return Err(
                "Cannot identify a single emulator for the AVD. Inspect it by hand.".into(),
            );
        }
        found = Some(pid);
    }
    Ok(found)
}

/// True when the slot's worker state holds a simulator set, even an empty one. Its worker then
/// refuses to make an Android device there.
pub fn simulator_storage(file: &WorkersFile, slot: u8) -> bool {
    std::fs::symlink_metadata(file.daemon_state(slot).join(SIMULATORS)).is_ok()
}

/// How long one `simctl` call may take. A CoreSimulator that stops answering must not hold up
/// the supervisor: it parks that slot and goes on with the others.
const SIMCTL_LIMIT: Duration = Duration::from_secs(60);

/// Runs a command for at most `limit`. `None` when it ran out of time; it is then killed and
/// reaped, so nothing it started outlives the call.
fn run_limited(command: &mut Command, limit: Duration) -> Option<bool> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let began = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status.success()),
            Ok(None) if began.elapsed() < limit => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Shuts down and deletes one simulator through `xcrun simctl --set`, each call limited in time.
fn delete_with(xcrun: &Path, limit: Duration, set: &Path, udid: &str) -> Result<(), String> {
    delete_using(limit, |action| {
        run_limited(
            Command::new(xcrun)
                .args(["simctl", "--set"])
                .arg(set)
                .args([action, udid]),
            limit,
        )
    })
}

fn delete_using(
    limit: Duration,
    mut simctl: impl FnMut(&str) -> Option<bool>,
) -> Result<(), String> {
    let late = || {
        Err(format!(
            "macOS did not answer within {} seconds while removing the simulator.",
            limit.as_secs()
        ))
    };
    // Shutting down a simulator that is already off fails; only the delete must succeed.
    if simctl("shutdown").is_none() {
        return late();
    }
    match simctl("delete") {
        Some(true) => Ok(()),
        Some(false) => Err("macOS did not delete the simulator.".into()),
        None => late(),
    }
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub enum Guest {
    None,
    Simulator(String),
    Emulator {
        name: String,
        ini: bool,
        avd: bool,
        pid: Option<i32>,
    },
    /// The folder of a `tether-fleet worker serve`, and the Android device in it.
    World(Option<String>),
}

impl Guest {
    fn device(&self) -> Option<&str> {
        match self {
            Self::None => None,
            Self::Simulator(id) => Some(id),
            Self::Emulator { name, .. } => (!name.is_empty()).then_some(name.as_str()),
            Self::World(device) => device.as_deref(),
        }
    }
}

/// Whose private storage is inspected, for the messages.
pub struct Place {
    /// "Slot 3" or "The preparation".
    pub name: String,
    /// What happens to it after an error: "Slot 3 stays parked."
    pub kept: String,
}

impl Place {
    fn slot(slot: u8) -> Self {
        Self {
            name: format!("Slot {slot}"),
            kept: format!("Slot {slot} stays parked."),
        }
    }
}

/// What one private state folder holds of its guest.
#[derive(Debug, serde::Serialize)]
pub struct Storage {
    pub guest: Guest,
    pub pending: bool,
    seed: Option<Seed>,
    // Part of the local preview digest. The report never prints a container ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    container: Option<container::Identity>,
}

/// A copy that never booted. Older workers put the device set directly in FleetSeed.
#[derive(Debug, serde::Serialize)]
struct Seed {
    set: Option<String>,
    device: Option<String>,
}

fn copied_simulator(state: &Path, owner: &str) -> Result<Option<Seed>, String> {
    let root = state.join(SEED);
    let unexpected = || {
        format!("{owner}'s copied device files hold something unexpected. Inspect them by hand.")
    };
    match std::fs::symlink_metadata(&root) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(info) if info.is_dir() => {}
        _ => return Err(unexpected()),
    }
    let mut names = entries(&root)?.ok_or_else(unexpected)?;
    let mut set = None;
    if let [(name, true)] = names.as_slice()
        && name.strip_prefix("set-").is_some_and(is_uuid)
    {
        set = Some(name.clone());
        names = entries(&root.join(name))?.ok_or_else(unexpected)?;
    }
    let mut device = None;
    for (name, dir) in names {
        match name.as_str() {
            "device_set.plist" if !dir => {}
            name if dir && is_uuid(name) && device.is_none() => device = Some(name.to_owned()),
            _ => return Err(unexpected()),
        }
    }
    Ok(Some(Seed { set, device }))
}

#[derive(serde::Serialize)]
struct Plan {
    slot: u8,
    storage: Storage,
    /// The pool slot whose record this generation published.
    pool_slot: Option<u8>,
    /// Includes the identities of the marker, the pool slot and the worker's state.
    #[serde(skip)]
    occupancy: Option<Record>,
    leftovers: Vec<(u8, String)>,
    /// The plan can be inspected but cannot be applied.
    blocked: Option<&'static str>,
}

pub fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

fn entries(path: &Path) -> Result<Option<Vec<(String, bool)>>, String> {
    if std::fs::symlink_metadata(path).is_ok_and(|info| info.is_symlink()) {
        return Err("The slot's private device storage is a link. Inspect it by hand.".into());
    }
    let read = match std::fs::read_dir(path) {
        Ok(read) => read,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("Cannot list the slot's private device storage.".into()),
    };
    let mut names = Vec::new();
    for entry in read {
        if names.len() == 1024 {
            return Err(
                "Too many entries to inspect the slot's private storage. Inspect it by hand."
                    .into(),
            );
        }
        let entry = entry.map_err(|_| "Cannot list the slot's private device storage.")?;
        let kind = entry
            .file_type()
            .map_err(|_| "Cannot list the slot's private device storage.")?;
        if kind.is_symlink() {
            return Err(
                "The slot's private device storage holds a link. Inspect it by hand.".into(),
            );
        }
        names.push((
            entry.file_name().to_string_lossy().into_owned(),
            kind.is_dir(),
        ));
    }
    Ok(Some(names))
}

/// The one AVD among the entries of an Android home: its name, and whether its `.ini` file and
/// its folder are there.
fn android_device(
    owner: &str,
    entries: Vec<(String, bool)>,
    is_worker_name: impl Fn(&str) -> bool,
) -> Result<Option<(String, bool, bool)>, String> {
    let unexpected =
        || format!("{owner}'s Android home holds something unexpected. Inspect it by hand.");
    let mut found = None::<(String, bool, bool)>;
    for (entry, dir) in entries {
        let (stem, is_avd) = match (entry.strip_suffix(".avd"), entry.strip_suffix(".ini")) {
            (Some(stem), _) if dir => (stem, true),
            (_, Some(stem)) if !dir => (stem, false),
            _ => return Err(unexpected()),
        };
        if !is_worker_name(stem) || found.as_ref().is_some_and(|(name, ..)| name != stem) {
            return Err(unexpected());
        }
        let (_, ini, avd) = found.get_or_insert_with(|| (stem.to_owned(), false, false));
        *(if is_avd { avd } else { ini }) = true;
    }
    Ok(found)
}

type WorldIdentity = (Option<String>, Option<container::Identity>);

/// Opening a world also recovers every marked process, even when the AVD has
/// already gone. Include that evidence in the device checked against the log.
fn world_device(world: &Path, owner: &str) -> Result<Option<WorldIdentity>, String> {
    use std::os::unix::fs::MetadataExt;

    // Repeat the folder check immediately before removing the whole world.
    let Some(files) = entries(world)? else {
        return Ok(None);
    };
    let unexpected =
        || format!("{owner}'s Android worker has an unexpected marker. Inspect it by hand.");
    let read = |path: &Path, limit| {
        let bytes = store::read_private(path, limit).map_err(|_| unexpected())?;
        if bytes.is_some() && !std::fs::symlink_metadata(path).is_ok_and(|meta| meta.nlink() == 1) {
            return Err(unexpected());
        }
        Ok(bytes)
    };
    private_dir(rustix::fs::CWD, world).map_err(|_| unexpected())?;
    let avd = world.join("avd");
    let found = android_device(
        owner,
        entries(&avd)?.unwrap_or_default(),
        is_worker_avd_name,
    )?;
    let mut emulator = found.as_ref().is_some_and(|(_, ini, _)| *ini);
    let mut device = found.map(|(name, ..)| name);
    // A requirement can only accompany this exact AVD. It cannot introduce
    // another device, stand in for its identity or authorize a container.
    let required = device.as_deref().map(owner_requirement);
    for (file, dir) in files {
        match (file.as_str(), dir) {
            ("home" | "avd" | "tmp" | "run" | "logs" | "markers", true)
            | ("worker.lock" | "adb.sock", false) => {}
            (name, false) if required.as_deref() == Some(name) => {
                read(&world.join(name), 0)?.ok_or_else(unexpected)?;
                emulator = true;
            }
            _ => {
                return Err(format!(
                    "{owner}'s Android worker folder holds something unexpected. Inspect it by hand."
                ));
            }
        }
    }
    let folder = world.join("markers");
    if let Some(markers) = entries(&folder)? {
        private_dir(rustix::fs::CWD, &folder).map_err(|_| unexpected())?;
        if markers.len() > 2 {
            return Err(unexpected());
        }
        for (file, _) in markers {
            let bytes = read(&folder.join(&file), 1 << 20)?.ok_or_else(unexpected)?;
            let marker: AndroidMarker = serde_json::from_slice(&bytes).map_err(|_| unexpected())?;
            match marker.kind {
                MarkerKind::Emulator
                    if is_worker_avd_name(&marker.name)
                        && file == format!("emulator-{}.json", marker.name)
                        && device.as_ref().is_none_or(|name| name == &marker.name) =>
                {
                    emulator = true;
                    device = Some(marker.name);
                }
                MarkerKind::AdbServer
                    if file == "adb-server.json"
                        && marker.name
                            == format!("localfilesystem:{}", world.join(ADB_SOCKET).display()) => {}
                _ => return Err(unexpected()),
            }
        }
    }
    // A container uses the same AVD naming scheme. Its record authorizes
    // engine cleanup and cannot describe an emulator at the same time.
    let identity = match &device {
        Some(name) => {
            container::recorded(&avd.join(format!("{name}.avd"))).map_err(|_| unexpected())?
        }
        None => None,
    };
    if emulator && identity.is_some() {
        return Err(unexpected());
    }
    Ok(Some((device, identity)))
}

/// Looks at the private storage of one state folder. The one guest in it must be `logged`, the
/// device its worker said it created; without such an ID only `unlogged_allowed` lets it pass.
pub fn storage(
    state: &Path,
    place: &Place,
    logged: Option<&str>,
    unlogged_allowed: bool,
    guests: &dyn Guests,
) -> Result<Storage, String> {
    super::serve::check_simulator_record(state)?;
    let owner = &place.name;
    let simulators = entries(&state.join(SIMULATORS))?;
    let emulators = entries(&state.join(EMULATORS))?;
    let mut guest = Guest::None;
    let mut container = None;
    let mut pending = false;
    if let Some(names) = simulators {
        let mut found = Vec::new();
        for (name, dir) in names {
            match name.as_str() {
                PENDING => pending = true,
                "device_set.plist" if !dir => {}
                name if dir && is_uuid(name) => found.push(name.to_owned()),
                _ => {
                    return Err(format!(
                        "{owner}'s simulator set holds something unexpected. Inspect it by hand."
                    ));
                }
            }
        }
        if found.len() > 1 {
            return Err(format!(
                "{owner}'s simulator set holds more than one simulator. Inspect it by hand."
            ));
        }
        if let Some(udid) = found.pop() {
            if !logged.map_or(unlogged_allowed, |device| {
                device.eq_ignore_ascii_case(&udid)
            }) {
                return Err(format!(
                    "{owner}'s simulator is not the one its worker created. Inspect it by hand."
                ));
            }
            guest = Guest::Simulator(udid);
        }
    }
    if let Some(names) = emulators {
        if guest != Guest::None {
            return Err(format!(
                "{owner} holds both a simulator and an emulator. Inspect it by hand."
            ));
        }
        let device = android_device(owner, names, |name| {
            name.strip_prefix("Fleet-CI-").is_some_and(is_uuid)
                || (cfg!(debug_assertions)
                    && logged == Some(name)
                    && name.strip_prefix(TEST_AVD_PREFIX).is_some_and(is_uuid))
        })?;
        if let Some((name, ini, avd)) = device {
            // An AVD's device ID is its name.
            if !logged.map_or(unlogged_allowed, |device| device == name) {
                return Err(format!(
                    "{owner}'s Android device is not the one its worker created. Inspect it by hand."
                ));
            }
            let pid = guests.emulator_process(&name)?;
            guest = Guest::Emulator {
                name,
                ini,
                avd,
                pid,
            };
        } else {
            guest = Guest::Emulator {
                name: String::new(),
                ini: false,
                avd: false,
                pid: None,
            };
        }
    }
    let world = state.join(WORLD);
    if let Some((device, identity)) = world_device(&world, owner)? {
        if guest != Guest::None {
            return Err(format!(
                "{owner} holds the devices of two kinds of worker. Inspect it by hand."
            ));
        }
        container = identity;
        if let Some(name) = &device
            && !logged.map_or(unlogged_allowed, |device| device == name)
        {
            return Err(format!(
                "{owner}'s Android device is not the one its worker created. Inspect it by hand."
            ));
        }
        guest = Guest::World(device);
    }
    Ok(Storage {
        guest,
        pending,
        container,
        seed: copied_simulator(state, owner)?,
    })
}

fn inspect(
    file: &WorkersFile,
    slot: u8,
    record: &SlotRecord,
    unlogged_allowed: bool,
    guests: &dyn Guests,
) -> Result<Plan, String> {
    let state = file.daemon_state(slot);
    let storage = storage(
        &state,
        &Place::slot(slot),
        record.device.as_deref(),
        unlogged_allowed,
        guests,
    )?;
    // The pool record this generation published, if it is still there.
    let state_id = marker::path_identity(&state);
    let mine = marker::checked(&file.pool, record.pool_slot.as_deref())?
        .into_iter()
        .filter(|found| {
            state_id.is_some()
                && found
                    .record
                    .as_ref()
                    .is_some_and(|r| Some(r.state) == state_id)
        })
        .collect::<Vec<_>>();
    if mine.len() > 1 {
        return Err(format!(
            "More than one pool record names slot {slot}. Inspect the pool by hand."
        ));
    }
    let (pool_slot, occupancy) = match mine.into_iter().next() {
        None => (None, None),
        Some(found) => {
            let pool_record: &Record = found.record.as_ref().ok_or("Cannot read a pool record.")?;
            let Some(generation) = record.generation.as_deref() else {
                return Err(format!(
                    "Pool slot {} holds a record for slot {slot}, but its worker never logged a generation. Inspect it by hand.",
                    found.pool_slot
                ));
            };
            if !pool_record.generation.eq_ignore_ascii_case(generation)
                || pool_record.slot_name != found.pool_slot.to_string()
                || record
                    .pool_slot
                    .as_ref()
                    .is_some_and(|slot| slot != &pool_record.slot_name)
                || pool_record.marker != found.marker
                || pool_record.slot != found.slot
            {
                return Err(format!(
                    "Pool slot {} holds a record that does not match slot {slot}'s worker. Inspect it by hand.",
                    found.pool_slot
                ));
            }
            (Some(found.pool_slot), found.record)
        }
    };
    let leftovers = leftovers(file, &state)?;
    let blocked = match storage.guest.device() {
        Some(_) if record.device.is_none() => Some(NO_DEVICE_ID),
        Some(_)
            if record
                .generation
                .as_deref()
                .is_none_or(|generation| !is_uuid(generation)) =>
        {
            Some(
                "The device has no recorded worker generation. Keep the slot parked and inspect the worker's log.",
            )
        }
        _ => None,
    };
    Ok(Plan {
        blocked,
        slot,
        storage,
        pool_slot,
        occupancy,
        leftovers,
    })
}

/// Preparation folders that a finished generation of this state left in the pool.
fn leftovers(file: &WorkersFile, state: &Path) -> Result<Vec<(u8, String)>, String> {
    let Some(state) = marker::path_identity(state) else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for number in 1..=marker::POOL_SLOTS {
        let slot = file.pool.join(number.to_string());
        let Ok(Some(names)) = entries(&slot) else {
            continue;
        };
        for (name, dir) in names {
            let Some(generation) = name.strip_prefix(marker::PREPARING) else {
                continue;
            };
            if !dir {
                continue;
            }
            let Ok(fd) = marker::dir(None, slot.join(&name)) else {
                continue;
            };
            // This can predate pool_reserved. The preparing directory's own
            // record names its generation and the two directories it belongs to.
            if let Some(record) = marker::read(&fd).ok().flatten()
                && record.state == state
            {
                if generation != record.generation
                    || number.to_string() != record.slot_name
                    || marker::path_identity(&slot) != Some(record.slot)
                    || marker::identity(&fd).ok() != Some(record.marker)
                {
                    return Err(format!(
                        "A preparation in pool slot {number} no longer matches its record. Inspect it by hand."
                    ));
                }
                found.push((number, name));
            }
        }
    }
    found.sort_unstable();
    Ok(found)
}

const NO_DEVICE_ID: &str = "No device ID was logged, so nothing shows that this slot's worker \
    created it. Inspect it by hand. Keep the slot parked until its owner can identify the device \
    from the worker's log or remove it independently. Then inspect the slot again.";

/// A change detector, never proof of ownership. Also identify the actual directories and files:
/// the same guest name can be reused. The slot and state locks are held across this check.
fn preview_id(file: &WorkersFile, record: &SlotRecord, plan: &Plan) -> Result<String, String> {
    use std::os::unix::fs::MetadataExt;

    let state = file.daemon_state(plan.slot);
    let mut paths = vec![file.slot_dir(plan.slot), state.clone()];
    if let Some(slot) = plan.pool_slot {
        paths.push(file.pool.join(slot.to_string()).join(marker::OCCUPIED));
    }
    for (slot, name) in &plan.leftovers {
        paths.push(file.pool.join(slot.to_string()).join(name));
    }
    if let Some(seed) = &plan.storage.seed {
        paths.push(
            state
                .join(SEED)
                .join(seed.set.as_deref().unwrap_or_default()),
        );
    }
    if plan.storage.pending {
        paths.push(state.join(SIMULATORS).join(PENDING));
    }
    if let Guest::World(device) = &plan.storage.guest {
        let root = state.join(WORLD);
        for name in [
            "worker.lock",
            ADB_SOCKET,
            "avd",
            "markers",
            "markers/adb-server.json",
        ] {
            paths.push(root.join(name));
        }
        if let Some(name) = device {
            paths.push(root.join(format!("markers/emulator-{name}.json")));
            paths.push(root.join(owner_requirement(name)));
            for file in ["container", "container-id"] {
                paths.push(root.join(format!("avd/{name}.avd/{file}")));
            }
        }
        paths.push(root);
    }
    let mut android = |home: &Path, name: &str| {
        paths.push(home.join(format!("{name}.avd")));
        paths.push(home.join(format!("{name}.ini")));
    };
    match &plan.storage.guest {
        Guest::Simulator(id) => paths.push(state.join(SIMULATORS).join(id)),
        Guest::Emulator { name, .. } if !name.is_empty() => android(&state.join(EMULATORS), name),
        Guest::World(Some(name)) => android(&state.join(WORLD).join("avd"), name),
        _ => {}
    }
    let mut files = Vec::new();
    for path in paths {
        files.push(match std::fs::symlink_metadata(path) {
            Ok(meta) if !meta.is_symlink() => {
                Some((meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            _ => return Err("Cannot identify the slot's files. Inspect the slot again.".into()),
        });
    }
    let bytes = serde_json::to_vec(&(record, plan, files))
        .map_err(|_| "Cannot describe the parked slot.")?;
    Ok(tether_service::digest(&bytes))
}

fn describe(plan: &Plan) -> Vec<String> {
    let mut lines = Vec::new();
    match &plan.storage.guest {
        Guest::None => lines.push(format!(
            "Slot {}: no guest left in its private storage.",
            plan.slot
        )),
        Guest::Simulator(udid) => lines.push(format!(
            "Slot {}: simulator {udid} in its private set.",
            plan.slot
        )),
        Guest::Emulator { name, pid, .. } if !name.is_empty() => lines.push(format!(
            "Slot {}: Android device {name}{}.",
            plan.slot,
            if pid.is_some() { ", still running" } else { "" }
        )),
        Guest::Emulator { .. } => lines.push(format!("Slot {}: an empty Android home.", plan.slot)),
        Guest::World(Some(name)) => lines.push(format!(
            "Slot {}: Android device {name} and what its worker started.",
            plan.slot
        )),
        Guest::World(None) => lines.push(format!(
            "Slot {}: a worker's Android folder without a device.",
            plan.slot
        )),
    }
    if let Some(reason) = plan.blocked {
        lines.push(reason.into());
    }
    if plan.storage.seed.is_some() {
        lines.push("A copy of a saved device that never started is still there.".into());
    }
    if plan.storage.pending {
        lines.push("Its cleanup marker is still there.".into());
    }
    if let Some(pool_slot) = plan.pool_slot {
        lines.push(format!(
            "Its generation still occupies pool slot {pool_slot}."
        ));
    }
    for (pool_slot, _) in &plan.leftovers {
        lines.push(format!(
            "A finished generation left a preparation folder in pool slot {pool_slot}."
        ));
    }
    lines
}

pub fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let began = Instant::now();
    while began.elapsed() < limit {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    done()
}

fn remove_entry(parent: &Path, name: &str, dir: bool) -> Result<(), String> {
    let fd =
        marker::dir(None, parent).map_err(|_| "Cannot open a folder to clean up.".to_string())?;
    match unlinkat(
        &fd,
        name,
        if dir {
            AtFlags::REMOVEDIR
        } else {
            AtFlags::empty()
        },
    ) {
        Ok(()) | Err(Errno::NOENT) => Ok(()),
        Err(_) => Err("Cannot remove a folder that recovery expected to be empty.".into()),
    }
}

/// Removes exactly what `storage` found in this state folder.
pub fn remove_guest(
    state: &Path,
    place: &Place,
    found: &Storage,
    guests: &dyn Guests,
) -> Result<(), String> {
    let Place { name: owner, kept } = place;
    match &found.guest {
        Guest::None => {}
        Guest::Simulator(udid) => {
            let set = state.join(SIMULATORS);
            guests.delete_simulator(&set, udid)?;
            if !wait_until(DELETE_WAIT, || !set.join(udid).exists()) {
                return Err(format!("macOS did not confirm the deletion. {kept}"));
            }
        }
        Guest::Emulator {
            name,
            ini,
            avd,
            pid,
        } => {
            let home = state.join(EMULATORS);
            if !name.is_empty() && guests.emulator_process(name)? != *pid {
                return Err(format!(
                    "{owner}'s emulator changed since inspection. {kept}"
                ));
            }
            if let Some(pid) = pid {
                child::signal(*pid, Signal::TERM);
                if !wait_until(STOP_WAIT, || {
                    guests.emulator_process(name).is_ok_and(|p| p.is_none())
                }) {
                    return Err(format!("{owner}'s Android device did not stop. {kept}"));
                }
            }
            if *avd {
                std::fs::remove_dir_all(home.join(format!("{name}.avd")))
                    .map_err(|_| format!("Cannot remove the files of {owner}'s Android device."))?;
            }
            if *ini {
                remove_entry(&home, &format!("{name}.ini"), false)?;
            }
            remove_entry(state, EMULATORS, true)?;
        }
        Guest::World(expected) => {
            let world = state.join(WORLD);
            let reviewed = (expected.clone(), found.container.clone());
            if world_device(&world, owner)?.as_ref() != Some(&reviewed) {
                return Err(format!(
                    "{owner}'s Android device changed since inspection. {kept}"
                ));
            }
            guests
                .remove_world(&world, &reviewed)
                .map_err(|error| format!("{error} {kept}"))?;
        }
    }
    if found.pending {
        remove_entry(&state.join(SIMULATORS), PENDING, true)
            .or_else(|_| remove_entry(&state.join(SIMULATORS), PENDING, false))?;
    }
    if let Some(copy) = &found.seed {
        let root = state.join(SEED);
        let set = root.join(copy.set.as_deref().unwrap_or_default());
        if let Some(udid) = &copy.device {
            // CoreSimulator may know the copy or not: a half made one is no device to it. No
            // process has ever used these files, so they go either way.
            let _ = guests.delete_simulator(&set, udid);
        }
        std::fs::remove_dir_all(&set)
            .map_err(|_| format!("Cannot remove the copied device files. {kept}"))?;
        if copy.set.is_some() {
            remove_entry(state, SEED, true)?;
        }
    }
    Ok(())
}

fn apply(file: &WorkersFile, plan: &Plan, guests: &dyn Guests) -> Result<(), String> {
    let slot = plan.slot;
    let state = file.daemon_state(slot);
    remove_guest(&state, &Place::slot(slot), &plan.storage, guests)?;
    if let Some(pool_slot) = plan.pool_slot {
        let slot_path = file.pool.join(pool_slot.to_string());
        // Deleting a device can take minutes. The same numbered slot and state can
        // already belong to a new generation, or its marker can have been replaced.
        let still = marker::for_state(&file.pool, &state)?;
        if !still.is_some_and(|found| {
            found.pool_slot == pool_slot
                && found.record == plan.occupancy
                && found.record.is_some_and(|record| {
                    record.slot == found.slot && record.marker == found.marker
                })
        }) {
            return Err(format!(
                "Pool slot {pool_slot} changed during recovery. Inspect it by hand."
            ));
        }
        remove_entry(&slot_path, marker::OCCUPIED, true)?;
    }
    if !plan.leftovers.is_empty() && leftovers(file, &state)? != plan.leftovers {
        return Err(format!(
            "Slot {slot}'s preparations changed. Inspect it again."
        ));
    }
    for (pool_slot, name) in &plan.leftovers {
        remove_entry(&file.pool.join(pool_slot.to_string()), name, true)?;
    }
    Ok(())
}

/// Only complete events from this worker's bounded private file count as evidence. Recovery
/// must neither wait on a pipe nor truncate another file through a link.
fn read_events(
    file: &WorkersFile,
    slot: u8,
    record: &mut SlotRecord,
    now: u64,
) -> Result<(), String> {
    let mut reader = child::Reader {
        offset: record.offset,
        ..child::Reader::top()
    };
    reader.scan(&child::current_log(file, slot), |line| {
        if let Some(event) = line {
            record.apply(event, now);
        }
    })?;
    record.offset = reader.offset;
    Ok(())
}

/// Fill missing identities from the worker's log. Even a complete record can
/// predate a conflicting event the supervisor did not read before a restart.
fn completed(file: &WorkersFile, slot: u8, record: &SlotRecord) -> SlotRecord {
    let mut record = record.clone();
    if record.conflicting_provisioning() {
        return record;
    }
    // A log may start after the reservation. Check any explicit fields against
    // the saved place, but only a logged reservation can supply a missing device.
    let mut logged = SlotRecord {
        platform: record.platform,
        generation: record.generation.clone(),
        pool_slot: record.pool_slot.clone(),
        ..SlotRecord::default()
    };
    // If the worker had yet to choose a platform, it may have returned
    // an unused place and taken another before the supervisor read either.
    if record.platform.is_none() {
        logged.creates = record.creates;
        logged.baseline = record.baseline.clone();
        logged.recipe = record.recipe.clone();
    }
    if read_events(file, slot, &mut logged, 0).is_err() {
        return record;
    }
    if logged.conflicting_provisioning()
        || record
            .device
            .as_deref()
            .zip(logged.device.as_deref())
            .is_some_and(|(known, read)| !record.same_device(known, read))
        || record
            .generation
            .as_deref()
            .zip(logged.generation.as_deref())
            .is_some_and(|(known, read)| !known.eq_ignore_ascii_case(read))
        || record
            .pool_slot
            .as_ref()
            .zip(logged.pool_slot.as_ref())
            .is_some_and(|(known, read)| known != read)
    {
        record.device = None;
        return record;
    }
    if (record.generation.is_some() && record.device.is_some())
        || !logged.seen.reserved
        || logged.generation.is_none()
        || (record.device.is_some() && record.device != logged.device)
        || (record.pool_slot.is_some() && record.pool_slot != logged.pool_slot)
    {
        return record;
    }
    if record.generation.is_none() {
        record.generation = logged.generation.clone();
    }
    if record.generation == logged.generation {
        record.pool_slot = logged.pool_slot;
        if record.device.is_none() {
            record.device = logged.device;
        }
    }
    record
}

enum StateLocks {
    Held(Vec<DirLock>),
    Busy(&'static str),
}

/// The locks of a worker's state folder and of its simulators, which say that no process uses
/// them. A worker that never got as far as its state folder left nothing to lock.
fn try_state_locks(file: &WorkersFile, slot: u8) -> Result<StateLocks, String> {
    let state = file.daemon_state(slot);
    let mut locks = Vec::new();
    for (path, what) in [
        (&state, "worker state"),
        (&state.join(SIMULATORS), "simulator set"),
    ] {
        if std::fs::symlink_metadata(path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            continue;
        }
        let Some(lock) = DirLock::try_take(path)? else {
            return Ok(StateLocks::Busy(what));
        };
        locks.push(lock);
    }
    Ok(StateLocks::Held(locks))
}

fn state_locks(file: &WorkersFile, slot: u8) -> Result<Vec<DirLock>, String> {
    match try_state_locks(file, slot)? {
        StateLocks::Held(locks) => Ok(locks),
        StateLocks::Busy(what) => Err(format!("A process holds slot {slot}'s {what}.")),
    }
}

/// The caller holds the supervisor's slot. Take the state locks before the
/// pool slot and inspect its occupancy again under that lock.
fn locked_plan(
    file: &WorkersFile,
    slot: u8,
    record: &SlotRecord,
    unlogged_allowed: bool,
    guests: &dyn Guests,
) -> Result<(SlotRecord, Plan, Vec<DirLock>), String> {
    let mut locks = state_locks(file, slot)?;
    let record = completed(file, slot, record);
    let pool = marker::for_state(&file.pool, &file.daemon_state(slot))?;
    if let Some(found) = &pool {
        let number = found.pool_slot;
        let lock = DirLock::try_take(&file.pool.join(number.to_string()))?;
        locks.push(lock.ok_or_else(|| {
            format!("Pool slot {number} is locked by a running worker. Slot {slot} stays parked.")
        })?);
    }
    let plan = inspect(file, slot, &record, unlogged_allowed, guests)?;
    if plan.pool_slot != pool.map(|found| found.pool_slot) {
        return Err(format!(
            "Pool occupancy changed. Inspect slot {slot} again."
        ));
    }
    Ok((record, plan, locks))
}

/// A worker that leaves a device for saving keeps its place occupied. Hold
/// that same place through sealing, then let recovery take its own locks.
pub fn at_rest(
    file: &WorkersFile,
    slot: u8,
    record: &SlotRecord,
    guests: &dyn Guests,
) -> Result<(SlotRecord, Storage, Vec<DirLock>), String> {
    let (record, plan, locks) = locked_plan(file, slot, record, false, guests)?;
    if plan.pool_slot.is_none() || plan.blocked.is_some() {
        return Err(format!(
            "Cannot verify slot {slot}'s reservation for saving."
        ));
    }
    Ok((record, plan.storage, locks))
}

#[derive(Clone, Copy)]
enum Request<'a> {
    Inspect,
    Apply(Option<&'a str>),
    Automatic,
}

#[derive(Debug, serde::Serialize)]
pub struct Report {
    #[serde(rename = "report")]
    pub lines: Vec<String>,
    applied: bool,
    clean: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    expect: Option<String>,
}

/// The checked steps, for a slot whose lock the caller holds: refuse while any process uses the
/// slot's state, inspect what its generation left, and on request remove exactly that.
/// `worker` is the record when its process may still run, and `None` after a restart: a process
/// id from before it names some other process now and is never used. Also returns the device it
/// removed, if there was one.
fn checked(
    file: &WorkersFile,
    slot: u8,
    record: &SlotRecord,
    worker: Option<&SlotRecord>,
    request: Request<'_>,
    guests: &dyn Guests,
) -> Result<(Report, Option<String>), String> {
    if worker_running(file, slot, worker) {
        return Err(format!(
            "A worker still runs on slot {slot}. Stop it first."
        ));
    }
    let (record, plan, _locks) = locked_plan(
        file,
        slot,
        record,
        !matches!(request, Request::Automatic),
        guests,
    )?;
    let mut report = Report {
        lines: describe(&plan),
        applied: false,
        clean: empty_plan(&plan),
        expect: None,
    };
    if matches!(request, Request::Inspect) {
        if plan.blocked.is_none() {
            let id = preview_id(file, &record, &plan)?;
            report.lines.push(format!(
                "Run again with --apply --expect {id} to free slot {slot} if it still matches this inspection."
            ));
            report.expect = Some(id);
        }
        return Ok((report, None));
    }
    if let Some(reason) = plan.blocked {
        return Err(reason.into());
    }
    if let Request::Apply(Some(expected)) = request
        && preview_id(file, &record, &plan)? != expected
    {
        return Err(format!(
            "Slot {slot} changed since the preview. Inspect it again before applying."
        ));
    }
    apply(file, &plan, guests)?;
    if !empty_plan(&inspect(file, slot, &record, false, guests)?) {
        return Err(format!(
            "Something remains on slot {slot}. Inspect it again before applying."
        ));
    }
    report.applied = true;
    report.clean = true;
    let removed = plan.storage.guest.device().map(str::to_owned);
    Ok((report, removed))
}

/// Takes one slot's lock. The supervisor holds it while it uses the slot and lets go when it
/// parks the slot, so recovery of one slot never waits for the others.
fn slot_lock(file: &WorkersFile, slot: u8) -> Result<DirLock, String> {
    DirLock::try_take(&file.slot_dir(slot))?.ok_or_else(|| {
        format!("Slot {slot} is in use: its supervisor holds it, or another command works on it.")
    })
}

/// Under the slot lock, queue the save answer before publishing a free slot.
/// After a stop the next worker can reuse a free slot and clear its old request.
/// A parked slot keeps its request until recovery succeeds.
fn finish_recovery(file: &WorkersFile, slot: u8, record: &SlotRecord) -> Result<(), String> {
    if record.state == State::Free {
        saving::drop_request(file, slot, record);
    }
    save_slot(file, slot, record)
}

/// Recovers one parked slot whose lock the caller holds.
fn recover_held(
    file: &WorkersFile,
    slot: u8,
    request: Request<'_>,
    unfollowed: bool,
    guests: &dyn Guests,
) -> Result<Report, String> {
    let mut record = load_slot(file, slot);
    if unfollowed && record.state == State::Free && !left_nothing(file, slot, guests) {
        // The supervisor does not adopt slots above the limit. Review the same
        // unexplained state here without writing anything during a preview.
        park_unexplained(&mut record, 0);
    }
    if record.state != State::Parked && !(unfollowed && record.state.busy()) {
        return Err(format!(
            "Slot {slot} is not parked. Run tether-fleet worker status."
        ));
    }
    if matches!(request, Request::Automatic) && record.reason.as_deref() == Some(STATE_LEFT) {
        return Err(needs_review(slot));
    }
    let result = checked(file, slot, &record, Some(&record), request, guests);
    let (mut report, removed) = match result {
        Ok(done) => done,
        Err(message) => {
            if !matches!(request, Request::Inspect) && !worker_running(file, slot, Some(&record)) {
                let now = now_ms();
                let failed = tell::on_slot(HostEventKind::PurgeFailed, now, slot, &record);
                // Otherwise the slot's next worker tells it. A damaged record stays as it was
                // found.
                if !tell::at_once(file, &[failed])
                    && record.reason.as_deref() != Some(RECORD_DAMAGED)
                {
                    let device = record.device.clone();
                    record.note(PastEvent::PurgeFailed, now, device, None);
                    let _ = save_slot(file, slot, &record);
                }
            }
            return Err(message);
        }
    };
    if !report.applied {
        return Ok(report);
    }
    let now = now_ms();
    record.set(State::Free, now, Some("recovered"));
    record.pid = None;
    if removed.is_some() {
        let purged = HostEvent {
            device: removed.clone(),
            ..tell::on_slot(HostEventKind::Purged, now, slot, &record)
        };
        if !tell::at_once(file, &[purged]) {
            record.note(PastEvent::Purged, now, removed, None);
        }
    }
    finish_recovery(file, slot, &record)?;
    report
        .lines
        .push(format!("Recovered slot {slot}. It is free."));
    Ok(report)
}

#[cfg(test)]
pub(super) fn recover(
    file: &WorkersFile,
    slot: u8,
    apply_it: bool,
    guests: &dyn Guests,
) -> Result<Vec<String>, String> {
    review(file, slot, apply_it, None, guests).map(|result| result.lines)
}

/// `worker recover` takes just one slot. A preview never grants ownership of an unknown guest.
pub fn review(
    file: &WorkersFile,
    slot: u8,
    apply_it: bool,
    expected: Option<&str>,
    guests: &dyn Guests,
) -> Result<Report, String> {
    // A slot above a lowered total is followed by nobody, so any record there may be recovered.
    let beyond =
        slot > file.limits.total && (1..=16).contains(&slot) && file.slot_dir(slot).is_dir();
    if !(1..=file.limits.total).contains(&slot) && !beyond {
        return Err(format!("Choose a slot from 1 to {}.", file.limits.total));
    }
    let _lock = slot_lock(file, slot)?;
    let before = load_slot(file, slot);
    let request = if apply_it {
        Request::Apply(expected)
    } else {
        Request::Inspect
    };
    let result = recover_held(file, slot, request, beyond, guests);
    if apply_it && (before.state == State::Parked || (beyond && before.state.busy())) {
        let (removed, failed, kept) = match &result {
            Ok(_) => (1, 0, 0),
            Err(_) if worker_running(file, slot, Some(&before)) => (0, 0, 1),
            Err(_) => (0, 1, 0),
        };
        let swept = tell::swept(now_ms(), "recover", removed, failed, kept);
        tell::at_once(file, &[swept]);
    }
    result
}

/// The supervisor's recovery at startup after the Mac restarted: the same checks as `recover`
/// for a slot whose worker belonged to the previous boot session. The caller holds the slot.
/// Returns the device it removed, if there was one.
pub fn after_restart(
    file: &WorkersFile,
    slot: u8,
    record: &SlotRecord,
    guests: &dyn Guests,
) -> Result<Option<String>, String> {
    checked(file, slot, record, None, Request::Automatic, guests).map(|(_, removed)| removed)
}

/// True when a slot that nobody runs on holds nothing at all: no guest, no cleanup marker and no
/// pool record or preparation folder naming its state. The caller holds the slot.
pub fn left_nothing(file: &WorkersFile, slot: u8, guests: &dyn Guests) -> bool {
    check_empty(file, slot, guests) == Some(true)
}

/// Only lock contention warrants another supervisor pass. Unreadable storage
/// needs inspection just like a guest left behind.
pub(super) fn check_empty(file: &WorkersFile, slot: u8, guests: &dyn Guests) -> Option<bool> {
    match try_state_locks(file, slot) {
        Ok(StateLocks::Busy(_)) => None,
        Ok(StateLocks::Held(_locks)) => Some(clear_storage(file, slot, guests)),
        Err(_) => Some(false),
    }
}

fn clear_storage(file: &WorkersFile, slot: u8, guests: &dyn Guests) -> bool {
    inspect(file, slot, &SlotRecord::default(), false, guests).is_ok_and(|plan| empty_plan(&plan))
}

/// A free record may name a retired device. It cannot vouch for what is here now.
pub(super) fn park_unexplained(record: &mut SlotRecord, now: u64) {
    *record = SlotRecord {
        ios_storage: record.ios_storage,
        past: std::mem::take(&mut record.past),
        refused: record.refused.take(),
        ..SlotRecord::default()
    };
    record.set(State::Parked, now, Some(STATE_LEFT));
}

fn needs_review(slot: u8) -> String {
    format!(
        "Slot {slot} is in use or still holds something. Inspect it with tether-fleet worker recover before reusing it."
    )
}

/// A preview never writes. On apply, park leftovers only after checking again under the
/// slot and state locks. A live worker or a competing command keeps its files unchanged.
fn confirmed_free(
    file: &WorkersFile,
    slot: u8,
    apply: bool,
    guests: &dyn Guests,
) -> Result<bool, String> {
    if left_nothing(file, slot, guests) {
        return Ok(true);
    }
    if apply
        && let Ok(_slot) = slot_lock(file, slot)
        && let Ok(_state) = state_locks(file, slot)
    {
        let mut record = load_slot(file, slot);
        if record.state == State::Free && !clear_storage(file, slot, guests) {
            park_unexplained(&mut record, now_ms());
            save_slot(file, slot, &record)?;
        }
    }
    Ok(false)
}

fn empty_plan(plan: &Plan) -> bool {
    plan.storage.guest == Guest::None
        && plan.storage.seed.is_none()
        && plan.pool_slot.is_none()
        && !plan.storage.pending
        && plan.leftovers.is_empty()
}

/// Leaving uses the checked configuration and owns both supervisor locks from
/// before the drain until the joined files are gone. Never delegate to a supervisor
/// that started in the meantime.
pub(crate) struct Leaving<'a> {
    file: &'a WorkersFile,
    pool: std::os::fd::OwnedFd,
    state: marker::Identity,
    supervisor: marker::Identity,
    _locks: (DirLock, DirLock),
}

impl<'a> Leaving<'a> {
    pub fn take(file: &'a WorkersFile) -> Result<Self, String> {
        let pool =
            private_dir(rustix::fs::CWD, &file.pool).map_err(|_| "Cannot open the joined pool.")?;
        let Some(locks) = take_locks_patiently(file)? else {
            return Err("Another supervisor or command uses the joined pool or state.".into());
        };
        let state =
            marker::path_identity(&file.state).ok_or("Cannot identify the joined state.")?;
        let supervisor = marker::path_identity(&paths::supervisor_lock(file))
            .ok_or("Cannot identify the supervisor lock.")?;
        Ok(Self {
            file,
            pool,
            state,
            supervisor,
            _locks: locks,
        })
    }

    fn check_pool(&self) -> Result<(), String> {
        if !marker::identity(&self.pool)
            .is_ok_and(|id| marker::path_identity(&self.file.pool) == Some(id))
            || marker::path_identity(&self.file.state) != Some(self.state)
            || marker::path_identity(&paths::supervisor_lock(self.file)) != Some(self.supervisor)
        {
            return Err("The joined pool or state changed. Inspect it before leaving.".into());
        }
        Ok(())
    }

    fn check_drain(&self) -> Result<(), String> {
        private_dir(&self.pool, Path::new(paths::POOL_DRAIN))
            .map(drop)
            .map_err(|_| "Cannot confirm the joined pool's drain marker.".into())
    }

    pub fn empty(&self, guests: &dyn Guests) -> Result<Report, String> {
        self.check_pool()?;
        drain(&self.pool)?;
        self.check_drain()?;
        let (lines, clean) = empty_slots(self.file, None, true, guests, Some(self))?;
        Ok(Report {
            lines,
            clean,
            applied: true,
            expect: None,
        })
    }
}

/// Only a pool created by `join` is deleted as a whole. Unlike `worker empty` on a
/// shared pool, this requires every place to be free, even one another worker took.
/// Keep these locks until the caller has finished deleting the joined machine's files.
pub(crate) fn lock_empty_pool(joined: &Leaving<'_>) -> Result<Vec<DirLock>, String> {
    joined.check_pool()?;
    let file = joined.file;
    let mut locks = Vec::new();
    joined.check_drain()?;
    let slots = entries(&file.state.join("slots"))?
        .ok_or("The joined slots are missing. Inspect the worker state.")?;
    for (name, dir) in slots {
        let slot = name
            .parse::<u8>()
            .ok()
            .filter(|slot| {
                dir && (1..=marker::POOL_SLOTS).contains(slot) && name == slot.to_string()
            })
            .ok_or("The joined state contains an unexpected slot. Inspect it before leaving.")?;
        locks.push(slot_lock(file, slot)?);
        locks.extend(state_locks(file, slot)?);
        if load_slot(file, slot).state.busy() || !clear_storage(file, slot, &System) {
            return Err(needs_review(slot));
        }
    }
    // A reservation may name a state folder outside this workers file, or have no
    // usable record at all. Neither kind can be removed by leaving this machine.
    for number in 1..=marker::POOL_SLOTS {
        let path = file.pool.join(number.to_string());
        if std::fs::symlink_metadata(&path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            continue;
        }
        locks.push(
            DirLock::try_take(&path)?.ok_or_else(|| format!("Pool slot {number} is in use."))?,
        );
        if entries(&path)?.is_none_or(|names| {
            names
                .iter()
                .any(|(name, _)| name == marker::OCCUPIED || name.starts_with(marker::PREPARING))
        }) {
            return Err(format!(
                "Pool slot {number} may still be occupied. Inspect it before leaving."
            ));
        }
    }
    Ok(locks)
}

/// What `look` finds on one slot.
pub struct Left {
    /// There is a simulator or an Android device.
    pub device: bool,
    /// Neither a device nor any other trace of a worker.
    pub nothing: bool,
    /// What there is, as `recover` describes it.
    pub lines: Vec<String>,
}

/// What `recover` would report for a slot, without its locks: it only opens and lists, so it may
/// look at a slot that is in use. An error is what recovery would stop at.
pub fn look(
    file: &WorkersFile,
    slot: u8,
    record: &SlotRecord,
    guests: &dyn Guests,
) -> Result<Left, String> {
    // A free slot has no worker whose log could name a device.
    let record = if record.state.busy() {
        completed(file, slot, record)
    } else {
        record.clone()
    };
    let mut plan = inspect(file, slot, &record, true, guests)?;
    // `recover` itself explains why an unlogged device cannot be removed.
    plan.blocked = None;
    Ok(Left {
        device: plan.storage.guest.device().is_some(),
        nothing: empty_plan(&plan),
        lines: describe(&plan),
    })
}

/// What `empty` asks of a running supervisor: end the leases on these slots now.
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct EmptyRequest {
    pub version: u32,
    pub platform: Option<Platform>,
    /// Milliseconds since 1970 when `empty` wrote it.
    #[serde(default)]
    pub written: u64,
}

fn drain(pool: &std::os::fd::OwnedFd) -> Result<(), String> {
    match mkdirat(pool, paths::POOL_DRAIN, Mode::RWXU) {
        Ok(()) | Err(Errno::EXIST) => Ok(()),
        Err(_) => Err("Cannot drain the worker pool.".into()),
    }
}

pub fn empty(
    file: &WorkersFile,
    only: Option<Platform>,
    apply_it: bool,
    guests: &dyn Guests,
) -> Result<(Vec<String>, bool), String> {
    if apply_it {
        // Close the pool before looking, so nothing new starts behind the list.
        let pool = marker::dir(None, &file.pool)
            .map_err(|_| "Cannot open the worker pool.".to_string())?;
        drain(&pool)?;
    }
    empty_slots(file, only, apply_it, guests, None)
}

fn empty_slots(
    file: &WorkersFile,
    only: Option<Platform>,
    apply_it: bool,
    guests: &dyn Guests,
    joined: Option<&Leaving<'_>>,
) -> Result<(Vec<String>, bool), String> {
    let mut lines = Vec::new();
    // Slots above `limits.total` belong to nobody here; say so instead of passing over them.
    let beyond = slots_beyond_total(file)
        .into_iter()
        .filter(|&slot| {
            only.is_none_or(|platform| load_slot(file, slot).platform == Some(platform))
        })
        .collect::<Vec<_>>();
    let mut busy = Vec::new();
    let mut kept_slots = Vec::new();
    for slot in 1..=file.limits.total {
        let record = load_slot(file, slot);
        if only.is_some_and(|platform| record.platform != Some(platform)) {
            continue;
        }
        if record.state == State::Free {
            if !confirmed_free(file, slot, apply_it, guests)? {
                kept_slots.push(needs_review(slot));
            }
            continue;
        }
        if record.state == State::Parked && record.reason.as_deref() == Some(STATE_LEFT) {
            kept_slots.push(needs_review(slot));
            continue;
        }
        let baseline = record.baseline.clone().unwrap_or_default();
        lines.push(match record.state {
            State::Parked => {
                format!("Slot {slot} is parked. --apply checks ownership before recovery.")
            }
            State::Held => {
                format!("Slot {slot} holds a device lease for {baseline}. --apply ends that lease.")
            }
            State::Unknown => {
                format!("Slot {slot} is unknown. --apply recovers it once nothing runs there.")
            }
            _ => format!("Slot {slot} runs a worker for {baseline}. --apply stops it."),
        });
        busy.push(slot);
    }
    if !beyond.is_empty() {
        lines.push(beyond_total_sentence(&beyond));
    }
    let clear = beyond.is_empty() && kept_slots.is_empty();
    if busy.is_empty() {
        lines.extend(kept_slots);
        if clear {
            lines.push("Nothing to empty.".into());
        }
        if apply_it {
            lines.push(STAYS_DRAINED.into());
        }
        return Ok((lines, !apply_it || clear));
    }
    if !apply_it {
        lines.extend(kept_slots);
        lines.push(
            "Run again with --apply to drain the pool, stop these workers and recover their slots."
                .into(),
        );
        return Ok((lines, true));
    }
    lines = kept_slots;
    // Leave already owns both locks. Only an ordinary empty may ask a supervisor
    // that holds them to stop workers on its behalf.
    let locks = if let Some(joined) = joined {
        joined.check_pool()?;
        None
    } else {
        take_locks_patiently(file)?
    };
    let finished = match (joined, locks) {
        (None, None) if !supervisor_running(file) => {
            return Err(
                "Another command works on this pool. Try again when it has finished.".into(),
            );
        }
        // A supervisor runs: ask it to end these leases now. It parks or frees each slot.
        (None, None) => {
            let request = EmptyRequest {
                version: 1,
                platform: only,
                written: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64),
            };
            let bytes = serde_json::to_vec(&request).map_err(|_| "Cannot encode a request.")?;
            let path = paths::empty_request(file);
            store::write_private(&path, &bytes)?;
            lines.push("Asked the running supervisor to end these leases now.".into());
            // The supervisor removes the request when it reads it, within a second or two.
            let taken = wait_until(Duration::from_millis(EMPTY_REQUEST_MS), || !path.exists());
            if !taken {
                let _ = std::fs::remove_file(&path);
                return Err(
                    "The supervisor did not take the request. Check that it still runs \
                     with tether-fleet worker status, then try again."
                        .into(),
                );
            }
            wait_until(EMPTY_WAIT, || {
                busy.iter().all(|&slot| {
                    let record = load_slot(file, slot);
                    matches!(record.state, State::Free | State::Parked)
                        || (record.state == State::Unknown && !worker_running(file, slot, None))
                })
            })
        }
        (Some(_), _) | (_, Some(_)) => stop_unsupervised(file, &busy)?,
    };
    if let Some(joined) = joined {
        joined.check_pool()?;
    }
    if !finished {
        lines.push(
            "Some workers did not stop within 10 minutes. Their slots stay as they are.".into(),
        );
    }
    let mut clean = finished && clear;
    if !beyond.is_empty() {
        lines.push(beyond_total_sentence(&beyond));
    }
    let (mut removed, mut failed, mut kept) = (0, 0, 0);
    for &slot in &busy {
        if load_slot(file, slot).state == State::Free && confirmed_free(file, slot, true, guests)? {
            removed += 1;
            lines.push(format!("Slot {slot} retired its device."));
            continue;
        }
        let Ok(_lock) = slot_lock(file, slot) else {
            clean = false;
            kept += 1;
            lines.push(format!("Slot {slot} is still in use."));
            continue;
        };
        let mut record = load_slot(file, slot);
        if record.state == State::Unknown && !worker_running(file, slot, None) {
            record.set(State::Parked, now_ms(), Some("emptied"));
            save_slot(file, slot, &record)?;
        }
        match record.state {
            State::Free if left_nothing(file, slot, guests) => {
                removed += 1;
                lines.push(format!("Slot {slot} retired its device."));
            }
            State::Parked => match recover_held(file, slot, Request::Automatic, false, guests) {
                Ok(more) => {
                    removed += 1;
                    lines.extend(more.lines);
                }
                Err(message) => {
                    clean = false;
                    failed += 1;
                    lines.push(message);
                }
            },
            _ => {
                clean = false;
                kept += 1;
                lines.push(format!("Slot {slot} is still in use."));
            }
        }
    }
    let swept = tell::swept(now_ms(), "empty", removed, failed, kept);
    tell::at_once(file, &[swept]);
    lines.push(STAYS_DRAINED.into());
    Ok((lines, clean))
}

/// Without a supervisor: stop the workers left running, wait, and settle each slot from its log.
fn stop_unsupervised(file: &WorkersFile, busy: &[u8]) -> Result<bool, String> {
    let running = busy
        .iter()
        .copied()
        .filter(|&slot| {
            let record = load_slot(file, slot);
            record.state != State::Parked && worker_running(file, slot, Some(&record))
        })
        .collect::<Vec<_>>();
    for &slot in &running {
        // Only the worker itself. Another process that holds the slot's state is waited for.
        if let Some(pid) = child::worker(&load_slot(file, slot)) {
            child::signal(pid, Signal::TERM);
        }
    }
    let finished = wait_until(EMPTY_WAIT, || {
        running
            .iter()
            .all(|&slot| !worker_running(file, slot, Some(&load_slot(file, slot))))
    });
    for &slot in busy {
        let Ok(_lock) = slot_lock(file, slot) else {
            continue;
        };
        let mut record = load_slot(file, slot);
        if matches!(record.state, State::Free | State::Parked | State::Unknown)
            || worker_running(file, slot, Some(&record))
        {
            continue;
        }
        let now = now_ms();
        let left = read_events(file, slot, &mut record, now).is_err()
            || marker::left_for_state(
                &file.pool,
                &file.daemon_state(slot),
                record.pool_slot.as_deref(),
            );
        record.finish(None, left, true, now);
        finish_recovery(file, slot, &record)?;
    }
    Ok(finished)
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
pub(super) mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use rustix::fs::{XattrFlags, fgetxattr, fsetxattr};
    use serde_json::json;

    use crate::workers::run::take_locks;
    use crate::workers::slots::SlotRecord;

    #[derive(Default)]
    struct Fake {
        deleted: RefCell<Vec<String>>,
        fail: bool,
        emulator: Option<i32>,
    }

    impl Guests for Fake {
        fn delete_simulator(&self, set: &Path, udid: &str) -> Result<(), String> {
            self.deleted.borrow_mut().push(udid.to_owned());
            if self.fail {
                return Err("macOS did not delete the simulator.".into());
            }
            std::fs::remove_dir_all(set.join(udid)).unwrap();
            Ok(())
        }
        fn emulator_process(&self, _: &str) -> Result<Option<i32>, String> {
            Ok(self.emulator)
        }
    }

    pub(in crate::workers) const GENERATION: &str = "0F1E2D3C-0000-4000-8000-00000000A001";
    pub(in crate::workers) const UDID: &str = "00000000-0000-0000-0000-00000000A001";
    const ANDROID: &str = "Fleet-CI-00000000-0000-4000-8000-00000000A00E";

    pub(in crate::workers) struct World {
        _root: tempfile::TempDir,
        pub(in crate::workers) file: WorkersFile,
    }

    fn private(path: &Path) {
        std::fs::create_dir_all(path).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn id(path: &Path) -> String {
        let id = marker::path_identity(path).unwrap();
        format!("{}:{}", id.dev as i64, id.ino)
    }

    /// Same name and record, on another directory.
    pub(in crate::workers) fn replace_marker(path: &Path, original: &Path) {
        let old = marker::dir(None, path).unwrap();
        let mut bytes = [0u8; 256];
        let count = fgetxattr(&old, marker::ATTRIBUTE, &mut bytes[..]).unwrap();
        std::fs::rename(path, original).unwrap();
        private(path);
        fsetxattr(
            marker::dir(None, path).unwrap(),
            marker::ATTRIBUTE,
            &bytes[..count],
            XattrFlags::CREATE,
        )
        .unwrap();
    }

    /// A parked slot 1 whose worker reserved pool slot 2 and created one simulator.
    pub(in crate::workers) fn world() -> World {
        // Short: an adb socket has to fit below it.
        let root = tempfile::tempdir_in("/tmp").unwrap();
        let base = root.path().canonicalize().unwrap();
        private(&base);
        let file: WorkersFile =
            serde_json::from_value(json!({"version":1,"hub":"https://hub.example.com",
            "pool": base.join("pool"), "state": base.join("state"), "tokens": base.join("tokens"),
            "limits": {"total": 2}, "targets":[{"baseline":"phone@1","ready":1}]}))
            .unwrap();
        for path in [
            &file.pool,
            &file.state,
            &file.tokens,
            &file.pool.join("1"),
            &file.pool.join("2"),
        ] {
            private(path);
        }
        let state = file.daemon_state(1);
        for path in [
            file.state.join("slots"),
            file.slot_dir(1),
            state.clone(),
            state.join(SIMULATORS),
        ] {
            private(&path);
        }
        private(&state.join(SIMULATORS).join(UDID));
        private(&state.join(SIMULATORS).join(PENDING));
        let occupied = file.pool.join("2").join(marker::OCCUPIED);
        private(&occupied);
        let value = format!(
            "{GENERATION}:2:{}:{}:{}",
            id(&state),
            id(&file.pool.join("2")),
            id(&occupied)
        );
        let fd = marker::dir(None, &occupied).unwrap();
        fsetxattr(
            &fd,
            marker::ATTRIBUTE,
            value.as_bytes(),
            XattrFlags::empty(),
        )
        .unwrap();
        let mut record = SlotRecord::default();
        record.spawn(
            crate::workers::slots::Start {
                id: "phone@1",
                recipe: "phone@1",
                creates: false,
                platform: Some(Platform::Ios),
                warm: true,
                boot: None,
            },
            1,
        );
        record.generation = Some(GENERATION.into());
        record.device = Some(UDID.into());
        record.pid = None;
        record.set(State::Parked, 2, Some("exited_without_retirement"));
        save_slot(&file, 1, &record).unwrap();
        World { _root: root, file }
    }

    impl crate::baseline::seal::Machine for Fake {
        fn simulator_runs(&self, _: &Path, _: &str) -> Result<bool, String> {
            Ok(false)
        }

        fn shut_down_simulator(&self, _: &Path, _: &str) -> Result<(), String> {
            panic!("the fixture is already shut down");
        }

        fn build_of(&self, _: &tether_fleet_client::worker::Baseline) -> Option<String> {
            Some("24A434".into())
        }
    }

    // Fail the atomic slot record write at the boundary where the next supervisor
    // could see Free. Directory permissions alone would not stop a privileged test.
    fn block_slot_write(file: &WorkersFile) -> PathBuf {
        let temp = file
            .slot_dir(1)
            .join(format!(".slot.json.{}", std::process::id()));
        private(&temp);
        temp
    }

    fn save_answers(file: &WorkersFile) -> Vec<serde_json::Value> {
        tell::waiting(file)
            .into_iter()
            .filter(|e| e["event"] == "baseline_save_ended")
            .collect()
    }

    fn save_request() -> tether_hub_link::baseline::save::Request {
        use tether_hub_link::baseline::save::{Request, Stage};
        Request {
            version: 1,
            name: "shop@1".into(),
            save: "5f2a".into(),
            device: UDID.into(),
            generation: GENERATION.into(),
            stage: Stage::Ready,
            reason: None,
        }
    }

    #[test]
    fn save_answer_before_reuse_in_manual_recovery_belongs_to_the_original_booking() {
        use tether_fleet_client::worker::Baseline;
        use tether_hub_link::baseline::save::{TAKEN, reason};

        for substituted in [false, true] {
            let mut w = world();
            let file = &mut w.file;
            let fake = Fake::default();
            file.save = vec!["shop".into()];
            file.limits.free_disk_gb = 0.0;
            let spec = "com.apple.CoreSimulator.SimDeviceType.iPhone-17@com.apple.CoreSimulator.SimRuntime.iOS-27-0";
            Baseline::create(&file.pool, "phone@1", Platform::Ios, spec).unwrap();
            let state = file.daemon_state(1);
            let data = state.join(SIMULATORS).join(UDID).join("data");
            private(&data);
            std::fs::write(data.join("note"), "fixture").unwrap();
            let mut request = save_request();
            request.write(&state).unwrap();
            // Stop after a real claim, seal and cleanup, before telling the hub.
            let done = saving::Job {
                file: file.clone(),
                slot: 1,
                record: load_slot(file, 1),
                request: request.clone(),
                verdict: saving::Verdict::Seal,
            }
            .run(&fake);
            done.removed.unwrap();
            let digest = done.outcome.unwrap();
            assert!(state.join(TAKEN).is_file());
            if substituted {
                request.save = "other".into();
                store::write_private(&state.join(TAKEN), &serde_json::to_vec(&request).unwrap())
                    .unwrap();
            }

            // Neither preview nor a refused recovery consumes the original claim.
            recover(file, 1, false, &fake).unwrap();
            assert!(review(file, 1, true, Some("stale"), &fake).is_err());
            assert_eq!(saving::left(file, 1).unwrap().0.save, "5f2a");
            assert!(save_answers(file).is_empty());

            let blocked = block_slot_write(file);
            assert!(recover(file, 1, true, &fake).is_err());
            assert_eq!(load_slot(file, 1).state, State::Parked);
            let told = save_answers(file);
            assert_eq!(told.len(), 1);
            assert_eq!(told[0]["more"]["save"], "5f2a");
            if substituted {
                assert_eq!(told[0]["reason"], reason::MISMATCH);
                assert!(told[0]["more"]["digest"].is_null());
            } else {
                assert_eq!(told[0]["reason"], saving::SAVED);
                assert_eq!(told[0]["more"]["digest"], digest);
            }
            assert!(saving::left(file, 1).is_none());
            std::fs::remove_dir(blocked).unwrap();
            recover(file, 1, true, &fake).unwrap();
            assert_eq!(load_slot(file, 1).state, State::Free);
            assert_eq!(save_answers(file), told);
            assert_eq!(*fake.deleted.borrow(), [UDID]);
        }
    }

    #[test]
    fn save_answer_before_reuse_in_unsupervised_empty_keeps_the_workers_failure() {
        use tether_hub_link::baseline::save::{Stage, reason};

        let w = world();
        let file = &w.file;
        let fake = Fake::default();
        let mut record = load_slot(file, 1);
        record.set(State::Retiring, 3, Some("retiring"));
        save_slot(file, 1, &record).unwrap();
        let mut request = save_request();
        request.stage = Stage::Failed;
        request.reason = Some(reason::NOT_QUIET.into());
        request.write(&file.daemon_state(1)).unwrap();
        // A worker that gave up retired its device before the supervisor read its log.
        after_restart(file, 1, &record, &fake).unwrap();
        let retired = json!({"event":"retired", "device":UDID, "worker_generation":GENERATION});
        store::write_private(
            &child::current_log(file, 1),
            format!("{retired}\n").as_bytes(),
        )
        .unwrap();
        let blocked = block_slot_write(file);
        assert!(empty(file, None, true, &fake).is_err());
        assert_eq!(load_slot(file, 1).state, State::Retiring);
        let told = save_answers(file);
        assert_eq!(told.len(), 1);
        assert_eq!(told[0]["reason"], reason::NOT_QUIET);
        assert_eq!(told[0]["more"]["save"], "5f2a");
        assert!(saving::left(file, 1).is_none());
        std::fs::remove_dir(blocked).unwrap();
        assert!(empty(file, None, true, &fake).unwrap().1);
        assert_eq!(load_slot(file, 1).state, State::Free);
        assert_eq!(save_answers(file), told);
        assert_eq!(*fake.deleted.borrow(), [UDID]);
    }

    #[test]
    fn an_interrupted_preparation_must_still_be_the_directory_its_worker_made() {
        let w = world();
        let fake = Fake::default();
        let slot = w.file.pool.join("2");
        let name = format!("{}{GENERATION}", marker::PREPARING);
        let staging = slot.join(&name);
        std::fs::rename(slot.join(marker::OCCUPIED), &staging).unwrap();
        // No reservation was published, so no pool_reserved or device event exists.
        std::fs::remove_dir_all(w.file.daemon_state(1).join(SIMULATORS)).unwrap();
        let mut record = load_slot(&w.file, 1);
        record.device = None;
        record.generation = None;
        save_slot(&w.file, 1, &record).unwrap();
        let refused = || {
            let message = recover(&w.file, 1, true, &fake).unwrap_err();
            assert!(message.contains("no longer matches"), "{message}");
            assert_eq!(load_slot(&w.file, 1).state, State::Parked);
        };
        for other in [
            slot.join(format!("{}{UDID}", marker::PREPARING)),
            w.file.pool.join("1").join(&name),
        ] {
            std::fs::rename(&staging, &other).unwrap();
            refused();
            std::fs::rename(&other, &staging).unwrap();
        }
        let original = w.file.state.join("saved");
        replace_marker(&staging, &original);
        refused();
        std::fs::remove_dir(&staging).unwrap();
        std::fs::rename(&original, &staging).unwrap();
        recover(&w.file, 1, true, &fake).unwrap();
        assert!(!staging.exists());
        assert!(fake.deleted.borrow().is_empty());
    }

    #[test]
    fn recovery_reports_first_and_applies_exactly_once() {
        let w = world();
        let fake = Fake::default();
        let inspect = || review(&w.file, 1, false, None, &fake).unwrap();
        let preview = inspect();
        let report = preview.lines.join("\n");
        let pin = preview.expect.as_deref().unwrap();
        assert_eq!(pin.len(), 16);
        assert_eq!(inspect().expect, preview.expect);
        assert!(report.contains(&format!("--apply --expect {pin}")));
        assert!(
            report.contains(UDID) && report.contains("pool slot 2"),
            "{report}"
        );
        assert!(!preview.clean && !preview.applied);
        assert!(fake.deleted.borrow().is_empty());
        let response = review(&w.file, 1, true, Some(pin), &fake).unwrap();
        assert!(response.clean && response.applied && response.expect.is_none());
        let done = response.lines.join("\n");
        assert!(done.contains("Recovered slot 1"), "{done}");
        assert_eq!(*fake.deleted.borrow(), vec![UDID.to_owned()]);
        assert!(!w.file.pool.join("2").join(marker::OCCUPIED).exists());
        assert!(
            !w.file
                .daemon_state(1)
                .join(SIMULATORS)
                .join(PENDING)
                .exists()
        );
        let freed = load_slot(&w.file, 1);
        assert_eq!(freed.state, State::Free);
        // The hub hears of it from any worker of the pool; the slot's next one has no news.
        assert!(freed.past.is_empty());
        let told = tell::waiting(&w.file);
        assert_eq!(told.len(), 2, "{told:?}");
        assert_eq!(told[0]["event"], "purged");
        assert_eq!(told[0]["device"], UDID);
        assert_eq!(told[0]["more"]["slot"], 1);
        assert_eq!(told[1]["event"], "cleanup_finished");
        assert_eq!(told[1]["reason"], "recover");
        assert_eq!(
            told[1]["more"]["counts"],
            json!({"removed": 1, "failed": 0, "kept": 0})
        );
        // A second run finds nothing parked and does nothing.
        assert!(recover(&w.file, 1, true, &fake).is_err());
        assert_eq!(fake.deleted.borrow().len(), 1);
        assert_eq!(tell::waiting(&w.file).len(), 2);
    }

    #[test]
    fn a_preview_follows_neither_a_replacement_with_the_same_name_nor_a_new_generation() {
        for reused_slot in [false, true] {
            let w = world();
            let fake = Fake::default();
            let pin = || {
                review(&w.file, 1, false, None, &fake)
                    .unwrap()
                    .expect
                    .unwrap()
            };
            let before = pin();
            let state = w.file.daemon_state(1);
            let pool = w.file.pool.join("2");
            let occupied = pool.join(marker::OCCUPIED);
            let device = state.join(SIMULATORS).join(UDID);
            if reused_slot {
                let mut record = load_slot(&w.file, 1);
                let generation = "0F1E2D3C-0000-4000-8000-00000000B002";
                record.generation = Some(generation.into());
                save_slot(&w.file, 1, &record).unwrap();
                let value = format!(
                    "{generation}:2:{}:{}:{}",
                    id(&state),
                    id(&pool),
                    id(&occupied)
                );
                let fd = marker::dir(None, &occupied).unwrap();
                fsetxattr(
                    &fd,
                    marker::ATTRIBUTE,
                    value.as_bytes(),
                    XattrFlags::empty(),
                )
                .unwrap();
            } else {
                std::fs::rename(&device, w.file.state.join("original")).unwrap();
                private(&device);
            }
            let error = review(&w.file, 1, true, Some(&before), &fake).unwrap_err();
            assert!(error.contains("changed since the preview"), "{error}");
            assert!(device.is_dir() && occupied.is_dir());
            assert_eq!(load_slot(&w.file, 1).state, State::Parked);
            assert!(fake.deleted.borrow().is_empty());
            assert!(
                !tell::waiting(&w.file)
                    .iter()
                    .any(|event| event["event"] == "purged")
            );
            let now = pin();
            assert_ne!(before, now);
            review(&w.file, 1, true, Some(&now), &fake).unwrap();
            assert_eq!(*fake.deleted.borrow(), [UDID]);
        }
    }

    #[test]
    fn a_full_or_unwritable_event_file_never_keeps_a_recovered_slot_occupied() {
        use tether_hub_link::spool::EVENTS;

        for full in [true, false] {
            let w = world();
            let fake = Fake::default();
            if full {
                let events = vec![tell::swept(now_ms(), "recover", 1, 0, 0); EVENTS];
                assert!(tell::at_once(&w.file, &events));
                assert_eq!(tell::waiting(&w.file).len(), EVENTS);
            } else {
                std::fs::write(w.file.pool.join(".tether-events"), "unavailable").unwrap();
            }
            recover(&w.file, 1, true, &fake).unwrap();
            let record = load_slot(&w.file, 1);
            assert_eq!(record.state, State::Free);
            assert_eq!(*fake.deleted.borrow(), [UDID]);
            let waiting = tell::waiting(&w.file);
            let queued = waiting
                .iter()
                .filter(|event| event["event"] == "purged")
                .count();
            let deferred = record
                .past
                .iter()
                .filter(|past| past.event == PastEvent::Purged)
                .count();
            assert_eq!((queued, deferred), if full { (1, 0) } else { (0, 1) });
        }
    }

    #[test]
    fn an_unreadable_marker_on_the_logged_slot_blocks_recovery_only_there() {
        let w = world();
        let fake = Fake::default();
        let mut record = load_slot(&w.file, 1);
        record.pool_slot = Some("2".into());
        save_slot(&w.file, 1, &record).unwrap();
        let occupied = w.file.pool.join("2").join(marker::OCCUPIED);
        let unrelated = w.file.pool.join("1").join(marker::OCCUPIED);
        private(&unrelated);
        let preview = review(&w.file, 1, false, None, &fake).unwrap();
        let pin = preview.expect.as_deref().unwrap();
        let fd = marker::dir(None, &occupied).unwrap();
        fsetxattr(&fd, marker::ATTRIBUTE, b"damaged", XattrFlags::empty()).unwrap();
        assert!(marker::left_for_state(
            &w.file.pool,
            &w.file.daemon_state(1),
            Some("2")
        ));
        assert!(review(&w.file, 1, false, None, &fake).is_err());
        assert!(review(&w.file, 1, true, Some(pin), &fake).is_err());
        assert!(review(&w.file, 1, true, None, &fake).is_err());
        assert!(after_restart(&w.file, 1, &record, &fake).is_err());
        assert!(fake.deleted.borrow().is_empty());
        assert_eq!(load_slot(&w.file, 1).state, State::Parked);
        assert!(occupied.exists());
        // An operator removed the damaged marker after checking its owner.
        std::fs::remove_dir(&occupied).unwrap();
        assert!(!marker::left_for_state(
            &w.file.pool,
            &w.file.daemon_state(1),
            Some("2")
        ));
        assert!(review(&w.file, 1, true, None, &fake).unwrap().clean);
        assert_eq!(*fake.deleted.borrow(), [UDID]);
        assert!(unrelated.exists());
    }

    #[test]
    fn a_busy_pool_slot_blocks_recovery_before_any_device_is_removed() {
        let w = world();
        let fake = Fake::default();
        let _lock = DirLock::try_take(&w.file.pool.join("2")).unwrap().unwrap();
        refused(&w, &fake, "locked by a running worker");
        assert!(w.file.daemon_state(1).join(SIMULATORS).join(UDID).is_dir());
        assert_eq!(load_slot(&w.file, 1).state, State::Parked);
    }

    #[test]
    fn a_copy_that_was_not_finished_goes_with_the_slot_and_something_else_in_it_stops_recovery() {
        let w = world();
        let fake = Fake::default();
        let seed = w.file.daemon_state(1).join(SEED);
        let copy = seed.join("00000000-0000-0000-0000-00000000A009");
        private(&copy);
        std::fs::write(copy.join("half"), b"x").unwrap();
        std::fs::write(seed.join("device_set.plist"), b"x").unwrap();
        assert!(!left_nothing(&w.file, 1, &fake));
        std::fs::write(seed.join("note"), b"x").unwrap();
        refused(&w, &fake, "unexpected");
        std::fs::remove_file(seed.join("note")).unwrap();
        private(&seed.join("00000000-0000-0000-0000-00000000A010"));
        refused(&w, &fake, "unexpected");
        std::fs::remove_dir(seed.join("00000000-0000-0000-0000-00000000A010")).unwrap();
        recover(&w.file, 1, true, &fake).unwrap();
        assert!(!seed.exists());
        assert!(left_nothing(&w.file, 1, &fake));
    }

    #[test]
    fn recovery_uses_the_private_device_set_of_the_interrupted_copy() {
        let w = world();
        let fake = Fake::default();
        let seed = w.file.daemon_state(1).join(SEED);
        let set = seed.join(format!("set-{GENERATION}"));
        let device = "00000000-0000-0000-0000-00000000A009";
        private(&seed);
        private(&set);
        private(&set.join(device));
        std::fs::write(set.join("device_set.plist"), b"x").unwrap();
        let extra = seed.join(format!("set-{UDID}"));
        private(&extra);
        refused(&w, &fake, "unexpected");
        std::fs::remove_dir(extra).unwrap();
        std::fs::write(set.join("note"), b"x").unwrap();
        refused(&w, &fake, "unexpected");
        std::fs::remove_file(set.join("note")).unwrap();
        recover(&w.file, 1, true, &fake).unwrap();
        assert_eq!(*fake.deleted.borrow(), [UDID, device]);
        assert!(!seed.exists());
        assert!(left_nothing(&w.file, 1, &fake));
    }

    fn refused(w: &World, fake: &Fake, needle: &str) {
        let error = recover(&w.file, 1, true, fake).unwrap_err();
        assert!(error.contains(needle), "{error}");
        assert!(fake.deleted.borrow().is_empty());
        assert!(w.file.pool.join("2").join(marker::OCCUPIED).exists());
        assert_eq!(load_slot(&w.file, 1).state, State::Parked);
    }

    #[test]
    fn a_partial_directory_listing_is_never_taken_for_the_whole_inventory() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..=1024 {
            std::fs::write(dir.path().join(n.to_string()), []).unwrap();
        }
        assert!(
            entries(dir.path())
                .unwrap_err()
                .contains("Too many entries")
        );
    }

    #[test]
    fn recovery_refuses_every_unexpected_state() {
        let fake = Fake::default();
        // A second simulator in the private set.
        let w = world();
        private(
            &w.file
                .daemon_state(1)
                .join(SIMULATORS)
                .join("00000000-0000-0000-0000-00000000A002"),
        );
        refused(&w, &fake, "more than one simulator");
        // A simulator that is not the one the worker logged.
        let w = world();
        let mut record = load_slot(&w.file, 1);
        record.device = Some("00000000-0000-0000-0000-00000000A003".into());
        save_slot(&w.file, 1, &record).unwrap();
        refused(&w, &fake, "not the one its worker created");
        // A pool record from another generation.
        let w = world();
        let mut record = load_slot(&w.file, 1);
        record.generation = Some("0F1E2D3C-0000-4000-8000-00000000B002".into());
        save_slot(&w.file, 1, &record).unwrap();
        refused(&w, &fake, "does not match");
        // Something unknown in the private storage.
        let w = world();
        std::fs::write(w.file.daemon_state(1).join(SIMULATORS).join("note"), b"x").unwrap();
        refused(&w, &fake, "unexpected");
        // A process still holds the worker state.
        let w = world();
        let lock = DirLock::try_take(&w.file.daemon_state(1)).unwrap().unwrap();
        refused(&w, &fake, "still runs on slot 1");
        drop(lock);
        // Something holds the slot itself, such as its supervisor or another recovery.
        let w = world();
        let lock = DirLock::try_take(&w.file.slot_dir(1)).unwrap().unwrap();
        refused(&w, &fake, "Slot 1 is in use");
        drop(lock);
        // A slot that is not parked.
        let w = world();
        let mut record = load_slot(&w.file, 1);
        record.set(State::Ready, 3, None);
        save_slot(&w.file, 1, &record).unwrap();
        let error = recover(&w.file, 1, true, &fake).unwrap_err();
        assert!(error.contains("not parked"), "{error}");
        assert!(fake.deleted.borrow().is_empty());
        assert!(w.file.pool.join("2").join(marker::OCCUPIED).exists());
    }

    #[test]
    fn one_parked_slot_is_recovered_beside_a_running_supervisor() {
        let w = world();
        // The supervisor holds its pool and state locks, and slot 2, which it still uses.
        let _supervisor = take_locks(&w.file).unwrap().unwrap();
        private(&w.file.slot_dir(2));
        let _slot_2 = DirLock::try_take(&w.file.slot_dir(2)).unwrap().unwrap();
        let fake = Fake::default();
        let done = recover(&w.file, 1, true, &fake).unwrap().join("\n");
        assert!(done.contains("Recovered slot 1"), "{done}");
        assert_eq!(load_slot(&w.file, 1).state, State::Free);
        assert!(
            recover(&w.file, 2, false, &fake)
                .unwrap_err()
                .contains("in use")
        );
    }

    #[test]
    fn a_slot_is_clean_only_when_nothing_of_any_generation_is_left() {
        let w = world();
        let fake = Fake::default();
        assert!(
            !left_nothing(&w.file, 1, &fake),
            "a guest and a pool record are left"
        );
        recover(&w.file, 1, true, &fake).unwrap();
        assert!(left_nothing(&w.file, 1, &fake));
        std::fs::write(w.file.daemon_state(1).join(SIMULATORS).join("note"), b"x").unwrap();
        assert!(!left_nothing(&w.file, 1, &fake));
    }

    /// Turns the parked slot into one of `tether-fleet worker serve`, with this device.
    fn as_linux_worker(w: &World, device: &str) -> PathBuf {
        let state = w.file.daemon_state(1);
        std::fs::remove_dir_all(state.join(SIMULATORS)).unwrap();
        let world = state.join(WORLD);
        for path in [&world, &world.join("avd"), &world.join("avd/x.avd")] {
            private(path);
        }
        let avd = world.join("avd");
        std::fs::rename(avd.join("x.avd"), avd.join(format!("{device}.avd"))).unwrap();
        std::fs::write(avd.join(format!("{device}.ini")), "").unwrap();
        let mut record = load_slot(&w.file, 1);
        record.device = Some(device.to_owned());
        save_slot(&w.file, 1, &record).unwrap();
        world
    }

    fn world_marker(world: &Path, file: &str, kind: MarkerKind, name: &str) {
        let folder = world.join("markers");
        private(&folder);
        let marker = AndroidMarker {
            kind,
            name: name.into(),
            program_folder: world.join("sdk"),
            written: 1,
            process: None,
            boot: None,
        };
        store::write_private(&folder.join(file), &serde_json::to_vec(&marker).unwrap()).unwrap();
    }

    #[test]
    fn the_android_folder_of_a_worker_goes_with_its_one_device() {
        let w = world();
        let world = as_linux_worker(&w, ANDROID);
        let name = format!("emulator-{ANDROID}.json");
        world_marker(&world, &name, MarkerKind::Emulator, ANDROID);
        let socket = format!("localfilesystem:{}", world.join(ADB_SOCKET).display());
        world_marker(&world, "adb-server.json", MarkerKind::AdbServer, &socket);
        let fake = Fake::default();
        let preview = review(&w.file, 1, false, None, &fake).unwrap();
        assert!(preview.lines[0].contains(ANDROID), "{preview:?}");
        // The same device and file name with a new marker need a fresh preview.
        world_marker(&world, &name, MarkerKind::Emulator, ANDROID);
        let error = review(&w.file, 1, true, preview.expect.as_deref(), &fake).unwrap_err();
        assert!(error.contains("changed since"), "{error}");
        assert!(world.join("avd").join(format!("{ANDROID}.ini")).exists());
        assert!(!world.join("worker.lock").exists());
        let pin = review(&w.file, 1, false, None, &fake)
            .unwrap()
            .expect
            .unwrap();
        review(&w.file, 1, true, Some(&pin), &fake).unwrap();
        assert!(!world.exists());
        assert_eq!(load_slot(&w.file, 1).state, State::Free);
        assert!(!w.file.pool.join("2").join(marker::OCCUPIED).exists());
        assert!(left_nothing(&w.file, 1, &fake));
    }

    #[test]
    fn a_prepared_android_requirement_survives_review_and_cannot_replace_the_identity() {
        let w = world();
        let root = as_linux_worker(&w, ANDROID);
        let fake = Fake::default();
        let required = root.join(owner_requirement(ANDROID));
        let saved = root.join(format!("avd/{ANDROID}.avd/userdata.img"));
        std::fs::write(&saved, b"replacement").unwrap();
        store::write_private(&required, b"").unwrap();
        let preview = || {
            review(&w.file, 1, false, None, &fake)
                .unwrap()
                .expect
                .unwrap()
        };
        let first = preview();
        store::write_private(&required, b"").unwrap();
        assert_ne!(first, preview());
        // The world opens, but there is no proof in HOME. Neither the device
        // in the slot log nor the requirement authorizes a deletion.
        refused(&w, &fake, "still there");
        assert!(required.is_file() && root.join("worker.lock").is_file());
        assert_eq!(std::fs::read(saved).unwrap(), b"replacement");
    }

    #[test]
    fn a_foreign_or_invalid_owner_requirement_never_opens_the_world() {
        let w = world();
        let root = as_linux_worker(&w, ANDROID);
        let fake = Fake::default();
        let foreign = root.join(owner_requirement(
            "Fleet-CI-00000000-0000-4000-8000-00000000A00F",
        ));
        let required = root.join(owner_requirement(ANDROID));
        store::write_private(&foreign, b"").unwrap();
        refused(&w, &fake, "unexpected");
        std::fs::remove_file(foreign).unwrap();
        store::write_private(&required, b"unexpected contents").unwrap();
        refused(&w, &fake, "unexpected marker");
        store::write_private(&required, b"").unwrap();
        std::fs::hard_link(&required, root.join("worker.lock")).unwrap();
        refused(&w, &fake, "unexpected marker");
        std::fs::remove_file(root.join("worker.lock")).unwrap();
        std::fs::remove_dir_all(root.join("avd")).unwrap();
        refused(&w, &fake, "unexpected");
        assert!(required.is_file() && !root.join("worker.lock").exists());
    }

    #[test]
    fn a_foreign_or_uncertain_android_marker_never_opens_the_world() {
        let w = world();
        let world = as_linux_worker(&w, ANDROID);
        let fake = Fake::default();
        let other = "Fleet-CI-00000000-0000-4000-8000-00000000A00F";
        let foreign = format!("emulator-{other}.json");
        world_marker(&world, &foreign, MarkerKind::Emulator, other);
        refused(&w, &fake, "unexpected marker");
        // Without any AVD left a marker can still name a running emulator.
        std::fs::remove_dir_all(world.join("avd")).unwrap();
        refused(&w, &fake, "is not the one its worker created");
        world_marker(&world, &foreign, MarkerKind::Emulator, ANDROID);
        refused(&w, &fake, "unexpected marker");
        std::fs::remove_file(world.join("markers").join(foreign)).unwrap();
        world_marker(
            &world,
            "adb-server.json",
            MarkerKind::AdbServer,
            "localfilesystem:/other/adb.sock",
        );
        refused(&w, &fake, "unexpected marker");
        let path = world.join("markers/adb-server.json");
        store::write_private(&path, b"{").unwrap();
        refused(&w, &fake, "unexpected marker");
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink("absent", &path).unwrap();
        refused(&w, &fake, "holds a link");
        assert!(!world.join("worker.lock").exists());
    }

    // Reading an identity or refusing stale evidence must never open a worker world.
    struct NoWorld;

    impl Guests for NoWorld {
        fn delete_simulator(&self, _: &Path, _: &str) -> Result<(), String> {
            panic!("unexpected simulator")
        }
        fn emulator_process(&self, _: &str) -> Result<Option<i32>, String> {
            panic!("unexpected emulator")
        }
        fn remove_world(&self, _: &Path, _: &WorldIdentity) -> Result<(), String> {
            panic!("reached engine cleanup without the reviewed identity")
        }
    }

    fn as_container(w: &World) -> PathBuf {
        let avd = as_linux_worker(w, ANDROID).join("avd");
        std::fs::remove_file(avd.join(format!("{ANDROID}.ini"))).unwrap();
        let folder = avd.join(format!("{ANDROID}.avd"));
        store::write_private(&folder.join("container"), b"1\n").unwrap();
        folder
    }

    #[test]
    fn checked_recovery_never_adopts_an_emulator_in_place_of_a_container() {
        let w = world();
        let folder = as_container(&w);
        let root = w.file.daemon_state(1).join(WORLD);
        let marker = folder.join("container");
        let receipt = folder.join("container-id");
        store::write_private(&marker, b"2\n").unwrap();
        store::write_private(&receipt, format!("{}\n", "a".repeat(64)).as_bytes()).unwrap();
        let expected = world_device(&root, "worker").unwrap().unwrap();

        let result = AndroidWorld::open_if(&root, || {
            let current = world_device(&root, "worker").unwrap();
            let approved = current.as_ref() == Some(&expected);
            if approved {
                // The same name now describes an emulator, which needs no engine.
                std::fs::remove_file(&marker).unwrap();
                std::fs::remove_file(&receipt).unwrap();
                std::fs::write(root.join(format!("avd/{ANDROID}.ini")), b"").unwrap();
            }
            approved
        });
        assert!(result.is_err());
        assert!(folder.exists());
        assert!(root.join(format!("avd/{ANDROID}.ini")).exists());
        assert!(w.file.pool.join("2").join(marker::OCCUPIED).exists());
    }

    #[test]
    fn a_container_receipt_changed_in_place_invalidates_the_preview() {
        let w = world();
        let folder = as_container(&w);
        let receipt = folder.join("container-id");
        let preview = || review(&w.file, 1, false, None, &NoWorld).unwrap();
        let older = preview().expect.unwrap();
        store::write_private(&folder.join("container"), b"2\n").unwrap();
        store::write_private(&receipt, b"pending\n").unwrap();
        let pending = preview().expect.unwrap();
        assert_ne!(pending, older);
        let first = "a".repeat(64);
        std::fs::write(&receipt, format!("{first}\n")).unwrap();
        let ready = preview();
        assert!(!serde_json::to_string(&ready).unwrap().contains(&first));
        let approved = ready.expect.unwrap();
        assert_ne!(approved, pending);
        assert_eq!(preview().expect.as_ref(), Some(&approved));
        std::fs::write(&receipt, format!("{}\n", "b".repeat(64))).unwrap();
        let error = review(&w.file, 1, true, Some(&approved), &NoWorld).unwrap_err();
        assert!(error.contains("changed since the preview"), "{error}");
        assert!(receipt.exists());
        assert!(w.file.pool.join("2").join(marker::OCCUPIED).exists());
        assert_eq!(load_slot(&w.file, 1).state, State::Parked);
        assert!(
            !w.file
                .daemon_state(1)
                .join(WORLD)
                .join("worker.lock")
                .exists()
        );
    }

    #[test]
    fn an_unexpected_entry_after_inspection_prevents_world_cleanup() {
        let w = world();
        let root = as_linux_worker(&w, ANDROID);
        let state = w.file.daemon_state(1);
        let place = Place::slot(1);
        let found = storage(&state, &place, Some(ANDROID), false, &NoWorld).unwrap();
        let extra = root.join("unrelated");
        std::fs::write(&extra, b"preserve").unwrap();
        let error = remove_guest(&state, &place, &found, &NoWorld).unwrap_err();
        assert!(error.contains("unexpected"), "{error}");
        assert_eq!(std::fs::read(extra).unwrap(), b"preserve");
        assert!(root.join("avd").exists());
    }

    #[test]
    fn a_different_container_receipt_stops_the_last_cleanup_step() {
        let w = world();
        let folder = as_container(&w);
        let state = w.file.daemon_state(1);
        let place = Place::slot(1);
        let found = storage(&state, &place, Some(ANDROID), false, &NoWorld).unwrap();
        store::write_private(&folder.join("container"), b"2\n").unwrap();
        store::write_private(&folder.join("container-id"), b"pending\n").unwrap();
        let error = remove_guest(&state, &place, &found, &NoWorld).unwrap_err();
        assert!(error.contains("changed since inspection"), "{error}");
        assert!(folder.exists());
    }

    #[test]
    fn ambiguous_receipts_block_preview_manual_repair_and_restart() {
        let w = world();
        let folder = as_container(&w);
        let marker = folder.join("container");
        let receipt = folder.join("container-id");
        let refuses = || {
            let record = load_slot(&w.file, 1);
            for error in [
                review(&w.file, 1, false, None, &NoWorld).unwrap_err(),
                review(&w.file, 1, true, None, &NoWorld).unwrap_err(),
                after_restart(&w.file, 1, &record, &NoWorld).unwrap_err(),
            ] {
                assert!(error.contains("unexpected marker"), "{error}");
            }
            assert!(w.file.pool.join("2").join(marker::OCCUPIED).exists());
            assert_eq!(load_slot(&w.file, 1).state, State::Parked);
            assert!(
                !w.file
                    .daemon_state(1)
                    .join(WORLD)
                    .join("worker.lock")
                    .exists()
            );
        };
        store::write_private(&receipt, b"pending\n").unwrap();
        refuses(); // the earlier format has no separate ID
        std::fs::remove_file(&receipt).unwrap();
        store::write_private(&marker, b"2\n").unwrap();
        refuses(); // missing
        for value in [
            "a".repeat(64),
            format!("{}\n", "A".repeat(64)),
            format!("{}\nx", "a".repeat(64)),
        ] {
            store::write_private(&receipt, value.as_bytes()).unwrap();
            refuses();
        }
        store::write_private(&receipt, b"pending\n").unwrap();
        let other = w.file.state.join("other");
        std::fs::hard_link(&receipt, &other).unwrap();
        refuses();
        std::fs::remove_file(&receipt).unwrap();
        std::os::unix::fs::symlink(&other, &receipt).unwrap();
        refuses();
        std::fs::remove_file(&receipt).unwrap();
        std::fs::rename(other, &receipt).unwrap();
        std::fs::remove_file(marker).unwrap();
        refuses(); // orphan
    }

    #[test]
    fn only_the_private_container_record_can_select_engine_cleanup() {
        let w = world();
        let world = as_linux_worker(&w, ANDROID);
        let path = world.join(format!("avd/{ANDROID}.avd/container"));
        let fake = Fake::default();
        store::write_private(&path, b"0\n").unwrap();
        refused(&w, &fake, "unexpected marker");
        store::write_private(&path, b"1\n").unwrap();
        refused(&w, &fake, "unexpected marker");
        store::write_private(&path, b"2\n").unwrap();
        refused(&w, &fake, "unexpected marker");
        std::fs::remove_file(world.join(format!("avd/{ANDROID}.ini"))).unwrap();
        store::write_private(&path, b"3\n").unwrap();
        refused(&w, &fake, "unexpected marker");
        let reviewed = || {
            review(&w.file, 1, false, None, &fake)
                .unwrap()
                .expect
                .unwrap()
        };
        store::write_private(&path, b"1\n").unwrap();
        reviewed();
        // The container host now writes the engine's ID beside its record. Another ID is
        // another container, so an earlier review does not cover it.
        let id = world.join(format!("avd/{ANDROID}.avd/container-id"));
        store::write_private(&path, b"2\n").unwrap();
        store::write_private(&id, b"pending\n").unwrap();
        let earlier = reviewed();
        store::write_private(&id, format!("{}\n", "a".repeat(64)).as_bytes()).unwrap();
        assert!(earlier != reviewed());
        let alias = w.file.state.join("copy");
        std::fs::hard_link(&path, &alias).unwrap();
        refused(&w, &fake, "unexpected marker");
        std::fs::remove_file(alias).unwrap();
        world_marker(
            &world,
            &format!("emulator-{ANDROID}.json"),
            MarkerKind::Emulator,
            ANDROID,
        );
        refused(&w, &fake, "unexpected marker");
        assert!(!world.join("worker.lock").exists());
    }

    #[test]
    fn an_android_folder_with_anything_else_in_it_stays() {
        // Not the device the worker said it made.
        let w = world();
        let world = as_linux_worker(&w, ANDROID);
        let mut record = load_slot(&w.file, 1);
        record.device = Some("Fleet-CI-00000000-0000-4000-8000-00000000A00F".into());
        save_slot(&w.file, 1, &record).unwrap();
        refused(&w, &Fake::default(), "is not the one its worker created");
        assert!(world.exists());
        // Somebody else's device beside it.
        let w = super::tests::world();
        let world = as_linux_worker(&w, ANDROID);
        std::fs::write(world.join("unrelated"), "keep").unwrap();
        refused(&w, &Fake::default(), "holds something unexpected");
        assert_eq!(
            std::fs::read_to_string(world.join("unrelated")).unwrap(),
            "keep"
        );
        std::fs::remove_file(world.join("unrelated")).unwrap();
        private(&world.join("avd/Pixel_9.avd"));
        refused(&w, &Fake::default(), "holds something unexpected");
        // A worker that still has the folder.
        let w = super::tests::world();
        let world = as_linux_worker(&w, ANDROID);
        let (_held, _) = AndroidWorld::open(&w.file.state.join("elsewhere")).unwrap();
        std::fs::remove_dir_all(&world).unwrap();
        std::fs::rename(w.file.state.join("elsewhere"), &world).unwrap();
        assert!(recover(&w.file, 1, true, &Fake::default()).is_err());
        assert!(world.exists());
        // And a simulator set beside it.
        let w = super::tests::world();
        as_linux_worker(&w, ANDROID);
        let set = w.file.daemon_state(1).join(SIMULATORS);
        private(&set);
        private(&set.join(UDID));
        let mut record = load_slot(&w.file, 1);
        record.device = Some(UDID.into());
        save_slot(&w.file, 1, &record).unwrap();
        refused(&w, &Fake::default(), "two kinds of worker");
    }

    #[test]
    fn a_simctl_that_hangs_is_given_up_on_and_killed() {
        // Record the action in the caller. On a busy Mac a newly written script can
        // spend the whole timeout waiting to start, before it writes a marker.
        let mut actions = Vec::new();
        let limit = Duration::from_millis(100);
        let began = Instant::now();
        let error = delete_using(limit, |action| {
            actions.push(action.to_owned());
            if action == "shutdown" {
                return Some(false);
            }
            run_limited(Command::new("/bin/sleep").arg("30"), limit)
        })
        .unwrap_err();
        assert_eq!(actions, ["shutdown", "delete"]);
        let elapsed = began.elapsed();
        assert!(elapsed >= limit && elapsed < Duration::from_secs(5));
        assert!(error.contains("did not answer"), "{error}");

        // Exercise the actual command line with a separate, non-hanging stand-in.
        let root = tempfile::tempdir().unwrap();
        let xcrun = root.path().join("xcrun");
        // A shell writes it: a program that another test starts meanwhile would inherit a file this
        // process has open for writing, and Linux refuses to run a script while anyone has it so.
        let written = Command::new("/bin/sh")
            .args(["-c", r#"printf '%s\n' "$1" > "$0" && chmod 700 "$0""#])
            .arg(&xcrun)
            .arg(
                r#"#!/bin/sh
[ "$1" = simctl ] && [ "$2" = --set ] && [ -d "$3" ] && [ "$4" = delete ]"#,
            )
            .status()
            .unwrap();
        assert!(written.success());
        delete_with(&xcrun, Duration::from_secs(5), root.path(), UDID).unwrap();
    }

    #[test]
    fn a_damaged_record_parks_its_slot_and_recovery_still_removes_what_the_slot_holds() {
        let w = world();
        std::fs::write(
            crate::workers::paths::slot_record(&w.file, 1),
            b"{ not json",
        )
        .unwrap();
        let record = load_slot(&w.file, 1);
        assert_eq!(record.state, State::Parked);
        assert_eq!(record.reason.as_deref(), Some("record_damaged"));
        let fake = Fake::default();
        // Without the worker's log nothing says whose pool record that is.
        let error = recover(&w.file, 1, true, &fake).unwrap_err();
        assert!(error.contains("never logged a generation"), "{error}");
        assert!(fake.deleted.borrow().is_empty());
        // The log of another generation does not match either.
        log(&w.file, "0F1E2D3C-0000-4000-8000-00000000B002", UDID);
        assert!(recover(&w.file, 1, true, &fake).is_err());
        assert!(fake.deleted.borrow().is_empty());
        log(&w.file, GENERATION, UDID);
        recover(&w.file, 1, true, &fake).unwrap();
        assert_eq!(*fake.deleted.borrow(), [UDID]);
        assert!(!w.file.pool.join("2").join(marker::OCCUPIED).exists());
        assert_eq!(load_slot(&w.file, 1).state, State::Free);
    }

    /// The log of a worker that reserved its pool slot and created its device.
    fn log(file: &WorkersFile, generation: &str, device: &str) {
        store::write_private(
            &child::current_log(file, 1),
            format!(
                "{{\"event\":\"pool_reserved\",\"worker_generation\":\"{generation}\",\"pool_slot\":\"2\"}}\n\
                 {{\"event\":\"provisioned\",\"device\":\"{device}\"}}\n"
            ).as_bytes(),
        )
        .unwrap();
    }

    #[test]
    fn resuming_a_worker_log_never_credits_a_retired_suffix() {
        use std::io::Write;

        let w = world();
        let path = child::current_log(&w.file, 1);
        store::write_private(&path, &vec![b'x'; child::LINE_LIMIT + 1]).unwrap();
        let mut live = child::Reader::top();
        live.read(&path, |line| assert!(line.is_none())).unwrap();
        assert!(live.skipping);
        let mut record = load_slot(&w.file, 1);
        record.seen.reserved = true;
        record.offset = live.offset;
        save_slot(&w.file, 1, &record).unwrap();

        let mut log = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        log.write_all(b"{\"event\":\"retired\"}\n{\"event\":\"supervision\"}\n{\"event\":\"ret")
            .unwrap();
        let mut record = load_slot(&w.file, 1);
        read_events(&w.file, 1, &mut record, 1).unwrap();
        assert!(!record.seen.retired);
        assert!(record.seen.supervision);
        let mut stopped = record.clone();
        stopped.finish(None, false, true, 2);
        assert_eq!(stopped.state, State::Parked);

        log.write_all(b"ired\"}\n").unwrap();
        read_events(&w.file, 1, &mut record, 3).unwrap();
        assert!(record.seen.retired);
        record.finish(None, false, true, 4);
        assert_eq!(record.state, State::Free);
    }

    #[test]
    fn a_flexible_worker_can_change_platform_before_its_log_is_read() {
        let w = world();
        let fake = Fake::default();
        let mut record = SlotRecord::default();
        record.spawn(
            crate::workers::slots::Start {
                id: "create-any-0a1b2c3d",
                recipe: "create-any-0a1b2c3d",
                creates: true,
                platform: None,
                warm: false,
                boot: None,
            },
            1,
        );
        let first = json!({"event":"pool_reserved","platform":"android","pool_slot":"1",
            "worker_generation":"00000000-0000-4000-8000-00000000B003"});
        let last = json!({"event":"pool_reserved","platform":"ios","pool_slot":"2",
            "worker_generation":GENERATION});
        let made = json!({"event":"provisioned","platform":"ios","pool_slot":"2",
            "worker_generation":GENERATION,"device":UDID});
        store::write_private(
            &child::current_log(&w.file, 1),
            format!("{first}\n{last}\n{made}\n").as_bytes(),
        )
        .unwrap();
        after_restart(&w.file, 1, &record, &fake).unwrap();
        assert_eq!(*fake.deleted.borrow(), [UDID]);
    }

    #[test]
    fn first_provisioning_must_agree_with_the_saved_reservation() {
        let w = world();
        let fake = Fake::default();
        let mut record = load_slot(&w.file, 1);
        record.pool_slot = Some("2".into());
        save_slot(&w.file, 1, &record).unwrap();
        let path = child::current_log(&w.file, 1);
        let reserved =
            json!({"event":"pool_reserved","worker_generation":GENERATION,"pool_slot":"2"});
        let made = json!({"event":"provisioned","device":UDID,"worker_generation":GENERATION,
            "pool_slot":"2","platform":"ios"});
        for prefix in [format!("{reserved}\n"), String::new()] {
            store::write_private(&path, format!("{prefix}{made}\n").as_bytes()).unwrap();
            let pin = review(&w.file, 1, false, None, &fake)
                .unwrap()
                .expect
                .unwrap();
            for (key, value) in [
                ("worker_generation", "00000000-0000-0000-0000-00000000B003"),
                ("pool_slot", "1"),
                ("platform", "android"),
            ] {
                let mut conflict = made.clone();
                conflict[key] = json!(value);
                std::fs::write(&path, format!("{prefix}{conflict}\n")).unwrap();
                let preview = review(&w.file, 1, false, None, &fake).unwrap();
                assert!(
                    !preview.clean && preview.expect.is_none(),
                    "{prefix}{conflict}"
                );
                assert!(review(&w.file, 1, true, Some(&pin), &fake).is_err());
                assert!(after_restart(&w.file, 1, &record, &fake).is_err());
                assert!(fake.deleted.borrow().is_empty());
                assert!(w.file.pool.join("2").join(marker::OCCUPIED).exists());
                assert_eq!(load_slot(&w.file, 1).state, State::Parked);
            }
        }
        // A matching event alone cannot supply a missing device.
        record.device = None;
        store::write_private(&path, format!("{made}\n").as_bytes()).unwrap();
        assert!(after_restart(&w.file, 1, &record, &fake).is_err());
        assert!(fake.deleted.borrow().is_empty());
        log(&w.file, GENERATION, UDID);
        after_restart(&w.file, 1, &record, &fake).unwrap();
        assert_eq!(*fake.deleted.borrow(), [UDID]);
    }

    #[test]
    fn repeated_provisioning_cannot_authorize_a_different_device_for_recovery() {
        let reserved =
            json!({"event":"pool_reserved","worker_generation":GENERATION,"pool_slot":"2"});
        let made = json!({"event":"provisioned","device":UDID});
        let other = json!({"event":"provisioned","device":"00000000-0000-0000-0000-00000000A003"});
        let another = json!({"event":"pool_reserved","worker_generation":"00000000-0000-0000-0000-00000000B003","pool_slot":"2"});
        let valid = format!("{reserved}\n{made}\n{made}\n");
        for known in [false, true] {
            let w = world();
            let fake = Fake::default();
            let mut record = load_slot(&w.file, 1);
            if !known {
                record.device = None;
            }
            save_slot(&w.file, 1, &record).unwrap();
            let path = child::current_log(&w.file, 1);
            store::write_private(&path, valid.as_bytes()).unwrap();
            let pin = review(&w.file, 1, false, None, &fake)
                .unwrap()
                .expect
                .unwrap();
            for conflict in [
                format!("{reserved}\n{other}\n{made}\n"),
                format!("{another}\n{made}\n"),
                format!("{reserved}\n{made}\n{reserved}\n{made}\n"),
                format!("{reserved}\n{made}\n{other}\n{made}\n"),
            ] {
                // Change the contents without replacing the directory entry.
                std::fs::write(&path, conflict.as_bytes()).unwrap();
                let preview = review(&w.file, 1, false, None, &fake).unwrap();
                assert!(!preview.clean && preview.expect.is_none(), "{conflict}");
                assert!(review(&w.file, 1, true, Some(&pin), &fake).is_err());
                assert!(after_restart(&w.file, 1, &record, &fake).is_err());
                assert!(fake.deleted.borrow().is_empty());
                assert!(w.file.pool.join("2").join(marker::OCCUPIED).exists());
                assert_eq!(load_slot(&w.file, 1).state, State::Parked);
            }
            store::write_private(&path, valid.as_bytes()).unwrap();
            let checked = review(&w.file, 1, false, None, &fake).unwrap();
            review(&w.file, 1, true, Some(&checked.expect.unwrap()), &fake).unwrap();
            assert_eq!(*fake.deleted.borrow(), [UDID]);
        }
    }

    #[test]
    fn a_device_from_an_earlier_reservation_does_not_belong_to_the_next_one() {
        let w = world();
        let fake = Fake::default();
        let mut record = load_slot(&w.file, 1);
        record.device = None;
        save_slot(&w.file, 1, &record).unwrap();
        let earlier = "0F1E2D3C-0000-4000-8000-00000000B002";
        let reserved = |generation: &str| json!({"event":"pool_reserved", "worker_generation":generation, "pool_slot":"2"});
        let made = json!({"event":"provisioned", "device":UDID, "worker_generation":earlier});
        let latest = reserved(GENERATION);
        let elsewhere = json!({"event":"provisioned", "device":UDID, "worker_generation":GENERATION, "pool_slot":"1"});
        for lines in [
            format!("{}\n{made}\n{latest}\n", reserved(earlier)),
            format!("{made}\n{latest}\n"),
            format!("{latest}\n{made}\n"),
            format!("{latest}\n{elsewhere}\n"),
        ] {
            store::write_private(&child::current_log(&w.file, 1), lines.as_bytes()).unwrap();
            let preview = review(&w.file, 1, false, None, &fake).unwrap();
            assert!(!preview.clean && preview.expect.is_none());
            assert!(recover(&w.file, 1, true, &fake).is_err());
            assert!(fake.deleted.borrow().is_empty());
            assert_eq!(load_slot(&w.file, 1).state, State::Parked);
        }
        log(&w.file, GENERATION, UDID);
        recover(&w.file, 1, true, &fake).unwrap();
        assert_eq!(*fake.deleted.borrow(), [UDID]);
    }

    #[test]
    fn a_partial_generation_cannot_authorize_removal_even_without_a_pool_record() {
        let w = world();
        let fake = Fake::default();
        let mut record = load_slot(&w.file, 1);
        record.generation = Some("abcd-".into());
        save_slot(&w.file, 1, &record).unwrap();
        std::fs::remove_dir(w.file.pool.join("2").join(marker::OCCUPIED)).unwrap();
        let report = review(&w.file, 1, false, None, &fake).unwrap();
        assert!(report.expect.is_none() && !report.clean);
        assert!(recover(&w.file, 1, true, &fake).is_err());
        assert!(fake.deleted.borrow().is_empty());
        assert_eq!(load_slot(&w.file, 1).state, State::Parked);
    }

    #[test]
    fn a_device_name_without_a_generation_cannot_authorize_removal() {
        let w = world();
        let fake = Fake::default();
        let mut record = load_slot(&w.file, 1);
        record.generation = None;
        save_slot(&w.file, 1, &record).unwrap();
        std::fs::remove_dir(w.file.pool.join("2").join(marker::OCCUPIED)).unwrap();
        let report = review(&w.file, 1, false, None, &fake).unwrap();
        assert!(report.expect.is_none() && !report.clean && !report.applied);
        let error = recover(&w.file, 1, true, &fake).unwrap_err();
        assert!(error.contains("no recorded worker generation"), "{error}");
        assert!(fake.deleted.borrow().is_empty());
        assert_eq!(load_slot(&w.file, 1).state, State::Parked);
    }

    #[test]
    fn a_link_or_an_unreadable_log_cannot_supply_ownership() {
        let w = world();
        let fake = Fake::default();
        let mut record = load_slot(&w.file, 1);
        record.device = None;
        save_slot(&w.file, 1, &record).unwrap();
        log(&w.file, GENERATION, UDID);
        let path = child::current_log(&w.file, 1);
        let other = w.file.state.join("unrelated");
        std::fs::rename(&path, &other).unwrap();
        std::os::unix::fs::symlink(&other, &path).unwrap();
        let blocked = || {
            let preview = review(&w.file, 1, false, None, &fake).unwrap();
            assert!(!preview.clean && preview.expect.is_none());
            assert!(
                recover(&w.file, 1, true, &fake)
                    .unwrap_err()
                    .contains("No device ID")
            );
            assert!(fake.deleted.borrow().is_empty());
            assert_eq!(load_slot(&w.file, 1).state, State::Parked);
        };
        blocked();
        std::fs::remove_file(&path).unwrap();
        std::fs::hard_link(&other, &path).unwrap();
        blocked();
        std::fs::remove_file(&path).unwrap();
        private(&path);
        blocked();
        std::fs::remove_dir(&path).unwrap();
        log(&w.file, GENERATION, UDID);
        recover(&w.file, 1, true, &fake).unwrap();
        assert_eq!(*fake.deleted.borrow(), [UDID]);
        assert!(other.exists());
    }

    #[test]
    fn events_nobody_read_before_a_restart_still_identify_what_was_left() {
        let w = world();
        let mut record = load_slot(&w.file, 1);
        record.generation = None;
        record.device = None;
        record.state = State::Provisioning;
        let fake = Fake::default();
        log(&w.file, GENERATION, "00000000-0000-0000-0000-00000000A003");
        let error = after_restart(&w.file, 1, &record, &fake).unwrap_err();
        assert!(error.contains("not the one its worker created"), "{error}");
        log(&w.file, GENERATION, UDID);
        after_restart(&w.file, 1, &record, &fake).unwrap();
        assert_eq!(*fake.deleted.borrow(), [UDID]);
        assert!(!w.file.pool.join("2").join(marker::OCCUPIED).exists());
    }

    #[test]
    fn a_record_that_is_not_private_parks_its_slot_and_a_missing_state_folder_is_no_obstacle() {
        let w = world();
        let path = crate::workers::paths::slot_record(&w.file, 1);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            load_slot(&w.file, 1).reason.as_deref(),
            Some("record_damaged")
        );
        // Slot 2 was recorded before its worker made any folder.
        private(&w.file.slot_dir(2));
        let mut record = SlotRecord::default();
        record.set(State::Parked, 2, Some("unknown_left_something"));
        save_slot(&w.file, 2, &record).unwrap();
        recover(&w.file, 2, true, &Fake::default()).unwrap();
        assert_eq!(load_slot(&w.file, 2).state, State::Free);
    }

    #[test]
    fn a_reused_process_number_is_neither_signalled_nor_waited_for() {
        let w = world();
        let mut stranger = Command::new("/bin/sleep").arg("60").spawn().unwrap();
        let mut record = load_slot(&w.file, 1);
        record.pid = Some(stranger.id() as i32);
        record.set(State::Ready, 3, None);
        save_slot(&w.file, 1, &record).unwrap();
        let fake = Fake::default();
        let began = Instant::now();
        let result = empty(&w.file, None, true, &fake);
        std::thread::sleep(Duration::from_millis(200));
        let untouched = stranger.try_wait().unwrap().is_none();
        let _ = stranger.kill();
        let _ = stranger.wait();
        assert!(untouched, "another process was signalled");
        assert!(began.elapsed() < Duration::from_secs(10));
        let (report, clean) = result.unwrap();
        assert!(clean, "{report:?}");
        assert_eq!(*fake.deleted.borrow(), [UDID]);
        assert_eq!(load_slot(&w.file, 1).state, State::Free);
    }

    #[test]
    fn a_mac_emulator_that_started_after_inspection_keeps_its_device() {
        let w = world();
        let state = w.file.daemon_state(1);
        std::fs::remove_dir_all(state.join(SIMULATORS)).unwrap();
        let home = state.join(EMULATORS);
        private(&home);
        let device = home.join(format!("{ANDROID}.avd"));
        private(&device);
        let place = Place::slot(1);
        let mut fake = Fake::default();
        let found = storage(&state, &place, Some(ANDROID), false, &fake).unwrap();
        fake.emulator = Some(42);
        let error = remove_guest(&state, &place, &found, &fake).unwrap_err();
        assert!(error.contains("changed since inspection"), "{error}");
        assert!(device.exists());
        fake.emulator = None;
        remove_guest(&state, &place, &found, &fake).unwrap();
        assert!(!home.exists());
    }

    #[test]
    fn a_mac_test_emulator_needs_its_exact_record_even_for_manual_recovery() {
        let w = world();
        let fake = Fake::default();
        let state = w.file.daemon_state(1);
        std::fs::remove_dir_all(state.join(SIMULATORS)).unwrap();
        let home = state.join(EMULATORS);
        let name = format!("TetherTest-{ANDROID}");
        private(&home);
        private(&home.join(format!("{name}.avd")));
        std::fs::write(home.join(format!("{name}.ini")), "").unwrap();
        let mut record = load_slot(&w.file, 1);
        record.platform = Some(Platform::Android);
        for id in [None, Some(ANDROID.to_owned())] {
            record.device = id;
            save_slot(&w.file, 1, &record).unwrap();
            refused(&w, &fake, "holds something unexpected");
            assert!(home.join(format!("{name}.avd")).exists());
        }
        record.device = Some(name);
        save_slot(&w.file, 1, &record).unwrap();
        if cfg!(debug_assertions) {
            recover(&w.file, 1, true, &fake).unwrap();
            assert!(!home.exists());
        } else {
            refused(&w, &fake, "holds something unexpected");
        }
    }

    #[test]
    fn only_the_logged_device_is_recovered_even_after_a_person_previews_it() {
        const AVD: &str = "Fleet-CI-00000000-0000-0000-0000-00000000A001";
        const OTHER: &str = "Fleet-CI-00000000-0000-0000-0000-00000000A002";
        let fake = Fake::default();
        // A record that names one AVD and a home that holds another.
        let w = world();
        std::fs::remove_dir_all(w.file.daemon_state(1).join(SIMULATORS)).unwrap();
        let home = w.file.daemon_state(1).join(EMULATORS);
        private(&home);
        private(&home.join(format!("{OTHER}.avd")));
        let mut record = load_slot(&w.file, 1);
        record.device = Some(AVD.into());
        record.platform = Some(Platform::Android);
        save_slot(&w.file, 1, &record).unwrap();
        refused(&w, &fake, "not the one its worker created");
        assert!(after_restart(&w.file, 1, &record, &fake).is_err());
        assert!(home.join(format!("{OTHER}.avd")).exists());

        // A device with no ID in the record or the log.
        let w = world();
        let mut record = load_slot(&w.file, 1);
        record.device = None;
        save_slot(&w.file, 1, &record).unwrap();
        let error = after_restart(&w.file, 1, &record, &fake).unwrap_err();
        assert!(error.contains("Inspect it by hand"), "{error}");
        let (report, clean) = empty(&w.file, None, true, &fake).unwrap();
        assert!(!clean, "{report:?}");
        assert!(fake.deleted.borrow().is_empty());
        assert_eq!(load_slot(&w.file, 1).state, State::Parked);
        let preview = review(&w.file, 1, false, None, &fake).unwrap();
        assert!(!preview.clean && !preview.applied);
        assert!(preview.expect.is_none());
        let report = preview.lines.join("\n");
        assert!(
            report.contains("No device ID was logged") && !report.contains("--apply"),
            "{report}"
        );
        let error = recover(&w.file, 1, true, &fake).unwrap_err();
        assert!(error.contains("Inspect it by hand"), "{error}");
        assert!(fake.deleted.borrow().is_empty());
        assert_eq!(load_slot(&w.file, 1).state, State::Parked);
        // The owner dealt with the device independently. Its marker still needs cleanup.
        std::fs::remove_dir(w.file.daemon_state(1).join(SIMULATORS).join(UDID)).unwrap();
        let preview = review(&w.file, 1, false, None, &fake).unwrap();
        assert!(!preview.clean && !preview.applied);
        let pin = preview.expect.as_deref().unwrap();
        let done = review(&w.file, 1, true, Some(pin), &fake).unwrap();
        assert!(done.clean && done.applied);
        assert!(fake.deleted.borrow().is_empty());
        assert_eq!(load_slot(&w.file, 1).state, State::Free);
    }

    #[test]
    fn the_real_process_list_finds_an_emulator_and_not_a_program_that_names_its_device() {
        let avd = format!("Fleet-CI-test-{}", std::process::id());
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("Android SDK");
        std::fs::create_dir(&folder).unwrap();
        let run = |program: &str| {
            // A shell that waits for input: it leaves its arguments as they were, for `ps`. Started
            // through a link, since Linux names a process after the path it was started by.
            let program = folder.join(program);
            std::os::unix::fs::symlink("/bin/bash", &program).unwrap();
            Command::new(program)
                .args(["-c", "read -r line", "-avd", &avd])
                .stdin(Stdio::piped())
                .spawn()
                .unwrap()
        };
        let mut viewer = run("viewer");
        let alone = System.emulator_process(&avd);
        let mut emulator = run("qemu-system-aarch64");
        // Linux can show a process that has just begun without its arguments.
        let until = Instant::now() + Duration::from_secs(20);
        let mut both = System.emulator_process(&avd);
        while both == Ok(None) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
            both = System.emulator_process(&avd);
        }
        for child in [&mut viewer, &mut emulator] {
            let _ = child.kill();
            let _ = child.wait();
        }
        assert_eq!(alone.unwrap(), None);
        assert_eq!(both.unwrap(), Some(emulator.id() as i32));
    }

    #[test]
    fn a_process_listing_that_fails_is_not_taken_for_a_stopped_emulator() {
        let root = tempfile::tempdir().unwrap();
        let ps = root.path().join("ps");
        let script = |body: &str| {
            // Another process writes the file. A program that a test beside this one starts can
            // inherit a file open here for a moment, and Linux runs none that is open for writing.
            let written = Command::new("/bin/sh")
                .args([
                    "-c",
                    "printf '#!/bin/sh\\n%s\\n' \"$1\" > \"$0\" && chmod 700 \"$0\"",
                ])
                .arg(&ps)
                .arg(body)
                .status();
            assert!(written.unwrap().success());
        };
        script("exit 1");
        assert!(emulator_with(&ps, "Fleet-CI-1").is_err());
        script("exit 0");
        assert!(emulator_with(&ps, "Fleet-CI-1").is_err());
        // The first argument list asks for command lines, the second for programs.
        script(
            "case \"$*\" in\n\
             *command=*) echo '  40 grep -avd Fleet-CI-1'\n\
             echo '  41 emulator -avd Fleet-CI-12'\n\
             echo '  42 /sdk/qemu-system-aarch64 -avd Fleet-CI-1 -no-window';;\n\
             *) echo '  40 grep'\n echo '  41 emulator'\n echo '  42 /sdk/qemu-system-aarch64';;\n\
             esac",
        );
        assert_eq!(emulator_with(&ps, "Fleet-CI-1").unwrap(), Some(42));
        assert_eq!(emulator_with(&ps, "Fleet-CI-3").unwrap(), None);
        assert_eq!(running_with(&ps).unwrap(), ["Fleet-CI-1", "Fleet-CI-12"]);
        script(
            "case \"$*\" in\n\
             *command=*) echo '  40 emulator -no-avd Fleet-CI-1'\n\
             echo '  41 emulator -avd Fleet-CI-2'\n\
             echo '  42 emulator -avd Fleet-CI-2'\n\
             echo '  43 emulator -avd Fleet-CI-3 -avd other';;\n\
             *) for pid in 40 41 42 43; do echo \"  $pid emulator\"; done;;\n\
             esac",
        );
        assert_eq!(emulator_with(&ps, "Fleet-CI-1").unwrap(), None);
        for name in ["Fleet-CI-2", "Fleet-CI-3"] {
            assert!(
                emulator_with(&ps, name)
                    .unwrap_err()
                    .contains("single emulator")
            );
        }
        // A running simulator, and a shell that only mentions one.
        let set = "/Users/someone/A pool/FleetDevices";
        let boot = "data/var/run/launchd_bootstrap.plist";
        script(&format!(
            "case \"$*\" in\n\
             *command=*) echo '  50 launchd_sim {set}/{UDID}/{boot}'\n\
             echo '  51 less {set}/00000000-0000-0000-0000-00000000A002/{boot}'\n\
             echo '  52 launchd_sim {set}/other/{boot}';;\n\
             *) echo '  50 /Library/Somewhere/launchd_sim'\n echo '  51 less'\n\
             echo '  52 launchd_sim';;\n\
             esac"
        ));
        assert_eq!(running_with(&ps).unwrap(), [UDID]);
        script("exit 1");
        assert!(running_with(&ps).is_err());
    }

    #[test]
    fn the_devices_of_a_slot_are_listed_whoever_made_them() {
        let w = world();
        let state = w.file.daemon_state(1);
        const OTHER: &str = "00000000-0000-0000-0000-00000000A002";
        private(&state.join(SIMULATORS).join(OTHER));
        private(&state.join(SIMULATORS).join("notes"));
        private(&state.join(EMULATORS).join(format!("{ANDROID}.avd")));
        private(&state.join(EMULATORS).join("Somebody's phone.avd"));
        let mut found = devices(&w.file, 1).unwrap();
        found.sort();
        assert_eq!(found, [UDID, OTHER, ANDROID]);
        assert_eq!(devices(&w.file, 2).unwrap(), [] as [&str; 0]);
    }

    #[test]
    fn a_new_occupant_in_the_same_place_survives_a_slow_cleanup() {
        struct Reused(PathBuf);
        impl Guests for Reused {
            fn delete_simulator(&self, set: &Path, udid: &str) -> Result<(), String> {
                std::fs::remove_dir_all(set.join(udid)).unwrap();
                let occupant = self.0.join(marker::OCCUPIED);
                let old = self.0.join("old");
                replace_marker(&occupant, &old);
                Ok(())
            }
            fn emulator_process(&self, _: &str) -> Result<Option<i32>, String> {
                Ok(None)
            }
        }
        let w = world();
        let pool_slot = w.file.pool.join("2");
        let occupant = pool_slot.join(marker::OCCUPIED);
        let before = marker::path_identity(&occupant).unwrap();
        assert!(recover(&w.file, 1, true, &Reused(pool_slot)).is_err());
        assert_ne!(marker::path_identity(&occupant).unwrap(), before);
        assert_eq!(load_slot(&w.file, 1).state, State::Parked);
    }

    #[test]
    fn missing_and_stale_free_records_do_not_certify_an_empty_pool() {
        for missing in [true, false] {
            let w = world();
            let fake = Fake::default();
            if missing {
                std::fs::remove_file(paths::slot_record(&w.file, 1)).unwrap();
            } else {
                // Even matching device IDs in an old free record are no proof of ownership.
                let mut old = load_slot(&w.file, 1);
                old.set(State::Free, 3, Some("retired"));
                save_slot(&w.file, 1, &old).unwrap();
            }
            log(&w.file, GENERATION, UDID);
            let (report, _) = empty(&w.file, None, false, &fake).unwrap();
            assert!(!report.join(" ").contains("Nothing to empty."));
            assert!(!paths::pool_draining(&w.file));
            for _ in 0..2 {
                let (report, clean) = empty(&w.file, None, true, &fake).unwrap();
                assert!(!clean, "{report:?}");
                assert!(report.join(" ").contains("recover"), "{report:?}");
                assert!(fake.deleted.borrow().is_empty());
                assert!(w.file.pool.join("2").join(marker::OCCUPIED).is_dir());
            }
            let record = load_slot(&w.file, 1);
            assert_eq!(record.state, State::Parked);
            assert_eq!(record.reason.as_deref(), Some("state_left"));
            let preview = review(&w.file, 1, false, None, &fake).unwrap();
            let pin = preview.expect.unwrap();
            let done = review(&w.file, 1, true, Some(&pin), &fake).unwrap();
            assert!(done.clean && done.applied);
            assert_eq!(*fake.deleted.borrow(), [UDID]);
            assert!(empty(&w.file, None, true, &fake).unwrap().1);
        }
    }

    #[test]
    fn a_slot_without_a_record_is_not_reused_until_its_state_is_clear() {
        let w = world();
        let fake = Fake::default();
        let state = w.file.daemon_state(1);
        recover(&w.file, 1, true, &fake).unwrap();
        std::fs::remove_file(paths::slot_record(&w.file, 1)).unwrap();
        let lock = DirLock::try_take(&state).unwrap().unwrap();
        assert!(!empty(&w.file, None, true, &fake).unwrap().1);
        drop(lock);
        assert!(empty(&w.file, None, true, &fake).unwrap().1);
        let device = state.join(SIMULATORS).join(UDID);
        private(&device);
        assert!(!empty(&w.file, None, true, &fake).unwrap().1);
        let preview = review(&w.file, 1, false, None, &fake).unwrap();
        assert!(!preview.clean && preview.expect.is_none());
        assert!(recover(&w.file, 1, true, &fake).is_err());
        assert_eq!(fake.deleted.borrow().len(), 1);
        assert!(device.is_dir());
        // Its owner removed it independently.
        std::fs::remove_dir(device).unwrap();
        recover(&w.file, 1, true, &fake).unwrap();
        assert!(empty(&w.file, None, true, &fake).unwrap().1);
    }

    #[test]
    fn an_unrecorded_cleanup_above_the_limit_is_neither_missed_nor_removed() {
        let mut w = world();
        let fake = Fake::default();
        recover(&w.file, 1, true, &fake).unwrap();
        let pending = w.file.daemon_state(2).join(SIMULATORS).join(PENDING);
        for path in [
            w.file.slot_dir(2),
            w.file.daemon_state(2),
            pending.parent().unwrap().to_owned(),
            pending.clone(),
        ] {
            private(&path);
        }
        w.file.limits.total = 1;
        assert!(!paths::slot_record(&w.file, 2).exists());
        let (lines, clean) = empty(&w.file, None, true, &fake).unwrap();
        assert!(!clean, "{lines:?}");
        assert!(lines.join(" ").contains("Slot(s) 2 are above"));
        assert!(pending.is_dir());
        std::fs::remove_dir(pending).unwrap();
        assert!(empty(&w.file, None, true, &fake).unwrap().1);
    }

    #[test]
    fn empty_closes_an_idle_pool_and_names_slots_above_the_total() {
        let mut w = world();
        recover(&w.file, 1, true, &Fake::default()).unwrap();
        let drain = w.file.pool.join(paths::POOL_DRAIN);
        let (_, clean) = empty(&w.file, None, false, &Fake::default()).unwrap();
        assert!(clean && !drain.exists(), "a report changes nothing");
        let (report, clean) = empty(&w.file, None, true, &Fake::default()).unwrap();
        assert!(clean, "{report:?}");
        assert!(drain.exists() && report.join(" ").contains("stays drained"));
        private(&w.file.slot_dir(2));
        let mut record = SlotRecord::default();
        record.set(State::Parked, 2, Some("lost_without_retirement"));
        save_slot(&w.file, 2, &record).unwrap();
        w.file.limits.total = 1;
        let (report, clean) = empty(&w.file, None, true, &Fake::default()).unwrap();
        assert!(!clean, "slot 2 still holds something");
        assert!(
            report.join(" ").contains("Slot(s) 2 are above"),
            "{report:?}"
        );
    }

    #[test]
    fn a_failed_deletion_leaves_the_slot_parked_with_its_pool_record() {
        let w = world();
        let fake = Fake {
            fail: true,
            ..Fake::default()
        };
        // Looking changes nothing and tells nothing; each attempt that fails is told right then,
        // not when the slot runs again.
        assert!(recover(&w.file, 1, false, &fake).is_ok());
        assert!(tell::waiting(&w.file).is_empty());
        assert!(recover(&w.file, 1, true, &fake).is_err());
        assert_eq!(fake.deleted.borrow().len(), 1);
        assert!(w.file.pool.join("2").join(marker::OCCUPIED).exists());
        let told = tell::waiting(&w.file);
        assert_eq!(told.len(), 2, "{told:?}");
        assert_eq!(told[0]["event"], "purge_failed");
        assert_eq!(told[0]["device"], UDID);
        assert_eq!(told[0]["more"]["slot"], 1);
        assert_eq!(told[1]["more"]["counts"]["failed"], 1);
        assert!(load_slot(&w.file, 1).past.is_empty());
        // A spool that cannot be written leaves it to the slot's next worker.
        let spool = w.file.pool.join(".tether-events");
        std::fs::set_permissions(&spool, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(recover(&w.file, 1, true, &fake).is_err());
        assert!(recover(&w.file, 1, true, &fake).is_err());
        let parked = load_slot(&w.file, 1);
        assert_eq!(parked.state, State::Parked);
        assert_eq!(parked.past.len(), 1);
        assert_eq!(parked.past[0].event, PastEvent::PurgeFailed);
        assert_eq!(parked.past[0].device.as_deref(), Some(UDID));
    }

    #[test]
    fn leaving_uses_its_own_locks_to_recover_a_parked_worker() {
        let w = world();
        let joined = Leaving::take(&w.file).unwrap();
        let fake = Fake::default();
        let marker = w.file.pool.join(paths::POOL_DRAIN);
        store::write_private(&marker, b"unrelated").unwrap();
        assert!(joined.empty(&fake).is_err());
        assert!(fake.deleted.borrow().is_empty());
        assert_eq!(std::fs::read(&marker).unwrap(), b"unrelated");
        std::fs::remove_file(marker).unwrap();
        let report = joined.empty(&fake).unwrap();
        assert!(report.applied && report.clean, "{:?}", report.lines);
        assert_eq!(*fake.deleted.borrow(), [UDID]);
        assert!(!paths::empty_request(&w.file).exists());
        assert!(paths::pool_draining(&w.file));
        let locks = lock_empty_pool(&joined).unwrap();
        assert!(take_locks(&w.file).unwrap().is_none());
        drop(locks);
        drop(joined);
        assert!(take_locks(&w.file).unwrap().is_some());
    }

    #[test]
    fn empty_only_touches_its_own_slots() {
        let w = world();
        // Another state's record in pool slot 1 is not ours and must stay.
        let other = w.file.pool.join("1").join(marker::OCCUPIED);
        private(&other);
        let elsewhere = w._root.path().canonicalize().unwrap().join("elsewhere");
        private(&elsewhere);
        let value = format!(
            "{GENERATION}:1:{}:{}:{}",
            id(&elsewhere),
            id(&w.file.pool.join("1")),
            id(&other)
        );
        fsetxattr(
            marker::dir(None, &other).unwrap(),
            marker::ATTRIBUTE,
            value.as_bytes(),
            XattrFlags::empty(),
        )
        .unwrap();
        let fake = Fake::default();
        // The report works while a supervisor runs.
        let locks = take_locks(&w.file).unwrap().unwrap();
        let (report, _) = empty(&w.file, None, false, &fake).unwrap();
        assert!(report.join("\n").contains("Slot 1 is parked"));
        drop(locks);
        assert!(fake.deleted.borrow().is_empty());
        let (report, clean) = empty(&w.file, Some(Platform::Android), true, &fake).unwrap();
        assert!(clean, "{report:?}");
        assert!(
            fake.deleted.borrow().is_empty(),
            "the iOS slot is not in an Android-only empty"
        );
        let (report, clean) = empty(&w.file, None, true, &fake).unwrap();
        assert!(clean, "{report:?}");
        assert_eq!(fake.deleted.borrow().len(), 1);
        assert!(other.exists(), "another state's record stays");
        let told = tell::waiting(&w.file);
        let sweeps: Vec<_> = told
            .iter()
            .filter(|event| event["event"] == "cleanup_finished")
            .collect();
        assert_eq!(sweeps.len(), 1, "one for the whole sweep: {told:?}");
        assert_eq!(sweeps[0]["reason"], "empty");
        assert_eq!(sweeps[0]["more"]["counts"]["removed"], 1);
        assert!(w.file.pool.join(paths::POOL_DRAIN).exists());
    }
}

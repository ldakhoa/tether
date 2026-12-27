//! `worker recover` and `worker empty`. Recovery touches one parked slot: the one guest its
//! generation created in the slot's private storage and that generation's pool record. Anything
//! it does not expect stops it, and it says what to inspect.
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustix::fs::{AtFlags, Mode, mkdirat, unlinkat};
use rustix::io::Errno;
use rustix::process::Signal;
use tether_android_host::world::{TEST_AVD_PREFIX, World as AndroidWorld, is_worker_avd_name};
use tether_fleet_client::worker::Platform;
use tether_hub_link::protocol::{HostEvent, HostEventKind};

use super::child::{self, Reader};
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
    fn remove_world(&self, world: &Path) -> Result<(), String> {
        let (open, recovery) = AndroidWorld::open(world).map_err(|error| error.to_string())?;
        if !recovery.kept.is_empty() || !open.worker_avds().is_empty() {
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
                let (_, name) = command.split_once("-avd ")?;
                return name.split_whitespace().next().map(str::to_owned);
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
    let needle = format!("-avd {avd}");
    let named = processes(ps, "pid=,command=")?
        .into_iter()
        .filter(|(_, command)| {
            command.find(&needle).is_some_and(|at| {
                let after = command[at + needle.len()..].chars().next();
                after.is_none_or(char::is_whitespace)
            })
        })
        .collect::<Vec<_>>();
    // The program's own column: in a command line, a path with spaces looks like arguments.
    let programs = processes(ps, "pid=,comm=")?;
    Ok(named.iter().find_map(|(pid, _)| {
        programs
            .iter()
            .any(|(other, program)| other == pid && is_emulator(program))
            .then_some(*pid)
    }))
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

#[derive(Debug, PartialEq, Eq)]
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
#[derive(Debug)]
pub struct Storage {
    pub guest: Guest,
    pub pending: bool,
    seed: Option<Seed>,
}

/// A copy that never booted. Older workers put the device set directly in FleetSeed.
#[derive(Debug)]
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

struct Plan {
    slot: u8,
    storage: Storage,
    /// The pool slot whose record this generation published.
    pool_slot: Option<u8>,
    leftovers: Vec<(u8, String)>,
    /// There is a device and no logged ID to hold it to.
    unlogged: bool,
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
    let read = match std::fs::read_dir(path) {
        Ok(read) => read,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("Cannot list the slot's private device storage.".into()),
    };
    let mut names = Vec::new();
    for entry in read.take(1024) {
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
    if entries(&world)?.is_some() {
        if guest != Guest::None {
            return Err(format!(
                "{owner} holds the devices of two kinds of worker. Inspect it by hand."
            ));
        }
        let names = entries(&world.join("avd"))?.unwrap_or_default();
        let device = android_device(owner, names, is_worker_avd_name)?.map(|(name, ..)| name);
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
    let mine = marker::scan(&file.pool)?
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
    let pool_slot = match mine.into_iter().next() {
        None => None,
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
                || pool_record.marker != found.marker
                || pool_record.slot != found.slot
            {
                return Err(format!(
                    "Pool slot {} holds a record that does not match slot {slot}'s worker. Inspect it by hand.",
                    found.pool_slot
                ));
            }
            Some(found.pool_slot)
        }
    };
    let leftovers = leftovers(file, &state)?;
    let unlogged = record.device.is_none()
        && match &storage.guest {
            Guest::None => false,
            Guest::Simulator(_) => true,
            Guest::Emulator { name, .. } => !name.is_empty(),
            Guest::World(device) => device.is_some(),
        };
    Ok(Plan {
        unlogged,
        slot,
        storage,
        pool_slot,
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
        let Ok(Some(names)) = entries(&file.pool.join(number.to_string())) else {
            continue;
        };
        for (name, dir) in names {
            if !dir || !name.starts_with(marker::PREPARING) {
                continue;
            }
            let Ok(fd) = marker::dir(None, file.pool.join(number.to_string()).join(&name)) else {
                continue;
            };
            if marker::read(&fd)
                .ok()
                .flatten()
                .is_some_and(|record| record.state == state)
            {
                found.push((number, name));
            }
        }
    }
    Ok(found)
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
    if plan.unlogged {
        lines.push(
            "No device ID was logged, so nothing shows that this slot's worker created it. Look \
             at it before you apply."
                .into(),
        );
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
        Guest::World(_) => guests
            .remove_world(&state.join(WORLD))
            .map_err(|error| format!("{error} {kept}"))?,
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
        let lock = DirLock::try_take(&slot_path)?.ok_or_else(|| {
            format!(
                "Pool slot {pool_slot} is locked by a running worker. Slot {slot} stays parked."
            )
        })?;
        // Check again right before removal: the record must still name this state.
        let still = marker::for_state(&file.pool, &state)?;
        if still.as_ref().map(|found| found.pool_slot) != Some(pool_slot) {
            return Err(format!(
                "Pool slot {pool_slot} changed during recovery. Inspect it by hand."
            ));
        }
        remove_entry(&slot_path, marker::OCCUPIED, true)?;
        drop(lock);
    }
    for (pool_slot, name) in &plan.leftovers {
        remove_entry(&file.pool.join(pool_slot.to_string()), name, true)?;
    }
    Ok(())
}

/// The record with the generation and device its worker logged, when the record lacks them: it
/// was damaged, or the supervisor or the Mac stopped before it read that far. Every identity
/// check still applies to what the log says.
fn completed(file: &WorkersFile, slot: u8, record: &SlotRecord) -> SlotRecord {
    let mut record = record.clone();
    if record.generation.is_some() && record.device.is_some() {
        return record;
    }
    let mut logged = SlotRecord::default();
    let _ = Reader::top().scan(&child::current_log(file, slot), |line| {
        if let Some(line) = line {
            logged.apply(line, 0);
        }
    });
    if record.generation.is_none() {
        record.generation = logged.generation.clone();
    }
    if record.device.is_none() && record.generation == logged.generation {
        record.device = logged.device;
    }
    record
}

/// The locks of a worker's state folder and of its simulators, which say that no process uses
/// them. A worker that never got as far as its state folder left nothing to lock.
fn state_locks(file: &WorkersFile, slot: u8) -> Result<Vec<DirLock>, String> {
    let state = file.daemon_state(slot);
    let mut locks = Vec::new();
    if std::fs::symlink_metadata(&state).is_ok() {
        locks.push(
            DirLock::try_take(&state)?
                .ok_or_else(|| format!("A process holds slot {slot}'s worker state."))?,
        );
    }
    let set = state.join(SIMULATORS);
    if set.exists() {
        locks.push(
            DirLock::try_take(&set)?
                .ok_or_else(|| format!("A process holds slot {slot}'s simulator set."))?,
        );
    }
    Ok(locks)
}

/// The device a finished worker left on a slot whose lock the caller holds, for the supervisor to
/// save: the record with what the worker logged, the device, and the locks that keep every other
/// process away from it. Only the device the worker said it created is accepted.
pub fn at_rest(
    file: &WorkersFile,
    slot: u8,
    record: &SlotRecord,
    guests: &dyn Guests,
) -> Result<(SlotRecord, Storage, Vec<DirLock>), String> {
    let locks = state_locks(file, slot)?;
    let record = completed(file, slot, record);
    let state = file.daemon_state(slot);
    let device = record.device.as_deref();
    let found = storage(&state, &Place::slot(slot), device, false, guests)?;
    Ok((record, found, locks))
}

/// The checked steps, for a slot whose lock the caller holds: refuse while any process uses the
/// slot's state, inspect what its generation left, and with `apply_it` remove exactly that.
/// `worker` is the record when its process may still run, and `None` after a restart: a process
/// id from before it names some other process now and is never used. Also returns the device it
/// removed, if there was one.
fn checked(
    file: &WorkersFile,
    slot: u8,
    record: &SlotRecord,
    worker: Option<&SlotRecord>,
    apply_it: bool,
    unlogged_allowed: bool,
    guests: &dyn Guests,
) -> Result<(Vec<String>, Option<String>), String> {
    if worker_running(file, slot, worker) {
        return Err(format!(
            "A worker still runs on slot {slot}. Stop it first."
        ));
    }
    let _locks = state_locks(file, slot)?;
    let record = completed(file, slot, record);
    let plan = inspect(file, slot, &record, unlogged_allowed, guests)?;
    let mut removed = None;
    if apply_it {
        apply(file, &plan, guests)?;
        removed = match &plan.storage.guest {
            Guest::Simulator(id) => Some(id.clone()),
            Guest::Emulator { name, .. } if !name.is_empty() => Some(name.clone()),
            Guest::World(device) => device.clone(),
            _ => None,
        };
    }
    Ok((describe(&plan), removed))
}

/// Takes one slot's lock. The supervisor holds it while it uses the slot and lets go when it
/// parks the slot, so recovery of one slot never waits for the others.
fn slot_lock(file: &WorkersFile, slot: u8) -> Result<DirLock, String> {
    DirLock::try_take(&file.slot_dir(slot))?.ok_or_else(|| {
        format!("Slot {slot} is in use: its supervisor holds it, or another command works on it.")
    })
}

/// Recovers one parked slot whose lock the caller holds.
fn recover_held(
    file: &WorkersFile,
    slot: u8,
    apply_it: bool,
    unfollowed: bool,
    unlogged_allowed: bool,
    guests: &dyn Guests,
) -> Result<Vec<String>, String> {
    let mut record = load_slot(file, slot);
    if record.state != State::Parked && !(unfollowed && record.state.busy()) {
        return Err(format!(
            "Slot {slot} is not parked. Run tether-fleet worker status."
        ));
    }
    let result = checked(
        file,
        slot,
        &record,
        Some(&record),
        apply_it,
        unlogged_allowed,
        guests,
    );
    let (mut lines, removed) = match result {
        Ok(done) => done,
        Err(message) => {
            if apply_it && !worker_running(file, slot, Some(&record)) {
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
    if !apply_it {
        lines.push(format!(
            "Run again with --apply to remove exactly this and free slot {slot}."
        ));
        return Ok(lines);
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
    save_slot(file, slot, &record)?;
    saving::drop_request(file, slot, &record);
    lines.push(format!("Recovered slot {slot}. It is free."));
    Ok(lines)
}

/// `worker recover`. Works beside a running supervisor: it touches only the one parked slot,
/// and the supervisor takes the slot back once its record says free. A person decides here, after
/// reading the plan, so a device whose ID was never logged may be removed; one with another ID
/// may not.
pub fn recover(
    file: &WorkersFile,
    slot: u8,
    apply_it: bool,
    guests: &dyn Guests,
) -> Result<Vec<String>, String> {
    // A slot above a lowered total is followed by nobody, so any record there may be recovered.
    let beyond = slot > file.limits.total
        && (1..=16).contains(&slot)
        && paths::slot_record(file, slot).exists();
    if !(1..=file.limits.total).contains(&slot) && !beyond {
        return Err(format!("Choose a slot from 1 to {}.", file.limits.total));
    }
    let _lock = slot_lock(file, slot)?;
    let before = load_slot(file, slot);
    let result = recover_held(file, slot, apply_it, beyond, true, guests);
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
    checked(file, slot, record, None, true, false, guests).map(|(_, removed)| removed)
}

/// True when a slot that nobody runs on holds nothing at all: no guest, no cleanup marker and no
/// pool record or preparation folder naming its state. The caller holds the slot.
pub fn left_nothing(file: &WorkersFile, slot: u8, guests: &dyn Guests) -> bool {
    if worker_running(file, slot, None) {
        return false;
    }
    inspect(file, slot, &SlotRecord::default(), false, guests).is_ok_and(|plan| empty_plan(&plan))
}

fn empty_plan(plan: &Plan) -> bool {
    plan.storage.guest == Guest::None
        && plan.storage.seed.is_none()
        && plan.pool_slot.is_none()
        && !plan.storage.pending
        && plan.leftovers.is_empty()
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
    // `recover` itself warns before it removes such a device.
    plan.unlogged = false;
    Ok(Left {
        device: match &plan.storage.guest {
            Guest::None => false,
            Guest::Simulator(_) => true,
            Guest::Emulator { name, .. } => !name.is_empty(),
            Guest::World(device) => device.is_some(),
        },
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

pub fn empty(
    file: &WorkersFile,
    only: Option<Platform>,
    apply_it: bool,
    guests: &dyn Guests,
) -> Result<(Vec<String>, bool), String> {
    let mut lines = Vec::new();
    if apply_it {
        // Close the pool before looking, so nothing new starts behind the list.
        let pool = marker::dir(None, &file.pool)
            .map_err(|_| "Cannot open the worker pool.".to_string())?;
        match mkdirat(&pool, paths::POOL_DRAIN, Mode::RWXU) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(_) => return Err("Cannot drain the worker pool.".into()),
        }
    }
    // Slots above `limits.total` belong to nobody here; say so instead of passing over them.
    let beyond = slots_beyond_total(file)
        .into_iter()
        .filter(|&slot| {
            only.is_none_or(|platform| load_slot(file, slot).platform == Some(platform))
        })
        .collect::<Vec<_>>();
    let mut busy = Vec::new();
    for slot in 1..=file.limits.total {
        let record = load_slot(file, slot);
        if only.is_some_and(|platform| record.platform != Some(platform)) || !record.state.busy() {
            continue;
        }
        let baseline = record.baseline.clone().unwrap_or_default();
        lines.push(match record.state {
            State::Parked => format!("Slot {slot} is parked. --apply recovers it."),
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
    if busy.is_empty() {
        lines.push("Nothing to empty.".into());
        if apply_it {
            lines.push(STAYS_DRAINED.into());
        }
        return Ok((lines, !apply_it || beyond.is_empty()));
    }
    if !apply_it {
        lines.push(
            "Run again with --apply to drain the pool, stop these workers and recover their slots."
                .into(),
        );
        return Ok((lines, true));
    }
    lines.clear();
    let finished = match take_locks_patiently(file)? {
        None if !supervisor_running(file) => {
            return Err(
                "Another command works on this pool. Try again when it has finished.".into(),
            );
        }
        // A supervisor runs: ask it to end these leases now. It parks or frees each slot.
        None => {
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
        Some(_locks) => stop_unsupervised(file, &busy)?,
    };
    if !finished {
        lines.push(
            "Some workers did not stop within 10 minutes. Their slots stay as they are.".into(),
        );
    }
    let mut clean = finished && beyond.is_empty();
    if !beyond.is_empty() {
        lines.push(beyond_total_sentence(&beyond));
    }
    let (mut removed, mut failed, mut kept) = (0, 0, 0);
    for &slot in &busy {
        if load_slot(file, slot).state == State::Free {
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
            State::Free => {
                removed += 1;
                lines.push(format!("Slot {slot} retired its device."));
            }
            State::Parked => match recover_held(file, slot, true, false, false, guests) {
                Ok(more) => {
                    removed += 1;
                    lines.extend(more);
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
        if matches!(record.state, State::Parked | State::Unknown)
            || worker_running(file, slot, Some(&record))
        {
            continue;
        }
        let mut reader = Reader {
            offset: record.offset,
            skipping: false,
        };
        let mut events = Vec::new();
        let _ = reader.read(&child::current_log(file, slot), |line| {
            events.extend(line.map(<[u8]>::to_vec))
        });
        let now = now_ms();
        for line in events {
            record.apply(&line, now);
        }
        record.offset = reader.offset;
        let left = marker::left_for_state(&file.pool, &file.daemon_state(slot));
        record.finish(None, left, true, now);
        save_slot(file, slot, &record)?;
        if record.state == State::Free {
            saving::drop_request(file, slot, &record);
        }
    }
    Ok(finished)
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
pub(super) mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use rustix::fs::{XattrFlags, fsetxattr};
    use serde_json::json;

    use crate::workers::run::take_locks;
    use crate::workers::slots::SlotRecord;

    #[derive(Default)]
    struct Fake {
        deleted: RefCell<Vec<String>>,
        fail: bool,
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
            Ok(None)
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

    #[test]
    fn recovery_reports_first_and_applies_exactly_once() {
        let w = world();
        let fake = Fake::default();
        let report = recover(&w.file, 1, false, &fake).unwrap().join("\n");
        assert!(
            report.contains(UDID) && report.contains("pool slot 2"),
            "{report}"
        );
        assert!(fake.deleted.borrow().is_empty());
        let done = recover(&w.file, 1, true, &fake).unwrap().join("\n");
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

    #[test]
    fn the_android_folder_of_a_worker_goes_with_its_one_device() {
        let w = world();
        let world = as_linux_worker(&w, ANDROID);
        let fake = Fake::default();
        let lines = recover(&w.file, 1, false, &fake).unwrap();
        assert!(lines[0].contains(ANDROID), "{lines:?}");
        assert!(world.join("avd").join(format!("{ANDROID}.ini")).exists());
        recover(&w.file, 1, true, &fake).unwrap();
        assert!(!world.exists());
        assert_eq!(load_slot(&w.file, 1).state, State::Free);
        assert!(!w.file.pool.join("2").join(marker::OCCUPIED).exists());
        assert!(left_nothing(&w.file, 1, &fake));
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
        std::fs::write(
            child::current_log(file, 1),
            format!(
                "{{\"event\":\"pool_reserved\",\"worker_generation\":\"{generation}\",\"pool_slot\":\"2\"}}\n\
                 {{\"event\":\"provisioned\",\"device\":\"{device}\"}}\n"
            ),
        )
        .unwrap();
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
    fn only_the_logged_device_is_recovered_unless_a_person_accepts_one_with_no_id() {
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
        // `worker recover` says so in its plan, and a person may then apply it.
        let report = recover(&w.file, 1, false, &fake).unwrap().join("\n");
        assert!(report.contains("No device ID was logged"), "{report}");
        recover(&w.file, 1, true, &fake).unwrap();
        assert_eq!(*fake.deleted.borrow(), [UDID]);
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

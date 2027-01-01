//! The foreground supervisor. It starts one worker process per device, reads the events each
//! writes to its private log and keeps the targets filled within the limits. A worker outlives
//! the supervisor: a new supervisor finds it through the slot record and follows it.
//!
//! Locks: one on the pool and one on the state folder keep a second supervisor away, and one per
//! slot says who may change that slot. The supervisor holds a slot's lock while it uses the slot
//! and lets go when it parks it, so `worker recover` can work on that slot beside it; the
//! supervisor takes the slot back once it can lock it again and its record says it is free.
use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use rustix::process::Signal;
use serde_json::{Value, json};
use tether_fleet_client::worker::installed::{Installed, Stale};
use tether_fleet_client::worker::{Held, Platform, hold};
use tether_hub_link::baseline::save::Request;
use tether_hub_link::protocol::{HostEvent, HostEventKind};

use super::child::{self, Reader};
use super::config::{Started, Timing, WorkersFile};
use super::kinds::{Learning, Said};
use super::learn::{Learned, Phase};
use super::plan::{self, Decision, PoolRooms, Readings, TargetState, View};
use super::recover::{self, EmptyRequest};
use super::removing::Removing;
use super::saving::{self, Job, SAVING, Saving, Verdict};
use super::slots::{
    DrainStep, HubLink, Note, Outcome, SlotRecord, Start, State, drain_step, may_be_starting,
};
use super::store::{self, DirLock};
use super::told::{Level, Shortfalls, Told};
use super::updating::{self, Updating};
use super::{foreign, host, marker, named, now_ms, paths, sandbox, tell};

const SLOT_RECORD_LIMIT: u64 = 64 << 10;
/// How long a slot in `unknown` rests before it is settled: a worker whose start was never
/// recorded takes its state lock within this time.
const FILE_AGAIN_MS: u64 = 5_000;
const FILE_INVALID: &str = "file_invalid";
/// The status file is rewritten when something changed, and at least this often.
const STATUS_EVERY_MS: u64 = 10_000;
/// How often what is installed is compared with the baselines: runtimes change rarely.
const STALE_EVERY_MS: u64 = 60 * 60_000;
/// How often the devices of the pool are compared with the records.
const LOOK_EVERY_MS: u64 = 5_000;
/// `worker run` exits with this when a drain left slots parked or workers running.
pub const NOT_DRAINED: i32 = 13;

/// Debug builds only: the end-to-end tests read a refused file again sooner. Release builds
/// always wait [`FILE_AGAIN_MS`].
#[cfg(debug_assertions)]
fn file_again_ms() -> u64 {
    std::env::var("TETHER_FLEET_TEST_FILE_AGAIN_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .unwrap_or(FILE_AGAIN_MS)
}

#[cfg(not(debug_assertions))]
fn file_again_ms() -> u64 {
    FILE_AGAIN_MS
}

static SIGNALS: AtomicUsize = AtomicUsize::new(0);

extern "C" fn on_signal(_: libc::c_int) {
    SIGNALS.fetch_add(1, Ordering::SeqCst);
}

fn install_signals() {
    let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
    // SAFETY: the handler only touches an atomic counter, which is async-signal-safe.
    unsafe {
        libc::signal(libc::SIGTERM, handler);
        libc::signal(libc::SIGINT, handler);
    }
}

/// A look at the pool's devices that runs beside the supervisor, and the records it began with.
struct Looking {
    records: Vec<SlotRecord>,
    sight: std::thread::JoinHandle<Option<foreign::Sight>>,
}

/// What became of the slots at the start or in a repair, beside those that go on.
#[derive(Default)]
struct Settled {
    /// Their worker had finished unwatched.
    retired: usize,
    /// They were cleaned up, or are free again after something else used them.
    repaired: usize,
    /// They could not be.
    failed: usize,
}

/// What the supervisor knows about the process on one slot.
enum Process {
    None,
    /// Started by this supervisor: its exit status is known.
    Owned(Child),
    /// Found running after a restart: only its end is known.
    Followed,
}

pub struct Supervisor {
    path: PathBuf,
    file: WorkersFile,
    stamp: Option<Stamp>,
    file_problem: Option<&'static str>,
    /// When the workers file was last read, for one refused as invalid.
    file_read: u64,
    timing: Timing,
    platforms: Vec<Option<Platform>>,
    /// Keeps the baselines of the targets from being removed while this supervisor names them.
    baselines: Vec<Held>,
    stale: BTreeMap<String, Stale>,
    /// When what is installed was last asked for, to compare the baselines with it.
    stale_read: u64,
    /// The answer of the simulator service, which may take half a minute.
    asking: Option<std::thread::JoinHandle<Installed>>,
    slots: Vec<SlotRecord>,
    saved: Vec<Vec<u8>>,
    /// The lock of each slot this supervisor uses. `None` while the slot is parked.
    slot_locks: Vec<Option<DirLock>>,
    processes: Vec<Process>,
    readers: Vec<Reader>,
    abandoned: Vec<bool>,
    /// The saves of held devices that are under way.
    saves: Vec<Option<Saving>>,
    /// The versions an administrator of the hub has removed.
    removing: Removing,
    /// The updates of this machine that an administrator of the hub asked for.
    updating: Updating,
    /// The kinds kept because bookings asked for them. Their targets come after the file's own.
    learning: Learning,
    targets: BTreeMap<String, TargetState>,
    learned: Learned,
    learned_dirty: bool,
    last_spawn: Option<u64>,
    normal_since: Option<u64>,
    readings: Readings,
    draining_since: Option<u64>,
    /// Whether the drain gives held devices no time to finish.
    at_once: bool,
    /// Asked by `worker empty --apply`: since when, and for which platform (`None`: all).
    emptying: Option<(u64, Option<Platform>)>,
    signals_seen: usize,
    last_decision: (&'static str, Option<u64>),
    boot: Option<String>,
    status_written: (Vec<u8>, u64),
    teller: tell::Teller,
    told: Told,
    shortfalls: Shortfalls,
    watch: foreign::Watch,
    looking: Option<Looking>,
    looked: u64,
    settled: Settled,
    json: bool,
    _locks: (DirLock, DirLock),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    ino: u64,
    size: i64,
    mtime: i64,
    mtime_ns: i64,
    mode: u32,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let info = rustix::fs::lstat(path).ok()?;
    Some(Stamp {
        ino: info.st_ino as u64,
        size: info.st_size as i64,
        mtime: info.st_mtime as i64,
        mtime_ns: info.st_mtime_nsec as i64,
        mode: info.st_mode as u32,
    })
}

/// The platform of each target (`None`: either), and a hold on each baseline, so that nothing
/// removes it. Refuses a target these workers cannot run.
fn baselines(file: &WorkersFile) -> Result<(Vec<Option<Platform>>, Vec<Held>), String> {
    file.saves()?;
    file.learns()?;
    file.sandboxes()?;
    let mut platforms = Vec::new();
    let mut baselines = Vec::new();
    for target in &file.targets {
        let refused = |refusal: &str| format!("{} {refusal}", target.id());
        if let Some(create) = &target.create {
            file.creates().map_err(refused)?;
            platforms.push(create.platform());
            continue;
        }
        let held = hold(&file.pool, &target.baseline)
            .map_err(|error| format!("Baseline {}: {error}", target.id()))?;
        let platform = held.baseline.platform();
        file.serves(platform).map_err(refused)?;
        target.sandboxes(platform).map_err(refused)?;
        platforms.push(Some(platform));
        baselines.push(held);
    }
    Ok((platforms, baselines))
}

/// The targets whose baseline no longer fits this Mac.
pub fn stale<'a>(
    file: &WorkersFile,
    baselines: impl IntoIterator<Item = &'a tether_fleet_client::worker::Baseline>,
    installed: &Installed,
) -> BTreeMap<String, Stale> {
    let max_age = file.baseline_max_age().ok().flatten();
    let now = now_ms() / 1000;
    baselines
        .into_iter()
        .filter_map(|one| Some((one.id().to_owned(), installed.stale(one, max_age, now)?)))
        .collect()
}

/// Resolves each target's baseline in the pool and returns its platform, or `None` for a target
/// whose slots serve either.
pub fn platforms(file: &WorkersFile) -> Result<Vec<Option<Platform>>, String> {
    file.targets
        .iter()
        .map(|target| {
            if let Some(create) = &target.create {
                return Ok(create.platform());
            }
            tether_fleet_client::worker::Baseline::load(&file.pool, &target.baseline)
                .map(|baseline| Some(baseline.platform()))
                .map_err(|error| format!("Baseline {}: {error}", target.id()))
        })
        .collect()
}

/// The reason of a slot whose record could not be read as JSON.
pub const RECORD_DAMAGED: &str = "record_damaged";

/// Reads one slot's record. A record that is damaged, too large, a link or not private parks
/// that slot alone, with nothing known about it: the other slots go on, and `worker recover`
/// inspects the slot's own folders and log.
pub fn load_slot(file: &WorkersFile, slot: u8) -> SlotRecord {
    let damaged = || {
        let mut record = SlotRecord::default();
        record.set(State::Parked, 0, Some(RECORD_DAMAGED));
        record
    };
    let path = paths::slot_record(file, slot);
    let mut record = match store::read_private(&path, SLOT_RECORD_LIMIT) {
        Ok(None) => SlotRecord::default(),
        Ok(Some(bytes)) => serde_json::from_slice(&bytes).unwrap_or_else(|_| damaged()),
        Err(_) => damaged(),
    };
    // The folder itself decides which slots Android can use, also when the record was lost.
    record.ios_storage = recover::simulator_storage(file, slot)
        || (record.ios_storage && record.state != State::Free);
    record
}

/// Slots above `limits.total` that still hold something, even if their record was lost.
pub fn slots_beyond_total(file: &WorkersFile) -> Vec<u8> {
    (file.limits.total + 1..=16)
        .filter(
            |&slot| match std::fs::symlink_metadata(file.slot_dir(slot)) {
                Ok(info) => {
                    !info.is_dir()
                        || load_slot(file, slot).state.busy()
                        || !recover::left_nothing(file, slot, &recover::System)
                }
                Err(error) => error.kind() != std::io::ErrorKind::NotFound,
            },
        )
        .collect()
}

/// The sentence for those slots, in `check` and when the supervisor starts.
pub fn beyond_total_sentence(slots: &[u8]) -> String {
    let list = slots
        .iter()
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "Slot(s) {list} are above limits.total but may still hold something. The \
         supervisor does not follow or count them. Raise limits.total again, or free each one \
         with tether-fleet worker recover."
    )
}

pub fn save_slot(file: &WorkersFile, slot: u8, record: &SlotRecord) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(record).map_err(|_| "Cannot encode a slot record.")?;
    store::write_private(&paths::slot_record(file, slot), &bytes)
}

/// Both locks a supervisor holds: one per pool and one per state folder.
pub fn take_locks(file: &WorkersFile) -> Result<Option<(DirLock, DirLock)>, String> {
    store::ensure_dir(&paths::supervisor_lock(file))?;
    let Some(pool) = DirLock::try_take(&paths::supervisor_lock(file))? else {
        return Ok(None);
    };
    let Some(state) = DirLock::try_take(&file.state)? else {
        return Ok(None);
    };
    Ok(Some((pool, state)))
}

/// `take_locks`, tried for a second: a `worker status` reader probes the lock for a moment.
pub fn take_locks_patiently(file: &WorkersFile) -> Result<Option<(DirLock, DirLock)>, String> {
    for attempt in 0..10 {
        if let Some(locks) = take_locks(file)? {
            return Ok(Some(locks));
        }
        if attempt < 9 {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(None)
}

/// How long `worker empty` waits for a running supervisor to pick up its request. An older
/// request is never carried out: it may come from an `empty` that ended long ago.
pub const EMPTY_REQUEST_MS: u64 = 30_000;

/// True when a supervisor holds this pool. A shared probe, so readers never block each other.
pub fn supervisor_running(file: &WorkersFile) -> bool {
    let lock = paths::supervisor_lock(file);
    lock.is_dir() && DirLock::held_by_writer(&lock).unwrap_or(true)
}

fn state_locked(file: &WorkersFile, slot: u8) -> bool {
    let state = file.daemon_state(slot);
    state.exists() && DirLock::held(&state).unwrap_or(true)
}

/// True when anything may run on the slot: the worker this record names, or any process that
/// holds the slot's state lock.
pub fn worker_running(file: &WorkersFile, slot: u8, record: Option<&SlotRecord>) -> bool {
    // The process first: probing the lock of a worker that starts could get in its way.
    record.and_then(child::worker).is_some() || state_locked(file, slot)
}

/// Free pool slots: no occupancy record and no preparation folder. Started workers do not use
/// slots kept for on-demand use, and a slot kept for one platform counts for that one only.
fn pool_room(file: &WorkersFile) -> PoolRooms {
    let mut rooms = PoolRooms::default();
    for number in 1..=marker::POOL_SLOTS {
        let dir = file.pool.join(number.to_string());
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut taken = false;
        let mut on_demand = false;
        let (mut ios_only, mut android_only) = (false, false);
        for entry in entries.take(64).flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            taken |= name == marker::OCCUPIED || name.starts_with(marker::PREPARING);
            on_demand |= name == marker::ON_DEMAND;
            ios_only |= name == marker::IOS_ONLY;
            android_only |= name == marker::ANDROID_ONLY;
        }
        if !taken {
            for (room, other_only) in [
                (&mut rooms.ios, android_only),
                (&mut rooms.android, ios_only),
                (&mut rooms.either, false),
            ] {
                if !other_only {
                    room.any += 1;
                    room.started += usize::from(!on_demand);
                }
            }
        }
    }
    rooms
}

impl Supervisor {
    pub fn start(path: &Path, json: bool) -> Result<Self, String> {
        let mut file = WorkersFile::load(path)?;
        file.resolve(host::installed, true)?;
        let timing = file.timing()?;
        let (platforms, baselines) = baselines(&file)?;
        named::note(path, &file)?;
        for dir in [&file.state, &file.state.join("slots")] {
            store::ensure_dir(dir)?;
        }
        let Some(locks) = take_locks_patiently(&file)? else {
            return Err("Another supervisor runs for this pool or state folder.".into());
        };
        // A request that an earlier `worker empty` left behind is not this supervisor's to carry
        // out: it would end the leases of workers it is about to follow.
        let _ = std::fs::remove_file(paths::empty_request(&file));
        // Nor is the previous supervisor's status this one's: until the first pass `status`
        // reads the slot records.
        let _ = std::fs::remove_file(paths::status(&file));
        let total = file.limits.total;
        let mut supervisor = Self {
            path: path.to_owned(),
            stamp: stamp(path),
            file_problem: None,
            file_read: now_ms(),
            timing,
            platforms,
            baselines,
            stale: BTreeMap::new(),
            stale_read: 0,
            asking: None,
            slots: Vec::new(),
            saved: Vec::new(),
            slot_locks: Vec::new(),
            processes: Vec::new(),
            readers: Vec::new(),
            abandoned: Vec::new(),
            saves: Vec::new(),
            removing: Removing::default(),
            updating: Updating::new(&file),
            learning: Learning::load(paths::kinds(&file), &file),
            targets: BTreeMap::new(),
            learned: Learned::load(&paths::learned(&file)),
            learned_dirty: false,
            last_spawn: None,
            // Startup counts as a long normal period: only a low reading makes filling wait.
            normal_since: Some(0),
            readings: Readings::default(),
            draining_since: None,
            at_once: false,
            emptying: None,
            signals_seen: 0,
            last_decision: ("starting", None),
            boot: host::boot_session(),
            status_written: (Vec::new(), 0),
            teller: tell::Teller::new(&file),
            told: Told::load(&paths::told(&file)),
            shortfalls: Shortfalls::default(),
            watch: foreign::Watch::default(),
            looking: None,
            looked: 0,
            settled: Settled::default(),
            json,
            file,
            _locks: locks,
        };
        supervisor.note_place();
        let beyond = slots_beyond_total(&supervisor.file);
        if !beyond.is_empty() {
            supervisor.say(
                "slots_beyond_total",
                &beyond_total_sentence(&beyond),
                json!({"slots": beyond}),
            );
        }
        let gone = foreign::let_go(&mut supervisor.told.foreign, total, now_ms());
        if !gone.is_empty() {
            for event in gone {
                supervisor.teller.tell(event);
            }
            supervisor.save_told();
        }
        for slot in 1..=total {
            store::ensure_dir(&supervisor.file.slot_dir(slot))?;
            // A recovery can finish while we start. Only a record read after acquiring
            // the slot can authorize adoption. Reclaim reads again if the lock is busy.
            let lock = DirLock::try_take(&supervisor.file.slot_dir(slot))?;
            let record = load_slot(&supervisor.file, slot);
            // A parked slot stays with whoever recovers it; a slot someone else locks is away.
            let lock = lock.filter(|_| record.state != State::Parked);
            supervisor
                .saved
                .push(serde_json::to_vec_pretty(&record).unwrap_or_default());
            supervisor.readers.push(Reader {
                offset: record.offset,
                skipping: false,
            });
            if record.reason.as_deref() == Some(RECORD_DAMAGED) {
                supervisor.say(
                    "slot_parked",
                    &format!(
                        "Slot {slot}'s record is damaged, so the slot is parked. Inspect it with tether-fleet worker recover."
                    ),
                    json!({"slot": slot, "reason": RECORD_DAMAGED}),
                );
            }
            supervisor.slots.push(record);
            supervisor.slot_locks.push(lock);
            supervisor.processes.push(Process::None);
            supervisor.abandoned.push(false);
            supervisor.saves.push(None);
        }
        supervisor.sync_targets();
        // Before the first pass, or it would give the devices of learned kinds back.
        supervisor.add_learned();
        // Recovery after a restart can take a while; a SIGTERM during it already counts and the
        // loop drains as soon as it begins.
        install_signals();
        let now = now_ms();
        for index in 0..supervisor.slots.len() {
            if supervisor.slot_locks[index].is_some() {
                supervisor.adopt(index, now);
            }
        }
        let Settled {
            repaired, failed, ..
        } = supervisor.settled;
        if repaired + failed > 0 {
            let kept = supervisor.running();
            let swept = tell::swept(now_ms(), "start", repaired, failed, kept);
            supervisor.teller.tell(swept);
        }
        supervisor.reconciled("start");
        supervisor.teller.pass_on();
        Ok(supervisor)
    }

    /// How many slots have a worker this supervisor follows.
    fn running(&self) -> usize {
        self.processes
            .iter()
            .filter(|process| !matches!(process, Process::None))
            .count()
    }

    /// Tells how the records and what runs were brought together, and starts counting again.
    fn reconciled(&mut self, reason: &str) {
        let settled = std::mem::take(&mut self.settled);
        let left = self
            .slots
            .iter()
            .filter(|slot| matches!(slot.state, State::Parked | State::Unknown))
            .count()
            + slots_beyond_total(&self.file).len();
        let counts = [
            ("kept", self.running()),
            ("retired", settled.retired),
            ("repaired", settled.repaired),
            ("left", left),
        ];
        let kind = HostEventKind::Reconciled;
        self.teller
            .tell(tell::counted(kind, now_ms(), reason, &counts));
    }

    /// Puts the targets of the learned kinds behind the file's own, in place of what was there.
    fn add_learned(&mut self) {
        let own = (self.file.targets.iter()).filter(|target| !target.learned);
        let own = own.count();
        self.file.targets.truncate(own);
        self.platforms.truncate(own);
        for (target, platform) in self.learning.targets(&self.file, &self.baselines) {
            self.file.targets.push(target);
            self.platforms.push(Some(platform));
        }
        self.sync_targets();
    }

    fn sync_targets(&mut self) {
        let ids = self
            .file
            .targets
            .iter()
            .map(|t| t.id().to_owned())
            .collect::<Vec<_>>();
        self.targets.retain(|id, _| ids.contains(id));
        for id in ids {
            self.targets.entry(id).or_default();
        }
    }

    fn say(&self, event: &str, message: &str, fields: Value) {
        if self.json {
            let mut line = json!({"event": event, "message": message});
            if let (Value::Object(line), Value::Object(fields)) = (&mut line, fields) {
                line.extend(fields);
            }
            // One write, so whoever follows the log never reads half an event.
            let _ = std::io::stderr().write_all(format!("{line}\n").as_bytes());
        } else {
            eprintln!("{message}");
        }
    }

    /// Settles one slot this supervisor just took: follows a worker that a previous supervisor
    /// started, recovers one from before a restart, and ends one that stopped unwatched.
    fn adopt(&mut self, index: usize, now: u64) {
        let slot = index as u8 + 1;
        let record = &self.slots[index];
        if !record.state.busy() || record.state == State::Parked {
            if record.state == State::Free {
                self.can_use(index, now);
            }
            return;
        }
        if record.state == State::Unknown && record.pid.is_none() {
            return;
        }
        let restarted =
            matches!((&record.boot, &self.boot), (Some(then), Some(now)) if then != now);
        if restarted {
            self.recover_after_restart(index, now);
            return;
        }
        if record.pid.is_none() {
            // Written before a start whose process id never reached the record: something may
            // run there that this supervisor cannot follow. Settle it once nothing runs.
            self.slots[index].set(State::Unknown, now, Some("worker_unknown"));
        } else if child::worker(record).is_some() {
            self.processes[index] = Process::Followed;
            self.say(
                "following",
                &format!("Following the worker on slot {slot}."),
                json!({"slot": slot}),
            );
        } else {
            self.settle(index, now);
            if self.slots[index].state == State::Free {
                self.settled.retired += 1;
            }
        }
    }

    /// A worker this supervisor did not start is gone. Its log and the pool say how the slot
    /// ends, unless another process still holds the slot's state: then nobody may touch it yet.
    fn settle(&mut self, index: usize, now: u64) {
        let slot = index as u8 + 1;
        if !state_locked(&self.file, slot) {
            self.end(index, None, now);
            return;
        }
        self.processes[index] = Process::None;
        let record = &mut self.slots[index];
        record.pid = None;
        record.set(State::Unknown, now, Some("state_in_use"));
        self.say(
            "state_in_use",
            &format!(
                "Slot {slot}: its worker is gone, but another process still holds its state. It is settled once that ends."
            ),
            json!({"slot": slot}),
        );
    }

    /// Signals the worker on one slot: a child of this supervisor, or a followed process that
    /// is still that worker. False when there is none.
    fn signal(&self, index: usize, signal: Signal) -> bool {
        let pid = match &self.processes[index] {
            Process::None => None,
            // Not reaped yet, so the number is still this child's.
            Process::Owned(process) => Some(process.id() as i32),
            Process::Followed => child::worker(&self.slots[index]),
        };
        pid.is_some_and(|pid| child::signal(pid, signal))
    }

    /// The machine restarted since this slot's worker started, so nothing of that generation runs.
    /// The same checked steps as `worker recover` remove exactly the one logged device; anything
    /// unexpected parks the slot. No process id from the old boot session is ever signalled.
    fn recover_after_restart(&mut self, index: usize, now: u64) {
        let slot = index as u8 + 1;
        let record = self.slots[index].clone();
        if let Some((request, outcome)) = saving::without_sealing(&self.file, slot) {
            self.tell_save(index, now, &request, &outcome);
            saving::forget(&self.file, slot);
        }
        match recover::after_restart(&self.file, slot, &record, &recover::System) {
            Ok(device) => {
                let record = &mut self.slots[index];
                record.pid = None;
                record.set(State::Free, now, Some("recovered_after_restart"));
                let recovered = HostEvent {
                    device,
                    ..tell::on_slot(HostEventKind::Recovered, now_ms(), slot, record)
                };
                self.settled.repaired += 1;
                self.teller.tell(recovered);
                self.say(
                    "recovered_after_restart",
                    &format!(
                        "Slot {slot}: this machine restarted; removed what its worker left. It is free."
                    ),
                    json!({"slot": slot}),
                );
            }
            Err(error) => {
                // Recovery errors are fixed sentences without paths or names.
                self.say(
                    "restart_recovery_failed",
                    &format!("Slot {slot}: {error}"),
                    json!({"slot": slot}),
                );
                let record = &mut self.slots[index];
                record.pid = None;
                record.set(State::Parked, now, Some("restart_needs_inspection"));
                let failed = tell::on_slot(HostEventKind::RecoveryFailed, now_ms(), slot, record);
                self.settled.failed += 1;
                self.teller.tell(failed);
                self.park(index);
            }
        }
    }

    /// Saves a parked slot's record and lets go of the slot for `worker recover`.
    fn park(&mut self, index: usize) {
        let slot = index as u8 + 1;
        let reason = self.slots[index].reason.clone().unwrap_or_default();
        if self.persist_slot(index).is_err() {
            self.say(
                "record_unsaved",
                "Could not save a parked slot's record; status may show it as before.",
                json!({"slot": slot}),
            );
        }
        self.slot_locks[index] = None;
        self.say(
            "slot_parked",
            &format!(
                "Slot {slot} is parked ({reason}). Inspect it with tether-fleet worker recover."
            ),
            json!({"slot": slot, "reason": reason}),
        );
    }

    pub fn run(mut self) -> Result<i32, String> {
        install_signals();
        self.say(
            "supervising",
            "Supervising workers. Stop with SIGTERM to drain.",
            json!({"slots": self.slots.len()}),
        );
        loop {
            let now = now_ms();
            self.watch_signals(now);
            self.watch_file(now);
            self.watch_kinds(now);
            self.watch_stale(now);
            self.watch_empty_request(now);
            self.watch_removals();
            self.watch_updates();
            self.reclaim(now);
            for index in 0..self.slots.len() {
                self.read(index, now, false);
                self.reap(index, now);
                self.finish_save(index, now);
            }
            self.look(now);
            if let Some(began) = self.draining_since {
                let grace = if self.at_once {
                    0
                } else {
                    self.timing.drain_grace.as_millis() as u64
                };
                self.stop_slots(now, began, grace, None);
                self.recheck_unknown(now);
                self.last_decision = ("draining", None);
                self.short(&[], now);
                if self.drained(now) {
                    self.persist();
                    self.write_status(now, true);
                    self.removing.finish();
                    self.updating.finish();
                    return Ok(self.finish_drain());
                }
            } else {
                if let Some((began, only)) = self.emptying {
                    self.stop_slots(now, began, 0, Some(only));
                    if !paths::pool_draining(&self.file) {
                        self.emptying = None;
                    }
                }
                self.recheck_unknown(now);
                self.fill(now);
            }
            self.persist();
            self.write_status(now, false);
            for _ in 0..10 {
                if SIGNALS.load(Ordering::SeqCst) != self.signals_seen {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    /// Compares the devices of the pool, and which of them run, with the records, and tells what
    /// somebody else did. The listing runs beside the supervisor, one at a time; nothing waits
    /// for it, and nothing is ever stopped, deleted or taken over because of it.
    fn look(&mut self, now: u64) {
        let Some(done) = self.looking.take_if(|looking| looking.sight.is_finished()) else {
            if self.looking.is_none() && now.abs_diff(self.looked) >= LOOK_EVERY_MS {
                self.looked = now;
                let file = self.file.clone();
                let slots = (1..=self.slots.len() as u8).collect::<Vec<_>>();
                self.looking = Some(Looking {
                    records: self.slots.clone(),
                    sight: std::thread::spawn(move || {
                        foreign::look(&file, &slots, &recover::System)
                    }),
                });
            }
            return;
        };
        let Ok(Some(sight)) = done.sight.join() else {
            return;
        };
        let mut changed = false;
        for (index, then) in done.records.iter().enumerate() {
            let slot = index as u8 + 1;
            let told = self.told.foreign.entry(slot).or_default();
            let records = (then, &self.slots[index]);
            for event in self.watch.slot(slot, records, &sight, told, now) {
                changed = true;
                if event.event != HostEventKind::DeviceForeignEnded {
                    let what = match event.reason.as_deref() {
                        Some("running") => "its device runs, and no worker started it",
                        Some("stopped") => "its device stopped, and no worker stopped it",
                        Some("missing") => "its device is gone, and no worker removed it",
                        _ => "a device is there that its record does not name",
                    };
                    self.say(
                        "device_foreign",
                        &format!(
                            "Slot {slot}: {what}. Nothing was changed; tether-fleet doctor workers \
                             says what to do."
                        ),
                        json!({"slot": slot, "reason": event.reason.clone()}),
                    );
                }
                self.teller.tell(event);
            }
        }
        self.told.foreign.retain(|_, found| !found.is_empty());
        if changed {
            self.save_told();
        }
    }

    /// Tells which targets have been below their number of started devices for too long.
    fn short(&mut self, levels: &[Level], now: u64) {
        let events = self.shortfalls.pass(levels, &mut self.told.targets, now);
        if events.is_empty() {
            return;
        }
        for event in events {
            self.teller.tell(event);
        }
        self.save_told();
    }

    /// Without the file a new supervisor may tell the same once more, which harms nobody.
    fn save_told(&self) {
        let _ = self.told.save(&paths::told(&self.file));
    }

    fn watch_signals(&mut self, now: u64) {
        let count = SIGNALS.load(Ordering::SeqCst);
        if count == self.signals_seen {
            return;
        }
        self.signals_seen = count;
        if self.draining_since.is_none() {
            self.draining_since = Some(now);
            self.at_once = updating::at_once();
            self.say(
                "draining",
                "Draining: no new devices; unused devices retire; held devices finish first.",
                json!({}),
            );
        } else {
            self.say(
                "draining",
                "Already draining. Cleanup continues; it is not skipped.",
                json!({}),
            );
        }
    }

    fn note_place(&mut self) {
        if !host::note_place(&self.file) {
            self.say(
                "components_unaware",
                "Cannot write Tether's private component records. tether-fleet component remove \
                 sees only running devices of this pool.",
                json!({}),
            );
        }
    }

    /// Reads the workers file when it changed. One refused as invalid is read again every few
    /// seconds, because creating a baseline it names repairs it without changing the file.
    fn watch_file(&mut self, now: u64) {
        let current = stamp(&self.path);
        let changed = current != self.stamp;
        let again = self.file_problem == Some(FILE_INVALID)
            && now.abs_diff(self.file_read) >= file_again_ms();
        if !changed && !again {
            return;
        }
        self.stamp = current;
        self.file_read = now;
        let next = WorkersFile::load(&self.path).and_then(|mut next| {
            // Only the pool this supervisor holds may get an automatic recipe.
            if next.pool == self.file.pool {
                next.resolve(host::installed, true)?;
            }
            Ok(next)
        });
        match next {
            Ok(next)
                if next.hub == self.file.hub
                    && next.pool == self.file.pool
                    && next.state == self.file.state
                    && next.tokens == self.file.tokens
                    && next.daemon == self.file.daemon
                    && next.limits.total == self.file.limits.total =>
            {
                match (next.timing(), baselines(&next)) {
                    (Ok(timing), Ok((platforms, baselines))) => {
                        self.file = next;
                        self.timing = timing;
                        self.platforms = platforms;
                        self.baselines = baselines;
                        self.stale_read = 0;
                        self.add_learned();
                        self.file_problem = None;
                        self.note_place();
                        // A changed file is a new start for targets stopped after failures.
                        for state in self.targets.values_mut() {
                            state.resume();
                        }
                        self.say("file_reloaded", "Read the changed workers file.", json!({}));
                    }
                    _ => self.refuse_file(FILE_INVALID, changed),
                }
            }
            Ok(_) => self.refuse_file("file_needs_restart", changed),
            Err(_) => self.refuse_file(FILE_INVALID, changed),
        }
    }

    /// Carries out what an administrator of the hub asked for. Not while the workers file on the
    /// disk is refused: it may no longer allow it.
    fn watch_removals(&mut self) {
        if self.file_problem.is_none()
            && let Some(sentence) = self.removing.pass(&self.file)
        {
            self.say("removals_refused", sentence, json!({}));
        }
    }

    /// Has this machine updated when an administrator of the hub asked for it. Without a workers
    /// file that can be read nothing says that it is allowed.
    fn watch_updates(&mut self) {
        let allowed = self.file_problem.is_none() && self.file.hub_updates;
        for (event, message, fields) in self.updating.pass(allowed, self.draining_since.is_some()) {
            self.say(event, &message, fields);
        }
    }

    /// Follows what bookings asked the hub for in vain: drops kinds nobody uses, and asks what is
    /// installed when there may be one to learn. Not while the workers file on the disk is
    /// refused: it may no longer allow it.
    fn watch_kinds(&mut self, now: u64) {
        if self.file_problem.is_some() {
            return;
        }
        let (gone, refused) = self.learning.follow(&self.file);
        if let Some(sentence) = refused {
            self.say("kinds_refused", sentence, json!({}));
        }
        let held = (self.slots.iter())
            .filter(|slot| slot.state == State::Held)
            .filter_map(|slot| slot.baseline.as_deref());
        self.learning.used(held, now);
        let dropped = self.learning.drop_unused(now);
        if gone || !dropped.is_empty() {
            self.add_learned();
        }
        self.say_kinds(dropped);
        if self.learning.news(&self.file) {
            self.stale_read = 0;
        }
    }

    fn say_kinds(&self, said: Vec<Said>) {
        for one in said {
            self.say(one.event, &one.message, json!({"kind": one.kind}));
        }
    }

    /// Compares the targets' baselines with what is installed, at the start, after a change of
    /// the file or a new kind to learn and every hour, and says what is new. A stale baseline is
    /// never repaired here. The workers do not wait for the answer.
    fn watch_stale(&mut self, now: u64) {
        let Some(asking) = self.asking.take_if(|asking| asking.is_finished()) else {
            let due = self.stale_read == 0 || now.saturating_sub(self.stale_read) >= STALE_EVERY_MS;
            if due && self.asking.is_none() {
                self.stale_read = now;
                self.asking = Some(std::thread::spawn(host::installed));
            }
            return;
        };
        let Ok(installed) = asking.join() else {
            return;
        };
        if self.file_problem.is_none() {
            let learned = (self.learning).learn(&self.file, &self.baselines, &installed, now);
            self.add_learned();
            self.say_kinds(learned);
        }
        let held = (self.baselines.iter())
            .chain(self.learning.baselines())
            .map(|one| &one.baseline);
        let found = stale(&self.file, held, &installed);
        for (id, reason) in &found {
            if self.stale.get(id) != Some(reason) {
                self.say(
                    "baseline_stale",
                    &format!("{id} is stale. {}", reason.sentence()),
                    json!({"baseline": id, "reason": reason.as_str()}),
                );
            }
        }
        self.stale = found;
    }

    /// Says why once for each change of the file, not again for each time it is read.
    fn refuse_file(&mut self, reason: &'static str, changed: bool) {
        if self.file_problem.replace(reason) == Some(reason) && !changed {
            return;
        }
        let message = if reason == "file_needs_restart" {
            "The workers file changed its hub, folders or total. No new devices until the supervisor restarts."
        } else {
            "The workers file is no longer valid or private, or a baseline it names is missing. No new devices until it is fixed; tether-fleet worker check says what is wrong."
        };
        self.say(reason, message, json!({}));
    }

    /// Picks up a request from `worker empty --apply`: end the leases on these slots now.
    fn watch_empty_request(&mut self, now: u64) {
        let path = paths::empty_request(&self.file);
        let Ok(Some(bytes)) = store::read_private(&path, 4096) else {
            return;
        };
        let _ = std::fs::remove_file(&path);
        let request = serde_json::from_slice::<EmptyRequest>(&bytes)
            .ok()
            .filter(|request| request.version == 1);
        let Some(request) = request else {
            self.say(
                "empty_request_unreadable",
                "Ignored an unreadable request from worker empty. Run it again.",
                json!({}),
            );
            return;
        };
        // Only a fresh request, and only while the pool is closed, as `empty --apply` leaves it.
        if now.saturating_sub(request.written) > EMPTY_REQUEST_MS
            || request.written > now + EMPTY_REQUEST_MS
            || !paths::pool_draining(&self.file)
        {
            self.say(
                "empty_request_ignored",
                "Ignored an old request from worker empty, or one for a pool that is open again.",
                json!({}),
            );
            return;
        }
        let only = match self.emptying {
            Some((_, earlier)) if earlier != request.platform => None,
            _ => request.platform,
        };
        let began = self.emptying.map_or(now, |(began, _)| began);
        self.emptying = Some((began, only));
        self.say(
            "emptying",
            "Emptying the pool: ending leases now, no new devices.",
            json!({}),
        );
    }

    /// Takes back slots it let go of, once their record says free and nobody holds them.
    fn reclaim(&mut self, now: u64) {
        for index in 0..self.slots.len() {
            if self.slot_locks[index].is_some() {
                continue;
            }
            let slot = index as u8 + 1;
            let record = load_slot(&self.file, slot);
            if record.state == State::Parked {
                self.slots[index] = record;
                continue;
            }
            let Ok(Some(lock)) = DirLock::try_take(&self.file.slot_dir(slot)) else {
                continue;
            };
            // Read again under the lock: only this version counts.
            let record = load_slot(&self.file, slot);
            if record.state == State::Parked {
                continue;
            }
            self.saved[index] = serde_json::to_vec_pretty(&record).unwrap_or_default();
            self.readers[index] = Reader {
                offset: record.offset,
                skipping: false,
            };
            self.slots[index] = record;
            self.slot_locks[index] = Some(lock);
            self.say(
                "slot_returned",
                &format!("Slot {slot} is back in use."),
                json!({"slot": slot}),
            );
            if self.slots[index].state == State::Free {
                self.settled.repaired += 1;
            }
            self.adopt(index, now);
        }
    }

    fn read(&mut self, index: usize, now: u64, stopped: bool) {
        if matches!(self.processes[index], Process::None) {
            return;
        }
        let slot = index as u8 + 1;
        child::bound_errors(&self.file, slot);
        let path = child::current_log(&self.file, slot);
        let mut lines = Vec::new();
        let reader = &mut self.readers[index];
        let collect = |line: Option<&[u8]>| lines.push(line.map(<[u8]>::to_vec));
        let result = if stopped {
            reader.scan(&path, collect).map(drop)
        } else {
            reader.read(&path, collect)
        };
        if result.is_err() {
            return;
        }
        self.slots[index].offset = self.readers[index].offset;
        for line in lines {
            let record = &mut self.slots[index];
            let refused = record.refused.clone();
            let note = match line {
                Some(line) => record.apply(&line, now),
                None => {
                    record.seen.garbage = record.seen.garbage.saturating_add(1);
                    None
                }
            };
            for event in tell::refusals(refused.as_deref(), now, slot, record) {
                self.teller.tell(event);
            }
            let Some(baseline) = record.baseline.clone() else {
                continue;
            };
            match note {
                Some(Note::Claimed) => {
                    let waited = !self.slots[index].warm;
                    if waited && self.keeps_started(&baseline, now) {
                        self.learned.record_missed(&baseline, now);
                    }
                    let held = self
                        .slots
                        .iter()
                        .filter(|slot| {
                            slot.state == State::Held && slot.baseline.as_deref() == Some(&baseline)
                        })
                        .count();
                    self.learned
                        .record_grant(&baseline, now, held.min(255) as u8);
                    self.learned_dirty = true;
                    if let Some(target) = self.targets.get_mut(&baseline) {
                        target.succeeded();
                        target.idle_cooled = 0;
                    }
                }
                Some(Note::Took(phase, ms)) => {
                    self.learned.record_time(&baseline, phase, ms);
                    self.learned_dirty = true;
                }
                Some(Note::SandboxChecked(at)) => self.report_sandbox(index, now, at),
                Some(Note::Hub(link)) => self.say_hub(index, link),
                None => {}
            }
        }
    }

    /// Whether the target of `baseline` wants a started device now, whatever it has.
    fn keeps_started(&self, baseline: &str, now: u64) -> bool {
        self.file
            .targets
            .iter()
            .find(|target| target.id() == baseline)
            .is_some_and(|target| match target.started() {
                Started::Count(goal) => goal > 0,
                Started::Learn { most } => {
                    let after = self.file.limits.learn_after;
                    self.learned.estimate(baseline, most, after, now).count > 0
                }
            })
    }

    /// Says when a worker's device cannot be booked because of the hub, and when that ends.
    fn say_hub(&self, index: usize, link: HubLink) {
        let slot = index + 1;
        let (event, message) = match link {
            HubLink::Refused => (
                "hub_refused",
                format!(
                    "Slot {slot}: the hub refused this worker, so nobody can book its device. \
                     Check the token in the slot's file; the worker asks the hub again."
                ),
            ),
            HubLink::Failed => (
                "hub_failed",
                format!(
                    "Slot {slot}: the worker cannot join the hub, so nobody can book its device."
                ),
            ),
            HubLink::Reconnecting => (
                "hub_reconnecting",
                format!("Slot {slot}: the worker lost the hub and tries again."),
            ),
            HubLink::Connected => (
                "hub_connected",
                format!("Slot {slot}: the worker joined the hub."),
            ),
            HubLink::Connecting => return,
        };
        self.say(event, &message, json!({"slot": slot}));
    }

    fn reap(&mut self, index: usize, now: u64) {
        let exit = match &mut self.processes[index] {
            Process::None => return,
            Process::Owned(child) => match child.try_wait() {
                Ok(Some(status)) => {
                    use std::os::unix::process::ExitStatusExt;
                    Some(
                        status
                            .code()
                            .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)),
                    )
                }
                Ok(None) => return,
                Err(_) => None,
            },
            Process::Followed => {
                if child::worker(&self.slots[index]).is_none() {
                    // Read what the worker wrote last before deciding.
                    self.read(index, now, true);
                    self.settle(index, now);
                }
                return;
            }
        };
        // Read what the worker wrote last before deciding.
        self.read(index, now, true);
        self.end(index, exit, now);
    }

    fn end(&mut self, index: usize, exit: Option<i32>, now: u64) {
        let slot = index as u8 + 1;
        self.processes[index] = Process::None;
        self.abandoned[index] = false;
        // Catch up on a log the worker kept writing while nobody read it.
        let path = child::current_log(&self.file, slot);
        let mut lines = Vec::new();
        let inspected = self.readers[index]
            .scan(&path, |line| lines.push(line.map(<[u8]>::to_vec)))
            .unwrap_or(false);
        for line in lines.into_iter().flatten() {
            if let Some(Note::SandboxChecked(at)) = self.slots[index].apply(&line, now) {
                self.report_sandbox(index, now, at);
            }
        }
        self.slots[index].offset = self.readers[index].offset;
        let marker_left = marker::left_for_state(
            &self.file.pool,
            &self.file.daemon_state(slot),
            self.slots[index].pool_slot.as_deref(),
        );
        if self.begin_save(index, marker_left, now) {
            return;
        }
        let record = &mut self.slots[index];
        // A clean exit or a stopped event alone can only free a slot if we
        // could check that no reservation was logged. Preserve a retirement
        // already read from a trusted log, subject to the normal marker check.
        if !inspected && !record.seen.retired && !marker_left {
            record.seen.unconfirmed = true;
        }
        let stop_requested = record.release_at.is_some() || record.term_at.is_some();
        let warm = record.warm;
        let was_ready = record.seen.started;
        let baseline = record.baseline.clone();
        let outcome = record.finish(exit, marker_left, stop_requested, now);
        let mut stopped_target = None;
        let target = baseline.as_ref().and_then(|id| self.targets.get_mut(id));
        match outcome {
            Outcome::Freed {
                failed,
                crashed,
                idle,
                ..
            } => {
                if let Some(target) = target {
                    if failed || crashed {
                        if target.failed(now) {
                            stopped_target = baseline.clone();
                        }
                    } else {
                        if was_ready {
                            // A device that was ready and ended normally: not a failure in a row.
                            target.succeeded();
                        }
                        if idle && warm {
                            target.idle_cooled = target.idle_cooled.saturating_add(1).min(16);
                        }
                    }
                }
                let reason = if crashed {
                    "worker_crashed"
                } else if failed {
                    "worker_failed"
                } else {
                    "retired"
                };
                self.say(
                    "slot_free",
                    &format!("Slot {slot} is free."),
                    json!({"slot": slot, "reason": reason}),
                );
            }
            Outcome::Parked(_) => {
                if let Some(target) = target
                    && target.failed(now)
                {
                    stopped_target = baseline.clone();
                }
                self.park(index);
            }
        }
        if let Some(id) = stopped_target {
            self.say(
                "target_stopped",
                &format!("{id} failed three times in a row. No new devices for it until the workers file changes or the supervisor restarts."),
                json!({"baseline": id}),
            );
        }
    }

    /// Report the check when its event arrives. Waiting for the worker to finish retiring
    /// could put an old failure after a later pass on another slot of the same target.
    fn report_sandbox(&mut self, index: usize, now: u64, reported: Option<u64>) {
        let record = &self.slots[index];
        let Some(id) = record.baseline.clone() else {
            return;
        };
        let Some(target) = self.targets.get_mut(&id) else {
            return;
        };
        if !target.accept_check(reported, record.sandbox.is_some()) {
            return;
        }
        let Some(reason) = record.sandbox.clone() else {
            return self.in_sandbox(&id, now);
        };
        if target.sandbox.as_ref() == Some(&reason) {
            return;
        }
        target.sandbox = Some(reason.clone());
        let kind = HostEventKind::SimulatorProblem;
        self.teller.tell(tell::on_target(kind, now, &id, &reason));
        self.say(
            "sandbox_failed",
            &format!("{id}: {}", sandbox::sentence(&reason)),
            json!({"slot": index + 1, "baseline": id, "reason": reason}),
        );
    }

    /// A simulator of this target explicitly passed the sandbox check for its boot.
    fn in_sandbox(&mut self, id: &str, now: u64) {
        if let Some(target) = self.targets.get_mut(id)
            && target.sandbox_passed()
        {
            let kind = HostEventKind::SimulatorRecovered;
            self.teller.tell(tell::on_target(kind, now, id, "sandbox"));
        }
    }

    /// Looks for a request to save the device of a slot whose worker is gone. True when the slot
    /// now waits for its device to be sealed or removed, which happens beside this loop. A worker
    /// that gave up and retired as after every hold only needs its reason told.
    fn begin_save(&mut self, index: usize, marker_left: bool, now: u64) -> bool {
        let slot = index as u8 + 1;
        let Some((request, verdict)) = saving::left(&self.file, slot) else {
            return false;
        };
        if let Verdict::Over(reason) = &verdict
            && self.slots[index].seen.retired
            && !marker_left
        {
            let outcome = Err(reason.clone());
            self.tell_save(index, now, &request, &outcome);
            saving::forget(&self.file, slot);
            return false;
        }
        let sealing = matches!(verdict, Verdict::Seal);
        let record = &mut self.slots[index];
        // The process number stays: a supervisor that starts again settles this slot by it.
        record.set(State::Retiring, now, Some(SAVING));
        let job = Job {
            file: self.file.clone(),
            slot,
            record: record.clone(),
            request,
            verdict,
        };
        let _ = self.persist_slot(index);
        if sealing {
            self.say(
                "baseline_saving",
                &format!("Slot {slot}: saving its device as {}.", job.request.name),
                json!({"slot": slot, "baseline": job.request.name}),
            );
        }
        self.saves[index] = Some(Saving::begin(job, recover::System));
        true
    }

    /// Settles a slot once its save ended: free when the device is gone, parked otherwise. The
    /// request goes last, so that a supervisor stopped in between tells the same end again.
    fn finish_save(&mut self, index: usize, now: u64) {
        let Some(saving) = self.saves[index].take_if(|saving| saving.is_finished()) else {
            return;
        };
        let slot = index as u8 + 1;
        let done = saving.end();
        self.tell_save(index, now, &done.request, &done.outcome);
        self.slots[index].pid = None;
        match done.removed {
            Ok(()) => {
                let record = &mut self.slots[index];
                record.set(State::Free, now, Some("retired"));
                let baseline = record.baseline.clone();
                if let Some(target) = baseline.and_then(|id| self.targets.get_mut(&id)) {
                    target.succeeded();
                }
                let _ = self.persist_slot(index);
                saving::forget(&self.file, slot);
                self.say(
                    "slot_free",
                    &format!("Slot {slot} is free."),
                    json!({"slot": slot, "reason": "retired"}),
                );
            }
            Err(error) => {
                // Recovery errors are fixed sentences without paths or names.
                self.say(
                    "save_cleanup_failed",
                    &format!("Slot {slot}: {error}"),
                    json!({"slot": slot}),
                );
                let record = &mut self.slots[index];
                record.set(State::Parked, now, Some("save_needs_inspection"));
                let failed = tell::on_slot(HostEventKind::RecoveryFailed, now, slot, record);
                self.teller.tell(failed);
                saving::forget(&self.file, slot);
                self.park(index);
            }
        }
    }

    /// Tells the hub, by way of the pool's events, and whoever reads the log how a save ended.
    fn tell_save(&mut self, index: usize, now: u64, request: &Request, outcome: &saving::Outcome) {
        let slot = index as u8 + 1;
        let event = saving::ended(now, slot, &self.slots[index], request, outcome);
        self.teller.tell(event);
        // At once: the request that could tell it again is about to go.
        self.teller.pass_on();
        let name = &request.name;
        match outcome {
            Ok(digest) => self.say(
                "baseline_saved",
                &format!("Slot {slot}: saved its device as {name}."),
                json!({"slot": slot, "baseline": name, "digest": digest}),
            ),
            Err(reason) => self.say(
                "baseline_save_failed",
                &format!("Slot {slot}: its device was not saved as {name} ({reason})."),
                json!({"slot": slot, "baseline": name, "reason": reason}),
            ),
        }
    }

    /// Settles a slot in `unknown` once nothing runs there: free when nothing at all was left,
    /// parked otherwise. Never by the events of an earlier generation.
    fn recheck_unknown(&mut self, now: u64) {
        for index in 0..self.slots.len() {
            let slot = index as u8 + 1;
            let record = &self.slots[index];
            if record.state != State::Unknown
                || self.slot_locks[index].is_none()
                || !matches!(self.processes[index], Process::None)
                || may_be_starting(record, self.draining_since.is_some(), now)
                || worker_running(&self.file, slot, None)
            {
                continue;
            }
            let marker_left = marker::left_for_state(
                &self.file.pool,
                &self.file.daemon_state(slot),
                self.slots[index].pool_slot.as_deref(),
            );
            if self.begin_save(index, marker_left, now) {
                continue;
            }
            let empty = !marker_left
                && match recover::check_empty(&self.file, slot, &recover::System) {
                    Some(empty) => empty,
                    None => continue,
                };
            if empty {
                let record = &mut self.slots[index];
                record.pid = None;
                record.set(State::Free, now, Some("nothing_left"));
                self.settled.repaired += 1;
            } else {
                let record = &mut self.slots[index];
                record.pid = None;
                record.set(State::Parked, now, Some("unknown_left_something"));
                self.settled.failed += 1;
                self.park(index);
            }
        }
        if self.settled.retired + self.settled.repaired + self.settled.failed > 0 {
            self.reconciled("repair");
        }
    }

    fn fill(&mut self, now: u64) {
        let pool_draining = paths::pool_draining(&self.file);
        self.readings = host::read(&self.file.state);
        match plan::low(&self.readings, &self.file) {
            Some(_) => self.normal_since = None,
            None if self.normal_since.is_none() => self.normal_since = Some(now),
            None => {}
        }
        let usable = (1..=self.slots.len() as u8)
            .map(|slot| {
                self.slot_locks[slot as usize - 1].is_some()
                    && child::token_present(&self.file, slot)
            })
            .collect::<Vec<_>>();
        let targets = self
            .file
            .targets
            .iter()
            .map(|target| self.targets.get(target.id()).cloned().unwrap_or_default())
            .collect::<Vec<_>>();
        let view = View {
            file: &self.file,
            platforms: &self.platforms,
            slots: &self.slots,
            targets: &targets,
            learned: &self.learned,
            readings: self.readings,
            now,
            fill_delay_ms: self.timing.fill_delay.as_millis() as u64,
            resume_after_ms: self.timing.resume_after.as_millis() as u64,
            last_spawn: self.last_spawn,
            normal_since: self.normal_since,
            draining: false,
            pool_draining,
            usable: &usable,
            blocked: self.file_problem,
            pool_room: pool_room(&self.file),
        };
        let decision = view.decide();
        // While the pool drains or is emptied nobody wants started devices.
        // Nor did anybody ask for a certain number of a learned kind.
        let levels = (0..self.file.targets.len())
            .filter(|&index| !pool_draining && !self.file.targets[index].learned)
            .map(|index| {
                let baseline = self.file.targets[index].id();
                let usual = |phase| self.learned.usual(baseline, phase).unwrap_or(0);
                let (goal, ready) = view.started_level(index);
                let last = match &decision {
                    Decision::Wait { why, .. } | Decision::Release { why, .. } => *why,
                    Decision::Spawn { .. } => "starting",
                };
                Level {
                    baseline: baseline.to_owned(),
                    goal,
                    ready,
                    usual: usual(Phase::Provisioning).saturating_add(usual(Phase::Starting)),
                    why: view.short_of(index, last),
                }
            })
            .collect::<Vec<_>>();
        self.short(&levels, now);
        match decision {
            Decision::Wait { why, until } => self.last_decision = (why, until),
            Decision::Release { slot, why } => {
                let index = slot as usize - 1;
                if self.signal(index, Signal::USR1) {
                    self.slots[index].release_at = Some(now);
                    self.say(
                        "releasing",
                        &format!("Giving back slot {slot}, which nobody uses ({why})."),
                        json!({"slot": slot, "reason": why}),
                    );
                }
                self.last_decision = (why, None);
            }
            Decision::Spawn { slot, target, warm } => self.spawn(slot, target, warm, now),
        }
    }

    /// A free or missing record alone cannot authorize starting over an earlier guest.
    fn can_use(&mut self, index: usize, now: u64) -> bool {
        let slot = index as u8 + 1;
        let empty = if worker_running(&self.file, slot, None) {
            None
        } else {
            recover::check_empty(&self.file, slot, &recover::System)
        };
        match empty {
            Some(true) => return true,
            None => self.slots[index].set(State::Unknown, now, Some("state_in_use")),
            Some(false) => {
                recover::park_unexplained(&mut self.slots[index], now);
                self.park(index);
            }
        }
        false
    }

    fn spawn(&mut self, slot: u8, target: usize, warm: bool, now: u64) {
        let index = slot as usize - 1;
        self.last_spawn = Some(now);
        if !self.can_use(index, now) {
            return;
        }
        let platform = self.platforms[target];
        let wanted = &self.file.targets[target];
        let recipe = wanted.recipe().into_owned();
        let id = wanted.id().to_owned();
        let creates = wanted.create.is_some();
        // The record comes first: a supervisor stopped right after the start still finds the
        // slot busy, and the worker's events tell `recover` which generation it was.
        self.slots[index].spawn(
            Start {
                id: &id,
                recipe: &recipe,
                platform,
                warm,
                creates,
                boot: self.boot.as_deref(),
            },
            now,
        );
        self.readers[index] = Reader {
            offset: 0,
            skipping: false,
        };
        let idle = self.timing.idle.as_secs();
        let arguments = child::arguments(
            &self.file,
            slot,
            &self.file.targets[target],
            platform,
            warm,
            idle,
        );
        let started = self
            .persist_slot(index)
            .and_then(|()| store::ensure_dir(&self.file.daemon_state(slot)).map(drop))
            // A request that is still here belongs to an earlier device of this slot.
            .map(|()| saving::forget(&self.file, slot))
            .and_then(|()| child::token(&self.file, slot))
            .and_then(|token| {
                child::spawn(
                    &self.file,
                    slot,
                    self.file.targets[target].source(),
                    &arguments,
                    &token,
                    self.slots[index].past_text().as_deref(),
                )
            });
        match started {
            Ok(process) => {
                self.slots[index].pid = Some(process.id() as i32);
                self.processes[index] = Process::Owned(process);
                self.last_decision = ("starting_worker", None);
                // Record the process before anything else can happen to this supervisor.
                let _ = self.persist_slot(index);
                self.say(
                    "spawned",
                    &format!(
                        "Starting a {} worker for {id} on slot {slot}.",
                        match (creates, warm) {
                            (true, _) => "waiting",
                            (false, true) => "started",
                            (false, false) => "ready",
                        }
                    ),
                    json!({"slot": slot, "baseline": id, "warm": warm}),
                );
            }
            Err(message) => {
                // Nothing started: the slot is free again.
                self.slots[index].set(State::Free, now, Some("start_failed"));
                let _ = self.persist_slot(index);
                let stopped = self
                    .targets
                    .get_mut(&id)
                    .is_some_and(|target| target.failed(now));
                self.last_decision = ("start_failed", None);
                self.say("start_failed", &message, json!({"slot": slot}));
                if stopped {
                    self.say(
                        "target_stopped",
                        &format!("{id} failed three times in a row. No new devices for it until the workers file changes or the supervisor restarts."),
                        json!({"baseline": id}),
                    );
                }
            }
        }
    }

    /// One step of a drain, or of an empty request for `only` (`Some(None)`: every platform).
    fn stop_slots(&mut self, now: u64, began: u64, grace: u64, only: Option<Option<Platform>>) {
        for index in 0..self.slots.len() {
            if matches!(self.processes[index], Process::None) || self.abandoned[index] {
                continue;
            }
            let record = &self.slots[index];
            if let Some(Some(platform)) = only
                && record.platform != Some(platform)
            {
                continue;
            }
            let slot = index as u8 + 1;
            match drain_step(record, began, grace, now) {
                DrainStep::Wait => {}
                DrainStep::Release => {
                    if self.signal(index, Signal::USR1) {
                        self.slots[index].release_at = Some(now);
                    }
                }
                DrainStep::Stop => {
                    // The time counts even when nothing took the signal, so a drain always ends.
                    self.signal(index, Signal::TERM);
                    self.slots[index].term_at = Some(now);
                }
                DrainStep::Abandon => {
                    self.abandoned[index] = true;
                    self.slots[index].reason = Some("still_running_after_drain".into());
                    self.say(
                        "still_running",
                        &format!("The worker on slot {slot} has not finished. Leaving it alone; it is reported as still running."),
                        json!({"slot": slot}),
                    );
                }
            }
        }
    }

    /// Nothing left to wait for: every worker has gone or was given up on, and no slot may
    /// still hide one that just started.
    fn drained(&self, now: u64) -> bool {
        (0..self.slots.len()).all(|i| match self.processes[i] {
            Process::None if self.saves[i].is_some() => false,
            Process::None => {
                self.slot_locks[i].is_none() || !may_be_starting(&self.slots[i], true, now)
            }
            _ => self.abandoned[i],
        })
    }

    fn finish_drain(&mut self) -> i32 {
        let parked = self
            .slots
            .iter()
            .filter(|s| s.state == State::Parked)
            .count();
        // Abandoned workers, and every slot that is neither free nor parked: `recheck_unknown`
        // settled the ones where nothing runs, so something not ours to stop still uses it.
        let running = (0..self.slots.len())
            .filter(|&i| {
                self.abandoned[i] || !matches!(self.slots[i].state, State::Free | State::Parked)
            })
            .count();
        let message = match (parked, running) {
            (0, 0) => "Drained. Every worker confirmed its retirement.".to_owned(),
            _ => format!(
                "Drained with {parked} parked slot(s) and {running} worker(s) still running. See tether-fleet worker status."
            ),
        };
        self.say(
            "drained",
            &message,
            json!({"parked": parked, "running": running}),
        );
        if parked + running == 0 {
            0
        } else {
            NOT_DRAINED
        }
    }

    fn persist_slot(&mut self, index: usize) -> Result<(), String> {
        // Never write a record of a slot this supervisor let go of.
        if self.slot_locks[index].is_none() {
            return Ok(());
        }
        let bytes = serde_json::to_vec_pretty(&self.slots[index]).unwrap_or_default();
        if bytes != self.saved[index] {
            save_slot(&self.file, index as u8 + 1, &self.slots[index])?;
            self.saved[index] = bytes;
        }
        Ok(())
    }

    fn persist(&mut self) {
        for index in 0..self.slots.len() {
            let _ = self.persist_slot(index);
        }
        // Last, so that no record of a slot waits for the hub's events.
        self.teller.pass_on();
        if self.learned_dirty {
            self.learned.prune(now_ms());
            if self.learned.save(&paths::learned(&self.file)).is_ok() {
                self.learned_dirty = false;
            }
        }
    }

    /// Rewrites the status file when anything but the time changed, and every 10 s.
    fn write_status(&mut self, now: u64, force: bool) {
        let mut status = super::status::build(super::status::Input {
            file: &self.file,
            platforms: &self.platforms,
            slots: &self.slots,
            targets: &self.targets,
            learned: &self.learned,
            kinds: self.learning.status(),
            stale: &self.stale,
            readings: Some(self.readings),
            running: true,
            draining: self.draining_since.is_some() || self.emptying.is_some(),
            decision: Some(self.last_decision),
            pid: Some(std::process::id()),
            now,
        });
        status["updated"] = Value::Null;
        let content = serde_json::to_vec(&status).unwrap_or_default();
        if !force
            && content == self.status_written.0
            && now.saturating_sub(self.status_written.1) < STATUS_EVERY_MS
        {
            return;
        }
        status["updated"] = json!(now);
        if let Ok(bytes) = serde_json::to_vec_pretty(&status)
            && store::write_private_report(&paths::status(&self.file), &bytes).is_ok()
        {
            self.status_written = (content, now);
        }
    }
}

/// Phases whose usual time is known, for the stalled check.
pub fn phase_of(record: &SlotRecord) -> Option<(Phase, u64)> {
    match record.state {
        State::Provisioning => Some((Phase::Provisioning, record.making_since()?)),
        State::Starting => Some((Phase::Starting, record.provisioned_at?)),
        // Sealing takes as long as the device is large.
        State::Retiring if record.reason.as_deref() == Some(SAVING) => None,
        State::Retiring => Some((Phase::Retiring, record.retiring_at?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // No process, signal handlers or host discovery. Exercise the supervisor's
    // normal final read and slot decision against a private, empty test pool.
    fn worker(root: &Path) -> Supervisor {
        let file: WorkersFile = serde_json::from_value(json!({
            "version":1, "hub":"http://127.0.0.1:9", "pool":root.join("pool"),
            "state":root.join("state"), "tokens":root.join("tokens"),
            "limits":{"total":1}, "targets":[]
        }))
        .unwrap();
        for dir in [
            &file.pool,
            &file.state,
            &file.state.join("slots"),
            &file.slot_dir(1),
            &file.daemon_state(1),
        ] {
            store::ensure_dir(dir).unwrap();
        }
        let locks = take_locks(&file).unwrap().unwrap();
        let mut record = SlotRecord::default();
        record.set(State::Provisioning, 1, None);
        Supervisor {
            path: root.join("workers.json"),
            stamp: None,
            file_problem: None,
            file_read: 0,
            timing: file.timing().unwrap(),
            platforms: Vec::new(),
            baselines: Vec::new(),
            stale: BTreeMap::new(),
            stale_read: 0,
            asking: None,
            slots: vec![record],
            saved: vec![Vec::new()],
            slot_locks: vec![DirLock::try_take(&file.slot_dir(1)).unwrap()],
            processes: vec![Process::None],
            readers: vec![Reader::top()],
            abandoned: vec![false],
            saves: vec![None],
            removing: Removing::default(),
            updating: Updating::new(&file),
            learning: Learning::load(paths::kinds(&file), &file),
            targets: BTreeMap::new(),
            learned: Learned::load(&paths::learned(&file)),
            learned_dirty: false,
            last_spawn: None,
            normal_since: Some(0),
            readings: Readings::default(),
            draining_since: None,
            at_once: false,
            emptying: None,
            signals_seen: 0,
            last_decision: ("starting", None),
            boot: None,
            status_written: (Vec::new(), 0),
            teller: tell::Teller::new(&file),
            told: Told::load(&paths::told(&file)),
            shortfalls: Shortfalls::default(),
            watch: foreign::Watch::default(),
            looking: None,
            looked: 0,
            settled: Settled::default(),
            json: false,
            file,
            _locks: locks,
        }
    }

    #[test]
    fn an_unreadable_final_log_does_not_prove_the_worker_exited_before_reserving() {
        for (case, expected) in [
            ("empty", State::Free),
            ("retired", State::Free),
            ("known", State::Free),
            ("linked", State::Parked),
            ("stopped", State::Parked),
            ("missing", State::Parked),
            ("oversized", State::Parked),
        ] {
            let root = tempfile::tempdir().unwrap();
            let mut supervisor = worker(root.path());
            let path = child::current_log(&supervisor.file, 1);
            let events = b"{\"event\":\"pool_reserved\"}\n{\"event\":\"retired\"}\n";
            if case != "missing" {
                store::write_private(&path, if case == "empty" { b"" } else { events }).unwrap();
            }
            match case {
                "linked" | "known" | "stopped" => {
                    if case == "known" {
                        let record = &mut supervisor.slots[0];
                        record.apply(br#"{"event":"pool_reserved"}"#, 2);
                        record.apply(br#"{"event":"retired"}"#, 3);
                        record.offset = events.len() as u64;
                        supervisor.readers[0].offset = record.offset;
                    }
                    supervisor.slots[0].seen.stopped = case == "stopped";
                    std::fs::hard_link(&path, root.path().join("other")).unwrap();
                }
                "oversized" => {
                    std::fs::OpenOptions::new()
                        .write(true)
                        .open(&path)
                        .unwrap()
                        .set_len(child::LOG_LIMIT + 1)
                        .unwrap();
                }
                _ => {}
            }
            let exit = (case != "stopped").then_some(0);
            supervisor.end(0, exit, 4);
            assert_eq!(supervisor.slots[0].state, expected, "{case}");
            if expected == State::Parked {
                assert_eq!(
                    load_slot(&supervisor.file, 1).state,
                    State::Parked,
                    "{case}"
                );
                assert!(supervisor.slot_locks[0].is_none(), "{case}");
            }
            if case == "oversized" {
                assert_eq!(std::fs::metadata(path).unwrap().len(), child::LOG_LIMIT + 1);
            }
        }
    }

    #[test]
    fn a_busy_simulator_set_defers_reuse_until_the_slot_can_be_checked() {
        for leftover in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let mut supervisor = worker(root.path());
            supervisor.slots[0].set(State::Free, 1, None);
            let set = supervisor.file.daemon_state(1).join(recover::SIMULATORS);
            store::ensure_dir(&set).unwrap();
            let lock = DirLock::try_take(&set).unwrap().unwrap();
            // A preview can be checking the set even after the worker state probe.
            assert!(!worker_running(&supervisor.file, 1, None));
            supervisor.adopt(0, 2);
            assert_eq!(supervisor.slots[0].state, State::Unknown);
            supervisor.recheck_unknown(70_000);
            assert_eq!(supervisor.slots[0].state, State::Unknown);
            assert!(supervisor.slot_locks[0].is_some());

            if leftover {
                store::ensure_dir(&set.join(".tether-pending")).unwrap();
            }
            drop(lock);
            supervisor.recheck_unknown(70_001);
            if leftover {
                assert_eq!(supervisor.slots[0].state, State::Parked);
                assert!(supervisor.slot_locks[0].is_none());
                assert!(set.join(".tether-pending").is_dir());
            } else {
                assert_eq!(supervisor.slots[0].state, State::Free);
                assert!(supervisor.can_use(0, 70_002));
            }
        }
    }
}

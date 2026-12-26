//! `tether-fleet doctor workers`: compares what is in a pool's folders with the records of its
//! workers. It opens and lists, and changes nothing: no record, no folder, and no lock that a
//! worker or a supervisor would have to wait for.
use std::path::Path;
use std::time::Duration;

use tether_service::ops::quoted;

use super::child;
use super::config::WorkersFile;
use super::foreign::{self, What};
use super::learn::Learned;
use super::marker;
use super::recover::{self, Guests};
use super::run::{load_slot, supervisor_running};
use super::slots::{SlotRecord, State};
use super::status::stalled;
use super::store::DirLock;
use super::{now_ms, paths, sandbox};
use crate::doctor::{Check, Status};

/// A supervisor reads what its workers say every second or so. A device that is made or removed
/// at this moment differs from its record for as long; what still differs later is a finding.
const AGAIN_AFTER: Duration = Duration::from_secs(2);
const LOOKS: usize = 3;

#[derive(Debug, PartialEq)]
struct Finding {
    check: Check,
    /// It concerns a slot that a running supervisor uses, so it may be gone in a moment.
    moving: bool,
}

/// The checks of `doctor workers` for one workers file.
pub fn checks(path: &Path) -> Vec<Check> {
    let file = match WorkersFile::load(path) {
        Ok(file) => file,
        Err(problem) => return vec![Check::new("workers_file", Status::Fail, problem)],
    };
    let mut found = compare(&file, path, &recover::System);
    for _ in 1..LOOKS {
        if !found.iter().any(|finding| finding.moving) {
            break;
        }
        std::thread::sleep(AGAIN_AFTER);
        let again = compare(&file, path, &recover::System);
        let same = again == found;
        found = again;
        if same {
            break;
        }
    }
    found.into_iter().map(|finding| finding.check).collect()
}

/// One look at the pool.
fn compare(file: &WorkersFile, path: &Path, guests: &dyn Guests) -> Vec<Finding> {
    if !file.pool.is_dir() {
        return vec![still(
            "pool",
            Status::Fail,
            "The pool is not set up. Run tether-fleet worker setup with this file.",
        )];
    }
    let look = Look {
        file,
        path,
        guests,
        supervised: supervisor_running(file),
        learned: Learned::load(&paths::learned(file)),
        running: guests.running().ok(),
        now: now_ms(),
    };
    let mut findings = vec![if look.supervised {
        still("supervisor", Status::Ok, "A supervisor runs for this pool.")
    } else {
        still(
            "supervisor",
            Status::Ok,
            "No supervisor runs for this pool, so nothing changes while this check looks.",
        )
    }];
    let mut fits = Vec::new();
    for slot in 1..=marker::POOL_SLOTS {
        let found = if slot <= file.limits.total {
            look.slot(slot)
        } else {
            look.beyond(slot)
        };
        match found {
            Some(finding) => findings.push(finding),
            None if slot <= file.limits.total => fits.push(slot.to_string()),
            None => {}
        }
    }
    if !fits.is_empty() {
        findings.push(still(
            "slots",
            Status::Ok,
            format!("What is on slot(s) {} fits the records.", fits.join(", ")),
        ));
    }
    findings.extend(sandboxes(file));
    findings.extend(records(file));
    findings.extend(entries(&file.pool));
    findings
}

fn still(id: &'static str, status: Status, message: impl Into<String>) -> Finding {
    Finding {
        check: Check::new(id, status, message),
        moving: false,
    }
}

struct Look<'a> {
    file: &'a WorkersFile,
    path: &'a Path,
    guests: &'a dyn Guests,
    supervised: bool,
    learned: Learned,
    /// The devices that run. `None` when they cannot be listed, which says nothing about any.
    running: Option<Vec<String>>,
    now: u64,
}

impl Look<'_> {
    fn found(&self, id: &'static str, status: Status, message: String) -> Option<Finding> {
        Some(Finding {
            check: Check::new(id, status, message),
            moving: self.supervised,
        })
    }

    fn command(&self, command: &str) -> String {
        format!(
            "tether-fleet worker {command} {}",
            quoted(&self.path.to_string_lossy())
        )
    }

    fn recover(&self, slot: u8) -> String {
        format!("{} {slot}", self.command("recover"))
    }

    /// One slot of the workers file. `None` when its record and its folders agree.
    fn slot(&self, slot: u8) -> Option<Finding> {
        let record = load_slot(self.file, slot);
        match record.state {
            State::Free => self.free(slot),
            State::Parked => Some(self.parked(slot, &record)),
            _ if !self.supervised => self.unfollowed(slot, &record),
            State::Unknown => self.found(
                "slot_unknown",
                Status::Warning,
                format!(
                    "Slot {slot} is unknown{}: a process that is not its worker still uses it. The \
                     supervisor frees or parks the slot once that process has ended.",
                    reason(&record)
                ),
            ),
            _ => self.followed(slot, &record),
        }
    }

    /// Nobody uses a free slot, so nothing may be there. `worker recover` takes parked slots only:
    /// a record that says "free" names no device that could be held against the one found.
    fn free(&self, slot: u8) -> Option<Finding> {
        let left = match recover::look(self.file, slot, &SlotRecord::default(), self.guests) {
            Ok(left) if left.nothing => return None,
            Ok(left) => left.lines.join(" "),
            Err(problem) => problem,
        };
        if !self.supervised && in_use(self.file, slot, None) {
            return self.found(
                "slot_in_use",
                Status::Warning,
                format!(
                    "Slot {slot} is free in its record, but a process uses its worker state. \
                     Somebody may run a worker there by hand."
                ),
            );
        }
        self.found(
            "slot_unexpected",
            Status::Fail,
            format!(
                "Slot {slot} is free in its record, but something is there. {left} No record \
                 says who made it, and the next worker may refuse to start beside it. Look at it \
                 in the slot's folder, slots/{slot}/daemon, and remove it by hand if nobody needs \
                 it."
            ),
        )
    }

    fn parked(&self, slot: u8, record: &SlotRecord) -> Finding {
        let after = self.recover(slot);
        let (left, then) = match recover::look(self.file, slot, record, self.guests) {
            Ok(left) => (left.lines.join(" "), "See what recovery would remove with:"),
            // Recovery stops at the same thing.
            Err(problem) => (problem, "When that is settled, run:"),
        };
        still(
            "slot_parked",
            Status::Fail,
            format!(
                "Slot {slot} is parked{}. {left} {then} {after}",
                reason(record)
            ),
        )
    }

    /// A slot in use, as its record says, that no supervisor follows.
    fn unfollowed(&self, slot: u8, record: &SlotRecord) -> Option<Finding> {
        if in_use(self.file, slot, Some(record)) {
            return self.found(
                "slot_unfollowed",
                Status::Warning,
                format!(
                    "Slot {slot} is {} and its worker still runs, but no supervisor follows it. \
                     Start the supervisor again: it takes the worker over and keeps its lease.",
                    word(record.state)
                ),
            );
        }
        let left = match recover::look(self.file, slot, record, self.guests) {
            Ok(left) => left.lines.join(" "),
            Err(problem) => problem,
        };
        self.found(
            "slot_lost",
            Status::Fail,
            format!(
                "Slot {slot} is {} in its record, but its worker is gone. {left} Start the \
                 supervisor again: it frees or parks the slot. Or see what emptying the pool \
                 would do with: {}",
                word(record.state),
                self.command("empty")
            ),
        )
    }

    /// A slot whose worker the running supervisor follows.
    fn followed(&self, slot: u8, record: &SlotRecord) -> Option<Finding> {
        if matches!(record.state, State::Ready | State::Held) {
            let missing = match recover::look(self.file, slot, record, self.guests) {
                Ok(left) if left.device => None,
                Ok(_) => Some("there is no device in its private storage.".to_owned()),
                Err(problem) => Some(format!("its private storage does not fit. {problem}")),
            };
            if let Some(missing) = missing {
                return self.found(
                    "slot_without_device",
                    Status::Fail,
                    format!(
                        "Slot {slot} is {} in its record, but {missing} End its lease or let its \
                         worker retire. If the supervisor parks the slot then, run: {}",
                        word(record.state),
                        self.recover(slot)
                    ),
                );
            }
        }
        // Its worker logs that it makes a device before there is one, so this is somebody else's.
        if record.state == State::Open
            && recover::devices(self.file, slot).is_ok_and(|there| !there.is_empty())
        {
            return self.found(
                "slot_unexpected",
                Status::Fail,
                format!(
                    "Slot {slot} is open and has made no device yet, but its folder holds one. No \
                     record says who made it, and the next worker may refuse to start beside it. \
                     Look at it in slots/{slot}/daemon, and remove it by hand if nobody needs it."
                ),
            );
        }
        if let Some(runs) = self.runs(slot, record) {
            let what = if runs {
                "runs, and its worker did not start it. Shut it down where it was started"
            } else {
                "does not run, and its worker did not stop it. A worker gives such a device back \
                 by itself"
            };
            return self.found(
                "device_foreign_state",
                Status::Warning,
                format!(
                    "Slot {slot} is ready in its record, but its device {what}. If the supervisor \
                     parks the slot, run: {}",
                    self.recover(slot)
                ),
            );
        }
        // A file that loaded has a duration here.
        let after = self
            .file
            .timing()
            .map_or(u64::MAX, |timing| timing.stalled_after.as_millis() as u64);
        let factor = self.file.limits.stalled_factor;
        if stalled(record, &self.learned, factor, after, self.now) {
            return self.found(
                "slot_stalled",
                Status::Warning,
                format!(
                    "Slot {slot} is {} for much longer than its recipe usually takes. If the \
                     supervisor parks it, run: {}",
                    word(record.state),
                    self.recover(slot)
                ),
            );
        }
        None
    }

    /// The comparison the supervisor makes itself: whether the slot's own device runs, where the
    /// record says otherwise.
    fn runs(&self, slot: u8, record: &SlotRecord) -> Option<bool> {
        let there = recover::devices(self.file, slot).ok()?;
        foreign::judge(record, &there, self.running.as_ref()?)?
            .iter()
            .find_map(|found| match found.what {
                What::Running => Some(true),
                What::Stopped => Some(false),
                What::Foreign | What::Missing => None,
            })
    }

    /// A slot above `limits.total`: nobody follows it, whatever its record says.
    fn beyond(&self, slot: u8) -> Option<Finding> {
        if std::fs::symlink_metadata(self.file.slot_dir(slot)).is_err() {
            return None;
        }
        let record = load_slot(self.file, slot);
        let busy = record.state.busy();
        let known = if busy {
            record.clone()
        } else {
            SlotRecord::default()
        };
        let left = match recover::look(self.file, slot, &known, self.guests) {
            Ok(left) if left.nothing && !busy => return None,
            Ok(left) => left.lines.join(" "),
            Err(problem) => problem,
        };
        let total = self.file.limits.total;
        let above = format!("Slot {slot} is above limits.total ({total}), so nobody follows it.");
        Some(if in_use(self.file, slot, Some(&record)) {
            still(
                "slot_beyond_total",
                Status::Warning,
                format!(
                    "{above} A worker still runs there. Raise limits.total to {slot} again, or \
                     stop that worker."
                ),
            )
        } else if busy {
            still(
                "slot_beyond_total",
                Status::Fail,
                format!(
                    "{above} {left} Raise limits.total to {slot} again, or see what recovery \
                     would remove with: {}",
                    self.recover(slot)
                ),
            )
        } else {
            still(
                "slot_beyond_total",
                Status::Fail,
                format!(
                    "{above} {left} No record says who made it. Look at it in the slot's folder, \
                     slots/{slot}/daemon, and remove it by hand if nobody needs it."
                ),
            )
        })
    }
}

fn word(state: State) -> &'static str {
    match state {
        State::Free => "free",
        State::Provisioning => "provisioning",
        State::Open => "open",
        State::Starting => "starting",
        State::Ready => "ready",
        State::Held => "held",
        State::Retiring => "retiring",
        State::Parked => "parked",
        State::Unknown => "unknown",
    }
}

/// The typed reason of a record, in brackets. A reason is written by the supervisor alone, but a
/// record is a file: anything that is not such a word is left out.
fn reason(record: &SlotRecord) -> String {
    record
        .reason
        .as_deref()
        .filter(|reason| {
            (1..=64).contains(&reason.len())
                && reason.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        })
        .map_or_else(String::new, |reason| format!(" ({reason})"))
}

/// True when the slot's worker, or another process, uses its state. It asks with a shared lock,
/// and only where no supervisor starts workers: one that starts would find the lock taken.
fn in_use(file: &WorkersFile, slot: u8, record: Option<&SlotRecord>) -> bool {
    let state = file.daemon_state(slot);
    record.and_then(child::worker).is_some()
        || (state.exists() && DirLock::held_by_writer(&state).unwrap_or(true))
}

/// The pool's occupancy records that belong to no slot of this file. What is wrong with one that
/// does is part of its slot's finding.
fn records(file: &WorkersFile) -> Vec<Finding> {
    let found = match marker::scan(&file.pool) {
        Ok(found) => found,
        Err(problem) => return vec![still("pool_records", Status::Fail, problem)],
    };
    let mine = (1..=marker::POOL_SLOTS)
        .filter_map(|slot| marker::path_identity(&file.daemon_state(slot)))
        .collect::<Vec<_>>();
    found
        .into_iter()
        .filter_map(|found| match &found.record {
            Some(record) if mine.contains(&record.state) => None,
            Some(_) => Some(still(
                "pool_record_foreign",
                Status::Warning,
                format!(
                    "Pool slot {} is occupied by a worker of none of this file's slots. That is \
                     right when another supervisor or a worker started by hand shares the pool. \
                     Otherwise check it with tether-fleet doctor worker and that worker's state \
                     folder.",
                    found.pool_slot
                ),
            )),
            None => Some(still(
                "pool_record_damaged",
                Status::Fail,
                format!(
                    "Pool slot {} is marked occupied, but its record is missing or damaged, so no \
                     worker gets it. Make sure that no worker of this pool runs without a record, \
                     then remove the marker {} by hand.",
                    found.pool_slot,
                    marker::OCCUPIED
                ),
            )),
        })
        .collect()
}

/// For a file with simulators in a sandbox: whether this Mac has what that needs, and the slots
/// whose last simulator was not in it.
fn sandboxes(file: &WorkersFile) -> Vec<Finding> {
    if file.targets.iter().all(|target| target.sandbox.is_none()) {
        return Vec::new();
    }
    let id = "simulator_sandbox";
    if let Err(refusal) = file.sandboxes() {
        return vec![still(id, Status::Fail, refusal)];
    }
    if let Some(reason) = sandbox::missing(&file.daemon_program()) {
        return vec![still(id, Status::Fail, sandbox::sentence(reason))];
    }
    let mut found = (1..=file.limits.total)
        .filter_map(|slot| Some((slot, load_slot(file, slot).sandbox?)))
        .map(|(slot, reason)| {
            let says = format!("Slot {slot}: {}", sandbox::sentence(&reason));
            still(id, Status::Warning, says)
        })
        .collect::<Vec<_>>();
    if found.is_empty() {
        found.push(still(
            id,
            Status::Ok,
            "This Mac has what the simulator sandbox needs, and no slot's last simulator was \
             outside it.",
        ));
    }
    found
}

/// Entries of the pool folder that are neither its slots nor something Tether keeps there. They
/// are counted, not named: what somebody else put there may have any name.
fn entries(pool: &Path) -> Option<Finding> {
    let Ok(read) = std::fs::read_dir(pool) else {
        return Some(still(
            "pool_entries",
            Status::Fail,
            "Cannot list the pool. It must be a private folder of this account.",
        ));
    };
    let strange = read
        .take(4096)
        .filter_map(Result::ok)
        .filter(|entry| !entry.file_name().to_str().is_some_and(expected))
        .count();
    (strange > 0).then(|| {
        still(
            "pool_entries",
            Status::Warning,
            format!(
                "The pool folder holds {strange} thing(s) that are not Tether's. No worker uses \
                 them; keep them somewhere else."
            ),
        )
    })
}

/// Recipes, saved devices, preparations, the drain and the boot limit all begin with `.tether-`,
/// and a file that is being replaced has one more dot in front.
fn expected(name: &str) -> bool {
    name == ".DS_Store"
        || name.starts_with(".tether-")
        || name.starts_with("..tether-")
        || (1..=marker::POOL_SLOTS).any(|slot| slot.to_string() == name)
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[path = "compare_tests.rs"]
mod tests;

use super::*;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use rustix::fs::{XattrFlags, fsetxattr};
use serde_json::json;
use tether_fleet_client::worker::Platform;

use crate::workers::learn::Phase;
use crate::workers::recover::{EMULATORS, SIMULATORS};
use crate::workers::run::{save_slot, take_locks};
use crate::workers::slots::Start;

const GENERATION: &str = "0F1E2D3C-0000-4000-8000-00000000A001";
const UDID: &str = "00000000-0000-0000-0000-00000000A001";
const OTHER: &str = "00000000-0000-0000-0000-00000000A002";

/// Looking may ask whether an emulator runs. It must never remove anything.
struct Watch;

impl Guests for Watch {
    fn delete_simulator(&self, _: &Path, _: &str) -> Result<(), String> {
        panic!("doctor workers removed a simulator");
    }
    fn emulator_process(&self, _: &str) -> Result<Option<i32>, String> {
        Ok(None)
    }
}

/// The same, on a machine where these devices run.
struct Runs(&'static [&'static str]);

impl Guests for Runs {
    fn delete_simulator(&self, set: &Path, udid: &str) -> Result<(), String> {
        Watch.delete_simulator(set, udid)
    }
    fn emulator_process(&self, avd: &str) -> Result<Option<i32>, String> {
        Watch.emulator_process(avd)
    }
    fn running(&self) -> Result<Vec<String>, String> {
        Ok(self.0.iter().map(|id| (*id).to_owned()).collect())
    }
}

struct World {
    _root: tempfile::TempDir,
    base: PathBuf,
    file: WorkersFile,
}

fn private(path: &Path) {
    std::fs::create_dir_all(path).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

fn id(path: &Path) -> String {
    let id = marker::path_identity(path).unwrap();
    format!("{}:{}", id.dev as i64, id.ino)
}

/// Everything under a folder with its kind, size and time of change.
fn contents(path: &Path) -> Vec<(PathBuf, bool, u64, std::time::SystemTime)> {
    let mut all = Vec::new();
    let mut open = vec![path.to_owned()];
    while let Some(dir) = open.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let info = entry.metadata().unwrap();
            if info.is_dir() {
                open.push(entry.path());
            }
            all.push((
                entry.path(),
                info.is_dir(),
                info.len(),
                info.modified().unwrap(),
            ));
        }
    }
    all.sort();
    all
}

impl World {
    /// A pool with three slots that nobody has used.
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        private(&base);
        let file: WorkersFile =
            serde_json::from_value(json!({"version":1,"hub":"https://hub.example.com",
            "pool": base.join("pool"), "state": base.join("state"), "tokens": base.join("tokens"),
            "limits": {"total": 3}, "targets":[{"baseline":"phone@1","ready":1}]}))
            .unwrap();
        private(&file.pool);
        private(&file.state);
        private(&file.state.join("slots"));
        for slot in 1..=3 {
            private(&file.pool.join(slot.to_string()));
            private(&file.slot_dir(slot));
            private(&file.daemon_state(slot));
        }
        Self {
            _root: root,
            base,
            file,
        }
    }

    fn record(&self, slot: u8, state: State, device: Option<&str>) {
        let mut record = SlotRecord::default();
        record.spawn(
            Start {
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
        record.device = device.map(str::to_owned);
        record.set(
            state,
            2,
            (state == State::Parked).then_some("cleanup_unconfirmed"),
        );
        save_slot(&self.file, slot, &record).unwrap();
    }

    fn simulator(&self, slot: u8, udid: &str) {
        let set = self.file.daemon_state(slot).join(SIMULATORS);
        private(&set);
        private(&set.join(udid));
    }

    /// The occupancy record that a worker with this state folder publishes.
    fn occupy(&self, pool_slot: u8, state: &Path) {
        let slot = self.file.pool.join(pool_slot.to_string());
        let occupied = slot.join(marker::OCCUPIED);
        private(&occupied);
        let value = format!(
            "{GENERATION}:{pool_slot}:{}:{}:{}",
            id(state),
            id(&slot),
            id(&occupied)
        );
        fsetxattr(
            marker::dir(None, &occupied).unwrap(),
            marker::ATTRIBUTE,
            value.as_bytes(),
            XattrFlags::empty(),
        )
        .unwrap();
    }

    fn workers_file(&self) -> PathBuf {
        self.base.join("my workers.json")
    }

    /// The findings that are not "ok", after making sure that looking changed nothing.
    fn problems(&self) -> Vec<Check> {
        let before = contents(&self.base);
        let found = compare(&self.file, &self.workers_file(), &Watch);
        assert_eq!(before, contents(&self.base), "looking changed the pool");
        found
            .into_iter()
            .map(|finding| finding.check)
            .filter(|check| check.status != Status::Ok)
            .collect()
    }

    fn fits(&self) {
        let all = self.problems();
        assert!(all.is_empty(), "{all:#?}");
    }

    fn only(&self) -> Check {
        let mut all = self.problems();
        assert_eq!(all.len(), 1, "{all:#?}");
        all.remove(0)
    }

    fn recover(&self, slot: u8) -> String {
        format!(
            "tether-fleet worker recover '{}' {slot}",
            self.workers_file().display()
        )
    }
}

#[test]
fn a_pool_that_fits_its_records_has_no_finding() {
    let w = World::new();
    w.fits();
    // Everything Tether keeps beside the slots belongs there, also a saved device's folders.
    for name in [
        ".tether-baselines",
        ".tether-drain",
        ".tether-images",
        ".tether-preparations",
        ".tether-supervisor",
        ".tether-warm-boots",
    ] {
        private(&w.file.pool.join(name));
    }
    for name in [
        ".tether-reported",
        ".tether-workers",
        "..tether-workers.77",
        ".DS_Store",
    ] {
        std::fs::write(w.file.pool.join(name), b"x").unwrap();
    }
    // A slot that has served a simulator keeps its empty set.
    private(&w.file.daemon_state(1).join(SIMULATORS));
    w.fits();
    let _supervisor = take_locks(&w.file).unwrap().unwrap();
    w.record(2, State::Ready, Some(UDID));
    w.simulator(2, UDID);
    w.occupy(3, &w.file.daemon_state(2));
    w.fits();
}

#[test]
fn a_parked_slot_says_why_what_is_left_and_how_to_recover_it() {
    let w = World::new();
    w.record(2, State::Parked, Some(UDID));
    w.simulator(2, UDID);
    w.occupy(1, &w.file.daemon_state(2));
    let check = w.only();
    assert_eq!((check.id, &check.status), ("slot_parked", &Status::Fail));
    for part in [
        "Slot 2 is parked (cleanup_unconfirmed).",
        UDID,
        "pool slot 1",
        w.recover(2).as_str(),
    ] {
        assert!(check.message.contains(part), "{part}: {}", check.message);
    }
    // The command it names does what the finding says.
    let lines = recover::recover(&w.file, 2, false, &Watch).unwrap();
    assert!(lines.join(" ").contains(UDID), "{lines:?}");

    // Recovery would stop at a second simulator, so the finding says that first.
    w.simulator(2, OTHER);
    let check = w.only();
    assert!(
        check.message.contains("more than one simulator")
            && check.message.contains("When that is settled, run:")
            && check.message.contains(&w.recover(2)),
        "{}",
        check.message
    );
}

#[test]
fn a_damaged_record_is_a_parked_slot() {
    let w = World::new();
    let path = paths::slot_record(&w.file, 1);
    std::fs::write(&path, b"{ not json").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let check = w.only();
    assert_eq!(check.id, "slot_parked");
    assert!(
        check.message.contains("(record_damaged)"),
        "{}",
        check.message
    );
}

#[test]
fn a_reason_that_is_not_a_word_of_the_supervisor_is_not_repeated() {
    let w = World::new();
    w.record(1, State::Parked, None);
    let mut record = load_slot(&w.file, 1);
    record.reason = Some("private-response /Users/someone".into());
    save_slot(&w.file, 1, &record).unwrap();
    let check = w.only();
    assert!(
        check.message.starts_with("Slot 1 is parked. "),
        "{}",
        check.message
    );
}

#[test]
fn a_device_on_a_free_slot_is_unexpected_and_gets_no_recover_command() {
    let w = World::new();
    w.simulator(1, UDID);
    let home = w.file.daemon_state(3).join(EMULATORS);
    private(&home);
    private(&home.join(format!("Fleet-CI-{OTHER}.avd")));
    let found = w.problems();
    assert_eq!(found.len(), 2, "{found:#?}");
    for (check, device) in found.iter().zip([UDID, OTHER]) {
        assert_eq!(
            (check.id, &check.status),
            ("slot_unexpected", &Status::Fail)
        );
        assert!(check.message.contains(device), "{}", check.message);
        // recover refuses a slot that is not parked.
        assert!(!check.message.contains("recover"), "{}", check.message);
    }
    assert!(recover::recover(&w.file, 1, false, &Watch).is_err());
}

#[test]
fn a_free_slot_that_a_process_uses_is_only_a_warning() {
    let w = World::new();
    w.simulator(1, UDID);
    let _worker = DirLock::try_take(&w.file.daemon_state(1)).unwrap().unwrap();
    let check = w.only();
    assert_eq!((check.id, &check.status), ("slot_in_use", &Status::Warning));
}

#[test]
fn an_open_slot_holds_no_device_until_its_worker_makes_one() {
    let w = World::new();
    let _supervisor = take_locks(&w.file).unwrap().unwrap();
    w.record(1, State::Open, None);
    let look = || {
        compare(&w.file, &w.workers_file(), &Runs(&[UDID]))
            .into_iter()
            .map(|finding| finding.check)
            .filter(|check| check.status != Status::Ok)
            .map(|check| (check.id, check.status))
            .collect::<Vec<_>>()
    };
    assert_eq!(look(), []);
    w.simulator(1, UDID);
    assert_eq!(look(), [("slot_unexpected", Status::Fail)]);
    // The same device once the worker said that it makes one for a booking.
    let mut record = load_slot(&w.file, 1);
    let now = now_ms();
    record.creates = true;
    record.apply(br#"{"event":"pool_reserved","pool_slot":"1"}"#, now);
    record.apply(
        format!(r#"{{"event":"provisioned","device":"{UDID}"}}"#).as_bytes(),
        now,
    );
    save_slot(&w.file, 1, &record).unwrap();
    assert_eq!(look(), []);
}

#[test]
fn a_device_that_somebody_else_started_or_stopped_is_a_warning_with_its_recover_command() {
    let w = World::new();
    let _supervisor = take_locks(&w.file).unwrap().unwrap();
    w.record(1, State::Ready, Some(UDID));
    w.simulator(1, UDID);
    let look = |guests: &dyn Guests| {
        compare(&w.file, &w.workers_file(), guests)
            .into_iter()
            .map(|finding| finding.check)
            .filter(|check| check.status != Status::Ok)
            .collect::<Vec<_>>()
    };
    assert_eq!(look(&Runs(&[UDID])).len(), 0);
    // A listing that failed says nothing about the device.
    assert_eq!(look(&Watch).len(), 0);
    let stopped = look(&Runs(&[OTHER]));
    assert_eq!(stopped.len(), 1, "{stopped:#?}");
    assert_eq!(
        (stopped[0].id, &stopped[0].status),
        ("device_foreign_state", &Status::Warning)
    );
    for part in ["Slot 1", "does not run", w.recover(1).as_str()] {
        assert!(stopped[0].message.contains(part), "{}", stopped[0].message);
    }
    // One that waits unstarted must not run.
    let mut record = load_slot(&w.file, 1);
    record.warm = false;
    save_slot(&w.file, 1, &record).unwrap();
    assert_eq!(look(&Runs(&[])).len(), 0);
    let running = look(&Runs(&[UDID]));
    assert_eq!(running.len(), 1, "{running:#?}");
    assert!(
        running[0]
            .message
            .contains("its device runs, and its worker did not start it"),
        "{}",
        running[0].message
    );
    // Whoever holds a device may do either.
    record.set(State::Held, 3, None);
    save_slot(&w.file, 1, &record).unwrap();
    assert_eq!(look(&Runs(&[UDID])).len(), 0);
}

#[test]
fn a_record_without_its_device_is_found_while_the_supervisor_runs() {
    let w = World::new();
    let _supervisor = take_locks(&w.file).unwrap().unwrap();
    w.record(1, State::Ready, Some(UDID));
    let check = w.only();
    assert_eq!(
        (check.id, &check.status),
        ("slot_without_device", &Status::Fail)
    );
    assert!(check.message.contains(&w.recover(1)), "{}", check.message);
    // Another device than the one the worker made is no better.
    w.simulator(1, OTHER);
    let check = w.only();
    assert_eq!(check.id, "slot_without_device");
    assert!(
        check.message.contains("not the one its worker created"),
        "{}",
        check.message
    );
    // What a supervisor changes at any moment is looked at again before it is reported.
    assert!(
        compare(&w.file, &w.workers_file(), &Watch)
            .iter()
            .any(|finding| finding.moving)
    );
}

#[test]
fn a_busy_slot_without_a_supervisor_is_lost_or_only_unfollowed() {
    let w = World::new();
    w.record(1, State::Held, Some(UDID));
    w.simulator(1, UDID);
    let check = w.only();
    assert_eq!((check.id, &check.status), ("slot_lost", &Status::Fail));
    assert!(
        check.message.contains("Start the supervisor again")
            && check.message.contains("tether-fleet worker empty '/"),
        "{}",
        check.message
    );
    // Its worker lives on and holds its state.
    let _worker = DirLock::try_take(&w.file.daemon_state(1)).unwrap().unwrap();
    let check = w.only();
    assert_eq!(
        (check.id, &check.status),
        ("slot_unfollowed", &Status::Warning)
    );
}

#[test]
fn a_phase_that_takes_much_longer_than_usual_is_a_warning() {
    let w = World::new();
    let _supervisor = take_locks(&w.file).unwrap().unwrap();
    // The record's phase began in 1970.
    w.record(1, State::Provisioning, None);
    // Nobody knows yet what is usual.
    w.fits();
    let mut learned = Learned {
        version: 1,
        ..Learned::default()
    };
    learned.record_time("phone@1", Phase::Provisioning, 1_000);
    learned.save(&paths::learned(&w.file)).unwrap();
    let check = w.only();
    assert_eq!(
        (check.id, &check.status),
        ("slot_stalled", &Status::Warning)
    );
    assert!(
        check.message.contains("Slot 1 is provisioning") && check.message.contains(&w.recover(1)),
        "{}",
        check.message
    );
}

#[test]
fn a_slot_above_the_total_is_named_with_what_is_on_it() {
    let mut w = World::new();
    w.record(3, State::Held, Some(UDID));
    w.simulator(3, UDID);
    w.simulator(2, OTHER);
    w.file.limits.total = 1;
    let found = w.problems();
    assert_eq!(found.len(), 2, "{found:#?}");
    assert!(found.iter().all(|check| check.id == "slot_beyond_total"));
    assert!(
        found[0]
            .message
            .contains("Slot 2 is above limits.total (1)")
            && found[0].message.contains(OTHER)
            && !found[0].message.contains("recover"),
        "{}",
        found[0].message
    );
    assert!(
        found[1].message.contains(UDID) && found[1].message.contains(&w.recover(3)),
        "{}",
        found[1].message
    );
    assert!(recover::recover(&w.file, 3, false, &Watch).is_ok());
}

#[test]
fn pool_records_of_others_warn_and_damaged_ones_fail() {
    let w = World::new();
    let elsewhere = w.base.join("another worker");
    private(&elsewhere);
    w.occupy(1, &elsewhere);
    let check = w.only();
    assert_eq!(
        (check.id, &check.status),
        ("pool_record_foreign", &Status::Warning)
    );
    private(&w.file.pool.join("2").join(marker::OCCUPIED));
    let found = w.problems();
    assert_eq!(found.len(), 2, "{found:#?}");
    assert_eq!(
        (found[1].id, &found[1].status),
        ("pool_record_damaged", &Status::Fail)
    );
}

#[test]
fn other_things_in_the_pool_are_counted_and_never_named() {
    let w = World::new();
    std::fs::write(w.file.pool.join("private-response"), b"x").unwrap();
    private(&w.file.pool.join("17"));
    let check = w.only();
    assert_eq!(
        (check.id, &check.status),
        ("pool_entries", &Status::Warning)
    );
    assert!(check.message.contains("2 thing(s)"), "{}", check.message);
    assert!(!check.message.contains("private-response"));
}

#[test]
fn a_pool_that_was_never_set_up_says_so() {
    let w = World::new();
    std::fs::remove_dir_all(&w.file.pool).unwrap();
    let check = w.only();
    assert_eq!((check.id, &check.status), ("pool", &Status::Fail));
}

#[test]
fn a_workers_file_that_cannot_be_read_is_a_failed_check() {
    let w = World::new();
    let found = checks(&w.workers_file());
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].id, &found[0].status),
        ("workers_file", &Status::Fail)
    );
}

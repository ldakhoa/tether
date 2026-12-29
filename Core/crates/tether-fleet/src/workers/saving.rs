//! The supervisor's half of saving a device somebody held through the hub.
//!
//! The worker leaves a request in its state folder (see [`tether_hub_link::baseline::save`]) and
//! ends without deleting the device. The supervisor owns the pool and the end of every slot, so it
//! seals the device here, beside its loop, and then removes it the way a parked slot is
//! recovered, whether or not a version came of it. It starts to seal once: a request it took
//! before and did not finish is only looked at.

use std::path::Path;
use std::thread::JoinHandle;

use rustix::fs::{AtFlags, unlinkat};
use tether_fleet_client::worker::{Baseline, image};
use tether_hub_link::baseline::save::{self, FILE, LIMIT, Request, Stage, TAKEN, reason};
use tether_hub_link::protocol::{HostEvent, HostEventKind, More};

use super::config::WorkersFile;
use super::slots::SlotRecord;
use super::{host, recover, sandbox, store, tell};
use crate::baseline::seal::{self, Machine, Stopped};

/// The reason of a slot whose device is being sealed.
pub const SAVING: &str = "saving";
/// The reason in the event of a device that was saved.
pub const SAVED: &str = "saved";

/// What to do about the request of a slot whose worker is gone.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Seal the device.
    Seal,
    /// Sealing began before this supervisor did: see how far it came, and never begin again.
    Began,
    /// No version comes of it, for this reason.
    Over(String),
}

/// How a save ended: the digest of the version, or the reason why there is none.
pub type Outcome = Result<String, String>;

fn read(state: &Path, name: &str) -> Option<Request> {
    let path = state.join(name);
    let bytes = store::read_private(&path, LIMIT).ok().flatten()?;
    Request::parse(&bytes)
}

/// The request a worker left on this slot. Nothing for every other hold, and for a file that is
/// not a request: such a slot ends as it always did.
pub fn left(file: &WorkersFile, slot: u8) -> Option<(Request, Verdict)> {
    let state = file.daemon_state(slot);
    if let Some(request) = read(&state, TAKEN) {
        return Some((request, Verdict::Began));
    }
    let request = read(&state, FILE)?;
    let verdict = match (request.stage, &request.reason) {
        (Stage::Ready, _) => Verdict::Seal,
        (Stage::Failed, Some(reason)) => Verdict::Over(reason.clone()),
        // The worker or the Mac stopped before the device was quiet and off.
        (Stage::Accepted | Stage::Failed, _) => Verdict::Over(reason::INTERRUPTED.into()),
    };
    Some((request, verdict))
}

/// Marks the request as begun. False when that cannot be written: then nothing is sealed.
fn take(file: &WorkersFile, slot: u8) -> bool {
    let state = file.daemon_state(slot);
    std::fs::rename(state.join(FILE), state.join(TAKEN)).is_ok()
        && std::fs::File::open(&state).is_ok_and(|dir| dir.sync_all().is_ok())
}

/// Removes the request once its end is told, and before another worker uses the slot.
pub fn forget(file: &WorkersFile, slot: u8) {
    let state = file.daemon_state(slot);
    for name in [FILE, TAKEN] {
        let _ = unlinkat(rustix::fs::CWD, state.join(name), AtFlags::empty());
    }
}

/// How a save ended that began before this supervisor, or before the machine restarted. The
/// version is there whole or not at all, and only the device of this request can be its source.
fn began(file: &WorkersFile, request: &Request) -> Outcome {
    let sealed = Baseline::load(&file.pool, &request.name)
        .ok()
        .filter(|one| {
            one.image()
                .is_some_and(|image| image.source.eq_ignore_ascii_case(&request.device))
        });
    match sealed {
        Some(one) => Ok(one.digest()),
        None => {
            // What was copied so far belongs to nobody.
            image::sweep_unfinished(&file.pool);
            Err(reason::INTERRUPTED.into())
        }
    }
}

/// The end of a save whose device is not sealed any more: the machine restarted, or a person
/// recovers the slot. Files that were not on the disk when a machine lost power would be missing
/// in the version, so nothing is sealed after a restart.
pub fn without_sealing(file: &WorkersFile, slot: u8) -> Option<(Request, Outcome)> {
    let (request, verdict) = left(file, slot)?;
    let outcome = match verdict {
        Verdict::Began => began(file, &request),
        Verdict::Seal => Err(reason::INTERRUPTED.into()),
        Verdict::Over(reason) => Err(reason),
    };
    Some((request, outcome))
}

/// The same for a command that works without a supervisor: tells the end and forgets the request.
pub fn drop_request(file: &WorkersFile, slot: u8, record: &SlotRecord) {
    if let Some((request, outcome)) = without_sealing(file, slot) {
        tell::at_once(
            file,
            &[ended(super::now_ms(), slot, record, &request, &outcome)],
        );
        forget(file, slot);
    }
}

/// The event that says how a save ended, for the booking it belongs to.
pub fn ended(
    now: u64,
    slot: u8,
    record: &SlotRecord,
    request: &Request,
    outcome: &Outcome,
) -> HostEvent {
    let reason = outcome.as_ref().err().map_or(SAVED, String::as_str);
    HostEvent {
        device: Some(request.device.clone()),
        reason: Some(reason.to_owned()),
        more: Some(Box::new(More {
            baseline: Some(request.name.clone()),
            save: Some(request.save.clone()),
            digest: outcome.as_ref().ok().cloned(),
            ..More::default()
        })),
        ..tell::on_slot(HostEventKind::BaselineSaveEnded, now, slot, record)
    }
}

/// What one save works on, away from the supervisor's own state.
pub struct Job {
    pub file: WorkersFile,
    pub slot: u8,
    pub record: SlotRecord,
    pub request: Request,
    pub verdict: Verdict,
}

/// What became of it.
pub struct Done {
    pub request: Request,
    pub outcome: Outcome,
    /// The device was removed, or why the slot needs a person.
    pub removed: Result<(), String>,
}

/// A save under way beside the supervisor.
pub struct Saving {
    pub request: Request,
    thread: JoinHandle<Done>,
}

impl Saving {
    pub fn begin(job: Job, machine: impl Machine + Send + 'static) -> Self {
        Self {
            request: job.request.clone(),
            thread: std::thread::spawn(move || job.run(&machine)),
        }
    }

    pub fn is_finished(&self) -> bool {
        self.thread.is_finished()
    }

    pub fn end(self) -> Done {
        self.thread.join().unwrap_or_else(|_| Done {
            request: self.request,
            outcome: Err(reason::INTERRUPTED.into()),
            removed: Err("Saving the device stopped in the middle.".into()),
        })
    }
}

impl Job {
    /// Seals the device if that is still to be done, and removes it in every case.
    pub fn run(self, machine: &dyn Machine) -> Done {
        let outcome = match &self.verdict {
            Verdict::Over(reason) => Err(reason.clone()),
            Verdict::Began => began(&self.file, &self.request),
            Verdict::Seal => self.seal(machine).map_err(str::to_owned),
        };
        let removed = recover::after_restart(&self.file, self.slot, &self.record, machine);
        Done {
            request: self.request,
            outcome,
            removed: removed.map(drop),
        }
    }

    fn seal(&self, machine: &dyn Machine) -> Result<String, &'static str> {
        let (file, request) = (&self.file, &self.request);
        if !take(file, self.slot) {
            return Err(reason::NOT_SEALED);
        }
        // The file as it is now, not as the worker was started with.
        if !save::allows(&file.save, &request.name) {
            return Err(reason::NOT_ALLOWED);
        }
        let (record, storage, _locks) = recover::at_rest(file, self.slot, &self.record, machine)
            .map_err(|_| reason::MISMATCH)?;
        let same = |known: &Option<String>, asked: &str| {
            known
                .as_deref()
                .is_some_and(|known| known.eq_ignore_ascii_case(asked))
        };
        if !same(&record.generation, &request.generation) || !same(&record.device, &request.device)
        {
            return Err(reason::MISMATCH);
        }
        let like = record
            .recipe
            .as_deref()
            .and_then(|recipe| Baseline::load(&file.pool, sandbox::baseline(recipe)).ok())
            .ok_or(reason::NOT_SEALED)?;
        let room = || {
            host::read(&file.pool)
                .free_disk_gb
                .is_some_and(|free| free >= file.limits.free_disk_gb)
        };
        if !room() {
            return Err(reason::NO_ROOM);
        }
        let stopped = Stopped {
            state: &file.daemon_state(self.slot),
            storage: &storage,
            expected_build: None,
            // A worker says that a device is ready only after both.
            whole: true,
            quiet: true,
        };
        let mut step = |_: image::Step| if room() { Ok(()) } else { Err(image::NO_ROOM) };
        seal::seal(
            &file.pool,
            &request.name,
            &like,
            &stopped,
            machine,
            &mut step,
        )
        .map(|version| version.digest())
        .map_err(|refused| refused.code)
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use std::cell::RefCell;

    use tether_fleet_client::worker::Platform;

    use crate::workers::recover::tests::{GENERATION, UDID, World, replace_marker, world};
    use crate::workers::recover::{Guests, SIMULATORS};
    use crate::workers::run::load_slot;
    use crate::workers::{marker, now_ms};

    const SIMULATOR: &str = "com.apple.CoreSimulator.SimDeviceType.iPhone-17@com.apple.CoreSimulator.SimRuntime.iOS-27-0";
    const OTHER: &str = "00000000-0000-0000-0000-00000000A002";

    #[derive(Default)]
    struct Fake {
        deleted: RefCell<Vec<String>>,
        /// The place in the pool that must remain locked through sealing.
        reserved: Option<std::path::PathBuf>,
        /// Goes on running whatever it is told.
        runs: bool,
        /// Its runtime was removed.
        gone: bool,
        /// macOS does not delete it.
        stays: bool,
    }

    impl Guests for Fake {
        fn delete_simulator(&self, set: &Path, udid: &str) -> Result<(), String> {
            if self.stays {
                return Err("macOS did not delete the simulator.".into());
            }
            self.deleted.borrow_mut().push(udid.to_owned());
            std::fs::remove_dir_all(set.join(udid)).map_err(|_| "gone".into())
        }
        fn emulator_process(&self, _: &str) -> Result<Option<i32>, String> {
            Ok(None)
        }
    }

    impl Machine for Fake {
        fn simulator_runs(&self, _: &Path, _: &str) -> Result<bool, String> {
            Ok(self.runs)
        }
        fn shut_down_simulator(&self, _: &Path, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn build_of(&self, _: &Baseline) -> Option<String> {
            if let Some(pool_slot) = &self.reserved {
                assert!(store::DirLock::held_by_writer(pool_slot).unwrap());
            }
            (!self.gone).then(|| "24A434".into())
        }
    }

    fn request(stage: Stage) -> Request {
        Request {
            version: 1,
            name: "shop@1".into(),
            save: "5f2a".into(),
            device: UDID.into(),
            generation: GENERATION.into(),
            stage,
            reason: None,
        }
    }

    /// Slot 1 with a device somebody signed in on, as its worker leaves it for a save.
    fn held(request: &Request) -> World {
        let mut world = world();
        let file = &mut world.file;
        file.save = vec!["shop".into()];
        file.limits.free_disk_gb = 0.0;
        Baseline::create(&file.pool, "phone@1", Platform::Ios, SIMULATOR).unwrap();
        let state = file.daemon_state(1);
        let data = state.join(SIMULATORS).join(UDID).join("data");
        std::fs::create_dir(&data).unwrap();
        std::fs::write(data.join("note"), "signed in").unwrap();
        request.write(&state).unwrap();
        world
    }

    fn run(world: &World, machine: &Fake) -> Done {
        let (request, verdict) = left(&world.file, 1).unwrap();
        let job = Job {
            file: world.file.clone(),
            slot: 1,
            record: load_slot(&world.file, 1),
            request,
            verdict,
        };
        job.run(machine)
    }

    fn images(world: &World) -> usize {
        std::fs::read_dir(world.file.pool.join(".tether-images"))
            .map_or(0, |entries| entries.filter(|one| one.is_ok()).count())
    }

    /// Nothing of the slot's device is left for another hold.
    fn clean(world: &World) {
        let device = world.file.daemon_state(1).join(SIMULATORS).join(UDID);
        assert!(!device.exists());
        assert!(!world.file.pool.join("2").join(marker::OCCUPIED).exists());
    }

    #[test]
    fn a_device_that_waits_to_be_saved_becomes_a_version_and_is_removed() {
        let world = held(&request(Stage::Ready));
        let slot = world.file.pool.join("2");
        let machine = Fake {
            reserved: Some(slot.clone()),
            ..Fake::default()
        };
        let done = run(&world, &machine);
        assert!(!store::DirLock::held(&slot).unwrap());
        let digest = done.outcome.clone().unwrap();
        assert_eq!(done.removed, Ok(()));
        assert_eq!(*machine.deleted.borrow(), [UDID]);
        clean(&world);
        let saved = Baseline::load(&world.file.pool, "shop@1").unwrap();
        assert_eq!(saved.digest(), digest);
        assert_eq!(saved.image().unwrap().source, UDID);
        assert_eq!(saved.spec(), SIMULATOR);

        let record = load_slot(&world.file, 1);
        let event = ended(now_ms(), 1, &record, &done.request, &done.outcome);
        let more = event.more.unwrap();
        assert_eq!(event.reason.as_deref(), Some("saved"));
        assert_eq!(more.save.as_deref(), Some("5f2a"));
        assert_eq!(more.digest, Some(digest.clone()));

        // A supervisor that was killed before it told the end finds the version, and makes no
        // second one.
        assert_eq!(left(&world.file, 1).unwrap().1, Verdict::Began);
        assert_eq!(run(&world, &machine).outcome, Ok(digest));
        assert_eq!(images(&world), 1);
        forget(&world.file, 1);
        assert_eq!(left(&world.file, 1), None);
    }

    #[test]
    fn a_ready_save_cannot_publish_without_its_original_pool_place() {
        let ready = || held(&request(Stage::Ready));
        let refused = |world: &World| {
            let result = run(world, &Fake::default());
            assert_eq!(result.outcome, Err(reason::MISMATCH.into()));
            assert_eq!(images(world), 0);
            assert!(Baseline::load(&world.file.pool, "shop@1").is_err());
            result.removed
        };
        let missing = ready();
        std::fs::remove_dir(missing.file.pool.join("2").join(marker::OCCUPIED)).unwrap();
        // Recovery can still remove the logged device from its private set.
        refused(&missing).unwrap();
        clean(&missing);

        for busy in [true, false] {
            let world = ready();
            let slot = world.file.pool.join("2");
            let marker = slot.join(marker::OCCUPIED);
            let _lock = if busy {
                Some(store::DirLock::try_take(&slot).unwrap().unwrap())
            } else {
                replace_marker(&marker, &world.file.state.join("saved"));
                None
            };
            assert!(refused(&world).is_err());
            assert!(marker.exists());
            assert!(
                world
                    .file
                    .daemon_state(1)
                    .join(SIMULATORS)
                    .join(UDID)
                    .exists()
            );
        }
    }

    #[test]
    fn a_refused_save_leaves_neither_a_version_nor_a_device() {
        type Change = fn(&mut WorkersFile, &mut Fake);
        let keep: Change = |_, _| {};
        let cases: [(&str, Request, Change); 7] = [
            (
                reason::MISMATCH,
                Request {
                    generation: "0F1E2D3C-0000-4000-8000-00000000A002".into(),
                    ..request(Stage::Ready)
                },
                keep,
            ),
            (
                reason::MISMATCH,
                Request {
                    device: OTHER.into(),
                    ..request(Stage::Ready)
                },
                keep,
            ),
            (reason::NOT_ALLOWED, request(Stage::Ready), |file, _| {
                file.save.clear();
            }),
            (reason::NO_ROOM, request(Stage::Ready), |file, _| {
                file.limits.free_disk_gb = 1e9;
            }),
            (
                reason::NOT_SHUT_DOWN,
                request(Stage::Ready),
                |_, machine| {
                    machine.runs = true;
                },
            ),
            (reason::RUNTIME_GONE, request(Stage::Ready), |_, machine| {
                machine.gone = true;
            }),
            (reason::NAME_TAKEN, request(Stage::Ready), |file, _| {
                Baseline::create(&file.pool, "shop@1", Platform::Ios, SIMULATOR).unwrap();
            }),
        ];
        for (reason, request, change) in cases {
            let mut world = held(&request);
            let mut machine = Fake::default();
            change(&mut world.file, &mut machine);
            let done = run(&world, &machine);
            assert_eq!(done.outcome, Err(reason.to_owned()));
            assert_eq!(done.removed, Ok(()), "{reason}");
            assert_eq!(images(&world), 0, "{reason}");
            clean(&world);
        }
    }

    #[test]
    fn a_save_that_was_interrupted_is_dropped_and_never_begun_again() {
        // The worker was killed before the device was quiet and off.
        let world = held(&request(Stage::Accepted));
        let done = run(&world, &Fake::default());
        assert_eq!(done.outcome, Err(reason::INTERRUPTED.into()));
        assert_eq!(images(&world), 0);
        clean(&world);

        // The supervisor was killed while it copied the device.
        let world = held(&request(Stage::Ready));
        assert!(take(&world.file, 1));
        let store = world.file.pool.join(".tether-images");
        for part in [&store, &store.join(".sealing-5f2a")] {
            crate::workers::store::ensure_dir(part).unwrap();
        }
        let done = run(&world, &Fake::default());
        assert_eq!(done.outcome, Err(reason::INTERRUPTED.into()));
        assert_eq!(images(&world), 0);
        clean(&world);

        // The machine restarted: the files may not all be on the disk.
        let world = held(&request(Stage::Ready));
        let (_, outcome) = without_sealing(&world.file, 1).unwrap();
        assert_eq!(outcome, Err(reason::INTERRUPTED.into()));
    }

    #[test]
    fn a_reason_the_worker_gave_is_told_and_a_device_that_cannot_be_removed_needs_a_person() {
        let world = held(&Request {
            reason: Some(reason::NOT_QUIET.into()),
            ..request(Stage::Failed)
        });
        let machine = Fake {
            stays: true,
            ..Fake::default()
        };
        let done = run(&world, &machine);
        assert_eq!(done.outcome, Err(reason::NOT_QUIET.into()));
        assert!(done.removed.is_err());

        // A command without a supervisor tells the same end, once.
        let record = load_slot(&world.file, 1);
        drop_request(&world.file, 1, &record);
        drop_request(&world.file, 1, &record);
        let told = tell::waiting(&world.file);
        assert_eq!(told.len(), 1);
        assert_eq!(told[0]["reason"], reason::NOT_QUIET);
        assert_eq!(told[0]["more"]["save"], "5f2a");
    }

    #[test]
    fn a_file_that_is_no_request_changes_nothing() {
        let world = held(&request(Stage::Ready));
        let path = world.file.daemon_state(1).join(FILE);
        for text in ["", "{}", "not json", r#"{"version":2}"#] {
            std::fs::write(&path, text).unwrap();
            assert_eq!(left(&world.file, 1), None, "{text}");
        }
    }
}

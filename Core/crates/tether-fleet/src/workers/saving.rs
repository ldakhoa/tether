//! The supervisor's half of saving a device somebody held through the hub.
//!
//! The worker leaves a request in its state folder (see [`tether_hub_link::baseline::save`]) and
//! ends without deleting the device. The supervisor owns the pool and the end of every slot, so it
//! seals the device here, beside its loop, and then removes it the way a parked slot is
//! recovered, whether or not a version came of it. It starts to seal once: a request it took
//! before and did not finish is only looked at.

use std::path::Path;
use std::thread::JoinHandle;

use rustix::fs::{AtFlags, CWD, RenameFlags, renameat_with, unlinkat};
use tether_fleet_client::worker::{Baseline, MISSING, image, private_dir};
use tether_hub_link::baseline::save::{self, FILE, LIMIT, Request, Stage, TAKEN, reason};
use tether_hub_link::protocol::{HostEvent, HostEventKind, More};

use super::config::WorkersFile;
use super::slots::SlotRecord;
use super::{child, host, recover, sandbox, store, tell};
use crate::baseline::seal::{self, Machine, Stopped};

mod receipt;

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
    let file = store::WorkerFile::open(&path, false).ok()??;
    Request::parse(&file.snapshot(LIMIT).ok()?)
}

/// The request a worker left on this slot. Nothing for every other hold, and for a file that is
/// not a request: such a slot ends as it always did.
pub fn left(file: &WorkersFile, slot: u8) -> Option<(Request, Verdict)> {
    // Only the supervisor's original request may name the booking after a claim.
    // A missing or substituted worker file must not start another copy.
    private_dir(CWD, &file.slot_dir(slot)).ok()?;
    let path = file.slot_dir(slot).join(receipt::NAME);
    let damaged = match receipt::load(&path, file, slot) {
        Ok(Some(proof)) => return Some((proof.request(), Verdict::Began)),
        Ok(None) => false,
        Err(_) => true,
    };
    let state = file.daemon_state(slot);
    if let Some(request) = read(&state, TAKEN) {
        return Some((request, Verdict::Began));
    }
    let request = read(&state, FILE)?;
    if damaged {
        return Some((request, Verdict::Over(reason::MISMATCH.into())));
    }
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
    let Ok(dir) = private_dir(CWD, &state) else {
        return false;
    };
    renameat_with(&dir, FILE, &dir, TAKEN, RenameFlags::NOREPLACE).is_ok()
        && std::fs::File::from(dir).sync_all().is_ok()
}

/// Require the same complete request on exactly one side of the claim. A failed
/// read, another link or a second request cannot stand in for absence.
fn matching_request<'a>(
    path: &'a Path,
    other: &str,
    record: &SlotRecord,
    request: &Request,
) -> Option<store::WorkerFile<'a>> {
    let file = store::WorkerFile::open(path, false).ok()??;
    let actual = Request::parse(&file.snapshot(LIMIT).ok()?)?;
    (request.stage == Stage::Ready
        && request.reason.is_none()
        && !record.seen.unconfirmed
        && recover::is_uuid(&request.generation)
        && record
            .generation
            .as_deref()?
            .eq_ignore_ascii_case(&request.generation)
        && record.same_device(record.device.as_deref()?, &request.device)
        && actual == *request
        && file.missing(other)
        && file.unchanged())
    .then_some(file)
}

/// Removes the request once its end is told, and before another worker uses the slot.
pub fn forget(file: &WorkersFile, slot: u8) {
    let Ok(owner) = private_dir(CWD, &file.slot_dir(slot)) else {
        return;
    };
    let Ok(dir) = private_dir(&owner, Path::new("daemon")) else {
        return;
    };
    for name in [FILE, TAKEN] {
        if !matches!(
            unlinkat(&dir, name, AtFlags::empty()),
            Ok(()) | Err(rustix::io::Errno::NOENT)
        ) {
            return;
        }
    }
    receipt::forget(file, slot, &owner, &dir);
}

/// The last provisioning event may have reached the log before it reached the
/// slot record. Only fill a missing device for an already known reservation.
/// Keep the descriptor until the saved version has been checked.
fn logged_source<'a>(path: &'a Path, record: &SlotRecord) -> Option<store::WorkerFile<'a>> {
    let pool = record.pool_slot.as_deref()?;
    if !(1..=super::marker::POOL_SLOTS).any(|id| id.to_string() == pool) {
        return None;
    }
    let log = store::WorkerFile::open(path, false).ok()??;
    let bytes = log.snapshot(child::LOG_LIMIT).ok()?;
    let mut reserved = false;
    let mut made = false;
    for line in bytes.split_inclusive(|&byte| byte == b'\n') {
        let line = line.strip_suffix(b"\n")?;
        if line.len() > child::LINE_LIMIT {
            return None;
        }
        let fields =
            serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(line).ok()?;
        match fields.get("event")?.as_str()? {
            "pool_reserved"
                if !reserved
                    && fields.contains_key("worker_generation")
                    && fields.contains_key("pool_slot") =>
            {
                reserved = true
            }
            // Every repeat must still match the original request and place below.
            "provisioned" if reserved && fields.contains_key("device") => made = true,
            "pool_reserved" | "provisioned" | "retired" | "slot_closed" | "cleanup_unconfirmed" => {
                return None;
            }
            "save_ready" if !made => return None,
            _ => {}
        }
        if reserved && !record.matches_identity(&fields) {
            return None;
        }
    }
    (made && log.unchanged()).then_some(log)
}

/// How a save ended that began before this supervisor, or before the machine restarted. The
/// version is there whole or not at all, and only the device of this request can be its source.
fn began(file: &WorkersFile, slot: u8, record: &SlotRecord, request: &Request) -> Outcome {
    let mut record = record.clone();
    let path = child::current_log(file, slot);
    let evidence = if record.device.is_none() {
        record.device = Some(request.device.clone());
        Some(logged_source(&path, &record).ok_or(reason::MISMATCH)?)
    } else {
        None
    };
    let taken = file.daemon_state(slot).join(TAKEN);
    let claim = matching_request(&taken, FILE, &record, request).ok_or(reason::MISMATCH)?;
    let path = file.slot_dir(slot).join(receipt::NAME);
    let proof = receipt::load(&path, file, slot)?;
    let sealed = Baseline::load(&file.pool, &request.name).ok();
    if !claim.missing(FILE)
        || !claim.unchanged()
        || evidence.is_some_and(|log| !log.unchanged())
        || proof.as_ref().is_some_and(|proof| {
            !proof.matches(&record, request, &claim) || !proof.unchanged(file, slot)
        })
    {
        return Err(reason::MISMATCH.into());
    }
    if let Some(one) = &sealed
        && (record.platform != Some(one.platform())
            || !one
                .image()
                .is_some_and(|image| record.same_device(&image.source, &request.device)))
    {
        return Err(reason::MISMATCH.into());
    }
    match sealed {
        Some(one) if proof.is_some() => Ok(one.digest()),
        // A lone TAKEN can be from an older supervisor, or a stop before the
        // receipt reached disk. It cannot establish who asked for an existing version.
        Some(_) => Err(reason::MISMATCH.into()),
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
        Verdict::Began => began(file, slot, &super::run::load_slot(file, slot), &request),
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
            Verdict::Began => began(&self.file, self.slot, &self.record, &self.request),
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
        // The file as it is now, not as the worker was started with.
        if !save::allows(&file.save, &request.name) {
            return Err(reason::NOT_ALLOWED);
        }
        let (record, storage, _locks) = recover::at_rest(file, self.slot, &self.record, machine)
            .map_err(|_| reason::MISMATCH)?;
        let state = file.daemon_state(self.slot);
        matching_request(&state.join(FILE), TAKEN, &record, request).ok_or(reason::MISMATCH)?;
        if !take(file, self.slot) {
            return Err(reason::NOT_SEALED);
        }
        let taken = state.join(TAKEN);
        let claim = matching_request(&taken, FILE, &record, request).ok_or(reason::MISMATCH)?;
        // Never associate a pre-existing image of this device with a new claim.
        if Baseline::load(&file.pool, &request.name).err() != Some(MISSING) {
            return Err(reason::NAME_TAKEN);
        }
        let path = file.slot_dir(self.slot).join(receipt::NAME);
        let proof =
            receipt::create(&path, file, self.slot, request, &claim).ok_or(reason::NOT_SEALED)?;
        if !proof.matches(&record, request, &claim) || !claim.unchanged() || !claim.missing(FILE) {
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
            state: &state,
            storage: &storage,
            expected_build: None,
            // A worker says that a device is ready only after both.
            whole: true,
            quiet: true,
        };
        let mut step = |_: image::Step| {
            if !room() {
                return Err(image::NO_ROOM);
            }
            if !claim.missing(FILE) || !claim.unchanged() || !proof.unchanged(file, self.slot) {
                return Err("The worker's request changed during the save.");
            }
            Ok(())
        };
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
        builds: std::cell::Cell<usize>,
        replace_after_copy: Option<std::path::PathBuf>,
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
            self.builds.set(self.builds.get() + 1);
            if self.builds.get() == 2
                && let Some(path) = &self.replace_after_copy
            {
                // Even an identical replacement is not the request that was taken.
                store::write_private(path, &std::fs::read(path).unwrap()).unwrap();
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
    fn the_original_ready_request_must_still_be_the_only_one() {
        for change in ["replaced", "both", "unfinished", "reason", "alias"] {
            let ready = request(Stage::Ready);
            let world = held(&ready);
            let state = world.file.daemon_state(1);
            let mut job = Job {
                file: world.file.clone(),
                slot: 1,
                record: load_slot(&world.file, 1),
                request: ready.clone(),
                verdict: Verdict::Seal,
            };
            match change {
                "replaced" => Request {
                    save: "another".into(),
                    ..ready
                }
                .write(&state)
                .unwrap(),
                "both" => store::write_private(&state.join(TAKEN), b"older").unwrap(),
                "unfinished" => request(Stage::Accepted).write(&state).unwrap(),
                "reason" => {
                    job.request.reason = Some(reason::NOT_QUIET.into());
                    job.request.write(&state).unwrap();
                }
                "alias" => std::fs::hard_link(state.join(FILE), state.join("other")).unwrap(),
                _ => unreachable!(),
            }
            let result = job.run(&Fake::default());
            assert_eq!(result.outcome, Err(reason::MISMATCH.into()), "{change}");
            assert_eq!(images(&world), 0, "{change}");
            if change == "both" {
                assert_eq!(std::fs::read(state.join(TAKEN)).unwrap(), b"older");
            }
        }
    }

    #[test]
    fn a_claim_replaced_after_the_copy_cannot_publish() {
        let world = held(&request(Stage::Ready));
        let machine = Fake {
            replace_after_copy: Some(world.file.daemon_state(1).join(TAKEN)),
            ..Fake::default()
        };
        let result = run(&world, &machine);
        assert_eq!(machine.builds.get(), 2);
        assert_eq!(result.outcome, Err(reason::NOT_SEALED.into()));
        assert_eq!(images(&world), 0);
        assert!(Baseline::load(&world.file.pool, "shop@1").is_err());
    }

    fn proof(file: &WorkersFile) -> std::path::PathBuf {
        file.slot_dir(1).join("save-claim.json")
    }

    #[test]
    fn replacing_the_supervisors_receipt_before_publication_refuses_the_copy() {
        let world = held(&request(Stage::Ready));
        let machine = Fake {
            replace_after_copy: Some(proof(&world.file)),
            ..Fake::default()
        };
        let result = run(&world, &machine);
        assert_eq!(machine.builds.get(), 2);
        assert_eq!(result.outcome, Err(reason::NOT_SEALED.into()));
        assert_eq!(images(&world), 0);
        clean(&world);
    }

    #[test]
    fn a_changed_save_id_cannot_receive_the_original_bookings_result() {
        let original = request(Stage::Ready);
        let world = held(&original);
        let file = &world.file;
        let machine = Fake::default();
        let digest = run(&world, &machine).outcome.unwrap();
        let state = file.daemon_state(1);
        // Change only the booking's save id in place. There is still just one claim.
        let mut changed = original.clone();
        changed.save = "5f2b".into();
        std::fs::write(state.join(TAKEN), serde_json::to_vec(&changed).unwrap()).unwrap();
        assert!(!state.join(FILE).exists());
        let refused = Err(reason::MISMATCH.to_owned());
        assert_eq!(
            without_sealing(file, 1),
            Some((original.clone(), refused.clone()))
        );
        let done = run(&world, &machine);
        assert_eq!(done.request, original);
        assert_eq!(done.outcome, refused);
        assert_eq!(machine.builds.get(), 2);
        let record = load_slot(file, 1);
        drop_request(file, 1, &record);
        drop_request(file, 1, &record);
        let events = tell::waiting(file);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["more"]["save"], original.save);
        assert_eq!(events[0]["reason"], reason::MISMATCH);
        assert!(events[0]["more"]["digest"].is_null());
        assert!(!proof(file).exists());
        assert_eq!(left(file, 1), None);
        assert_eq!(
            Baseline::load(&file.pool, &original.name).unwrap().digest(),
            digest
        );
        assert_eq!(images(&world), 1);
        clean(&world);
    }

    #[test]
    fn an_unproven_claim_cannot_recover_a_digest_or_repeat_the_save() {
        for change in [
            "missing",
            "damaged",
            "edited",
            "replaced",
            "linked",
            "other_pool",
        ] {
            let ready = request(Stage::Ready);
            let mut world = held(&ready);
            let machine = Fake::default();
            let digest = run(&world, &machine).outcome.unwrap();
            let file = &mut world.file;
            let path = proof(file);
            match change {
                "missing" => {
                    if path.exists() {
                        std::fs::remove_file(&path).unwrap();
                    }
                }
                "damaged" => store::write_private(&path, b"{}").unwrap(),
                "edited" => {
                    let bytes = std::fs::read_to_string(&path).unwrap();
                    let edited = bytes.replace(&ready.save, "5f2b");
                    assert_ne!(edited, bytes);
                    std::fs::write(&path, edited).unwrap();
                }
                "replaced" => store::write_private(&path, &std::fs::read(&path).unwrap()).unwrap(),
                "linked" => std::fs::hard_link(&path, path.with_extension("other")).unwrap(),
                "other_pool" => {
                    // The same saved image, moved into a different private pool.
                    let other = file.state.join("other-pool");
                    store::ensure_dir(&other).unwrap();
                    store::ensure_dir(&other.join("1")).unwrap();
                    std::fs::rename(
                        file.pool.join(".tether-images"),
                        other.join(".tether-images"),
                    )
                    .unwrap();
                    file.pool = other;
                }
                _ => unreachable!(),
            }
            assert_eq!(
                without_sealing(file, 1),
                Some((ready.clone(), Err(reason::MISMATCH.into()))),
                "{change}"
            );
            assert_eq!(
                Baseline::load(&file.pool, &ready.name).unwrap().digest(),
                digest
            );
            assert_eq!(
                run(&world, &machine).outcome,
                Err(reason::MISMATCH.into()),
                "{change}"
            );
            assert_eq!(machine.builds.get(), 2, "{change}");
            assert_eq!(images(&world), 1);
        }
    }

    #[test]
    fn a_receipt_requires_the_original_pool_place_and_taken_request() {
        let original = request(Stage::Ready);
        let world = held(&original);
        let file = &world.file;
        let digest = run(&world, &Fake::default()).outcome.unwrap();
        let mut record = load_slot(file, 1);
        let refuse = || {
            assert_eq!(
                without_sealing(file, 1),
                Some((original.clone(), Err(reason::MISMATCH.into())))
            );
        };
        record.pool_slot = Some("1".into());
        crate::workers::run::save_slot(file, 1, &record).unwrap();
        refuse();
        record.pool_slot = Some("2".into());
        crate::workers::run::save_slot(file, 1, &record).unwrap();
        assert_eq!(
            without_sealing(file, 1),
            Some((original.clone(), Ok(digest)))
        );
        let taken = file.daemon_state(1).join(TAKEN);
        store::write_private(&taken, &std::fs::read(&taken).unwrap()).unwrap();
        refuse();
        std::fs::remove_file(&taken).unwrap();
        refuse();
        forget(file, 1);
        assert!(!proof(file).exists());
        assert_eq!(left(file, 1), None);
    }

    #[test]
    fn a_version_already_in_the_pool_cannot_become_a_new_bookings_receipt() {
        let ready = request(Stage::Ready);
        let previous = held(&ready);
        let digest = run(&previous, &Fake::default()).outcome.unwrap();
        let fresh = Request {
            save: "5f2b".into(),
            ..ready
        };
        let world = held(&fresh);
        let file = &world.file;
        std::fs::rename(
            previous.file.pool.join(".tether-images"),
            file.pool.join(".tether-images"),
        )
        .unwrap();
        let machine = Fake::default();
        assert_eq!(
            run(&world, &machine).outcome,
            Err(reason::NAME_TAKEN.into())
        );
        assert_eq!(machine.builds.get(), 0);
        assert!(!proof(file).exists());
        assert_eq!(
            without_sealing(file, 1),
            Some((fresh, Err(reason::MISMATCH.into())))
        );
        assert_eq!(
            Baseline::load(&file.pool, "shop@1").unwrap().digest(),
            digest
        );
        clean(&world);
    }

    #[test]
    fn a_stale_supervisor_receipt_is_never_reused_or_overwritten() {
        let world = held(&request(Stage::Ready));
        let path = proof(&world.file);
        store::write_private(&path, b"earlier").unwrap();
        let machine = Fake::default();
        let done = run(&world, &machine);
        assert_eq!(done.outcome, Err(reason::MISMATCH.into()));
        assert_eq!(machine.builds.get(), 0);
        forget(&world.file, 1);
        assert_eq!(std::fs::read(&path).unwrap(), b"earlier");
        assert_eq!(images(&world), 0);
        clean(&world);
    }

    #[test]
    fn a_missing_claim_cannot_turn_an_interrupted_save_back_into_a_ready_one() {
        let original = request(Stage::Ready);
        let world = held(&original);
        let file = &world.file;
        let machine = Fake {
            gone: true,
            stays: true,
            ..Fake::default()
        };
        assert_eq!(
            run(&world, &machine).outcome,
            Err(reason::RUNTIME_GONE.into())
        );
        assert_eq!(
            without_sealing(file, 1),
            Some((original.clone(), Err(reason::INTERRUPTED.into())))
        );
        let state = file.daemon_state(1);
        std::fs::rename(state.join(TAKEN), state.join(FILE)).unwrap();
        let next = Fake::default();
        assert_eq!(run(&world, &next).outcome, Err(reason::MISMATCH.into()));
        assert_eq!(next.builds.get(), 0);
        assert_eq!(images(&world), 0);
        clean(&world);
    }

    #[test]
    fn a_begun_save_never_reports_an_older_success_for_a_new_request_or_slot() {
        for change in [
            "generation",
            "malformed",
            "device",
            "platform",
            "new",
            "stage",
            "reason",
        ] {
            let ready = request(Stage::Ready);
            let world = held(&ready);
            let state = world.file.daemon_state(1);
            let machine = Fake::default();
            let digest = run(&world, &machine).outcome.unwrap();
            assert_eq!(
                without_sealing(&world.file, 1).unwrap().1,
                Ok(digest.clone())
            );
            let mut record = load_slot(&world.file, 1);
            let mut taken = ready.clone();
            match change {
                "generation" => record.generation = Some(OTHER.into()),
                "malformed" => {
                    taken.generation = "ab".into();
                    record.generation = Some(taken.generation.clone());
                }
                "device" => record.device = None,
                "platform" => record.platform = Some(Platform::Android),
                "new" => Request {
                    save: "another".into(),
                    ..ready
                }
                .write(&state)
                .unwrap(),
                "stage" => taken.stage = Stage::Accepted,
                "reason" => taken.reason = Some(reason::NOT_QUIET.into()),
                _ => unreachable!(),
            }
            crate::workers::run::save_slot(&world.file, 1, &record).unwrap();
            store::write_private(&state.join(TAKEN), &serde_json::to_vec(&taken).unwrap()).unwrap();
            assert_eq!(
                without_sealing(&world.file, 1).unwrap().1,
                Err(reason::MISMATCH.into()),
                "{change}"
            );
            assert_eq!(
                run(&world, &machine).outcome,
                Err(reason::MISMATCH.into()),
                "{change}"
            );
            assert_eq!(
                Baseline::load(&world.file.pool, "shop@1").unwrap().digest(),
                digest
            );
            assert_eq!(images(&world), 1);
        }
    }

    #[test]
    fn a_begun_save_requires_a_consistent_log_to_fill_a_missing_device() {
        use crate::workers::run::save_slot;
        let ready = request(Stage::Ready);
        let world = held(&ready);
        let file = &world.file;
        let digest = run(&world, &Fake::default()).outcome.unwrap();
        let mut record = load_slot(file, 1);
        record.generation = Some(GENERATION.to_ascii_lowercase());
        record.device = None;
        record.pool_slot = Some("2".into());
        save_slot(file, 1, &record).unwrap();
        let path = child::current_log(file, 1);
        let reserved = serde_json::json!({"event":"pool_reserved", "worker_generation":GENERATION, "pool_slot":"2"});
        let made = serde_json::json!({"event":"provisioned", "device":UDID.to_ascii_lowercase()});
        let conflict = serde_json::json!({"event":"save_ready", "device":OTHER});
        let valid = format!("{reserved}\n{made}\n");
        let outcome = || without_sealing(file, 1).unwrap().1;
        for log in [
            format!("{reserved}\n{made}"),
            format!("{made}\n{reserved}\n"),
            format!("{valid}{conflict}\n"),
            format!("{valid}{reserved}\n{made}\n"),
            format!("{valid}{{\"event\":\"retired\"}}\n"),
            valid.replace(GENERATION, OTHER),
            valid.replace("\"pool_slot\":\"2\"", "\"pool_slot\":\"1\""),
            valid.replace(&UDID.to_ascii_lowercase(), OTHER),
        ] {
            store::write_private(&path, log.as_bytes()).unwrap();
            assert_eq!(outcome(), Err(reason::MISMATCH.into()), "{log}");
        }
        for conflict in [
            serde_json::json!({"event":"provisioned"}),
            serde_json::json!({"event":"provisioned","device":OTHER}),
            serde_json::json!({"event":"provisioned","device":UDID,"worker_generation":OTHER}),
            serde_json::json!({"event":"provisioned","device":UDID,"pool_slot":"1"}),
            serde_json::json!({"event":"provisioned","device":UDID,"platform":"android"}),
        ] {
            let log = format!("{valid}{conflict}\n{made}\n");
            store::write_private(&path, log.as_bytes()).unwrap();
            assert_eq!(outcome(), Err(reason::MISMATCH.into()), "{log}");
        }
        let same = serde_json::json!({"event":"provisioned","device":UDID,
            "worker_generation":GENERATION,"pool_slot":"2","platform":"ios"});
        for log in [
            format!("{valid}{made}\n"),
            format!("{valid}{same}\n"),
            valid,
        ] {
            store::write_private(&path, log.as_bytes()).unwrap();
            assert_eq!(outcome(), Ok(digest.clone()), "{log}");
        }
        record.pool_slot = None;
        save_slot(file, 1, &record).unwrap();
        assert_eq!(outcome(), Err(reason::MISMATCH.into()));
        record.pool_slot = Some("2".into());
        save_slot(file, 1, &record).unwrap();
        std::fs::hard_link(&path, path.with_extension("alias")).unwrap();
        assert_eq!(outcome(), Err(reason::MISMATCH.into()));
        assert_eq!(
            Baseline::load(&file.pool, "shop@1").unwrap().digest(),
            digest
        );
        assert_eq!(images(&world), 1);
    }

    #[test]
    fn a_linked_state_cannot_confirm_or_forget_another_slots_request() {
        let world = held(&request(Stage::Ready));
        let file = &world.file;
        run(&world, &Fake::default()).outcome.unwrap();
        let state = file.daemon_state(1);
        let other = state.with_file_name("other-state");
        std::fs::rename(&state, &other).unwrap();
        std::os::unix::fs::symlink(&other, &state).unwrap();
        assert_eq!(without_sealing(file, 1), None);
        forget(file, 1);
        assert!(other.join(TAKEN).is_file());
    }

    #[test]
    fn a_different_save_cannot_replace_the_one_already_begun() {
        let ready = request(Stage::Ready);
        let world = held(&ready);
        let state = world.file.daemon_state(1);
        assert!(take(&world.file, 1));
        Request {
            save: "another".into(),
            ..ready.clone()
        }
        .write(&state)
        .unwrap();
        assert!(!take(&world.file, 1));
        assert_eq!(read(&state, TAKEN).unwrap(), ready);
        assert_eq!(read(&state, FILE).unwrap().save, "another");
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

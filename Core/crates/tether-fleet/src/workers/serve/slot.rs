//! A worker's place in the pool: one numbered folder that no other worker uses until the device
//! made in it is gone.
//!
//! The rules are those of the Mac's workers, so both kinds of supervisor and `tether-fleet pool`
//! read the same folders. An exclusive rename publishes the reservation. Losing the process never
//! frees the place while its device might still run: only [`PoolSlot::release`] does, or recovery.
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustix::fs::{
    AtFlags, CWD, FlockOperation, Mode, RenameFlags, XattrFlags, fgetxattr, flock, fsetxattr,
    mkdirat, renameat_with, statat, unlinkat,
};
use rustix::io::Errno;
use tether_fleet_client::worker::{Platform, private_dir};

use crate::workers::marker::{self, Identity};
use crate::workers::paths::POOL_DRAIN;

const WARM_BOOTS: &str = ".tether-warm-boots";
/// How long a warm worker waits for its turn to start its device.
const WARM_WAIT: Duration = Duration::from_secs(120);
const WARM_POLL: Duration = Duration::from_millis(250);

fn folder(parent: impl AsFd, path: impl AsRef<Path>) -> Result<OwnedFd, String> {
    private_dir(parent, path.as_ref()).map_err(|error| {
        match error {
            Errno::ACCESS | Errno::PERM => {
                "Fleet pool directories must be private and owned by this user."
            }
            _ => "Cannot open the Fleet worker pool or slot.",
        }
        .into()
    })
}

fn exists(parent: impl AsFd, name: &str, failed: &str) -> Result<bool, String> {
    match statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => Ok(true),
        Err(Errno::NOENT) => Ok(false),
        Err(_) => Err(failed.into()),
    }
}

fn identity(fd: &OwnedFd) -> Result<Identity, String> {
    marker::identity(fd).map_err(|_| "Cannot identify the Fleet worker directory.".into())
}

/// A reserved slot serves one platform or stays free for devices that start on demand. The rules
/// gate new work only: retirement relies on the record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Restrictions {
    ios: bool,
    android: bool,
    on_demand: bool,
}

impl Restrictions {
    fn read(slot: &OwnedFd) -> Result<Self, String> {
        let marked = |name: &str| -> Result<bool, String> {
            if !exists(slot, name, "Cannot check Fleet worker slot restrictions.")? {
                return Ok(false);
            }
            folder(slot, name).map(|_| true)
        };
        let rules = Self {
            ios: marked(marker::IOS_ONLY)?,
            android: marked(marker::ANDROID_ONLY)?,
            on_demand: marked(marker::ON_DEMAND)?,
        };
        if rules.ios && rules.android {
            return Err("A Fleet slot cannot be reserved for both platforms.".into());
        }
        Ok(rules)
    }

    /// Whether this worker may use the slot.
    fn admits(self, platform: Platform, warm: bool) -> bool {
        let excluded = match platform {
            Platform::Android => self.ios,
            Platform::Ios => self.android,
        };
        !excluded && !(warm && self.on_demand)
    }

    /// The least flexible slot goes first, which keeps general ones for work that needs them.
    fn priority(self) -> u8 {
        u8::from(self.on_demand) * 2 + u8::from(self.ios || self.android)
    }
}

/// Whether the pool takes no new workers. Anything at the marker's name closes it.
pub fn draining(pool: &Path) -> Result<bool, String> {
    is_draining(&folder(CWD, pool)?)
}

fn is_draining(pool: &OwnedFd) -> Result<bool, String> {
    exists(
        pool,
        POOL_DRAIN,
        "Cannot inspect the Fleet worker drain marker.",
    )
}

fn check_open(pool: &OwnedFd) -> Result<(), String> {
    if is_draining(pool)? {
        return Err("The Fleet worker pool is draining.".into());
    }
    Ok(())
}

/// Refuses while an earlier generation of this state still has its record in `slot`. A record that
/// is missing or damaged names nobody; its marker still keeps the slot taken.
fn check_prior(state: Identity, slot: &OwnedFd, name: &str) -> Result<(), String> {
    let occupant = match marker::dir(Some(slot), marker::OCCUPIED) {
        Ok(occupant) => occupant,
        Err(Errno::NOENT) => return Ok(()),
        Err(_) => return Err("Cannot inspect the Fleet pool occupancy marker.".into()),
    };
    let record = marker::read(&occupant)
        .map_err(|_| "Cannot read the Fleet pool generation.".to_string())?;
    match record {
        Some(record) if record.state == state && record.marker == identity(&occupant)? => {
            Err(format!(
                "Worker state already reserved in Fleet pool slot {name}. Inspect cleanup before \
                 restarting."
            ))
        }
        _ => Ok(()),
    }
}

/// The numbered folders that limit how many devices start at once in the background; empty
/// without a limit.
fn warm_boots(pool: &OwnedFd) -> Result<Vec<OwnedFd>, String> {
    if !exists(pool, WARM_BOOTS, "Cannot check the warm boot limit.")? {
        return Ok(Vec::new());
    }
    let directory = folder(pool, WARM_BOOTS)?;
    let mut slots = Vec::new();
    for number in 1..=marker::POOL_SLOTS {
        let name = number.to_string();
        if exists(&directory, &name, "Cannot check a warm boot slot.")? {
            slots.push(folder(&directory, &name)?);
        }
    }
    if slots.is_empty() {
        return Err("Create at least one private numbered directory in .tether-warm-boots.".into());
    }
    Ok(slots)
}

fn identities(folders: &[OwnedFd]) -> Result<Vec<Identity>, String> {
    folders.iter().map(identity).collect()
}

/// A lock on one of the pool's folders. A child process can hold a copy of the descriptor for a
/// moment, so the lock is given up by name and not by closing the file.
#[derive(Debug)]
pub struct Permit(OwnedFd);

impl Permit {
    fn take(folder: OwnedFd) -> Result<Option<Self>, String> {
        match flock(&folder, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(Some(Self(folder))),
            Err(Errno::WOULDBLOCK) => Ok(None),
            Err(_) => Err("Cannot lock a Fleet worker directory.".into()),
        }
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let _ = flock(&self.0, FlockOperation::Unlock);
    }
}

/// One worker's reservation. Dropping it gives up the lock and leaves the marker, so a place whose
/// device was not confirmed gone stays taken.
#[derive(Debug)]
pub struct PoolSlot {
    pub generation: String,
    pub number: u8,
    root: PathBuf,
    state: PathBuf,
    pool: OwnedFd,
    slot: Permit,
    occupant: OwnedFd,
    record: String,
    restrictions: Restrictions,
    warm: Vec<Identity>,
}

impl PoolSlot {
    /// Takes the first free place a worker may have. The caller holds the lock of
    /// `state`, the worker's own folder.
    pub fn reserve(
        root: &Path,
        state: &Path,
        platform: Platform,
        warm: bool,
    ) -> Result<Self, String> {
        let generation = uuid::Uuid::new_v4().to_string();
        let state_id = identity(&folder(CWD, state)?)?;
        let pool = folder(CWD, root)?;
        let boots = identities(&warm_boots(&pool)?)?;
        // Look at every slot before taking one: an earlier generation of this state may have a
        // higher one than the first that is free.
        let mut candidates = Vec::new();
        for number in 1..=marker::POOL_SLOTS {
            let name = number.to_string();
            if !exists(&pool, &name, "Cannot inspect the Fleet worker pool.")? {
                continue;
            }
            let slot = folder(&pool, &name)?;
            check_prior(state_id, &slot, &name)?;
            let rules = Restrictions::read(&slot)?;
            if rules.admits(platform, warm) {
                candidates.push((number, slot, rules));
            }
        }
        candidates.sort_by_key(|(_, _, rules)| std::cmp::Reverse(rules.priority()));
        for (number, slot, rules) in candidates {
            // A lock beside the marker, for the case that the marker gets removed by hand.
            let Some(lock) = Permit::take(slot)? else {
                continue;
            };
            if exists(
                &lock.0,
                marker::OCCUPIED,
                "Cannot inspect Fleet worker capacity.",
            )? {
                continue;
            }
            check_open(&pool)?;
            if Restrictions::read(&lock.0)? != rules {
                return Err("Fleet slot restrictions changed during admission.".into());
            }
            // A crash before the rename must not leave a marker that names nobody.
            let staging = format!("{}{generation}", marker::PREPARING);
            mkdirat(&lock.0, &staging, Mode::RWXU)
                .map_err(|_| "Cannot prepare Fleet worker capacity.")?;
            let occupant = folder(&lock.0, &staging)?;
            let record = record(
                &generation,
                number,
                [state_id, identity(&lock.0)?, identity(&occupant)?],
            );
            fsetxattr(
                &occupant,
                marker::ATTRIBUTE,
                record.as_bytes(),
                XattrFlags::CREATE,
            )
            .map_err(|_| {
                "Cannot record the Fleet worker generation. Inspect the slot and extended \
                 attribute support."
            })?;
            check_record(&occupant, &record)?;
            renameat_with(
                &lock.0,
                &staging,
                &lock.0,
                marker::OCCUPIED,
                RenameFlags::NOREPLACE,
            )
            .map_err(
                |_| "Cannot publish Fleet worker capacity. Inspect the slot before retrying.",
            )?;
            let reserved = Self {
                generation,
                number,
                root: root.to_owned(),
                state: state.to_owned(),
                pool,
                slot: lock,
                occupant,
                record,
                restrictions: rules,
                warm: boots,
            };
            reserved.verify()?;
            return Ok(reserved);
        }
        Err(
            "No free Fleet worker slot. Check capacity, slot restrictions and unconfirmed cleanup."
                .into(),
        )
    }

    /// Whether every folder of this reservation is still the one it was made with.
    pub fn verify(&self) -> Result<(), String> {
        let pool = folder(CWD, &self.root)?;
        if identity(&self.pool)? != identity(&pool)? {
            return Err("Fleet worker pool changed. Inspect the pool before reuse.".into());
        }
        let slot = folder(&pool, self.number.to_string())?;
        let occupant = folder(&slot, marker::OCCUPIED)?;
        let state = folder(CWD, &self.state)?;
        let now = record(
            &self.generation,
            self.number,
            [identity(&state)?, identity(&slot)?, identity(&occupant)?],
        );
        if now != self.record {
            return Err("Fleet worker directories changed. Inspect the pool before reuse.".into());
        }
        check_record(&self.occupant, &self.record)
    }

    /// [`Self::verify`], and that the pool still takes work in this place.
    pub fn verify_admission(&self) -> Result<(), String> {
        self.verify()?;
        check_open(&self.pool)?;
        if Restrictions::read(&self.slot.0)? != self.restrictions {
            return Err(
                "Fleet slot restrictions changed. Stop the pool before reconfiguring it.".into(),
            );
        }
        Ok(())
    }

    pub fn draining(&self) -> Result<bool, String> {
        is_draining(&self.pool)
    }

    /// Waits for this worker's turn to start its device in the background. `None` in a pool
    /// without a limit.
    pub async fn warm_boot(&self) -> Result<Option<Permit>, String> {
        self.warm_boot_within(WARM_WAIT).await
    }

    async fn warm_boot_within(&self, limit: Duration) -> Result<Option<Permit>, String> {
        let began = Instant::now();
        loop {
            self.verify_admission()?;
            let boots = warm_boots(&self.pool)?;
            if identities(&boots)? != self.warm {
                return Err(
                    "The warm boot limit changed. Stop the pool before reconfiguring it.".into(),
                );
            }
            if boots.is_empty() {
                return Ok(None);
            }
            for boot in boots {
                if let Some(permit) = Permit::take(boot)? {
                    // The pool may have closed while this took its turn.
                    self.verify_admission()?;
                    return Ok(Some(permit));
                }
            }
            if began.elapsed() >= limit {
                return Err("Timed out waiting for a Fleet warm boot slot.".into());
            }
            tokio::time::sleep(WARM_POLL).await;
        }
    }

    /// The turn of one worker at a time to give up its device for a drain or for memory.
    pub fn pressure_lock(&self) -> Result<Option<Permit>, String> {
        // A descriptor of its own: a lock on the one already open would be this process's for
        // as long as it runs.
        let pool = folder(&self.pool, ".")?;
        let permit = Permit::take(pool)?;
        self.verify()?;
        Ok(permit)
    }

    /// Frees the place. Only after the device is confirmed gone: it never removes anything but
    /// this generation's own marker.
    pub fn release(&self) -> Result<(), String> {
        self.verify()?;
        unlinkat(&self.slot.0, marker::OCCUPIED, AtFlags::REMOVEDIR).map_err(|_| {
            "Cannot release the Fleet worker slot. Inspect it before reuse.".to_string()
        })?;
        let _ = flock(&self.slot.0, FlockOperation::Unlock);
        Ok(())
    }
}

/// The text on a marker, as [`marker::Record`] reads it.
fn record(generation: &str, number: u8, folders: [Identity; 3]) -> String {
    let mut text = format!("{generation}:{number}");
    for Identity { dev, ino } in folders {
        // The device number is signed in the format, as macOS has it.
        text.push_str(&format!(":{}:{ino}", dev as i64));
    }
    text
}

fn check_record(occupant: &OwnedFd, record: &str) -> Result<(), String> {
    let mut buffer = [0u8; 256];
    match fgetxattr(occupant, marker::ATTRIBUTE, &mut buffer[..]) {
        Ok(count) if &buffer[..count] == record.as_bytes() => Ok(()),
        _ => Err("Fleet worker generation changed. Inspect the pool before reuse.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workers::store::{DirLock, ensure_dir};
    use std::os::unix::fs::PermissionsExt;

    struct Pool {
        root: tempfile::TempDir,
    }

    impl Pool {
        fn new(slots: &[(u8, &[&str])]) -> Self {
            let root = tempfile::tempdir().unwrap();
            std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
            let pool = Self { root };
            ensure_dir(&pool.path()).unwrap();
            for (number, marks) in slots {
                let slot = pool.path().join(number.to_string());
                ensure_dir(&slot).unwrap();
                for mark in *marks {
                    ensure_dir(&slot.join(mark)).unwrap();
                }
            }
            pool
        }

        fn path(&self) -> PathBuf {
            self.root.path().join("pool")
        }

        fn state(&self, name: &str) -> PathBuf {
            let state = self.root.path().join(name);
            ensure_dir(&state).unwrap();
            state
        }
    }

    #[test]
    fn a_place_is_taken_as_the_supervisor_reads_it_and_free_after_the_release() {
        let pool = Pool::new(&[(1, &[]), (2, &[])]);
        let (first, second) = (pool.state("a"), pool.state("b"));
        let one = PoolSlot::reserve(&pool.path(), &first, Platform::Android, false).unwrap();
        let two = PoolSlot::reserve(&pool.path(), &second, Platform::Android, false).unwrap();
        assert_eq!((one.number, two.number), (1, 2));
        let found = marker::for_state(&pool.path(), &first).unwrap().unwrap();
        let record = found.record.unwrap();
        assert_eq!(found.pool_slot, 1);
        assert_eq!(record.generation, one.generation);
        assert_eq!(record.slot_name, "1");
        assert_eq!(record.marker, found.marker);
        assert_eq!(record.slot, found.slot);
        assert!(DirLock::held(&pool.path().join("1")).unwrap());
        let full = PoolSlot::reserve(&pool.path(), &pool.state("c"), Platform::Android, false)
            .unwrap_err();
        assert!(full.starts_with("No free Fleet worker slot."), "{full}");
        one.verify_admission().unwrap();
        one.release().unwrap();
        assert!(marker::for_state(&pool.path(), &first).unwrap().is_none());
        assert!(!DirLock::held(&pool.path().join("1")).unwrap());
        assert_eq!(
            PoolSlot::reserve(&pool.path(), &first, Platform::Android, false)
                .unwrap()
                .number,
            1
        );
    }

    #[test]
    fn a_worker_that_vanished_keeps_its_place_and_cannot_start_again_in_the_same_state() {
        let pool = Pool::new(&[(1, &[]), (2, &[])]);
        let state = pool.state("a");
        drop(PoolSlot::reserve(&pool.path(), &state, Platform::Android, false).unwrap());
        assert!(marker::for_state(&pool.path(), &state).unwrap().is_some());
        let again = PoolSlot::reserve(&pool.path(), &state, Platform::Android, false).unwrap_err();
        assert!(
            again.contains("already reserved in Fleet pool slot 1"),
            "{again}"
        );
        // Another worker goes round it.
        let other =
            PoolSlot::reserve(&pool.path(), &pool.state("b"), Platform::Android, false).unwrap();
        assert_eq!(other.number, 2);
    }

    #[test]
    fn restrictions_choose_the_place_and_a_change_of_them_closes_it() {
        let pool = Pool::new(&[
            (1, &[]),
            (2, &[marker::IOS_ONLY]),
            (3, &[marker::ON_DEMAND, marker::ANDROID_ONLY]),
            (4, &[marker::ANDROID_ONLY]),
        ]);
        let take = |name: &str, warm| {
            PoolSlot::reserve(&pool.path(), &pool.state(name), Platform::Android, warm)
        };
        // The slot that can do least goes first; a started device keeps off the on-demand ones.
        let cold = take("a", false).unwrap();
        let warm = take("b", true).unwrap();
        let general = take("c", true).unwrap();
        assert_eq!((cold.number, warm.number, general.number), (3, 4, 1));
        // The last one is for simulators.
        assert!(take("d", false).is_err());
        ensure_dir(&pool.path().join("1").join(marker::IOS_ONLY)).unwrap();
        let changed = general.verify_admission().unwrap_err();
        assert!(changed.contains("restrictions changed"), "{changed}");
        // The device can still be retired.
        general.release().unwrap();
        ensure_dir(&pool.path().join("1").join(marker::ANDROID_ONLY)).unwrap();
        let both = take("e", false).unwrap_err();
        assert_eq!(both, "A Fleet slot cannot be reserved for both platforms.");
    }

    #[test]
    fn a_warm_iphone_respects_platform_and_on_demand_reservations() {
        let pool = Pool::new(&[
            (1, &[marker::ANDROID_ONLY]),
            (2, &[marker::ON_DEMAND]),
            (3, &[]),
            (4, &[marker::IOS_ONLY]),
        ]);
        let take =
            |name: &str| PoolSlot::reserve(&pool.path(), &pool.state(name), Platform::Ios, true);
        assert_eq!(take("a").unwrap().number, 4);
        assert_eq!(take("b").unwrap().number, 3);
        assert!(take("c").is_err());
    }

    #[test]
    fn a_draining_pool_takes_nobody_and_lets_those_inside_leave() {
        let pool = Pool::new(&[(1, &[]), (2, &[])]);
        let inside =
            PoolSlot::reserve(&pool.path(), &pool.state("a"), Platform::Android, false).unwrap();
        ensure_dir(&pool.path().join(POOL_DRAIN)).unwrap();
        assert!(draining(&pool.path()).unwrap() && inside.draining().unwrap());
        let closed = PoolSlot::reserve(&pool.path(), &pool.state("b"), Platform::Android, false)
            .unwrap_err();
        assert_eq!(closed, "The Fleet worker pool is draining.");
        assert!(inside.verify_admission().is_err());
        inside.verify().unwrap();
        let turn = inside.pressure_lock().unwrap().unwrap();
        assert!(inside.pressure_lock().unwrap().is_none(), "one at a time");
        drop(turn);
        assert!(inside.pressure_lock().unwrap().is_some());
        inside.release().unwrap();
    }

    #[test]
    fn a_folder_that_was_replaced_is_never_released() {
        let pool = Pool::new(&[(1, &[])]);
        let slot =
            PoolSlot::reserve(&pool.path(), &pool.state("a"), Platform::Android, false).unwrap();
        let place = pool.path().join("1");
        std::fs::rename(&place, pool.path().join("old")).unwrap();
        ensure_dir(&place).unwrap();
        ensure_dir(&place.join(marker::OCCUPIED)).unwrap();
        assert!(slot.verify().is_err());
        assert!(slot.release().is_err());
        assert!(place.join(marker::OCCUPIED).exists());
        // A pool others can read is no pool.
        std::fs::set_permissions(pool.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            PoolSlot::reserve(&pool.path(), &pool.state("b"), Platform::Android, false).is_err()
        );
    }

    #[tokio::test]
    async fn devices_that_start_in_the_background_take_turns() {
        let pool = Pool::new(&[(1, &[]), (2, &[])]);
        let one =
            PoolSlot::reserve(&pool.path(), &pool.state("a"), Platform::Android, true).unwrap();
        assert!(one.warm_boot().await.unwrap().is_none(), "no limit");
        one.release().unwrap();
        ensure_dir(&pool.path().join(WARM_BOOTS)).unwrap();
        ensure_dir(&pool.path().join(WARM_BOOTS).join("1")).unwrap();
        let one =
            PoolSlot::reserve(&pool.path(), &pool.state("a"), Platform::Android, true).unwrap();
        let two =
            PoolSlot::reserve(&pool.path(), &pool.state("b"), Platform::Android, true).unwrap();
        let turn = one.warm_boot().await.unwrap().unwrap();
        let late = two.warm_boot_within(Duration::ZERO).await.unwrap_err();
        assert!(late.starts_with("Timed out"), "{late}");
        drop(turn);
        assert!(two.warm_boot().await.unwrap().is_some());
        ensure_dir(&pool.path().join(WARM_BOOTS).join("2")).unwrap();
        let changed = two.warm_boot().await.unwrap_err();
        assert!(changed.contains("limit changed"), "{changed}");
    }
}

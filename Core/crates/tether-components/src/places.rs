//! Where Tether keeps simulators and emulators of its own, apart from the account's: the state
//! folders of its disposable workers and services. They note themselves here, so that removing
//! a component sees their devices, and with them how much disk space the Mac must keep free.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::store::{Folder, Lock};
use crate::{Reason, Refusal};

const LIMIT: usize = 64;
const SLOTS: usize = 64;
const LOCK_WAIT: Duration = Duration::from_secs(3);
/// Kept free when nothing noted a larger floor: where the Mac's own report of low disk space
/// begins.
const DEFAULT_FLOOR: u64 = 4 << 30;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Place {
    folder: PathBuf,
    #[serde(default)]
    keep_free: u64,
}

/// Notes a state folder and the disk space its owner keeps free. Safe to repeat.
pub fn note_place(components: &Path, folder: &Path, keep_free: Option<u64>) -> Result<(), Refusal> {
    note_place_within(components, folder, keep_free, LOCK_WAIT)
}

fn note_place_within(
    components: &Path,
    folder: &Path,
    keep_free: Option<u64>,
    wait: Duration,
) -> Result<(), Refusal> {
    let store = Folder::open(components)?;
    let place = Place {
        folder: folder.to_owned(),
        keep_free: keep_free.unwrap_or(0),
    };
    // Held for the moment of a read and a write. Whoever has it longer hangs, and a daemon that
    // starts must not hang with it.
    let deadline = Instant::now() + wait;
    let _lock = loop {
        match Lock::try_take(&store, "places")? {
            Some(lock) => break lock,
            None if Instant::now() >= deadline => return Err(Reason::StateUnusable.into()),
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    };
    let mut places = store.places();
    if places.contains(&place) {
        return Ok(());
    }
    places.retain(|old| old.folder != place.folder && old.folder.is_dir());
    places.push(place);
    let extra = places.len().saturating_sub(LIMIT);
    places.drain(..extra);
    store.set_places(&places)
}

pub(crate) struct Places {
    pub simulator_sets: Vec<PathBuf>,
    pub avd_folders: Vec<PathBuf>,
    pub floor: u64,
}

pub(crate) fn read(store: &Folder) -> Places {
    let mut found = Places {
        simulator_sets: Vec::new(),
        avd_folders: Vec::new(),
        floor: DEFAULT_FLOOR,
    };
    for place in store.places().into_iter().take(LIMIT) {
        if !place.folder.is_absolute() || !place.folder.is_dir() {
            continue;
        }
        found.floor = found.floor.max(place.keep_free);
        // A worker supervisor has one state folder per slot below its own.
        let slots = fs::read_dir(place.folder.join("slots"))
            .into_iter()
            .flatten()
            .flatten()
            .take(SLOTS)
            .map(|slot| slot.path().join("daemon"));
        for state in std::iter::once(place.folder.clone()).chain(slots) {
            found.simulator_sets.push(state.join("FleetDevices"));
            found.avd_folders.push(state.join("FleetAVDs"));
            found.avd_folders.push(state.join("avd"));
        }
    }
    found.simulator_sets.retain(|folder| folder.is_dir());
    found.avd_folders.retain(|folder| folder.is_dir());
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hanging_owner_of_the_places_holds_nobody_up() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("a/state");
        let folder = root.path().join("workers");
        fs::create_dir(&folder).unwrap();
        note_place(&state, &folder, None).unwrap();
        let held = fs::File::open(state.join("places.lock")).unwrap();
        rustix::fs::flock(&held, rustix::fs::FlockOperation::LockExclusive).unwrap();
        let started = Instant::now();
        let wait = Duration::from_millis(100);
        let refusal = note_place_within(&state, &folder, Some(1), wait).unwrap_err();
        assert_eq!(refusal.reason, Reason::StateUnusable);
        assert!(started.elapsed() < Duration::from_secs(10));
        drop(held);
        note_place(&state, &folder, Some(1)).unwrap();
    }
}

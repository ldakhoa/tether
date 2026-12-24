//! The files one lease keeps on the Mac.
//!
//! Each hold gets its own private folder (0700) that the client never learns the path of. An
//! entry arrives in a staging folder inside it, and takes its name only once all its bytes have
//! arrived and matched their checksum, so a replaced entry stays whole until then. The store
//! counts what every entry takes, and what transfers in progress will take, against the limits
//! in [`super`], and refuses a write that would leave the Mac's volume with less free space than
//! a device start needs.
//!
//! Names are compared without case, as the Mac's volume usually does, so two names never land on
//! the same file.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use super::{
    Code, Entry, EntryKind, MAX_COPIED_BYTES, MAX_ENTRIES, MAX_ENTRY_BYTES, MAX_LEASE_BYTES,
    MAX_MEMBERS, MIN_FREE_BYTES, names,
};

/// Where the store keeps entries in progress. Entry names never start with a dot.
const STAGING: &str = ".staging";
/// What the Mac's volume gives a file at a time.
const BLOCK: u64 = 4096;
/// The least an archive spends on one member: its header.
const MEMBER_HEADER: u64 = 512;

/// How much more than its archive's `size` a folder can take on the volume: every file in it is
/// rounded up to whole blocks. An archive of tiny files takes several times its own size.
fn rounding(kind: EntryKind, size: u64) -> u64 {
    match kind {
        EntryKind::File => 0,
        EntryKind::Folder => (size / MEMBER_HEADER).min(MAX_MEMBERS as u64) * BLOCK,
    }
}

/// Reports the free bytes of the volume that holds a path.
pub type FreeSpace = Arc<dyn Fn(&Path) -> io::Result<u64> + Send + Sync>;

/// The free space of a volume, as statvfs reports it to an unprivileged process.
pub fn volume_free_space(path: &Path) -> io::Result<u64> {
    let stats = rustix::fs::statvfs(path)?;
    Ok(stats.f_bavail.saturating_mul(stats.f_frsize))
}

/// What transfers in progress will take on the volume, for every store that shares it: each hold
/// has a store of its own, and all of them write to the same volume.
#[derive(Clone, Default)]
pub struct Reserved(Arc<Mutex<u64>>);

impl Reserved {
    fn lock(&self) -> MutexGuard<'_, u64> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn give_back(&self, bytes: u64) {
        *self.lock() -= bytes;
    }
}

pub struct Store {
    folder: PathBuf,
    free: FreeSpace,
    keep_free: u64,
    /// Locked after `state`, never before it.
    volume: Reserved,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    created: bool,
    closed: bool,
    /// By name without case.
    entries: BTreeMap<String, Entry>,
    /// Bytes of content promised to transfers in progress.
    reserved: u64,
    /// Bytes this hold copied to the device.
    copied: u64,
    /// Names, without case, that a transfer is writing.
    busy: HashSet<String>,
    /// Names, without case, that a transfer or the device is reading, and how many times.
    reading: HashMap<String, usize>,
    next_staging: u64,
}

impl State {
    fn used(&self) -> u64 {
        self.entries.values().map(|entry| entry.size).sum()
    }
}

impl Store {
    /// A store whose folder is `folder`. Nothing is created until the first write.
    pub fn new(folder: PathBuf, free: FreeSpace) -> Arc<Self> {
        Self::sharing(folder, free, Reserved::default(), MIN_FREE_BYTES)
    }

    /// As [`Self::new`], on a volume whose room other stores reserve from too, and which keeps
    /// `keep_free` bytes free.
    pub fn sharing(
        folder: PathBuf,
        free: FreeSpace,
        volume: Reserved,
        keep_free: u64,
    ) -> Arc<Self> {
        Arc::new(Self {
            folder,
            free,
            keep_free,
            volume,
            state: Mutex::new(State::default()),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Make room for entry `name` of `size` bytes. The entry takes its name when the returned
    /// reservation is committed; dropping it deletes what was staged.
    pub fn reserve(
        self: &Arc<Self>,
        name: &str,
        kind: EntryKind,
        size: u64,
        replace: bool,
    ) -> Result<Reservation, Code> {
        self.make_room(name, kind, Some(size), replace)
    }

    /// Make room for entry `name` whose size is not known yet (one the device writes): as much
    /// as one entry, what is left of the lease and the volume above its reserve allow. Whoever
    /// writes it must stop at [`Reservation::size`], and the entry is measured against it when
    /// committed, so no other transfer can take the same room meanwhile.
    pub fn reserve_up_to(
        self: &Arc<Self>,
        name: &str,
        kind: EntryKind,
        replace: bool,
    ) -> Result<Reservation, Code> {
        self.make_room(name, kind, None, replace)
    }

    fn make_room(
        self: &Arc<Self>,
        name: &str,
        kind: EntryKind,
        size: Option<u64>,
        replace: bool,
    ) -> Result<Reservation, Code> {
        if !names::valid(name) {
            return Err(Code::InvalidName);
        }
        if size.is_some_and(|size| size > MAX_ENTRY_BYTES) {
            return Err(Code::TooLarge);
        }
        let key = name.to_ascii_lowercase();
        let mut state = self.state();
        if state.closed {
            return Err(Code::Ended);
        }
        if state.busy.contains(&key) || state.reading.contains_key(&key) {
            return Err(Code::Busy);
        }
        let exists = state.entries.contains_key(&key);
        if exists && !replace {
            return Err(Code::Exists);
        }
        if !exists && state.entries.len() + state.busy.len() >= MAX_ENTRIES {
            return Err(Code::TooManyEntries);
        }
        if !state.created {
            create_private(&self.folder).map_err(|_| Code::Internal)?;
            create_private(&self.folder.join(STAGING)).map_err(|_| Code::Internal)?;
            state.created = true;
        }
        // A replaced entry stays until its replacement arrived, so both count.
        let lease_room = MAX_LEASE_BYTES.saturating_sub(state.used() + state.reserved);
        let mut volume = self.volume.lock();
        let volume_room = self.volume_room(&self.folder, *volume)?;
        let rounding = rounding(kind, size.unwrap_or(0));
        let (size, over) = match size {
            Some(size) => {
                if size > lease_room {
                    return Err(Code::LeaseFull);
                }
                if size.saturating_add(rounding) > volume_room {
                    return Err(Code::VolumeFull);
                }
                (size, Code::TooLarge)
            }
            None => {
                let room = MAX_ENTRY_BYTES.min(lease_room).min(volume_room);
                let over = if room == MAX_ENTRY_BYTES {
                    Code::TooLarge
                } else if room == lease_room {
                    Code::LeaseFull
                } else {
                    Code::VolumeFull
                };
                if room == 0 {
                    return Err(over);
                }
                (room, over)
            }
        };
        state.next_staging += 1;
        let staging = self
            .folder
            .join(STAGING)
            .join(state.next_staging.to_string());
        state.reserved += size;
        *volume += size + rounding;
        state.busy.insert(key.clone());
        Ok(Reservation {
            store: self.clone(),
            name: name.to_owned(),
            key,
            kind,
            size,
            rounding,
            over,
            staging,
            committed: false,
        })
    }

    /// What the volume of `path` has above the space the Mac keeps free, once transfers in
    /// progress took their `reserved` bytes.
    fn volume_room(&self, path: &Path, reserved: u64) -> Result<u64, Code> {
        let free = (self.free)(path).map_err(|_| Code::Internal)?;
        Ok(free.saturating_sub(reserved).saturating_sub(self.keep_free))
    }

    /// Set aside room for a copy of `size` bytes to the device, whose data is on the Mac's
    /// volume too. The copy counts towards what one hold may copy, however often it copies the
    /// same entry, unless it is [taken back](CopyRoom::take_back).
    pub fn copy_room(self: &Arc<Self>, size: u64) -> Result<CopyRoom, Code> {
        let mut state = self.state();
        if state.closed {
            return Err(Code::Ended);
        }
        if size > MAX_COPIED_BYTES.saturating_sub(state.copied) {
            return Err(Code::CopyLimit);
        }
        let mut volume = self.volume.lock();
        if size > self.volume_room(&self.folder, *volume)? {
            return Err(Code::VolumeFull);
        }
        state.copied += size;
        *volume += size;
        Ok(CopyRoom {
            store: self.clone(),
            size,
        })
    }

    /// The entry called `name` and where it is.
    pub fn find(&self, name: &str) -> Result<(Entry, PathBuf), Code> {
        if !names::valid(name) {
            return Err(Code::InvalidName);
        }
        let state = self.state();
        if state.closed {
            return Err(Code::Ended);
        }
        let entry = state
            .entries
            .get(&name.to_ascii_lowercase())
            .cloned()
            .ok_or(Code::NotFound)?;
        let path = self.folder.join(&entry.name);
        Ok((entry, path))
    }

    /// The entry called `name` and where it is, kept from being replaced or deleted until the
    /// returned hold is dropped.
    ///
    /// The entry is looked up and marked under one lock, so a delete or replace cannot come
    /// between the two.
    pub fn read(self: &Arc<Self>, name: &str) -> Result<(Entry, PathBuf, ReadHold), Code> {
        if !names::valid(name) {
            return Err(Code::InvalidName);
        }
        let key = name.to_ascii_lowercase();
        let mut state = self.state();
        if state.closed {
            return Err(Code::Ended);
        }
        let entry = state.entries.get(&key).cloned().ok_or(Code::NotFound)?;
        #[cfg(test)]
        tests_hook::after_lookup(self);
        let path = self.folder.join(&entry.name);
        if state.busy.contains(&key) {
            // Being replaced: the old entry is still whole, but would vanish mid-read.
            return Err(Code::Busy);
        }
        *state.reading.entry(key.clone()).or_default() += 1;
        Ok((
            entry,
            path,
            ReadHold {
                store: self.clone(),
                key,
            },
        ))
    }

    /// Every entry, by name, and what they take together.
    pub fn list(&self) -> (Vec<Entry>, u64) {
        let state = self.state();
        (state.entries.values().cloned().collect(), state.used())
    }

    /// Delete entry `name`. Refused while a transfer writes it.
    pub async fn delete(&self, name: &str) -> Result<(), Code> {
        if !names::valid(name) {
            return Err(Code::InvalidName);
        }
        let key = name.to_ascii_lowercase();
        let trash = self.trash_path();
        {
            let mut state = self.state();
            if state.closed {
                return Err(Code::Ended);
            }
            if state.busy.contains(&key) || state.reading.contains_key(&key) {
                return Err(Code::Busy);
            }
            let entry = state.entries.get(&key).ok_or(Code::NotFound)?;
            // The name is free on the disk as soon as it is free in the list: a new entry that
            // takes it before the old one's bytes are gone must not be mistaken for the old one.
            std::fs::rename(self.folder.join(&entry.name), &trash).map_err(|_| Code::Internal)?;
            state.entries.remove(&key);
        }
        tokio::task::spawn_blocking(move || remove_any(&trash))
            .await
            .map_err(|_| Code::Internal)?
            .map_err(|_| Code::Internal)
    }

    /// Refuse every new operation and delete the lease's folder with all it holds.
    pub async fn remove_all(&self) -> io::Result<()> {
        let created = {
            let mut state = self.state();
            state.closed = true;
            state.entries.clear();
            state.created
        };
        if !created {
            return Ok(());
        }
        let folder = self.folder.clone();
        tokio::task::spawn_blocking(move || match std::fs::remove_dir_all(&folder) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        })
        .await
        .map_err(io::Error::other)?
    }

    fn trash_path(&self) -> PathBuf {
        let mut state = self.state();
        state.next_staging += 1;
        self.folder
            .join(STAGING)
            .join(format!("trash-{}", state.next_staging))
    }
}

/// Keeps one entry from being replaced or deleted while it is read.
pub struct ReadHold {
    store: Arc<Store>,
    key: String,
}

impl Drop for ReadHold {
    fn drop(&mut self) {
        let mut state = self.store.state();
        if let Some(count) = state.reading.get_mut(&self.key) {
            *count -= 1;
            if *count == 0 {
                state.reading.remove(&self.key);
            }
        }
    }
}

/// Room for one copy to the device, set aside until it is dropped.
pub struct CopyRoom {
    store: Arc<Store>,
    size: u64,
}

impl CopyRoom {
    /// The device copied nothing: the hold may still copy these bytes.
    pub fn take_back(self) {
        self.store.state().copied -= self.size;
    }
}

impl Drop for CopyRoom {
    fn drop(&mut self) {
        self.store.volume.give_back(self.size);
    }
}

/// Room for one entry in progress.
pub struct Reservation {
    store: Arc<Store>,
    name: String,
    key: String,
    kind: EntryKind,
    size: u64,
    /// What it may take on the volume beyond `size`.
    rounding: u64,
    /// What a larger entry is refused with: the bound that set `size`.
    over: Code,
    staging: PathBuf,
    committed: bool,
}

impl Reservation {
    /// Where to write the entry. Nothing is there yet.
    pub fn path(&self) -> &Path {
        &self.staging
    }

    /// The most bytes the entry may take.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// The limit an entry larger than [`Self::size`] meets.
    pub fn over(&self) -> Code {
        self.over
    }

    /// Give the staged entry its name, replacing any entry of that name, recording `size` as
    /// what it takes. An entry larger than what was reserved is refused: the room was already
    /// counted against every limit when it was reserved.
    pub async fn commit(mut self, size: u64) -> Result<Entry, Code> {
        if size > self.size {
            return Err(self.over);
        }
        let entry = Entry {
            name: self.name.clone(),
            kind: self.kind,
            size,
        };
        let trash = self.store.trash_path();
        let replaced = {
            let mut state = self.store.state();
            if state.closed {
                return Err(Code::Ended);
            }
            let old = state.entries.get(&self.key).map(|old| old.name.clone());
            let target = self.store.folder.join(&self.name);
            let moved = match &old {
                Some(old) => {
                    std::fs::rename(self.store.folder.join(old), &trash)
                        .map_err(|_| Code::Internal)?;
                    true
                }
                None => false,
            };
            if std::fs::rename(&self.staging, &target).is_err() {
                if let Some(old) = &old {
                    let _ = std::fs::rename(&trash, self.store.folder.join(old));
                }
                return Err(Code::Internal);
            }
            self.committed = true;
            state.reserved -= self.size;
            self.store.volume.give_back(self.size + self.rounding);
            state.busy.remove(&self.key);
            state.entries.insert(self.key.clone(), entry.clone());
            moved
        };
        if replaced {
            let _ = tokio::task::spawn_blocking(move || remove_any(&trash)).await;
        }
        Ok(entry)
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        {
            let mut state = self.store.state();
            state.reserved -= self.size;
            self.store.volume.give_back(self.size + self.rounding);
            state.busy.remove(&self.key);
        }
        let staging = self.staging.clone();
        let remove = move || {
            let _ = remove_any(&staging);
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => drop(runtime.spawn_blocking(remove)),
            Err(_) => remove(),
        }
    }
}

/// Create a folder only its owner can open, or make an existing one so.
pub fn create_private(path: &Path) -> io::Result<()> {
    match std::fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let metadata = std::fs::symlink_metadata(path)?;
            if !metadata.is_dir() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
        }
        Err(error) => Err(error),
    }
}

/// Remove a file, link or folder, never following a link.
pub fn remove_any(path: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// A seam for tests that checks what another caller could see in the middle of a read.
#[cfg(test)]
pub(super) mod tests_hook {
    use std::cell::RefCell;

    type Hook = Box<dyn Fn(&super::Store)>;

    thread_local! {
        static AFTER_LOOKUP: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    pub fn set_after_lookup(hook: Option<Hook>) {
        AFTER_LOOKUP.with(|slot| *slot.borrow_mut() = hook);
    }

    pub(super) fn after_lookup(store: &super::Store) {
        AFTER_LOOKUP.with(|slot| {
            if let Some(hook) = slot.borrow().as_ref() {
                hook(store);
            }
        });
    }

    /// Delete entry `name` if no one holds the store's lock, as a concurrent delete would.
    pub fn delete_if_unlocked(store: &super::Store, name: &str) -> bool {
        match store.state.try_lock() {
            Ok(mut state) => state.entries.remove(&name.to_ascii_lowercase()).is_some(),
            Err(_) => false,
        }
    }
}

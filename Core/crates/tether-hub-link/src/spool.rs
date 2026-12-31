//! Events that wait in a file until a link takes them to the hub.
//!
//! Two kinds of programs have something to tell and no link at that moment: the supervisor of a
//! worker pool, which never has one, and a Mac that is about to quit. They put their events into
//! a [`Spool`], a private folder with one file in it. A worker of that pool, or the Mac at its
//! next start, takes them along with its own ([`crate::outbox::EventOutbox::carry`]) and removes
//! them once the link has written them.
//!
//! Every event gets an id when it is added. One process at a time holds the spool's turn, so two
//! workers never send the same event; a process that ends between sending and removing leaves the
//! event for the next one, and the hub keeps an id once.
//!
//! The file holds at most [`EVENTS`] events and [`BYTES`] bytes. The oldest make room and are
//! counted, and the count goes to the hub. Nothing here waits longer than [`PATIENCE`] for
//! another process: a caller that gets [`Busy`] keeps its events and tries again.

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustix::fs::{
    AtFlags, CWD, FileType, FlockOperation, Mode, OFlags, flock, fstat, mkdirat, openat, renameat,
    statat,
};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};

use crate::baseline::{nonce, private_dir};
use crate::protocol::{HostEvent, event_word};

/// The most events a spool holds.
pub const EVENTS: usize = 256;
/// The most bytes its file has.
pub const BYTES: usize = 256 << 10;
/// How long one call waits for another process that changes the file.
pub const PATIENCE: Duration = Duration::from_millis(100);
/// The folder in a worker pool. Tether's own names there begin with `.tether-`.
const IN_POOL: &str = ".tether-events";
const FILE: &str = "events.json";
const NEXT: &str = "events.new";
/// Locked for the moment of a change.
const LOCK: &str = "lock";
/// Locked by the process that takes the events to the hub.
const TURN: &str = "turn";

/// Another process changes the spool, or it cannot be written now.
#[derive(Debug, PartialEq, Eq)]
pub struct Busy;

/// A private folder of events that wait for a link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spool {
    folder: PathBuf,
    /// Whether it belongs to a worker pool, whose id its events carry.
    pool: bool,
}

/// The right to take a spool's events to the hub. It ends with the value or the process.
pub(crate) struct Turn(OwnedFd);

impl Drop for Turn {
    /// Closing the file is not enough: a program that another thread is starting at this moment has
    /// a copy of it until it runs.
    fn drop(&mut self) {
        let _ = flock(&self.0, FlockOperation::Unlock);
    }
}

#[derive(Default, Deserialize, Serialize)]
struct Stored {
    version: u32,
    /// Names the pool in its events: a random word, as its folder's name says too much.
    pool: String,
    #[serde(default)]
    dropped: u32,
    events: Vec<HostEvent>,
}

impl Stored {
    /// Nothing kept yet, under a new random name (so this is not `default()`).
    fn renamed() -> Self {
        Self {
            version: 1,
            pool: nonce(),
            ..Self::default()
        }
    }

    /// The file's bytes, after the oldest events made room within both bounds.
    fn bounded(&mut self) -> Option<Vec<u8>> {
        let over = self.events.len().saturating_sub(EVENTS);
        self.drop_oldest(over);
        loop {
            let bytes = serde_json::to_vec(self).ok()?;
            if bytes.len() <= BYTES {
                return Some(bytes);
            }
            if self.events.is_empty() {
                return None;
            }
            // An eighth at a time, so that this ends after a few rounds.
            self.drop_oldest(self.events.len().div_ceil(8));
        }
    }

    fn drop_oldest(&mut self, count: usize) {
        self.events.drain(..count);
        let count = u32::try_from(count).unwrap_or(u32::MAX);
        self.dropped = self.dropped.saturating_add(count);
    }
}

impl Spool {
    /// The spool of the worker pool at `pool`.
    pub fn of_pool(pool: &Path) -> Self {
        Self {
            folder: pool.join(IN_POOL),
            pool: true,
        }
    }

    /// A Mac's own spool in `folder`, which is made when it is first needed. The folder above it
    /// has to be there.
    pub fn of_mac(folder: PathBuf) -> Self {
        Self {
            folder,
            pool: false,
        }
    }

    /// Adds `events`, oldest first, all of them or none.
    pub fn add(&self, events: &[HostEvent]) -> Result<(), Busy> {
        self.add_after(0, events)
    }

    /// The same after `lost` earlier events that the caller could not keep.
    pub fn add_after(&self, lost: u32, events: &[HostEvent]) -> Result<(), Busy> {
        if events.is_empty() && lost == 0 {
            return Ok(());
        }
        match mkdirat(CWD, &self.folder, Mode::RWXU) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(_) => return Err(Busy),
        }
        self.change(|stored| {
            stored.dropped = stored.dropped.saturating_add(lost);
            for event in events {
                let mut event = event.clone();
                let more = event.more.get_or_insert_default();
                more.id.get_or_insert_with(nonce);
                more.pool = self.pool.then(|| stored.pool.clone());
                stored.events.push(event);
            }
        })
    }

    /// The oldest events, at most `most`, and how many made room since the last report.
    pub(crate) fn oldest(&self, most: usize) -> (Vec<HostEvent>, u32) {
        let Ok(folder) = private_dir(CWD, &self.folder) else {
            return Default::default();
        };
        let mut stored = read(&folder);
        stored.events.truncate(most);
        (stored.events, stored.dropped)
    }

    /// Removes the events named `ids`, and `dropped` from the count: the hub has them.
    pub(crate) fn remove(&self, ids: &[String], dropped: u32) -> Result<(), Busy> {
        self.change(|stored| {
            stored
                .events
                .retain(|event| !id(event).is_some_and(|id| ids.contains(id)));
            stored.dropped = stored.dropped.saturating_sub(dropped);
        })
    }

    /// The turn to take the events to the hub. None while another process has it, or while there
    /// is no spool yet.
    pub(crate) fn turn(&self) -> Option<Turn> {
        let folder = private_dir(CWD, &self.folder).ok()?;
        let file = lock_file(&folder, TURN)?;
        flock(&file, FlockOperation::NonBlockingLockExclusive).ok()?;
        Some(Turn(file))
    }

    /// Forgets every event and count, such as those meant for another hub.
    pub(crate) fn clear(&self) -> Result<(), Busy> {
        // Without a file nothing waits, and an empty one need not be made.
        let folder = private_dir(CWD, &self.folder).map_err(|_| Busy)?;
        if matches!(
            statat(&folder, FILE, AtFlags::SYMLINK_NOFOLLOW),
            Err(Errno::NOENT)
        ) {
            return Ok(());
        }
        self.change(|stored| *stored = Stored::renamed())
    }

    fn change(&self, change: impl FnOnce(&mut Stored)) -> Result<(), Busy> {
        let folder = private_dir(CWD, &self.folder).map_err(|_| Busy)?;
        let lock = lock_file(&folder, LOCK).ok_or(Busy)?;
        let began = Instant::now();
        // Released with the descriptor, at the end of this function.
        while flock(&lock, FlockOperation::NonBlockingLockExclusive).is_err() {
            if began.elapsed() >= PATIENCE {
                return Err(Busy);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut stored = read(&folder);
        change(&mut stored);
        let bytes = stored.bounded().ok_or(Busy)?;
        // The lock is held, so nobody else writes this name; what a crash left there goes.
        replace(&folder, NEXT, FILE, &bytes).ok_or(Busy)
    }
}

/// Writes `bytes` as the private file `name` in `folder`, whole or not at all, by way of `next`.
/// One caller at a time uses that name.
pub(crate) fn replace(folder: &OwnedFd, next: &str, name: &str, bytes: &[u8]) -> Option<()> {
    let file = openat(
        folder,
        next,
        OFlags::WRONLY | OFlags::CREATE | OFlags::TRUNC | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .ok()?;
    let mut file = File::from(file);
    file.write_all(bytes).and_then(|()| file.sync_data()).ok()?;
    renameat(folder, next, folder, name).ok()
}

/// The first `most` bytes of the file `name` in `folder` and one more, if it is a private file of
/// this account.
pub(crate) fn private_bytes(folder: &OwnedFd, name: &str, most: usize) -> Option<Vec<u8>> {
    let file = openat(
        folder,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    let info = fstat(&file).ok()?;
    if FileType::from_raw_mode(info.st_mode) != FileType::RegularFile
        || info.st_uid != rustix::process::geteuid().as_raw()
        || info.st_mode & 0o077 != 0
    {
        return None;
    }
    let mut bytes = Vec::new();
    File::from(file)
        .take(most as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

/// The id an event of a spool has.
pub(crate) fn id(event: &HostEvent) -> Option<&String> {
    event.more.as_ref()?.id.as_ref()
}

fn lock_file(folder: &OwnedFd, name: &str) -> Option<OwnedFd> {
    openat(
        folder,
        name,
        OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .ok()
}

fn decode(bytes: &[u8]) -> Option<Stored> {
    serde_json::from_slice::<Stored>(bytes)
        .ok()
        .filter(|stored| stored.version == 1 && event_word(&stored.pool))
}

/// What the file holds. One that is missing, damaged or not private counts as empty: it is
/// replaced at the next change, and no clean-up or hold waits for its repair.
fn read(folder: &OwnedFd) -> Stored {
    private_bytes(folder, FILE, BYTES)
        .and_then(|bytes| decode(&bytes))
        .unwrap_or_else(Stored::renamed)
}

/// A pool can leave with ordinary events still waiting, but a save needs its answer.
/// Check both sides of an interrupted rename. Unlike a normal read, damage must stop
/// removal. The caller must check again while holding the pool and spool locks.
pub fn can_discard_pool_events(pool: impl std::os::fd::AsFd) -> bool {
    use crate::protocol::HostEventKind::{BaselineSaveEnded, Unknown};

    let folder = match private_dir(pool, Path::new(IN_POOL)) {
        Ok(folder) => folder,
        Err(Errno::NOENT) => return true,
        Err(_) => return false,
    };
    [FILE, NEXT].into_iter().all(|name| {
        match statat(&folder, name, AtFlags::SYMLINK_NOFOLLOW) {
            Err(Errno::NOENT) => return true,
            Ok(info) if info.st_nlink == 1 => {}
            _ => return false,
        }
        let Some(stored) = private_bytes(&folder, name, BYTES)
            .filter(|bytes| bytes.len() <= BYTES)
            .and_then(|bytes| decode(&bytes))
        else {
            return false;
        };
        stored.events.len() <= EVENTS
            && stored.events.iter().all(|event| {
                !matches!(event.event, BaselineSaveEnded | Unknown)
                    && event.more.as_ref().is_some_and(|more| {
                        more.save.is_none()
                            && more.pool.as_ref() == Some(&stored.pool)
                            && more.id.as_deref().is_some_and(event_word)
                    })
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{HostEventKind, More};
    use std::os::unix::fs::PermissionsExt;

    fn a_pool() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        root
    }

    fn event(n: u32) -> HostEvent {
        HostEvent {
            count: Some(n),
            more: Some(Box::new(More {
                slot: Some(3),
                ..More::default()
            })),
            ..HostEvent::new(HostEventKind::PurgeFailed, 1_700_000_000)
        }
    }

    fn counts(events: &[HostEvent]) -> Vec<u32> {
        events.iter().map(|event| event.count.unwrap()).collect()
    }

    #[test]
    fn an_event_waits_whole_and_private_with_an_id_and_the_pools_name() {
        let root = a_pool();
        let spool = Spool::of_pool(root.path());
        assert_eq!(spool.oldest(9).0, []);
        assert!(spool.turn().is_none(), "nothing to take yet");
        spool.add(&[event(1), event(2)]).unwrap();
        spool.add(&[event(3)]).unwrap();
        let (events, dropped) = spool.oldest(EVENTS);
        assert_eq!((counts(&events), dropped), (vec![1, 2, 3], 0));
        let more: Vec<_> = events.iter().map(|e| e.more.clone().unwrap()).collect();
        assert!(more.iter().all(|m| m.slot == Some(3)));
        assert_ne!(more[0].id, more[1].id);
        assert_eq!(more[0].pool, more[2].pool);
        assert!(event_word(more[0].pool.as_deref().unwrap()));
        assert_eq!(events[0].at, 1_700_000_000);
        for name in [FILE, LOCK] {
            let file = root.path().join(IN_POOL).join(name);
            let mode = std::fs::metadata(file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{name}");
        }
        assert!(!root.path().join(IN_POOL).join(NEXT).exists());
    }

    #[test]
    fn the_oldest_make_room_and_are_counted() {
        let root = a_pool();
        let spool = Spool::of_pool(root.path());
        let many: Vec<_> = (0..EVENTS as u32 + 5).map(event).collect();
        spool.add(&many).unwrap();
        let (events, dropped) = spool.oldest(usize::MAX);
        assert_eq!((events.len(), dropped), (EVENTS, 5));
        assert_eq!(events[0].count, Some(5));
        spool.add_after(2, &[]).unwrap();
        assert_eq!(spool.oldest(0).1, 7, "and what the caller lost");
        // By size too, whatever each one holds.
        let long = HostEvent {
            reason: Some("a".repeat(4_000)),
            ..event(900)
        };
        spool.add(&vec![long; 100]).unwrap();
        let file = root.path().join(IN_POOL).join(FILE);
        assert!(std::fs::metadata(file).unwrap().len() <= BYTES as u64);
        let (events, dropped) = spool.oldest(usize::MAX);
        assert_eq!(events.len() + dropped as usize, EVENTS + 7 + 100);
        assert_eq!(events.last().unwrap().count, Some(900));
    }

    #[test]
    fn only_what_the_hub_has_is_removed() {
        let root = a_pool();
        let spool = Spool::of_pool(root.path());
        let many: Vec<_> = (0..EVENTS as u32 + 2).map(event).collect();
        spool.add(&many).unwrap();
        let (taken, dropped) = spool.oldest(2);
        assert_eq!(dropped, 2);
        let ids: Vec<_> = taken.iter().filter_map(id).cloned().collect();
        spool.remove(&ids, dropped).unwrap();
        let (left, dropped) = spool.oldest(usize::MAX);
        assert_eq!((left.len(), dropped), (EVENTS - 2, 0));
        assert_eq!(left[0].count, Some(4));
    }

    #[test]
    fn one_process_at_a_time_has_the_turn_and_a_change_never_waits_long() {
        let root = a_pool();
        let spool = Spool::of_pool(root.path());
        spool.add(&[event(1)]).unwrap();
        let turn = spool.turn().unwrap();
        assert!(spool.turn().is_none());
        // Whoever has the turn keeps nobody from adding.
        spool.add(&[event(2)]).unwrap();
        // A program that another thread starts has a copy of the file until it runs.
        let copy = turn.0.try_clone().unwrap();
        drop(turn);
        assert!(spool.turn().is_some());
        drop(copy);
        let folder = private_dir(CWD, &spool.folder).unwrap();
        let lock = lock_file(&folder, LOCK).unwrap();
        flock(&lock, FlockOperation::NonBlockingLockExclusive).unwrap();
        let began = Instant::now();
        assert_eq!(spool.add(&[event(3)]), Err(Busy));
        assert!(began.elapsed() < Duration::from_secs(5));
        drop(lock);
        spool.add(&[event(3)]).unwrap();
        assert_eq!(counts(&spool.oldest(9).0), [1, 2, 3]);
    }

    #[test]
    fn a_damaged_file_starts_again_and_a_folder_of_others_is_refused() {
        let root = a_pool();
        let spool = Spool::of_pool(root.path());
        spool.add(&[event(1)]).unwrap();
        let folder = root.path().join(IN_POOL);
        std::fs::write(folder.join(FILE), "{\"version\":1,\"pool\":\"a b\"").unwrap();
        assert_eq!(spool.oldest(9).0, []);
        spool.add(&[event(2)]).unwrap();
        assert_eq!(counts(&spool.oldest(9).0), [2]);
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(spool.add(&[event(3)]), Err(Busy));
        assert_eq!(spool.oldest(9).0, []);
    }

    #[test]
    fn a_macs_own_events_name_no_pool() {
        let root = a_pool();
        let spool = Spool::of_mac(root.path().join("events"));
        spool.add(&[event(1)]).unwrap();
        let events = spool.oldest(9).0;
        assert_eq!(events[0].more.as_ref().unwrap().pool, None);
        assert!(id(&events[0]).is_some());
    }
}

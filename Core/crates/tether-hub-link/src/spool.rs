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
//! The file holds at most [`EVENTS`] events and [`BYTES`] bytes. The oldest ordinary events
//! make room and are counted. A pool keeps its save answers until the link sends them.
//! A caller waits at most [`PATIENCE`] for another process. On [`Busy`] it keeps the
//! events and tries again.

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ring::digest::{SHA256, digest};
use rustix::fs::{
    AtFlags, CWD, FileType, FlockOperation, Mode, OFlags, RenameFlags, flock, fstat, fsync,
    mkdirat, openat, renameat, renameat_with, statat, unlinkat,
};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};

use crate::baseline::{nonce, private_dir};
use crate::protocol::{HostEvent, HostEventKind, event_word};

/// The most events a spool holds.
pub const EVENTS: usize = 256;
/// The most bytes its file has.
pub const BYTES: usize = 256 << 10;
/// How long one call waits for another process that changes the file.
pub const PATIENCE: Duration = Duration::from_millis(100);
/// The folder in a worker pool. Tether's own names there begin with `.tether-`.
const IN_POOL: &str = ".tether-events";
/// A private retry file for completed saves only, made when the normal spool is busy.
const SAVE_ENDS: &str = ".tether-save-ends";
/// One immutable batch per possible concurrent recovery. Together they have the
/// same limits as a retry file. Only a busy directory needs this extra space.
const HANDOFFS: usize = 16;
const FILE: &str = "events.json";
const NEXT: &str = "events.new";
/// Locked for the moment of a change.
const LOCK: &str = "lock";
/// Locked by the process that takes the events to the hub.
const TURN: &str = "turn";

/// Another process changes the spool, or it cannot be written now.
#[derive(Debug, PartialEq, Eq)]
pub struct Busy;

fn checksum(bytes: &[u8]) -> String {
    digest(&SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A supervisor can stop after writing an answer but before removing the request.
/// Use the same journal id on every delivery without exposing the booking's save id.
pub fn save_event_id(save: &str) -> String {
    checksum(format!("baseline.save_ended:{save}").as_bytes())
}

fn save_end(event: &HostEvent) -> bool {
    let Some(more) = event.more.as_deref() else {
        return false;
    };
    event.event == HostEventKind::BaselineSaveEnded
        && more.pool.is_none()
        && more
            .save
            .as_deref()
            .is_some_and(|save| event_word(save) && more.id.as_ref() == Some(&save_event_id(save)))
}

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

#[derive(Clone, Default, Deserialize, Serialize)]
struct Stored {
    version: u32,
    /// Names the pool in its events: a random word, as its folder's name says too much.
    pool: String,
    #[serde(default)]
    dropped: u32,
    events: Vec<HostEvent>,
}

impl Stored {
    /// The first answer for each save wins, including its original timestamp.
    fn merge_saves(&mut self, events: &[HostEvent]) {
        for event in events {
            if !self.events.iter().any(|old| id(old) == id(event)) {
                self.events.push(event.clone());
            }
        }
    }

    /// Move as many answers as fit in the pool. A worker may have removed
    /// only part of the previous batch. Leave the rest in the retry file.
    fn publish(&mut self, answers: &[HostEvent]) -> Result<Vec<HostEvent>, Busy> {
        // Compute the room left if every ordinary event had to give way.
        let mut kept = self.clone();
        kept.drop_ordinary(kept.events.len());
        let mut count = kept.events.len();
        let mut used = serde_json::to_vec(&kept).map_err(|_| Busy)?.len();
        let mut retry = Vec::new();
        for answer in answers {
            if self.events.iter().any(|old| id(old) == id(answer)) {
                continue;
            }
            if count >= EVENTS {
                retry.push(answer.clone());
                continue;
            }
            let mut event = answer.clone();
            event.more.get_or_insert_default().pool = Some(self.pool.clone());
            // Include the pool id and the comma between events in the JSON array.
            let size =
                serde_json::to_vec(&event).map_err(|_| Busy)?.len() + usize::from(count != 0);
            if used + size > BYTES {
                retry.push(answer.clone());
            } else {
                used += size;
                count += 1;
                self.events.push(event);
            }
        }
        Ok(retry)
    }

    /// Nothing kept yet, under a new random name (so this is not `default()`).
    fn renamed() -> Self {
        Self {
            version: 1,
            pool: nonce(),
            ..Self::default()
        }
    }

    /// The file's bytes, after ordinary events made room within both bounds.
    fn bounded(&mut self) -> Option<Vec<u8>> {
        let over = self.events.len().saturating_sub(EVENTS);
        if self.drop_ordinary(over) < over {
            return None;
        }
        loop {
            let bytes = serde_json::to_vec(self).ok()?;
            if bytes.len() <= BYTES {
                return Some(bytes);
            }
            // An eighth at a time. Stop if only save answers remain.
            if self.drop_ordinary(self.events.len().div_ceil(8)) == 0 {
                return None;
            }
        }
    }

    fn drop_ordinary(&mut self, limit: usize) -> usize {
        // Include older pool answers whose ids were assigned at random.
        let answer = |event: &HostEvent| {
            event.event == HostEventKind::BaselineSaveEnded
                && event.more.as_ref().is_some_and(|more| {
                    more.pool.as_ref() == Some(&self.pool)
                        && more.save.as_deref().is_some_and(event_word)
                        && more.id.as_deref().is_some_and(event_word)
                })
        };
        let mut removed = 0;
        self.events.retain(|event| {
            if removed == limit || answer(event) {
                return true;
            }
            removed += 1;
            false
        });
        self.dropped = self
            .dropped
            .saturating_add(u32::try_from(removed).unwrap_or(u32::MAX));
        removed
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

    /// Try the pool spool first. If it cannot take a save's answer, keep the answer
    /// apart from the slot that is about to be reused. No release waits for a lock.
    /// Passing an empty slice retries only the answers already on disk.
    pub fn save_ends(&self, events: &[HostEvent]) -> Result<(), Busy> {
        self.deliver(events, false)
    }

    /// As with save_ends, but a command that can exit after releasing a slot
    /// also leaves its answers on disk when another process holds the directory.
    pub fn keep_save_ends(&self, events: &[HostEvent]) -> Result<(), Busy> {
        self.deliver(events, true)
    }

    fn deliver(&self, events: &[HostEvent], keep: bool) -> Result<(), Busy> {
        if !self.pool || !events.iter().all(save_end) {
            return Err(Busy);
        }
        let pool = private_dir(CWD, self.folder.parent().ok_or(Busy)?).map_err(|_| Busy)?;
        let locked = |error| {
            if keep && error == Errno::WOULDBLOCK && !events.is_empty() {
                hand_off(&pool, events)
            } else {
                Err(Busy)
            }
        };
        let mut fresh = Stored::default();
        fresh.merge_saves(events);
        // An unreadable retry may hold an earlier answer for the same save.
        // The caller must keep new answers. An empty pass has nothing to keep.
        let folder = match private_dir(&pool, Path::new(SAVE_ENDS)) {
            Ok(folder) => folder,
            Err(Errno::NOENT) if events.is_empty() => return Ok(()),
            Err(Errno::NOENT) => {
                // Until the retry folder exists, serialize the direct write and
                // first retry creation on the primary directory. Another writer
                // may have created the retry folder since we looked.
                let primary = subfolder(&pool, IN_POOL).ok();
                if let Some(folder) = &primary {
                    if let Err(error) = flock(folder, FlockOperation::NonBlockingLockExclusive) {
                        return locked(error);
                    }
                    if matches!(
                        statat(&pool, SAVE_ENDS, AtFlags::SYMLINK_NOFOLLOW),
                        Err(Errno::NOENT)
                    ) && self.publish_saves(&pool, &mut fresh).is_ok()
                    {
                        return Ok(());
                    }
                }
                subfolder(&pool, SAVE_ENDS)?
            }
            Err(Errno::NOTDIR) => return self.publish_saves(&pool, &mut fresh),
            Err(_) if events.is_empty() => return Ok(()),
            Err(_) => return Err(Busy),
        };
        // A busy writer may already hold an earlier answer for this save.
        if let Err(error) = flock(&folder, FlockOperation::NonBlockingLockExclusive) {
            return locked(error);
        }

        // The retry file is older than the handoffs. Process both before a
        // new answer, and retire only the immutable files we actually read.
        let (waiting, names) = handoffs(&pool, &folder)?;
        if !names.is_empty() {
            fresh
                .events
                .retain(|e| !waiting.events.iter().any(|old| id(old) == id(e)));
            self.retry_saves(&pool, &folder, waiting)?;
            for name in names {
                unlinkat(&folder, name.as_str(), AtFlags::empty()).map_err(|_| Busy)?;
            }
            fsync(&folder).map_err(|_| Busy)?;
            if fresh.events.is_empty() {
                return Ok(());
            }
        }
        self.retry_saves(&pool, &folder, fresh)
    }

    /// Remove from the batch only what reached the synced primary spool.
    fn publish_saves(&self, pool: &OwnedFd, answers: &mut Stored) -> Result<(), Busy> {
        if answers.events.is_empty() {
            return Ok(());
        }
        let folder = subfolder(pool, IN_POOL)?;
        let mut retry = Vec::new();
        self.change_in(&folder, Duration::ZERO, |stored| {
            retry = stored.publish(&answers.events)?;
            if retry.len() == answers.events.len() {
                return Err(Busy);
            }
            Ok(())
        })?;
        fsync(&folder).map_err(|_| Busy)?;
        answers.events = retry;
        if answers.events.is_empty() {
            Ok(())
        } else {
            Err(Busy)
        }
    }

    /// The caller holds the retry folder lock. Earlier retries always come first.
    fn retry_saves(&self, pool: &OwnedFd, folder: &OwnedFd, mut fresh: Stored) -> Result<(), Busy> {
        // A different or damaged file must neither block the normal route
        // nor be overwritten or forwarded.
        let mut pending = match pending_saves(pool, folder, FILE) {
            Ok(Some(stored)) => stored,
            Ok(None) => return self.publish_saves(pool, &mut fresh),
            Err(Busy) if fresh.events.is_empty() => return Ok(()),
            Err(Busy) => return Err(Busy),
        };
        let before = pending.events.clone();
        pending.merge_saves(&fresh.events);
        // Only a synced write takes answers out of this batch.
        let _ = self.publish_saves(pool, &mut pending);
        if pending.events == before {
            return Ok(());
        }
        // If the new answers cannot all fit, still retire the retries that
        // made it onto the durable pool spool. The caller keeps the new ones.
        let encode = |pending: &mut Stored| {
            pending.pool = save_check(pool, &pending.events)?;
            serde_json::to_vec(&pending).map_err(|_| Busy)
        };
        let mut bytes = encode(&mut pending)?;
        let full = pending.events.len() > EVENTS || bytes.len() > BYTES;
        if full {
            pending
                .events
                .retain(|answer| before.iter().any(|old| id(old) == id(answer)));
            if pending.events == before {
                return Err(Busy);
            }
            bytes = encode(&mut pending)?;
        }
        if pending.events.is_empty() {
            let _ = unlinkat(folder, FILE, AtFlags::empty());
            let _ = fsync(folder);
        } else {
            write_file(folder, NEXT, FILE, &bytes, WriteMode::Retry).ok_or(Busy)?;
            fsync(folder).map_err(|_| Busy)?;
        }
        if full { Err(Busy) } else { Ok(()) }
    }

    /// The oldest events, at most `most`, and how many made room since the last report.
    pub(crate) fn oldest(&self, most: usize) -> (Vec<HostEvent>, u32) {
        let Ok(folder) = private_dir(CWD, &self.folder) else {
            return Default::default();
        };
        let mut stored = read(&folder).unwrap_or_default();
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
        self.change_in(&folder, PATIENCE, |stored| {
            change(stored);
            Ok(())
        })
    }

    fn change_in(
        &self,
        folder: &OwnedFd,
        patience: Duration,
        change: impl FnOnce(&mut Stored) -> Result<(), Busy>,
    ) -> Result<(), Busy> {
        let lock = lock_file(folder, LOCK).ok_or(Busy)?;
        let began = Instant::now();
        // Released with the descriptor, at the end of this function.
        while flock(&lock, FlockOperation::NonBlockingLockExclusive).is_err() {
            if began.elapsed() >= patience {
                return Err(Busy);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        // An unreadable pool file may hold answers the hub has yet to receive.
        // Only a missing file lets us start a fresh spool after a failed read.
        let mut stored = match read(folder) {
            Some(stored) => stored,
            None if !self.pool
                || matches!(
                    statat(folder, FILE, AtFlags::SYMLINK_NOFOLLOW),
                    Err(Errno::NOENT)
                ) =>
            {
                Stored::renamed()
            }
            None => return Err(Busy),
        };
        change(&mut stored)?;
        let bytes = stored.bounded().ok_or(Busy)?;
        // The lock is held, so nobody else writes this name; what a crash left there goes.
        replace(folder, NEXT, FILE, &bytes).ok_or(Busy)
    }
}

fn subfolder(pool: &OwnedFd, name: &str) -> Result<OwnedFd, Busy> {
    match mkdirat(pool, name, Mode::RWXU) {
        Ok(()) => fsync(pool).map_err(|_| Busy)?,
        Err(Errno::EXIST) => {}
        Err(_) => return Err(Busy),
    }
    private_dir(pool, Path::new(name)).map_err(|_| Busy)
}

/// The private retry file uses the spool format. Its pool field detects an edit or
/// a copy into another pool. Only the normal spool's own random id goes to the hub.
fn save_check(pool: &OwnedFd, events: &[HostEvent]) -> Result<String, Busy> {
    let stat = fstat(pool).map_err(|_| Busy)?;
    let body = serde_json::to_vec(&(stat.st_dev, stat.st_ino, events)).map_err(|_| Busy)?;
    Ok(checksum(&body))
}

/// A recovery command has no next pass. Deposit a bounded batch without
/// touching the journals or waiting for the writer that may have an older answer.
/// Separate names let several slots finish while the same directory is locked.
fn hand_off(pool: &OwnedFd, events: &[HostEvent]) -> Result<(), Busy> {
    let folder = subfolder(pool, SAVE_ENDS)?;
    let (waiting, _) = handoffs(pool, &folder)?;
    let mut fresh = Stored::default();
    fresh.merge_saves(events);
    fresh
        .events
        .retain(|e| !waiting.events.iter().any(|old| id(old) == id(e)));
    let mut places = 0..HANDOFFS;
    for batch in fresh.events.chunks(EVENTS / HANDOFFS) {
        let stored = Stored {
            version: 1,
            pool: save_check(pool, batch)?,
            events: batch.to_vec(),
            dropped: 0,
        };
        let bytes = serde_json::to_vec(&stored).map_err(|_| Busy)?;
        if bytes.len() > BYTES / HANDOFFS
            || !places.any(|i| {
                let name = format!("waiting-{i}.json");
                if !matches!(
                    statat(&folder, name.as_str(), AtFlags::SYMLINK_NOFOLLOW),
                    Err(Errno::NOENT)
                ) {
                    return false;
                }
                write_file(
                    &folder,
                    &format!("waiting-{i}.new"),
                    &name,
                    &bytes,
                    WriteMode::Handoff,
                )
                .is_some()
            })
        {
            return Err(Busy);
        }
    }
    fsync(&folder).map_err(|_| Busy)
}

fn handoffs(pool: &OwnedFd, folder: &OwnedFd) -> Result<(Stored, Vec<String>), Busy> {
    let mut answers = Stored::default();
    let mut names = Vec::new();
    for i in 0..HANDOFFS {
        let name = format!("waiting-{i}.json");
        if let Some(batch) = pending_saves(pool, folder, &name)?
            && !batch.events.is_empty()
        {
            answers.merge_saves(&batch.events);
            names.push(name);
        }
    }
    Ok((answers, names))
}

/// None means the entry is known to be foreign or damaged. A failed
/// inspection cannot establish that, so the caller must try again.
fn pending_saves(pool: &OwnedFd, folder: &OwnedFd, name: &str) -> Result<Option<Stored>, Busy> {
    match statat(folder, name, AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT) => {
            return Ok(Some(Stored {
                version: 1,
                ..Stored::default()
            }));
        }
        Ok(info) if FileType::from_raw_mode(info.st_mode) != FileType::RegularFile => {
            return Ok(None);
        }
        Ok(_) => {}
        Err(_) => return Err(Busy),
    }
    let file = match open_for_read(folder, name) {
        Ok(file) => file,
        Err(Errno::NOENT) if name != FILE => return Ok(None),
        Err(_) => return Err(Busy),
    };
    read_answers(pool, file, if name == FILE { 1 } else { HANDOFFS })
}

// A reader can retire a handoff and a second producer can reuse its name
// during inspection. Validate and read the same open file throughout.
fn read_answers(pool: &OwnedFd, file: OwnedFd, parts: usize) -> Result<Option<Stored>, Busy> {
    let info = fstat(&file).map_err(|_| Busy)?;
    if FileType::from_raw_mode(info.st_mode) != FileType::RegularFile
        || (parts == HANDOFFS && info.st_nlink == 0)
    {
        return Ok(None);
    }
    if info.st_nlink != 1 {
        return Err(Busy);
    }
    let bytes = read_private(file, BYTES / parts).ok_or(Busy)?;
    if bytes.len() > BYTES / parts {
        return Ok(None);
    }
    let Ok(stored) = serde_json::from_slice::<Stored>(&bytes) else {
        return Ok(None);
    };
    if stored.version != 1
        || stored.dropped != 0
        || stored.events.len() > EVENTS / parts
        || !stored.events.iter().all(save_end)
        || stored.pool != save_check(pool, &stored.events)?
        || serde_json::to_vec(&stored).map_err(|_| Busy)? != bytes
    {
        return Ok(None);
    }
    Ok(Some(stored))
}

/// Writes `bytes` as the private file `name` in `folder`, whole or not at all, by way of `next`.
/// One caller at a time uses that name.
pub(crate) fn replace(folder: &OwnedFd, next: &str, name: &str, bytes: &[u8]) -> Option<()> {
    write_file(folder, next, name, bytes, WriteMode::Replace)
}

enum WriteMode {
    Replace,
    Retry,
    Handoff,
}

fn write_file(
    folder: &OwnedFd,
    next: &str,
    name: &str,
    bytes: &[u8],
    mode: WriteMode,
) -> Option<()> {
    let creation = match mode {
        WriteMode::Replace => OFlags::TRUNC,
        WriteMode::Retry | WriteMode::Handoff => OFlags::EXCL,
    };
    let file = openat(
        folder,
        next,
        OFlags::WRONLY
            | OFlags::CREATE
            | creation
            | OFlags::NOFOLLOW
            | OFlags::CLOEXEC
            | OFlags::NONBLOCK,
        Mode::RUSR | Mode::WUSR,
    )
    .ok()?;
    let mut file = File::from(file);
    let commit = || match mode {
        WriteMode::Handoff => renameat_with(folder, next, folder, name, RenameFlags::NOREPLACE),
        _ => renameat(folder, next, folder, name),
    };
    if file
        .write_all(bytes)
        .and_then(|()| file.sync_data())
        .is_ok()
        && commit().is_ok()
    {
        return Some(());
    }
    if creation == OFlags::EXCL {
        let _ = unlinkat(folder, next, AtFlags::empty());
    }
    None
}

/// The first `most` bytes of the file `name` in `folder` and one more, if it is a private file of
/// this account.
pub(crate) fn private_bytes(folder: &OwnedFd, name: &str, most: usize) -> Option<Vec<u8>> {
    read_private(open_for_read(folder, name).ok()?, most)
}

fn open_for_read(folder: &OwnedFd, name: &str) -> Result<OwnedFd, Errno> {
    openat(
        folder,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
}

fn read_private(file: OwnedFd, most: usize) -> Option<Vec<u8>> {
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

/// A damaged file we could read starts again. None means the file was missing
/// or we could not read it privately and do not know what it held.
fn read(folder: &OwnedFd) -> Option<Stored> {
    let bytes = private_bytes(folder, FILE, BYTES)?;
    Some(decode(&bytes).unwrap_or_else(Stored::renamed))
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

    fn save(n: usize) -> HostEvent {
        let save = n.to_string();
        HostEvent {
            reason: Some("saved".into()),
            more: Some(Box::new(More {
                id: Some(save_event_id(&save)),
                save: Some(save),
                baseline: Some(format!("shop@{n}")),
                digest: Some("ab".repeat(32)),
                ..More::default()
            })),
            ..HostEvent::new(HostEventKind::BaselineSaveEnded, 1_700_000_000)
        }
    }

    #[test]
    fn save_delivery_unreadable_pool_refuses_ordinary_writes_and_removals() {
        let root = a_pool();
        let spool = Spool::of_pool(root.path());
        spool.add_after(1, &[event(1)]).unwrap();
        spool.save_ends(&[save(1)]).unwrap();
        let original = spool.oldest(EVENTS);
        let received = [id(&original.0[0]).unwrap().clone()];
        let primary = spool.folder.join(FILE);
        let bytes = std::fs::read(&primary).unwrap();

        std::fs::set_permissions(&primary, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert_eq!(spool.oldest(EVENTS), (vec![], 0));
        assert_eq!(spool.add_after(2, &[event(2)]), Err(Busy));
        assert_eq!(spool.remove(&received, 1), Err(Busy));
        assert_eq!(std::fs::read(&primary).unwrap(), bytes);

        std::fs::set_permissions(&primary, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(spool.oldest(EVENTS), original);
        spool.remove(&received, 1).unwrap();
        assert_eq!(spool.oldest(EVENTS), (vec![original.0[1].clone()], 0));
    }

    #[test]
    fn save_delivery_unreadable_pool_uses_the_retry_file_without_replacing_either_answer() {
        let root = a_pool();
        let spool = Spool::of_pool(root.path());
        spool.save_ends(&[save(1)]).unwrap();
        let original = spool.oldest(1).0;
        let primary = spool.folder.join(FILE);
        let retry = root.path().join(SAVE_ENDS).join(FILE);
        let set_mode = |path: &Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        let first = std::fs::read(&primary).unwrap();
        set_mode(&primary, 0o640);
        spool.save_ends(&[save(2)]).unwrap();
        let second = std::fs::read(&retry).unwrap();
        set_mode(&retry, 0o640);
        assert_eq!(spool.save_ends(&[save(3)]), Err(Busy));
        assert_eq!(std::fs::read(&primary).unwrap(), first);
        assert_eq!(std::fs::read(&retry).unwrap(), second);

        let restarted = Spool::of_pool(root.path());
        set_mode(&primary, 0o600);
        restarted.save_ends(&[]).unwrap();
        assert_eq!(restarted.oldest(EVENTS).0, original);
        assert_eq!(std::fs::read(&retry).unwrap(), second);
        set_mode(&retry, 0o600);
        restarted.save_ends(&[save(3)]).unwrap();
        restarted.save_ends(&[]).unwrap();
        assert!(!retry.exists());
        let (events, lost) = restarted.oldest(EVENTS);
        assert_eq!((events.len(), lost), (3, 0));
        assert_eq!(events[0], original[0]);
        assert_eq!(id(&events[1]), id(&save(2)));
        assert_eq!(id(&events[2]), id(&save(3)));
    }

    fn unreadable_retry(directory: bool) {
        let root = a_pool();
        let spool = Spool::of_pool(root.path());
        let pool = private_dir(CWD, root.path()).unwrap();
        let primary = subfolder(&pool, IN_POOL).unwrap();
        let lock = lock_file(&primary, LOCK).unwrap();
        flock(&lock, FlockOperation::NonBlockingLockExclusive).unwrap();
        let mut first = save(1);
        first.reason = Some("interrupted".into());
        first.more.as_mut().unwrap().digest = None;
        spool.save_ends(std::slice::from_ref(&first)).unwrap();
        drop(lock);

        // The primary takes new events again. Only the original answer
        // cannot be read, so a later success must not get ahead of it.
        spool.add(&[event(1)]).unwrap();
        let before = spool.oldest(EVENTS);
        let folder = root.path().join(SAVE_ENDS);
        let file = folder.join(FILE);
        let original = std::fs::read(&file).unwrap();
        let path = if directory { &folder } else { &file };
        let private = std::fs::metadata(path).unwrap().permissions();
        std::fs::set_permissions(
            path,
            std::fs::Permissions::from_mode(private.mode() | 0o040),
        )
        .unwrap();
        let batch = [save(1), save(2)];
        assert_eq!(spool.save_ends(&batch), Err(Busy));
        spool.save_ends(&[]).unwrap();
        assert_eq!(spool.oldest(EVENTS), before);
        assert_eq!(std::fs::read(&file).unwrap(), original);

        std::fs::set_permissions(path, private).unwrap();
        let restarted = Spool::of_pool(root.path());
        restarted.save_ends(&batch).unwrap();
        assert!(!file.exists());
        let (sent, dropped) = restarted.oldest(EVENTS);
        assert_eq!((sent.len(), dropped), (3, 0));
        assert_eq!(sent[0], before.0[0]);
        for (mut actual, expected) in sent.into_iter().skip(1).zip([first, save(2)]) {
            assert!(actual.more.as_mut().unwrap().pool.take().is_some());
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn save_delivery_unreadable_retry_file_keeps_the_first_answer() {
        unreadable_retry(false);
    }

    #[test]
    fn save_delivery_unreadable_retry_folder_keeps_the_first_answer() {
        unreadable_retry(true);
    }

    #[test]
    fn save_delivery_preserves_unrelated_files_and_damaged_retries() {
        for directory in [false, true] {
            let root = a_pool();
            let pool = private_dir(CWD, root.path()).unwrap();
            let path = if directory {
                drop(subfolder(&pool, SAVE_ENDS).unwrap());
                root.path().join(SAVE_ENDS).join(FILE)
            } else {
                root.path().join(SAVE_ENDS)
            };
            std::fs::write(&path, b"unrelated").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            let spool = Spool::of_pool(root.path());
            spool.save_ends(&[save(1)]).unwrap();
            assert_eq!(id(&spool.oldest(1).0[0]), id(&save(1)));
            assert_eq!(std::fs::read(path).unwrap(), b"unrelated");
        }
    }

    #[test]
    fn save_delivery_serializes_the_first_retry_with_a_direct_write() {
        let root = a_pool();
        let spool = Spool::of_pool(root.path());
        let retry = root.path().join(SAVE_ENDS);
        spool.save_ends(&[]).unwrap();
        assert!(!retry.exists() && !spool.folder.exists());

        // Another writer is deciding whether to create the first retry file.
        let pool = private_dir(CWD, root.path()).unwrap();
        let primary = subfolder(&pool, IN_POOL).unwrap();
        flock(&primary, FlockOperation::NonBlockingLockExclusive).unwrap();
        assert_eq!(spool.save_ends(&[save(1)]), Err(Busy));
        assert!(spool.oldest(1).0.is_empty());
        assert!(!retry.exists());
        drop(primary);

        spool.save_ends(&[save(1)]).unwrap();
        assert_eq!(id(&spool.oldest(1).0[0]), id(&save(1)));
        assert!(!retry.exists());
    }

    #[test]
    fn save_delivery_never_bypasses_a_locked_retry_with_a_later_answer() {
        let root = a_pool();
        let spool = Spool::of_pool(root.path());
        let pool = private_dir(CWD, root.path()).unwrap();
        let primary = subfolder(&pool, IN_POOL).unwrap();
        let lock = lock_file(&primary, LOCK).unwrap();
        flock(&lock, FlockOperation::NonBlockingLockExclusive).unwrap();
        let first = save(1);
        spool.save_ends(std::slice::from_ref(&first)).unwrap();
        drop(lock);

        // Only the retry folder is busy. Writing the later result straight
        // to the primary spool would displace the saved result on the next pass.
        let folder = private_dir(&pool, Path::new(SAVE_ENDS)).unwrap();
        flock(&folder, FlockOperation::NonBlockingLockExclusive).unwrap();
        let file = root.path().join(SAVE_ENDS).join(FILE);
        let original = std::fs::read(&file).unwrap();
        let mut late = first.clone();
        late.at += 1;
        late.reason = Some("interrupted".into());
        late.more.as_mut().unwrap().digest = None;
        let batch = [late, save(2)];
        assert_eq!(spool.save_ends(&batch), Err(Busy));
        assert!(spool.oldest(EVENTS).0.is_empty());
        assert_eq!(std::fs::read(&file).unwrap(), original);
        drop(folder);

        let restarted = Spool::of_pool(root.path());
        restarted.save_ends(&batch).unwrap();
        assert!(!file.exists());
        let (sent, dropped) = restarted.oldest(EVENTS);
        assert_eq!((sent.len(), dropped), (2, 0));
        for (mut actual, expected) in sent.into_iter().zip([first, save(2)]) {
            assert!(actual.more.as_mut().unwrap().pool.take().is_some());
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn save_delivery_uses_the_original_retry_then_the_handoff_before_new_answers() {
        let root = a_pool();
        let spool = Spool::of_pool(root.path());
        let pool = private_dir(CWD, root.path()).unwrap();
        let primary = subfolder(&pool, IN_POOL).unwrap();
        let lock = lock_file(&primary, LOCK).unwrap();
        flock(&lock, FlockOperation::NonBlockingLockExclusive).unwrap();
        spool.save_ends(&[save(1)]).unwrap();

        let folder = subfolder(&pool, SAVE_ENDS).unwrap();
        flock(&folder, FlockOperation::NonBlockingLockExclusive).unwrap();
        let later = |n| {
            let mut event = save(n);
            event.at += 1;
            event.reason = Some("interrupted".into());
            event.more.as_mut().unwrap().digest = None;
            event
        };
        spool.keep_save_ends(&[later(1), save(2)]).unwrap();
        spool.keep_save_ends(&[later(2)]).unwrap();
        let (waiting, names) = handoffs(&pool, &folder).unwrap();
        assert_eq!(waiting.events, [later(1), save(2)]);
        assert_eq!(names.len(), 1);
        drop(folder);

        // The primary is still locked. All three answers must now be in the retry file.
        spool.keep_save_ends(&[later(2), save(3)]).unwrap();
        let folder = subfolder(&pool, SAVE_ENDS).unwrap();
        assert!(handoffs(&pool, &folder).unwrap().1.is_empty());
        let retry = pending_saves(&pool, &folder, FILE).unwrap().unwrap();
        assert_eq!(retry.events, [save(1), save(2), save(3)]);
        drop(lock);
        Spool::of_pool(root.path()).save_ends(&[]).unwrap();
        assert_eq!(spool.oldest(EVENTS).0.len(), 3);
    }

    #[test]
    fn save_delivery_reads_one_snapshot_even_when_a_handoff_name_is_reused() {
        let root = a_pool();
        let spool = Spool::of_pool(root.path());
        let pool = private_dir(CWD, root.path()).unwrap();
        let folder = subfolder(&pool, SAVE_ENDS).unwrap();
        flock(&folder, FlockOperation::NonBlockingLockExclusive).unwrap();
        spool.keep_save_ends(&[save(1)]).unwrap();
        let old = open_for_read(&folder, "waiting-0.json").unwrap();
        drop(folder);
        spool.save_ends(&[]).unwrap();

        let folder = subfolder(&pool, SAVE_ENDS).unwrap();
        flock(&folder, FlockOperation::NonBlockingLockExclusive).unwrap();
        spool.keep_save_ends(&[save(2)]).unwrap();
        assert!(read_answers(&pool, old, HANDOFFS).unwrap().is_none());
        let current = pending_saves(&pool, &folder, "waiting-0.json")
            .unwrap()
            .unwrap();
        assert_eq!(current.events, [save(2)]);
        spool.keep_save_ends(&[save(3)]).unwrap();
        drop(folder);
        spool.save_ends(&[]).unwrap();
        let sent = spool.oldest(EVENTS).0;
        assert_eq!(sent.len(), 3);
        for (i, answer) in sent.iter().enumerate() {
            assert_eq!(id(answer), id(&save(i + 1)));
        }
    }

    #[test]
    fn save_delivery_concurrent_recoveries_have_separate_bounded_handoffs() {
        let root = a_pool();
        let spool = Spool::of_pool(root.path());
        let pool = private_dir(CWD, root.path()).unwrap();
        let folder = subfolder(&pool, SAVE_ENDS).unwrap();
        flock(&folder, FlockOperation::NonBlockingLockExclusive).unwrap();
        let mut large = save(1);
        large.device = Some("x".repeat(BYTES / HANDOFFS));
        assert_eq!(spool.keep_save_ends(&[large]), Err(Busy));
        assert_eq!(spool.keep_save_ends(&[event(1)]), Err(Busy));

        let start = std::sync::Barrier::new(HANDOFFS);
        std::thread::scope(|group| {
            for i in 1..=HANDOFFS {
                let (start, spool) = (&start, &spool);
                group.spawn(move || {
                    start.wait();
                    spool.keep_save_ends(&[save(i)]).unwrap();
                });
            }
        });
        assert_eq!(spool.keep_save_ends(&[save(HANDOFFS + 1)]), Err(Busy));
        let (waiting, names) = handoffs(&pool, &folder).unwrap();
        assert_eq!(waiting.events.len(), HANDOFFS);
        assert_eq!(names.len(), HANDOFFS);
        for name in names {
            let info = std::fs::metadata(root.path().join(SAVE_ENDS).join(name)).unwrap();
            assert_eq!(info.permissions().mode() & 0o777, 0o600);
            assert!(info.len() <= (BYTES / HANDOFFS) as u64);
        }
        drop(folder);
        spool.save_ends(&[]).unwrap();
        let (mut sent, lost) = spool.oldest(EVENTS);
        assert_eq!((sent.len(), lost), (HANDOFFS, 0));
        for actual in &mut sent {
            assert!(actual.more.as_mut().unwrap().pool.take().is_some());
        }
        for i in 1..=HANDOFFS {
            assert!(sent.contains(&save(i)));
        }
    }

    #[test]
    fn save_delivery_retains_handoffs_through_a_full_retry_and_ignores_foreign_files() {
        let root = a_pool();
        let spool = Spool::of_pool(root.path());
        let pool = private_dir(CWD, root.path()).unwrap();
        let primary = subfolder(&pool, IN_POOL).unwrap();
        let lock = lock_file(&primary, LOCK).unwrap();
        flock(&lock, FlockOperation::NonBlockingLockExclusive).unwrap();
        spool
            .save_ends(&(1..=EVENTS).map(save).collect::<Vec<_>>())
            .unwrap();
        let folder = subfolder(&pool, SAVE_ENDS).unwrap();
        let retry = root.path().join(SAVE_ENDS);
        let foreign = retry.join("waiting-0.json");
        let unrelated = retry.join("waiting-1.new");
        for path in [&foreign, &unrelated] {
            std::fs::write(path, b"untouched").unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }

        flock(&folder, FlockOperation::NonBlockingLockExclusive).unwrap();
        let last = save(EVENTS + 1);
        spool.keep_save_ends(std::slice::from_ref(&last)).unwrap();
        drop(folder);
        let handoff = retry.join("waiting-2.json");
        let copy = std::fs::read(&handoff).unwrap();
        assert_eq!(spool.save_ends(&[]), Err(Busy));
        assert_eq!(std::fs::read(&handoff).unwrap(), copy);
        drop(lock);

        // The first batch moves to the primary. The handoff is durable in events.json.
        spool.save_ends(&[]).unwrap();
        assert!(!handoff.exists());
        let sent = spool.oldest(EVENTS).0;
        assert_eq!(sent.len(), EVENTS);
        spool.remove(&[id(&sent[0]).unwrap().clone()], 0).unwrap();
        spool.save_ends(&[]).unwrap();
        assert_eq!(id(spool.oldest(EVENTS).0.last().unwrap()), id(&last));
        for path in [&foreign, &unrelated] {
            assert_eq!(std::fs::read(path).unwrap(), b"untouched");
        }
    }

    #[test]
    fn save_delivery_waits_on_disk_for_a_locked_pool_and_refuses_to_displace_answers() {
        let root = a_pool();
        let spool = Spool::of_pool(root.path());
        spool.add(&[event(1)]).unwrap();
        let pool = spool.oldest(1).0[0].more.clone().unwrap().pool;
        let folder = private_dir(CWD, &spool.folder).unwrap();
        let lock = lock_file(&folder, LOCK).unwrap();
        flock(&lock, FlockOperation::NonBlockingLockExclusive).unwrap();
        let saves: Vec<_> = (1..=EVENTS).map(save).collect();
        spool.save_ends(&saves).unwrap();
        spool.save_ends(&saves).unwrap();
        assert_eq!(spool.save_ends(&[save(EVENTS + 1)]), Err(Busy));
        let file = root.path().join(SAVE_ENDS).join(FILE);
        let meta = std::fs::metadata(&file).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert!(meta.len() <= BYTES as u64);
        drop(lock);
        spool.save_ends(&[]).unwrap();
        assert!(!file.exists());
        let (sent, lost) = spool.oldest(EVENTS);
        assert_eq!(lost, 1);
        assert_eq!(sent.len(), saves.len());
        for (event, expected) in sent.iter().zip(&saves) {
            assert_eq!(id(event), id(expected));
            assert_eq!(event.more.as_ref().unwrap().pool, pool);
        }
    }

    #[test]
    fn save_delivery_ignores_other_events_a_moved_file_and_an_edited_answer() {
        let root = a_pool();
        let spool = Spool::of_pool(root.path());
        assert_eq!(spool.save_ends(&[event(1)]), Err(Busy));
        std::fs::write(&spool.folder, b"busy").unwrap();
        spool.save_ends(&[save(1)]).unwrap();
        std::fs::remove_file(&spool.folder).unwrap();
        let folder = root.path().join(SAVE_ENDS);
        let file = folder.join(FILE);
        let other = a_pool();
        let moved = other.path().join(SAVE_ENDS);
        std::fs::rename(&folder, &moved).unwrap();
        let elsewhere = Spool::of_pool(other.path());
        elsewhere.save_ends(&[]).unwrap();
        assert!(elsewhere.oldest(1).0.is_empty());
        std::fs::rename(&moved, folder).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        let changed = text.replace("shop@1", "shop@2");
        assert_ne!(text, changed);
        std::fs::write(&file, &changed).unwrap();
        spool.save_ends(&[]).unwrap();
        assert!(spool.oldest(1).0.is_empty());
        // A damaged file still leaves the healthy primary route available.
        spool.save_ends(&[save(3)]).unwrap();
        assert_eq!(id(&spool.oldest(1).0[0]), id(&save(3)));
        assert_eq!(std::fs::read_to_string(file).unwrap(), changed);
    }

    #[test]
    fn save_delivery_keeps_pool_answers_when_routine_events_reach_either_bound() {
        let root = a_pool();
        let spool = Spool::of_pool(root.path());
        let mut legacy = save(1);
        legacy.more.as_mut().unwrap().id = None;
        spool.add(&[legacy, event(0)]).unwrap();
        spool.save_ends(&[save(2)]).unwrap();
        let originals = spool.oldest(3).0;
        let routine: Vec<_> = (1..=EVENTS as u32).map(event).collect();
        spool.add_after(3, &routine).unwrap();
        let (events, dropped) = spool.oldest(EVENTS);
        assert_eq!((events.len(), dropped), (EVENTS, 6));
        assert_eq!(events[0], originals[0]);
        assert_eq!(events[1], originals[2]);
        assert_eq!(events[2].count, Some(3));

        let large = HostEvent {
            reason: Some("x".repeat(4096)),
            ..event(901)
        };
        spool.add(&vec![large; 100]).unwrap();
        let (events, dropped) = spool.oldest(EVENTS);
        assert_eq!(events[0], originals[0]);
        assert_eq!(events[1], originals[2]);
        assert_eq!(events.last().unwrap().count, Some(901));
        assert_eq!(events.len() + dropped as usize, EVENTS + 106);
        assert!(std::fs::metadata(spool.folder.join(FILE)).unwrap().len() <= BYTES as u64);

        // A Mac's own queue still gives way in order, independent of the worker pool.
        let mac = Spool::of_mac(root.path().join("mac"));
        mac.add(&[save(3)]).unwrap();
        mac.add(&routine).unwrap();
        let (events, dropped) = mac.oldest(EVENTS);
        assert_eq!(dropped, 1);
        assert_eq!(counts(&events), counts(&routine));
    }

    #[test]
    fn save_delivery_moves_the_oldest_retry_into_each_available_place() {
        let root = a_pool();
        let spool = Spool::of_pool(root.path());
        let first: Vec<_> = (1..=EVENTS).map(save).collect();
        let next: Vec<_> = (EVENTS + 1..=2 * EVENTS).map(save).collect();
        spool.save_ends(&first).unwrap();
        let original = spool.oldest(EVENTS).0;
        spool.save_ends(&next).unwrap();
        spool.add_after(4, &[event(1), event(2)]).unwrap();
        assert_eq!(spool.oldest(EVENTS), (original.clone(), 6));
        let retry = root.path().join(SAVE_ENDS).join(FILE);
        let waiting = || {
            serde_json::from_slice::<Stored>(&std::fs::read(&retry).unwrap())
                .unwrap()
                .events
        };
        assert_eq!(waiting(), next);

        let last = save(2 * EVENTS + 1);
        assert_eq!(spool.save_ends(std::slice::from_ref(&last)), Err(Busy));
        assert_eq!(waiting(), next);
        assert_eq!(spool.oldest(EVENTS), (original.clone(), 6));
        let ack = |events: &[HostEvent]| {
            let ids: Vec<_> = events.iter().filter_map(id).cloned().collect();
            spool.remove(&ids, 0).unwrap();
        };
        ack(&original[..1]);
        spool.save_ends(std::slice::from_ref(&last)).unwrap();
        let restarted = Spool::of_pool(root.path());
        restarted.save_ends(&[]).unwrap();
        let (current, dropped) = restarted.oldest(EVENTS);
        assert_eq!((current.len(), dropped), (EVENTS, 6));
        assert_eq!(current[..EVENTS - 1], original[1..]);
        assert_eq!(id(&current[EVENTS - 1]), id(&next[0]));
        let mut remaining = next[1..].to_vec();
        remaining.push(last);
        assert_eq!(waiting(), remaining);
        ack(&current);
        restarted.save_ends(&[]).unwrap();
        assert!(!retry.exists());
        let (sent, lost) = restarted.oldest(EVENTS);
        assert_eq!((sent.len(), lost), (EVENTS, 6));
        for (event, expected) in sent.iter().zip(&remaining) {
            assert_eq!(id(event), id(expected));
            assert_eq!(
                event.more.as_ref().unwrap().pool,
                original[0].more.as_ref().unwrap().pool
            );
        }
    }

    #[test]
    fn save_delivery_refuses_byte_overflow_without_evicting_an_earlier_answer() {
        let root = a_pool();
        let spool = Spool::of_pool(root.path());
        let large = |n| HostEvent {
            device: Some("x".repeat(BYTES / 2)),
            ..save(n)
        };
        spool.save_ends(&[large(1)]).unwrap();
        let original = spool.oldest(EVENTS);
        spool.save_ends(&[large(2)]).unwrap();
        assert_eq!(spool.save_ends(&[large(3)]), Err(Busy));
        assert_eq!(spool.oldest(EVENTS), original);
        let file = root.path().join(SAVE_ENDS).join(FILE);
        assert!(std::fs::metadata(&file).unwrap().len() <= BYTES as u64);
        spool.remove(&[save_event_id("1")], 0).unwrap();
        spool.save_ends(&[]).unwrap();
        assert!(!file.exists());
        let (events, dropped) = spool.oldest(EVENTS);
        assert_eq!((events.len(), dropped), (1, 0));
        assert_eq!(id(&events[0]), id(&save(2)));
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

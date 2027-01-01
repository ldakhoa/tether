//! Once the service is stopped and every slot is empty, remember exactly what can go.
//! An interrupted leave can have removed only a prefix of this list. The receipt supplies
//! comparisons, never a path to delete. Every name comes from the private folders again.

use std::fs::File;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use rustix::fs::{
    AtFlags, CWD, Dir, FileType, FlockOperation, Mode, OFlags, Stat, XattrFlags, fgetxattr, flock,
    fsetxattr, fstat, openat, statat, unlinkat,
};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use tether_hub_link::baseline::private_dir;

use super::record::{FILE, Folder, Layout, Record};
use crate::workers::{marker, paths, recover, store};

const RECEIPT: &str = ".leave.json";
#[cfg(target_os = "linux")]
const ATTRIBUTE: &str = "user.dev.tether.fleet.leave.v1";
#[cfg(not(target_os = "linux"))]
const ATTRIBUTE: &str = "dev.tether.fleet.leave.v1";
const UNMARKED: &str = "Cannot mark the joined folders for cleanup. Check that their filesystem supports extended attributes and try leaving again.";
const SAVE_ENDS: &str = ".tether-save-ends";
const PENDING: &str = "The pool has a pending save result or an unreadable event file. Check the original worker and its events before leaving.";
// Remove the service configuration before dismantling either supervisor lock.
const ROOTS: [&str; 5] = ["workers.json", "pool", "state", "tokens", FILE];
const LIMIT: u64 = 4 << 20;
const MAX_ENTRIES: usize = 8192;
const CHANGED: &str = "The joined files or cleanup record changed. Inspect them before leaving.";
const BUSY: &str =
    "Another command or worker still uses the joined folders. Stop it before leaving.";
const INTERRUPTED: &str = "Could not finish removing the joined files. Check the folders and retry tether-fleet join leave.";

pub(super) fn lock(folder: &Folder) -> Result<Option<store::DirLock>, String> {
    if std::fs::symlink_metadata(&folder.0).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        return Ok(None);
    }
    store::DirLock::try_take(&folder.0)?
        .map(Some)
        .ok_or_else(|| BUSY.into())
}

// A concurrent spawn can hold a copy until exec. Closing our descriptor alone
// would leave a retry blocked after this inventory has been dropped.
struct CleanupLock(Rc<File>);

impl CleanupLock {
    fn take(file: &Rc<File>) -> Result<Self, Errno> {
        flock(file.as_ref(), FlockOperation::NonBlockingLockExclusive)?;
        Ok(Self(Rc::clone(file)))
    }
}

impl Drop for CleanupLock {
    fn drop(&mut self) {
        let _ = flock(self.0.as_ref(), FlockOperation::Unlock);
    }
}

// Draining can write another event and replace an unfinished spool file. Check
// before stopping the service, before draining and again in the locked inventory.
pub(super) fn check_events(folder: &Folder) -> Result<(), String> {
    let pool = private_dir(CWD, &folder.pool()).map_err(|_| CHANGED)?;
    // The supervisor moves answers from the retry folder to the pool spool.
    // Check in that order and keep its retry lock until both checks are done.
    let _retry = match private_dir(&pool, Path::new(SAVE_ENDS)) {
        Ok(dir) => {
            let dir = Rc::new(File::from(dir));
            let lock = CleanupLock::take(&dir).map_err(|_| PENDING)?;
            if !entry_names(dir.as_ref())?.is_empty() {
                return Err(PENDING.into());
            }
            Some(lock)
        }
        Err(Errno::NOENT) => None,
        Err(_) => return Err(PENDING.into()),
    };
    check_spool(&pool)
}

fn check_spool(pool: impl AsFd) -> Result<(), String> {
    if !tether_hub_link::spool::can_discard_pool_events(pool) {
        return Err(PENDING.into());
    }
    Ok(())
}

type Id = (rustix::fs::Dev, u64);

fn id(info: &Stat) -> Id {
    (info.st_dev, info.st_ino)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Directory,
    /// Already held by Leaving or lock_empty_pool on the first attempt.
    Guarded,
    File,
    LeaseLock,
}

fn numbered(name: &str) -> bool {
    name.parse::<u8>()
        .is_ok_and(|slot| (1..=marker::POOL_SLOTS).contains(&slot) && slot.to_string() == name)
}

/// Private permissions alone do not make a folder ours. In particular a renamed
/// slot can still be locked or occupied, out of sight of the numbered slot scan.
fn kind(path: &Path) -> Result<Kind, &'static str> {
    use Kind::{Directory, File, Guarded, LeaseLock};
    let parts = path
        .iter()
        .map(|part| part.to_str())
        .collect::<Option<Vec<_>>>()
        .ok_or(CHANGED)?;
    let session = |name: &str| name.len() == 32 && name.bytes().all(|b| b.is_ascii_hexdigit());
    Ok(match parts.as_slice() {
        [RECEIPT | FILE | "workers.json"] => File,
        ["tokens" | "pool"] => Directory,
        ["tokens", slot] if numbered(slot) => File,
        ["pool", ".tether-supervisor"] => Guarded,
        ["pool", slot] if numbered(slot) => Guarded,
        [
            "pool",
            slot,
            marker::ON_DEMAND | marker::IOS_ONLY | marker::ANDROID_ONLY,
        ] if numbered(slot) => Directory,
        [
            "pool",
            paths::POOL_DRAIN
            | ".tether-warm-boots"
            | ".tether-baselines"
            | ".tether-events"
            | ".tether-kinds"
            | ".tether-removals",
        ] => Directory,
        ["pool", ".tether-warm-boots", slot] if numbered(slot) => Directory,
        // A saved device, preparation or undelivered notification needs its owner.
        [
            "pool",
            ".tether-images" | ".tether-preparations" | SAVE_ENDS,
        ] => Directory,
        ["pool", ".tether-workers" | ".tether-reported"] => File,
        ["pool", ".tether-baselines", name]
            if name
                .strip_suffix(".json")
                .is_some_and(|id| tether_hub_link::baseline::version(id).is_ok()) =>
        {
            File
        }
        [
            "pool",
            ".tether-events",
            "events.json" | "events.new" | "lock" | "turn",
        ] => File,
        ["pool", ".tether-kinds", "word" | "asked"] => File,
        ["pool", ".tether-removals", name]
            if name.ends_with(".order")
                || name.ends_with(".answer")
                || name.ends_with(".asked") =>
        {
            File
        }
        ["state"] => Guarded,
        ["state", "updates" | "slots"] => Directory,
        ["state", "updates", "machine" | "allowed"] => File,
        ["state", "updates", name] if name.ends_with(".request") || name.ends_with(".answer") => {
            File
        }
        [
            "state",
            "status.json" | "told.json" | "learned.json" | "kinds.json" | "empty-request.json",
        ] => File,
        ["state", "slots", slot, tail @ ..] if numbered(slot) => match tail {
            [] | ["daemon"] | ["daemon", recover::SIMULATORS] => Guarded,
            ["slot.json" | "current.log" | "previous.log" | "current.err" | "previous.err"] => File,
            ["daemon", "AgentFiles" | "Leases"] => Directory,
            ["daemon", "Leases", ".registry.lock"] => LeaseLock,
            ["daemon", "Leases", name] if session(name) => Directory,
            ["daemon", "Leases", name, ".lock"] if session(name) => LeaseLock,
            _ => return Err(CHANGED),
        },
        _ => return Err(CHANGED),
    })
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Entry {
    path: PathBuf,
    id: Id,
    // Removing children changes a directory's times. An ordinary file must stay unchanged.
    changed: Option<[i64; 2]>,
}

impl Entry {
    fn checked(parent: &File, path: PathBuf) -> Result<Option<Self>, String> {
        let info = match statat(
            parent,
            path.file_name().ok_or(CHANGED)?,
            AtFlags::SYMLINK_NOFOLLOW,
        ) {
            Ok(info) => info,
            Err(Errno::NOENT) => return Ok(None),
            Err(_) => return Err(CHANGED.into()),
        };
        let kind = kind(&path)?;
        // Older foreground workers inherited the shell's umask for these empty
        // lock files. Their containing directories must still be private.
        let legacy = kind == Kind::LeaseLock && info.st_mode & 0o033 == 0;
        if info.st_uid != rustix::process::geteuid().as_raw()
            || (!legacy && info.st_mode & 0o077 != 0)
        {
            return Err(CHANGED.into());
        }
        let changed = match (kind, FileType::from_raw_mode(info.st_mode)) {
            (Kind::Directory | Kind::Guarded, FileType::Directory) => None,
            (Kind::File | Kind::LeaseLock, FileType::RegularFile)
                if info.st_nlink == 1 && (kind != Kind::LeaseLock || info.st_size == 0) =>
            {
                Some([info.st_ctime as i64, info.st_ctime_nsec as i64])
            }
            _ => return Err(CHANGED.into()),
        };
        Ok(Some(Self {
            path,
            id: id(&info),
            changed,
        }))
    }

    fn verify(&self, parent: &File) -> Result<(), String> {
        if Self::checked(parent, self.path.clone())?.as_ref() != Some(self) {
            return Err(CHANGED.into());
        }
        Ok(())
    }
}

struct Step {
    entry: Entry,
    parent: Rc<File>,
    // Both directories and file locks stay held through the final removal.
    held: Option<Rc<File>>,
    _lock: Option<CleanupLock>,
}

impl Step {
    // An empty directory created after an interruption can get the very same
    // inode. Its times cannot identify it either, since removing children
    // changes them. Mark the locked directories with the receipt's inode.
    fn mark(&self, file: Id) -> Result<(), String> {
        if self.entry.changed.is_none() {
            let dir = self.held.as_deref().ok_or(CHANGED)?;
            fsetxattr(dir, ATTRIBUTE, &file.1.to_le_bytes(), XattrFlags::empty())
                .map_err(|_| UNMARKED)?;
            dir.sync_all().map_err(|_| INTERRUPTED)?;
        }
        Ok(())
    }

    fn matches(&self, entry: &Entry, file: Id) -> bool {
        if &self.entry != entry {
            return false;
        }
        if entry.changed.is_some() {
            return true;
        }
        let mut bytes = [0; 8];
        self.held.as_deref().is_some_and(|dir| {
            fgetxattr(dir, ATTRIBUTE, &mut bytes[..]) == Ok(bytes.len())
                && bytes == file.1.to_le_bytes()
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    Check,
    Leave,
    Resume,
}

fn entry_names(dir: impl AsFd) -> Result<Vec<String>, &'static str> {
    let mut names = Vec::new();
    for child in Dir::read_from(dir).map_err(|_| CHANGED)? {
        let child = child.map_err(|_| CHANGED)?;
        let name = child.file_name().to_str().map_err(|_| CHANGED)?;
        if !matches!(name, "." | "..") {
            if names.len() >= MAX_ENTRIES {
                return Err(CHANGED);
            }
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

fn inspect(root: &Rc<File>, pass: Pass) -> Result<Vec<Step>, String> {
    fn visit(
        parent: &Rc<File>,
        path: PathBuf,
        pass: Pass,
        steps: &mut Vec<Step>,
    ) -> Result<(), String> {
        if steps.len() >= MAX_ENTRIES || path.components().count() > 32 {
            return Err(CHANGED.into());
        }
        let Some(entry) = Entry::checked(parent, path.clone())? else {
            if path.components().count() == 1 {
                return Ok(());
            }
            return Err(CHANGED.into());
        };
        let name = Path::new(path.file_name().ok_or(CHANGED)?);
        let mut held = None;
        let mut lock = None;
        if entry.changed.is_none() || pass != Pass::Check {
            let opened = if entry.changed.is_none() {
                private_dir(&**parent, name)
            } else {
                openat(
                    &**parent,
                    name,
                    OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                    Mode::empty(),
                )
            }
            .map_err(|_| CHANGED)?;
            if id(&fstat(&opened).map_err(|_| CHANGED)?) != entry.id {
                return Err(CHANGED.into());
            }
            let file = Rc::new(File::from(opened));
            if pass == Pass::Resume || (pass == Pass::Leave && kind(&path)? != Kind::Guarded) {
                // A busy child can end this visit before the parent gets a step.
                lock = Some(CleanupLock::take(&file).map_err(|_| BUSY)?);
            }
            held = Some(file);
        }
        if entry.changed.is_none() {
            let dir = held.as_ref().ok_or(CHANGED)?;
            let mut names = entry_names(&**dir)?;
            // Keep the drain in place until all numbered slots are gone.
            names.sort_unstable_by(|a, b| {
                (a == paths::POOL_DRAIN, a).cmp(&(b == paths::POOL_DRAIN, b))
            });
            for name in names {
                visit(dir, path.join(name), pass, steps)?;
            }
            if path == Path::new("pool") {
                check_spool(&**dir)?;
            }
        }
        if steps.len() >= MAX_ENTRIES {
            return Err(CHANGED.into());
        }
        steps.push(Step {
            entry,
            parent: parent.clone(),
            held,
            _lock: lock,
        });
        Ok(())
    }
    let mut steps = Vec::new();
    for name in ROOTS {
        visit(root, name.into(), pass, &mut steps)?;
    }
    Ok(steps)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: u32,
    root: Id,
    file: Id,
    record: Record,
    entries: Vec<Entry>,
}

pub(super) struct Pending {
    root: Rc<File>,
    proof: Entry,
    receipt: Receipt,
}

impl Pending {
    pub fn record(&self) -> &Record {
        &self.receipt.record
    }

    pub fn load(folder: &Folder) -> Result<Option<Self>, String> {
        let root = match private_dir(CWD, &folder.0) {
            Ok(fd) => Rc::new(File::from(fd)),
            Err(Errno::NOENT) => return Ok(None),
            Err(_) => return Err(CHANGED.into()),
        };
        let Some(proof) = Entry::checked(&root, RECEIPT.into())? else {
            return Ok(None);
        };
        let bytes = store::read_private(&folder.0.join(RECEIPT), LIMIT)?.ok_or(CHANGED)?;
        let receipt: Receipt = serde_json::from_slice(&bytes).map_err(|_| CHANGED)?;
        if receipt.version != 1
            || receipt.entries.len() > MAX_ENTRIES
            || proof.id != receipt.file
            || id(&fstat(&*root).map_err(|_| CHANGED)?) != receipt.root
            || !receipt
                .entries
                .iter()
                .filter(|entry| entry.path.components().count() == 1)
                .map(|entry| entry.path.as_path())
                .eq(ROOTS.map(Path::new))
        {
            return Err(CHANGED.into());
        }
        proof.verify(&root)?;
        Ok(Some(Self {
            root,
            proof,
            receipt,
        }))
    }

    // Only called with both supervisor locks and the checked pool's slot locks held.
    pub fn commit(folder: &Folder, record: &Record, original: &Layout) -> Result<Self, String> {
        let root = Rc::new(File::from(
            private_dir(CWD, &folder.0).map_err(|_| CHANGED)?,
        ));
        let steps = inspect(&root, Pass::Leave)?;
        if &folder.for_leave(record)?.1 != original {
            return Err(CHANGED.into());
        }
        let mut temp = tempfile::NamedTempFile::new_in(&folder.0).map_err(|_| INTERRUPTED)?;
        let file = id(&fstat(temp.as_file()).map_err(|_| CHANGED)?);
        for step in &steps {
            step.mark(file)?;
        }
        let receipt = Receipt {
            version: 1,
            root: id(&fstat(&*root).map_err(|_| CHANGED)?),
            file,
            record: record.clone(),
            entries: steps.into_iter().map(|step| step.entry).collect(),
        };
        serde_json::to_writer(temp.as_file_mut(), &receipt).map_err(|_| INTERRUPTED)?;
        if temp.as_file().metadata().map_err(|_| INTERRUPTED)?.len() > LIMIT {
            return Err(
                "Too many joined files to record safely. Inspect the joined folders.".into(),
            );
        }
        temp.as_file().sync_all().map_err(|_| INTERRUPTED)?;
        temp.persist_noclobber(folder.0.join(RECEIPT))
            .map_err(|_| INTERRUPTED)?;
        root.sync_all().map_err(|_| INTERRUPTED)?;
        Self::load(folder)?.ok_or_else(|| CHANGED.into())
    }

    pub fn finish(
        &self,
        folder: &Folder,
        resume: bool,
        stopped: impl Fn() -> Result<(), String>,
    ) -> Result<(), String> {
        // The service query can take time. Keep the locks on the first inventory
        // and require an identical second one before deleting even its first entry.
        let locked = inspect(&self.root, if resume { Pass::Resume } else { Pass::Leave })?;
        let entries = &self.receipt.entries;
        let skip = entries.len().checked_sub(locked.len()).ok_or(CHANGED)?;
        let matches = |steps: &[Step]| {
            steps.len() == entries.len() - skip
                && steps
                    .iter()
                    .zip(&entries[skip..])
                    .all(|(step, entry)| step.matches(entry, self.receipt.file))
        };
        if (!resume && skip != 0) || !matches(&locked) {
            return Err(CHANGED.into());
        }
        stopped()?;
        if !matches(&inspect(&self.root, Pass::Check)?) {
            return Err(CHANGED.into());
        }
        let verify = || {
            let current = private_dir(CWD, &folder.0).map_err(|_| CHANGED)?;
            if id(&fstat(&current).map_err(|_| CHANGED)?) != self.receipt.root {
                return Err(CHANGED.into());
            }
            self.proof.verify(&self.root)
        };
        for step in &locked {
            verify()?;
            step.entry.verify(&step.parent)?;
            let flags = if step.entry.changed.is_none() {
                AtFlags::REMOVEDIR
            } else {
                AtFlags::empty()
            };
            unlinkat(
                &*step.parent,
                step.entry.path.file_name().ok_or(CHANGED)?,
                flags,
            )
            .map_err(|_| INTERRUPTED)?;
            step.parent.sync_all().map_err(|_| INTERRUPTED)?;
            #[cfg(test)]
            super::tests::removed(&folder.0.join(&step.entry.path))?;
        }
        verify()?;
        if !inspect(&self.root, Pass::Check)?.is_empty() {
            return Err(CHANGED.into());
        }
        unlinkat(&*self.root, RECEIPT, AtFlags::empty()).map_err(|_| INTERRUPTED)?;
        self.root.sync_all().map_err(|_| INTERRUPTED)?;
        // Anything else in the top-level folder is not ours.
        let _ = std::fs::remove_dir(&folder.0);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_releases_its_locks_even_if_a_child_inherited_the_open_files() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        store::ensure_dir(&state).unwrap();
        store::write_private(&state.join("status.json"), b"{}").unwrap();
        let root = Rc::new(File::open(temp.path()).unwrap());
        let steps = inspect(&root, Pass::Resume).unwrap();
        // A child between fork and exec shares the same open file descriptions.
        let inherited: Vec<_> = steps
            .iter()
            .map(|step| step.held.as_ref().unwrap().try_clone().unwrap())
            .collect();
        assert_eq!(inherited.len(), 2);
        assert!(matches!(inspect(&root, Pass::Resume), Err(e) if e == BUSY));
        drop(steps);
        let retry = inspect(&root, Pass::Resume).unwrap();
        assert_eq!(retry.len(), 2);
        drop(inherited);
    }
}

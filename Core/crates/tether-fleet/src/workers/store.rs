//! Private files and directories for the supervisor. Nothing here follows a link, and nothing is
//! readable by group or others.
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::path::Path;

use rustix::fs::{
    AtFlags, CWD, FileType, FlockOperation, Mode, OFlags, Stat, fchmod, flock, fstat, mkdirat,
    open, openat, renameat, statat, unlinkat,
};
use rustix::io::Errno;
use tether_fleet_client::worker::private_dir;

const FILE_ERROR: &str = "Cannot read a private worker file.";

fn single(info: &Stat) -> bool {
    FileType::from_raw_mode(info.st_mode) == FileType::RegularFile
        && info.st_nlink == 1
        && info.st_uid == rustix::process::geteuid().as_raw()
        && info.st_mode & 0o077 == 0
}

/// Hold a worker log or save request open while checking it. A worker appends
/// through its descriptor, so never reopen a checked log by name for writing.
pub(super) struct WorkerFile<'a> {
    dir: OwnedFd,
    parent: &'a Path,
    name: &'a OsStr,
    initial: Stat,
    pub file: File,
}

impl<'a> WorkerFile<'a> {
    pub fn open(path: &'a Path, writable: bool) -> Result<Option<Self>, String> {
        let name = path.file_name().ok_or(FILE_ERROR)?;
        let parent = path.parent().ok_or(FILE_ERROR)?;
        let dir = private_dir(CWD, parent).map_err(|_| FILE_ERROR)?;
        let mode = if writable {
            OFlags::RDWR
        } else {
            OFlags::RDONLY
        };
        let fd = match openat(
            &dir,
            name,
            mode | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => fd,
            Err(Errno::NOENT) => return Ok(None),
            Err(_) => return Err(FILE_ERROR.into()),
        };
        let initial = fstat(&fd).map_err(|_| FILE_ERROR)?;
        if !single(&initial) {
            return Err(FILE_ERROR.into());
        }
        Ok(Some(Self {
            dir,
            parent,
            name,
            initial,
            file: File::from(fd),
        }))
    }

    pub fn len(&self) -> u64 {
        self.initial.st_size as u64
    }

    pub fn snapshot(&self, limit: u64) -> Result<Vec<u8>, String> {
        if self.len() > limit {
            return Err("A worker file is larger than expected.".into());
        }
        let mut bytes = vec![0; self.len() as usize];
        self.file
            .read_exact_at(&mut bytes, 0)
            .map_err(|_| FILE_ERROR)?;
        if !self.unchanged() {
            return Err("A worker file changed during inspection.".into());
        }
        Ok(bytes)
    }

    pub fn missing(&self, other: &str) -> bool {
        matches!(
            statat(&self.dir, other, AtFlags::SYMLINK_NOFOLLOW),
            Err(Errno::NOENT)
        )
    }

    pub fn byte(&self, at: u64) -> std::io::Result<u8> {
        let mut byte = [0];
        self.file.read_exact_at(&mut byte, at)?;
        Ok(byte[0])
    }

    fn same_file_and_size(&self) -> Option<Stat> {
        let parent = private_dir(CWD, self.parent).ok()?;
        let current = fstat(&parent).ok()?;
        let opened = fstat(&self.dir).ok()?;
        if current.st_dev != opened.st_dev || current.st_ino != opened.st_ino {
            return None;
        }
        let entry = statat(&self.dir, self.name, AtFlags::SYMLINK_NOFOLLOW).ok()?;
        let old = &self.initial;
        if entry.st_dev != old.st_dev || entry.st_ino != old.st_ino {
            return None;
        }
        let now = fstat(&self.file).ok()?;
        (single(&now) && now.st_size == old.st_size).then_some(now)
    }

    pub fn unchanged(&self) -> bool {
        let old = &self.initial;
        self.same_file_and_size().is_some_and(|now| {
            now.st_mtime == old.st_mtime
                && now.st_mtime_nsec == old.st_mtime_nsec
                && now.st_ctime == old.st_ctime
                && now.st_ctime_nsec == old.st_ctime_nsec
        })
    }

    /// Truncating to zero would let the next append turn the tail of a discarded line
    /// into a new event. Write the invalid JSON prefix first so even a restart between
    /// the two operations cannot make that tail valid.
    pub fn discard_partial(&self) -> Result<bool, String> {
        let first = self.byte(0).map_err(|_| FILE_ERROR)?;
        if !self.unchanged() {
            return Ok(false);
        }
        if first != 0 {
            self.file.write_all_at(&[0], 0).map_err(|_| FILE_ERROR)?;
            // Our own write changed the times. Still refuse a replacement or append.
            if self.same_file_and_size().is_none() {
                return Ok(false);
            }
        }
        self.file
            .set_len(1)
            .map_err(|_| "Cannot bound a worker log.")?;
        Ok(true)
    }

    /// A writer moved the end or another file took the name. Leave both alone until the next poll.
    pub fn clear(&self) -> Result<bool, String> {
        if !self.unchanged() {
            return Ok(false);
        }
        self.file
            .set_len(0)
            .map_err(|_| "Cannot bound a worker log.")?;
        Ok(true)
    }
}

/// Rotate only the two private logs in the same slot directory.
pub(super) fn fresh_log(current: &Path, previous: &Path) -> Result<File, String> {
    let parent = current.parent().ok_or(FILE_ERROR)?;
    if previous.parent() != Some(parent) {
        return Err(FILE_ERROR.into());
    }
    let dir = private_dir(CWD, parent).map_err(|_| FILE_ERROR)?;
    let current = current.file_name().ok_or(FILE_ERROR)?;
    let previous = previous.file_name().ok_or(FILE_ERROR)?;
    let present = |name: &OsStr| match statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(info) if single(&info) => Ok(true),
        Err(Errno::NOENT) => Ok(false),
        _ => Err(FILE_ERROR),
    };
    present(previous)?;
    if present(current)? {
        renameat(&dir, current, &dir, previous).map_err(|_| FILE_ERROR)?;
    }
    let mode = Mode::RUSR | Mode::WUSR;
    let fd = openat(
        &dir,
        current,
        OFlags::APPEND
            | OFlags::WRONLY
            | OFlags::CREATE
            | OFlags::EXCL
            | OFlags::NOFOLLOW
            | OFlags::CLOEXEC,
        mode,
    )
    .map_err(|_| FILE_ERROR)?;
    fchmod(&fd, mode).map_err(|_| FILE_ERROR)?;
    Ok(File::from(fd))
}

/// Reads a private regular file of at most `limit` bytes. `Ok(None)` when it does not exist.
pub fn read_private(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, String> {
    let fd = match open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Ok(None),
        Err(_) => return Err("Cannot open a private supervisor file.".into()),
    };
    let info = fstat(&fd).map_err(|_| "Cannot read a private supervisor file.")?;
    if FileType::from_raw_mode(info.st_mode) != FileType::RegularFile
        || info.st_uid != rustix::process::geteuid().as_raw()
        || info.st_mode & 0o077 != 0
    {
        return Err("A supervisor file is not private to this account.".into());
    }
    let mut bytes = Vec::new();
    File::from(fd)
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Cannot read a private supervisor file.")?;
    if bytes.len() as u64 > limit {
        return Err("A supervisor file is larger than expected.".into());
    }
    Ok(Some(bytes))
}

/// Replaces a file in one step, so a reader sees the old or the new content, never a part, and
/// waits until it is on disk.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    replace_private(path, bytes, true)
}

/// Like `write_private`, without waiting for the disk: for a report that is rewritten anyway.
pub fn write_private_report(path: &Path, bytes: &[u8]) -> Result<(), String> {
    replace_private(path, bytes, false)
}

fn replace_private(path: &Path, bytes: &[u8], sync: bool) -> Result<(), String> {
    let parent = path.parent().ok_or("A supervisor file needs a folder.")?;
    let name = path.file_name().ok_or("A supervisor file needs a name.")?;
    let dir = private_dir(CWD, parent).map_err(|_| "A supervisor folder is not private.")?;
    let temp = format!(".{}.{}", name.to_string_lossy(), std::process::id());
    let _ = unlinkat(&dir, &temp, AtFlags::empty());
    let fd = rustix::fs::openat(
        &dir,
        &temp,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .map_err(|_| "Cannot write a supervisor file.")?;
    let mut file = File::from(fd);
    let result = file
        .write_all(bytes)
        .and_then(|()| if sync { file.sync_data() } else { Ok(()) })
        .map_err(|_| "Cannot write a supervisor file.".to_string())
        .and_then(|()| {
            renameat(&dir, &temp, &dir, name).map_err(|_| "Cannot save a supervisor file.".into())
        });
    if result.is_err() {
        let _ = unlinkat(&dir, &temp, AtFlags::empty());
    }
    result
}

/// Creates one private directory. `Ok(true)` when it was created, `Ok(false)` when a private one
/// was already there. Anything else at that name is refused, never replaced.
pub fn ensure_dir(path: &Path) -> Result<bool, String> {
    let created = match mkdirat(CWD, path, Mode::RWXU) {
        Ok(()) => true,
        Err(Errno::EXIST) => false,
        Err(_) => return Err(format!("Cannot create {}.", describe(path))),
    };
    private_dir(CWD, path).map_err(|_| {
        format!(
            "{} must be a private folder owned by this account.",
            describe(path)
        )
    })?;
    Ok(created)
}

/// Names a folder by its last part only: full paths stay out of messages and logs.
pub fn describe(path: &Path) -> String {
    path.file_name()
        .map(|name| format!("the folder {}", name.to_string_lossy()))
        .unwrap_or_else(|| "a folder".into())
}

/// An exclusive, non-blocking lock on a private directory. `Ok(None)` when someone holds it.
pub struct DirLock(OwnedFd);

impl DirLock {
    pub fn try_take(path: &Path) -> Result<Option<Self>, String> {
        let fd = private_dir(CWD, path).map_err(|_| format!("Cannot open {}.", describe(path)))?;
        match flock(&fd, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(Some(Self(fd))),
            Err(Errno::WOULDBLOCK) => Ok(None),
            Err(_) => Err(format!("Cannot lock {}.", describe(path))),
        }
    }

    /// True when a process holds the lock. Takes and drops it at once otherwise.
    pub fn held(path: &Path) -> Result<bool, String> {
        Ok(Self::try_take(path)?.is_none())
    }

    /// Like `held`, with a shared lock: two readers never get in each other's way.
    pub fn held_by_writer(path: &Path) -> Result<bool, String> {
        let fd = private_dir(CWD, path).map_err(|_| format!("Cannot open {}.", describe(path)))?;
        match flock(&fd, FlockOperation::NonBlockingLockShared) {
            Ok(()) => {
                let _ = flock(&fd, FlockOperation::Unlock);
                Ok(false)
            }
            Err(Errno::WOULDBLOCK) => Ok(true),
            Err(_) => Err(format!("Cannot lock {}.", describe(path))),
        }
    }
}

impl Drop for DirLock {
    fn drop(&mut self) {
        let _ = flock(&self.0, FlockOperation::Unlock);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn private_files_round_trip_and_loose_ones_are_refused() {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let file = root.path().join("status.json");
        assert_eq!(read_private(&file, 10).unwrap(), None);
        write_private(&file, b"{}").unwrap();
        assert_eq!(read_private(&file, 10).unwrap().unwrap(), b"{}");
        assert!(read_private(&file, 1).is_err());
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_private(&file, 10).is_err());
        let dir = root.path().join("lock");
        assert!(ensure_dir(&dir).unwrap());
        assert!(!ensure_dir(&dir).unwrap());
        let lock = DirLock::try_take(&dir).unwrap().unwrap();
        assert!(DirLock::held(&dir).unwrap());
        assert!(DirLock::held_by_writer(&dir).unwrap());
        drop(lock);
        assert!(!DirLock::held_by_writer(&dir).unwrap());
        assert!(!DirLock::held(&dir).unwrap());
    }
}

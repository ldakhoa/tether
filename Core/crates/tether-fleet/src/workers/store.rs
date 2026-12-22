//! Private files and directories for the supervisor. Nothing here follows a link, and nothing is
//! readable by group or others.
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::path::Path;

use rustix::fs::{
    AtFlags, CWD, FileType, FlockOperation, Mode, OFlags, flock, fstat, mkdirat, open, renameat,
    unlinkat,
};
use rustix::io::Errno;
use tether_fleet_client::worker::private_dir;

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

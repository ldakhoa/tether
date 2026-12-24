//! The private folder: a lock and a running operation per platform, the last result, the record
//! of what Tether installed, and a bounded log of the tools' output.

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use rustix::fs::{
    AtFlags, CWD, FileType, FlockOperation, Mode, OFlags, fchmod, flock, fstat, mkdirat, open,
    openat, renameat, unlinkat,
};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};

use crate::{Component, Done, Platform, Reason, Refusal};

const FILE_LIMIT: u64 = 256 << 10;
pub(crate) const LOG_LIMIT: usize = 64 << 10;
/// Components the record holds; the oldest leaves first and is then no longer Tether's.
pub(crate) const RECORD_LIMIT: usize = 64;

pub(crate) struct Folder {
    fd: OwnedFd,
}

/// What runs now, for a second request to join and for whoever comes after a crash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Operation {
    pub id: String,
    pub component: String,
    pub install: bool,
    pub started: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LastResult {
    pub id: String,
    pub done: Option<Done>,
    pub refusal: Option<Refusal>,
}

/// One component Tether installed. `identity` changes when somebody replaces it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Owned {
    pub component: String,
    pub identity: String,
    pub installed_at: u64,
    /// Whether a booking on the fleet hub needed it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub for_booking: bool,
}

fn unusable<T>(result: rustix::io::Result<T>) -> Result<T, Refusal> {
    result.map_err(|_| Reason::StateUnusable.into())
}

fn is_private(fd: impl AsFd, kind: FileType) -> bool {
    fstat(fd).is_ok_and(|info| {
        FileType::from_raw_mode(info.st_mode) == kind
            && info.st_uid == rustix::process::geteuid().as_raw()
            && info.st_mode & 0o077 == 0
    })
}

impl Folder {
    /// Opens the folder, making it (and missing folders above it) private to this account.
    pub fn open(path: &Path) -> Result<Self, Refusal> {
        if !path.is_absolute() {
            return Err(Reason::StateUnusable.into());
        }
        let missing: Vec<&Path> = path.ancestors().take_while(|p| !p.exists()).collect();
        for folder in missing.into_iter().rev() {
            match mkdirat(CWD, folder, Mode::RWXU) {
                Ok(()) | Err(Errno::EXIST) => (),
                Err(_) => return Err(Reason::StateUnusable.into()),
            }
        }
        let fd = unusable(open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ))?;
        if !is_private(&fd, FileType::Directory) {
            return Err(Reason::StateUnusable.into());
        }
        Ok(Self { fd })
    }

    fn read<T: for<'a> Deserialize<'a>>(&self, name: &str) -> Option<T> {
        let fd = openat(
            &self.fd,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .ok()?;
        if !is_private(&fd, FileType::RegularFile) {
            return None;
        }
        let mut bytes = Vec::new();
        File::from(fd)
            .take(FILE_LIMIT + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// Replaces a file in one step, private from the start.
    fn write(&self, name: &str, bytes: &[u8]) -> Result<(), Refusal> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let temp = format!(
            ".{name}.{}.{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let fd = unusable(openat(
            &self.fd,
            &temp,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        ))?;
        let mut file = File::from(fd);
        let written = file
            .write_all(bytes)
            .and_then(|()| file.sync_data())
            .is_ok()
            && renameat(&self.fd, &temp, &self.fd, name).is_ok();
        if !written {
            let _ = unlinkat(&self.fd, &temp, AtFlags::empty());
            return Err(Reason::StateUnusable.into());
        }
        Ok(())
    }

    fn save<T: Serialize>(&self, name: &str, value: &T) -> Result<(), Refusal> {
        let bytes = serde_json::to_vec(value).map_err(|_| Reason::StateUnusable)?;
        self.write(name, &bytes)
    }

    pub fn operation(&self, platform: Platform) -> Option<Operation> {
        self.read(&format!("{}.operation.json", platform.as_str()))
    }

    pub fn set_operation(
        &self,
        platform: Platform,
        operation: Option<&Operation>,
    ) -> Result<(), Refusal> {
        let name = format!("{}.operation.json", platform.as_str());
        match operation {
            Some(operation) => self.save(&name, operation),
            None => match unlinkat(&self.fd, &name, AtFlags::empty()) {
                Ok(()) | Err(Errno::NOENT) => Ok(()),
                Err(_) => Err(Reason::StateUnusable.into()),
            },
        }
    }

    pub fn last_result(&self, platform: Platform) -> Option<LastResult> {
        self.read(&format!("{}.last.json", platform.as_str()))
    }

    pub fn set_last_result(&self, platform: Platform, last: &LastResult) -> Result<(), Refusal> {
        self.save(&format!("{}.last.json", platform.as_str()), last)
    }

    fn record_name(platform: Platform) -> String {
        format!("{}.installed.json", platform.as_str())
    }

    /// What Tether installed. A record that cannot be read owns nothing.
    pub fn owned(&self, platform: Platform) -> Vec<Owned> {
        self.read(&Self::record_name(platform)).unwrap_or_default()
    }

    /// Changes the record; the caller holds the platform's lock.
    pub fn set_owned(
        &self,
        platform: Platform,
        component: &Component,
        new: Option<Owned>,
    ) -> Result<(), Refusal> {
        let mut owned = self.owned(platform);
        let key = component.key();
        owned.retain(|one| one.component != key);
        owned.extend(new);
        let extra = owned.len().saturating_sub(RECORD_LIMIT);
        owned.drain(..extra);
        self.save(&Self::record_name(platform), &owned)
    }

    pub fn places(&self) -> Vec<crate::places::Place> {
        self.read("places.json").unwrap_or_default()
    }

    pub fn set_places(&self, places: &[crate::places::Place]) -> Result<(), Refusal> {
        self.save("places.json", &places)
    }

    /// Keeps the end of one run's output, replacing the run before.
    pub fn write_log(&self, platform: Platform, heading: &str, output: &[u8]) {
        let room = LOG_LIMIT.saturating_sub(heading.len() + 1);
        let tail = &output[output.len().saturating_sub(room)..];
        let bytes = [heading.as_bytes(), b"\n", tail].concat();
        let _ = self.write(&format!("{}.log", platform.as_str()), &bytes);
    }

    /// Notes an accepted license, with who allowed it. Bounded like the log.
    pub fn note_licence(&self, line: &str) {
        let mut lines: Vec<String> = self.read("licences.json").unwrap_or_default();
        lines.push(line.to_owned());
        let extra = lines.len().saturating_sub(256);
        lines.drain(..extra);
        let _ = self.save("licences.json", &lines);
    }
}

/// The turn of one platform. The installer inherits the open file, so if Tether is killed, the
/// lock stays until the installer it left behind has ended too.
pub(crate) struct Lock {
    file: OwnedFd,
    left: bool,
}

impl Lock {
    /// `Ok(None)` when another operation has it.
    pub fn try_take(folder: &Folder, name: &str) -> Result<Option<Self>, Refusal> {
        let open = || {
            openat(
                &folder.fd,
                format!("{name}.lock"),
                OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::RUSR | Mode::WUSR,
            )
        };
        // macOS answers "no such file" to some of those who make one file at the same moment.
        let mut opened = open();
        for _ in 0..50 {
            if !matches!(opened, Err(Errno::NOENT)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
            opened = open();
        }
        let fd = unusable(opened)?;
        let _ = fchmod(&fd, Mode::RUSR | Mode::WUSR);
        if !is_private(&fd, FileType::RegularFile) {
            return Err(Reason::StateUnusable.into());
        }
        match flock(&fd, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(Some(Self {
                file: fd,
                left: false,
            })),
            Err(Errno::WOULDBLOCK) => Ok(None),
            Err(_) => Err(Reason::StateUnusable.into()),
        }
    }

    pub fn as_fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }

    /// Lets go without unlocking: a tool that goes on by itself keeps the turn until it ends.
    pub fn leave_to_tool(mut self) {
        self.left = true;
    }
}

impl Drop for Lock {
    /// Unlocks for every holder of the open file: whatever a tool left running in the
    /// background no longer counts once the operation is over.
    fn drop(&mut self) {
        if !self.left {
            let _ = flock(&self.file, FlockOperation::Unlock);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lock_that_many_make_at_once_goes_to_one_and_fails_for_nobody() {
        for _ in 0..200 {
            let root = tempfile::tempdir().unwrap();
            let folder = Folder::open(&root.path().join("state")).unwrap();
            let gate = std::sync::Barrier::new(8);
            let taken = std::thread::scope(|scope| {
                let tries: Vec<_> = (0..8)
                    .map(|_| {
                        scope.spawn(|| {
                            gate.wait();
                            Lock::try_take(&folder, "ios").unwrap()
                        })
                    })
                    .collect();
                let locks: Vec<_> = tries.into_iter().map(|one| one.join().unwrap()).collect();
                locks.iter().flatten().count()
            });
            assert_eq!(taken, 1);
        }
    }
}

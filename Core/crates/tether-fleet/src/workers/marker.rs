//! The pool's occupancy records. A worker publishes `.tether-occupied` in a numbered pool slot and
//! tags it with its generation and the identities of its state, slot and marker directories. The
//! supervisor reads those identities, never paths, to tell which record belongs to which slot.
use std::os::fd::OwnedFd;
use std::path::Path;

use rustix::fs::{AtFlags, CWD, Mode, OFlags, fgetxattr, fstat, open, openat, statat};
use rustix::io::Errno;

/// Restrictions a pool slot can carry, as the worker reads them.
pub const ON_DEMAND: &str = ".tether-on-demand";
pub const IOS_ONLY: &str = ".tether-ios-only";
pub const ANDROID_ONLY: &str = ".tether-android-only";
pub const OCCUPIED: &str = ".tether-occupied";
pub const PREPARING: &str = ".tether-preparing-";
/// The extended attribute that holds a record. Linux lets programs write only names that begin
/// with `user.`.
#[cfg(not(target_os = "linux"))]
pub const ATTRIBUTE: &str = "dev.tether.fleet.worker.v1";
#[cfg(target_os = "linux")]
pub const ATTRIBUTE: &str = "user.dev.tether.fleet.worker.v1";
pub const POOL_SLOTS: u8 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity {
    pub dev: u64,
    pub ino: u64,
}

impl Identity {
    fn parse(dev: &str, ino: &str) -> Option<Self> {
        Some(Self {
            dev: dev.parse::<i64>().ok()? as u64,
            ino: ino.parse().ok()?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub generation: String,
    pub slot_name: String,
    pub state: Identity,
    pub slot: Identity,
    pub marker: Identity,
}

impl Record {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(bytes).ok()?;
        let parts = text.split(':').collect::<Vec<_>>();
        let [generation, slot_name, sd, si, pd, pi, md, mi] = parts.as_slice() else {
            return None;
        };
        let uuid = generation.len() == 36
            && generation.bytes().enumerate().all(|(i, b)| {
                if [8, 13, 18, 23].contains(&i) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            });
        if !uuid
            || slot_name.is_empty()
            || slot_name.len() > 2
            || !slot_name.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        Some(Self {
            generation: (*generation).to_owned(),
            slot_name: (*slot_name).to_owned(),
            state: Identity::parse(sd, si)?,
            slot: Identity::parse(pd, pi)?,
            marker: Identity::parse(md, mi)?,
        })
    }
}

pub fn dir(parent: Option<&OwnedFd>, path: impl AsRef<Path>) -> rustix::io::Result<OwnedFd> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    match parent {
        Some(parent) => openat(parent, path.as_ref(), flags, Mode::empty()),
        None => open(path.as_ref(), flags, Mode::empty()),
    }
}

pub fn identity(fd: &OwnedFd) -> rustix::io::Result<Identity> {
    let info = fstat(fd)?;
    Ok(Identity {
        dev: info.st_dev as u64,
        ino: info.st_ino as u64,
    })
}

pub fn path_identity(path: &Path) -> Option<Identity> {
    let info = statat(CWD, path, AtFlags::SYMLINK_NOFOLLOW).ok()?;
    Some(Identity {
        dev: info.st_dev as u64,
        ino: info.st_ino as u64,
    })
}

/// The error for "no such extended attribute": `ENOATTR` on macOS, `ENODATA` on Linux.
#[cfg(target_os = "macos")]
const NO_ATTRIBUTE: Errno = Errno::NOATTR;
#[cfg(not(target_os = "macos"))]
const NO_ATTRIBUTE: Errno = Errno::NODATA;

/// Reads the record on an open marker directory. `Ok(None)` when it has none or a damaged one.
pub fn read(marker: &OwnedFd) -> Result<Option<Record>, String> {
    let mut buffer = [0u8; 256];
    match fgetxattr(marker, ATTRIBUTE, &mut buffer[..]) {
        Ok(count) => Ok(Record::parse(&buffer[..count])),
        Err(error) if error == NO_ATTRIBUTE || error == Errno::RANGE => Ok(None),
        Err(_) => Err("Cannot read a pool occupancy record.".into()),
    }
}

/// One occupancy record found in the pool.
#[derive(Debug)]
pub struct Found {
    pub pool_slot: u8,
    pub record: Option<Record>,
    /// The directory's own identity, compared with the one in the record.
    pub marker: Identity,
    pub slot: Identity,
}

/// Every `.tether-occupied` marker in numbered pool slots 1 to 16.
pub fn scan(pool: &Path) -> Result<Vec<Found>, String> {
    let root = dir(None, pool).map_err(|_| "Cannot open the worker pool.".to_string())?;
    let mut found = Vec::new();
    for number in 1..=POOL_SLOTS {
        let slot = match dir(Some(&root), number.to_string()) {
            Ok(slot) => slot,
            Err(Errno::NOENT) => continue,
            Err(_) => return Err(format!("Cannot open pool slot {number}.")),
        };
        let marker = match dir(Some(&slot), OCCUPIED) {
            Ok(marker) => marker,
            Err(Errno::NOENT) => continue,
            Err(_) => return Err(format!("Cannot inspect pool slot {number}.")),
        };
        found.push(Found {
            pool_slot: number,
            record: read(&marker)?,
            marker: identity(&marker).map_err(|_| format!("Cannot inspect pool slot {number}."))?,
            slot: identity(&slot).map_err(|_| format!("Cannot inspect pool slot {number}."))?,
        });
    }
    Ok(found)
}

/// A marker with no usable record may belong to the last worker that logged
/// that place. Do not free it or block a different worker's recovery.
pub fn checked(pool: &Path, logged: Option<&str>) -> Result<Vec<Found>, String> {
    let entries = scan(pool)?;
    if let Some(number) = logged.and_then(|s| s.parse::<u8>().ok())
        && entries
            .iter()
            .any(|entry| entry.pool_slot == number && entry.record.is_none())
    {
        return Err(format!(
            "Cannot confirm occupancy of pool slot {number}. Inspect its marker by hand."
        ));
    }
    Ok(entries)
}

/// The marker whose record names this worker state directory, if any. An error counts as a
/// marker left behind, so a slot whose pool cannot be read is parked rather than freed.
pub fn for_state(pool: &Path, state: &Path) -> Result<Option<Found>, String> {
    Ok(find(scan(pool)?, state))
}

fn find(entries: Vec<Found>, state: &Path) -> Option<Found> {
    let id = path_identity(state)?;
    entries.into_iter().find(|found| {
        found
            .record
            .as_ref()
            .is_some_and(|record| record.state == id)
    })
}

pub fn left_for_state(pool: &Path, state: &Path, logged: Option<&str>) -> bool {
    checked(pool, logged).map_or(true, |entries| find(entries, state).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_parse_only_in_the_daemon_format() {
        let good = b"0F1E2D3C-0000-4000-8000-00000000A001:3:16777230:100:16777230:200:16777230:300";
        let record = Record::parse(good).unwrap();
        assert_eq!(record.slot_name, "3");
        assert_eq!(
            record.state,
            Identity {
                dev: 16_777_230,
                ino: 100
            }
        );
        assert_eq!(record.marker.ino, 300);
        assert!(Record::parse(b"not-a-uuid:3:1:2:3:4:5:6").is_none());
        assert!(Record::parse(b"0F1E2D3C-0000-4000-8000-00000000A001:3:1:2:3:4:5").is_none());
        assert!(Record::parse(b"0F1E2D3C-0000-4000-8000-00000000A001:x:1:2:3:4:5:6").is_none());
    }
}

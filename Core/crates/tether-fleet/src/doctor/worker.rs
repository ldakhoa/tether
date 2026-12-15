//! Snapshot the same on-disk fences used by FleetAVDHome and FleetDeviceSet.
//! Never take the daemon's lock, open AVD pointers or remove anything.
use super::{Check, Status};
use rustix::fs::{AtFlags, Dir, Mode, OFlags, fstat, openat, statat};
use rustix::io::Errno;
use std::os::fd::{AsFd, OwnedFd};
use std::path::Path;

fn private_dir(parent: impl AsFd, path: &Path) -> rustix::io::Result<OwnedFd> {
    let fd = openat(
        parent,
        path,
        OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY,
        Mode::empty(),
    )?;
    let info = fstat(&fd)?;
    if info.st_uid != rustix::process::geteuid().as_raw() || info.st_mode & 0o077 != 0 {
        return Err(Errno::ACCESS);
    }
    Ok(fd)
}

fn simulator(state: &OwnedFd) -> Check {
    let id = "simulator_cleanup";
    let clear = || {
        Check::new(
            id,
            Status::Ok,
            "No simulator cleanup marker or UUID entry found.",
        )
    };
    let unknown = || {
        Check::new(
            id,
            Status::Fail,
            "Cannot verify the private FleetDevices directory. Check ownership and permissions.",
        )
    };
    let set = match private_dir(state, Path::new("FleetDevices")) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return clear(),
        Err(_) => return unknown(),
    };
    let Ok(entries) = Dir::read_from(&set) else {
        return unknown();
    };
    for entry in entries {
        let Ok(entry) = entry else { return unknown() };
        let name = entry.file_name().to_bytes();
        if name.eq_ignore_ascii_case(b".tether-pending") || uuid_name(name) {
            return Check::new(
                id,
                Status::Fail,
                "Simulator work may be active or unfinished. Inspect the private device set and creation log before restarting.",
            );
        }
    }
    clear()
}

fn uuid_name(name: &[u8]) -> bool {
    name.len() == 36
        && name.iter().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                *c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

pub(super) fn checks(path: &Path, slot: Option<&Path>) -> Option<Vec<Check>> {
    let state = private_dir(rustix::fs::CWD, path);
    let mut results = match &state {
        Ok(fd) => guest_checks(fd),
        Err(_) => vec![Check::new(
            "worker_state",
            Status::Fail,
            "Use an existing private state directory owned by the worker account. Check for symbolic links.",
        )],
    };
    if let Some(path) = slot {
        results.push(pool_slot(path, state.as_ref().ok())?);
    }
    Some(results)
}

fn guest_checks(state: &OwnedFd) -> Vec<Check> {
    let android = match statat(state, "FleetAVDs", AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT) => {
            Check::new("emulator_cleanup", Status::Ok, "No FleetAVDs entry found.")
        }
        Ok(_) => Check::new(
            "emulator_cleanup",
            Status::Fail,
            "FleetAVDs exists. Check for an active worker and verify guest exit and ownership before recovery.",
        ),
        Err(_) => Check::new(
            "emulator_cleanup",
            Status::Fail,
            "Cannot check the private Android home.",
        ),
    };
    vec![
        Check::new(
            "worker_state",
            Status::Ok,
            "Private directory. This snapshot cannot confirm process exit or grant a lease.",
        ),
        android,
        simulator(state),
    ]
}

/// Inspect only the numbered slot from the generation log. Other workers
/// may legitimately hold adjacent slots. An absent marker cannot prove
/// that the daemon has exited or that its advisory lock has been released.
fn pool_slot(path: &Path, state: Option<&OwnedFd>) -> Option<Check> {
    let name = path.file_name()?.to_str()?;
    if !(1..=16).any(|index| index.to_string() == name) {
        return None;
    }
    let id = "pool_slot_cleanup";
    let slot = private_dir(rustix::fs::CWD, path.parent()?)
        .and_then(|pool| private_dir(pool, Path::new(name)));
    let Ok(slot) = slot else {
        return Some(Check::new(
            id,
            Status::Fail,
            "Cannot verify the private pool and numbered slot. Check ownership and permissions.",
        ));
    };
    Some(match private_dir(&slot, Path::new(".tether-occupied")) {
        Err(Errno::NOENT) => Check::new(
            id,
            Status::Ok,
            "No occupancy marker found. Confirm the generation and process exit separately.",
        ),
        Ok(marker) => {
            if let Some(generation) =
                state.and_then(|state| generation(state, &slot, &marker, name))
            {
                let mut check = Check::new(
                    id,
                    Status::Fail,
                    format!(
                        "Slot marked occupied for generation {generation}. Verify daemon exit and guest cleanup."
                    ),
                );
                check.worker_generation = Some(generation);
                check
            } else {
                Check::new(
                    id,
                    Status::Fail,
                    "Slot marked occupied. Cannot match this state directory to a recorded generation. Keep the slot quarantined.",
                )
            }
        }
        Err(_) => Check::new(
            id,
            Status::Fail,
            "Cannot verify the private pool occupancy marker.",
        ),
    })
}

// Match FleetWorkerPool.swift. Never print arbitrary xattr bytes or paths.
// Even a matching record is diagnostic only. A daemon or guest may still be live.
fn generation(state: &OwnedFd, slot: &OwnedFd, marker: &OwnedFd, name: &str) -> Option<String> {
    let mut buffer = [0u8; 192];
    let count =
        rustix::fs::fgetxattr(marker, "dev.tether.fleet.worker.v1", &mut buffer[..]).ok()?;
    let (id, record) = std::str::from_utf8(&buffer[..count])
        .ok()?
        .split_once(':')?;
    if !uuid_name(id.as_bytes()) {
        return None;
    }
    let identity = |fd: &OwnedFd| {
        let info = fstat(fd).ok()?;
        Some(format!("{}:{}", info.st_dev, info.st_ino))
    };
    let expected = format!(
        "{name}:{}:{}:{}",
        identity(state)?,
        identity(slot)?,
        identity(marker)?
    );
    (record == expected).then(|| id.to_owned())
}

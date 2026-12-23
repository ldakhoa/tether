//! Snapshot the same on-disk fences used by FleetAVDHome, FleetDeviceSet and SessionShutdownStore.
//! Never take the daemon's lock, open AVD pointers or remove anything.
use super::{Check, Status};
use rustix::fs::{AtFlags, Dir, fstat, statat};
use rustix::io::Errno;
use std::os::fd::OwnedFd;
use std::path::Path;
use tether_fleet_client::worker::{Baseline, private_dir};

use crate::workers::marker::ATTRIBUTE;
use crate::workers::serve::WORLD;
use crate::workers::{host, now_ms};

fn shared_cleanup(state: &OwnedFd) -> Check {
    let id = "shared_cleanup";
    match shutdown_pending(state) {
        Ok(false) => Check::new(id, Status::Ok, "No shared shutdown markers found."),
        Ok(true) => Check::new(
            id,
            Status::Fail,
            "Shared device work may be active or unfinished. Verify ownership and shutdown before recovery.",
        ),
        Err(_) => Check::new(
            id,
            Status::Fail,
            "Cannot verify FleetShutdown. Check directory ownership and mode 0700.",
        ),
    }
}

/// Whether the pool's baselines still fit this Mac. Nothing for a pool without any.
fn baselines(pool: &Path) -> Option<Check> {
    let id = "baselines";
    let list = match Baseline::list(pool) {
        Ok(list) if list.is_empty() => return None,
        // The slot's own check already says that the pool is not private.
        Err(_) if private_dir(rustix::fs::CWD, pool).is_err() => return None,
        Ok(list) => list,
        Err(_) => {
            return Some(Check::new(
                id,
                Status::Warning,
                "Cannot read the pool's baselines. Run tether-fleet baseline list.",
            ));
        }
    };
    let installed = host::installed();
    let now = now_ms() / 1000;
    let stale = list
        .iter()
        .filter_map(|one| Some((one.id(), installed.stale(one, None, now)?)))
        .collect::<Vec<_>>();
    Some(match stale.as_slice() {
        [] => Check::new(
            id,
            Status::Ok,
            "Every baseline of this pool fits this machine.",
        ),
        [(name, reason), rest @ ..] => Check::new(
            id,
            Status::Warning,
            format!(
                "{name} is stale. {}{}",
                reason.sentence(),
                if rest.is_empty() {
                    String::new()
                } else {
                    format!(" {} more: see tether-fleet baseline check.", rest.len())
                }
            ),
        ),
    })
}

fn shutdown_pending(state: &OwnedFd) -> rustix::io::Result<bool> {
    let path = Path::new("FleetShutdown");
    let dir = match private_dir(state, path) {
        Err(Errno::NOENT) => return Ok(false),
        result => result?,
    };
    let opened = fstat(&dir)?;
    // Even malformed entries require inspection. Never open a marker or print its name.
    for entry in Dir::read_from(&dir)? {
        if !matches!(entry?.file_name().to_bytes(), b"." | b"..") {
            return Ok(true);
        }
    }
    let current = statat(state, path, AtFlags::SYMLINK_NOFOLLOW)?;
    if current.st_dev != opened.st_dev
        || current.st_ino != opened.st_ino
        || current.st_uid != opened.st_uid
        || current.st_mode & 0o777 != 0o700
    {
        return Err(Errno::ACCESS);
    }
    Ok(false)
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
    if !matches!(
        statat(state, "FleetSeed", AtFlags::SYMLINK_NOFOLLOW),
        Err(Errno::NOENT)
    ) {
        return Check::new(
            id,
            Status::Fail,
            "FleetSeed holds an unfinished copy of a saved device. Check for an active worker, then use tether-fleet worker recover.",
        );
    }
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
    if let Ok(fd) = &state {
        results.push(shared_cleanup(fd));
    }
    results.extend(slot.and_then(Path::parent).and_then(baselines));
    Some(results)
}

fn guest_checks(state: &OwnedFd) -> Vec<Check> {
    let there = |name: &str| match statat(state, name, AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT) => Ok(false),
        other => other.map(|_| true),
    };
    // A Mac's worker keeps its emulator in the first, a worker without a Mac in the second.
    let android = match (there("FleetAVDs"), there(WORLD)) {
        (Ok(false), Ok(false)) => Check::new(
            "emulator_cleanup",
            Status::Ok,
            "No FleetAVDs or FleetWorld entry found.",
        ),
        (_, Ok(true)) => Check::new(
            "emulator_cleanup",
            Status::Fail,
            "FleetWorld exists. Check for an active worker, then use tether-fleet worker recover.",
        ),
        (Ok(true), _) => Check::new(
            "emulator_cleanup",
            Status::Fail,
            "FleetAVDs exists. Check for an active worker and verify guest exit and ownership before recovery.",
        ),
        _ => Check::new(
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

/// A free logged slot does not rule out the same state being fenced
/// elsewhere in the pool. Other states can legitimately hold adjacent slots.
fn pool_slot(path: &Path, state: Option<&OwnedFd>) -> Option<Check> {
    let name = path.file_name()?.to_str()?;
    if !(1..=16).any(|index| index.to_string() == name) {
        return None;
    }
    let id = "pool_slot_cleanup";
    let pair = private_dir(rustix::fs::CWD, path.parent()?)
        .and_then(|pool| private_dir(&pool, Path::new(name)).map(|slot| (pool, slot)));
    let Ok((pool, slot)) = pair else {
        return Some(Check::new(
            id,
            Status::Fail,
            "Cannot verify the private pool and numbered slot. Check ownership and permissions.",
        ));
    };
    Some(match private_dir(&slot, Path::new(".tether-occupied")) {
        Err(Errno::NOENT) => match state.map(|fd| reserved_elsewhere(fd, &pool, name)) {
            Some(Ok(false)) => Check::new(
                id,
                Status::Ok,
                "No matching occupancy marker found. Confirm the generation and process exit separately.",
            ),
            Some(Ok(true)) => Check::new(
                id,
                Status::Fail,
                "Another numbered slot holds a marker for this state. Keep it quarantined and check the original pool layout.",
            ),
            _ => Check::new(
                id,
                Status::Fail,
                "Cannot verify worker state against the private pool. Check ownership and permissions.",
            ),
        },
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

fn reserved_elsewhere(state: &OwnedFd, pool: &OwnedFd, selected: &str) -> rustix::io::Result<bool> {
    for index in 1..=16 {
        let name = index.to_string();
        if name == selected {
            continue;
        }
        let marker = match private_dir(pool, Path::new(&name))
            .and_then(|slot| private_dir(slot, Path::new(".tether-occupied")))
        {
            Ok(fd) => fd,
            Err(Errno::NOENT) => continue,
            Err(error) => return Err(error),
        };
        if state_record(state, &marker).is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn identity(fd: &OwnedFd) -> Option<String> {
    let info = fstat(fd).ok()?;
    Some(format!("{}:{}", info.st_dev, info.st_ino))
}

// Match FleetWorkerPool.checkPriorReservation even when a slot was
// renumbered. Never print untrusted xattr bytes or paths.
fn state_record(state: &OwnedFd, marker: &OwnedFd) -> Option<String> {
    let mut buffer = [0u8; 192];
    let count = rustix::fs::fgetxattr(marker, ATTRIBUTE, &mut buffer[..]).ok()?;
    let record = std::str::from_utf8(&buffer[..count]).ok()?;
    let parts: Vec<_> = record.split(':').collect();
    (parts.len() == 8
        && uuid_name(parts[0].as_bytes())
        && parts[2..4].join(":") == identity(state)?
        && parts[6..8].join(":") == identity(marker)?)
    .then(|| record.to_owned())
}

// Only a complete match may identify the generation in diagnostic output.
fn generation(state: &OwnedFd, slot: &OwnedFd, marker: &OwnedFd, name: &str) -> Option<String> {
    let bytes = state_record(state, marker)?;
    let (id, record) = bytes.split_once(':')?;
    let expected = format!(
        "{name}:{}:{}:{}",
        identity(state)?,
        identity(slot)?,
        identity(marker)?
    );
    (record == expected).then(|| id.to_owned())
}

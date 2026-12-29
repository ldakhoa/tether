//! Admission headroom for Android data volumes. The engine keeps each claim with its volume, so
//! another worker sees it even while the first is starting or after it died. This is not a quota.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::{ASK, Engine, HostError, LABEL, is_worker_avd_name};
use crate::capacity::DISK_FLOOR;

/// The supervisor passes only the value from the workers file.
pub const DISK_VARIABLE: &str = "TETHER_FLEET_CONTAINER_DISK_BYTES";
/// Two default Android slots and the disk floor fit the 5 GiB kept free on a small worker.
pub(super) const DEFAULT_BYTES: u64 = 512 << 20;
pub(super) const CLAIM: &str = "dev.tether.fleet.disk-bytes";

pub fn valid_reserve(bytes: u64) -> bool {
    bytes > 0 && bytes.checked_add(DISK_FLOOR).is_some()
}

pub(super) fn reserve(value: Option<&OsStr>) -> Result<u64, HostError> {
    let Some(value) = value else {
        return Ok(DEFAULT_BYTES);
    };
    value
        .to_str()
        .and_then(|s| s.parse().ok())
        .filter(|&bytes| valid_reserve(bytes))
        .ok_or_else(|| {
            HostError::Setup(format!(
                "{DISK_VARIABLE} needs a positive byte count with room for the disk floor."
            ))
        })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Volume {
    name: String,
    driver: String,
    scope: String,
    mountpoint: PathBuf,
    options: Option<BTreeMap<String, String>>,
    labels: BTreeMap<String, String>,
}

fn unknown() -> HostError {
    HostError::Setup("Could not verify the Android data volumes and their disk reserves. Check the local engine and recover any stopped workers before trying again.".into())
}

/// Include only regular local volumes under this engine's own root. Every listed volume must
/// still be present, with its original claim. A removal during inspection can wait for a retry.
fn needed(
    root: &Path,
    mut names: BTreeSet<&str>,
    volumes: Vec<Volume>,
    bytes: u64,
    made: Option<&str>,
) -> Result<u64, HostError> {
    if !valid_reserve(bytes) || made.is_some_and(|name| !names.contains(name)) {
        return Err(unknown());
    }
    let mut total = if made.is_some() {
        DISK_FLOOR
    } else {
        DISK_FLOOR + bytes
    };
    for volume in volumes {
        let name = volume.name.as_str();
        let claim = volume
            .labels
            .get(CLAIM)
            .and_then(|s| s.parse().ok())
            .filter(|&bytes| valid_reserve(bytes))
            .ok_or_else(unknown)?;
        if !names.remove(name)
            || volume.driver != "local"
            || volume.scope != "local"
            || volume.options.is_some_and(|options| !options.is_empty())
            || volume.mountpoint != root.join("volumes").join(name).join("_data")
            || volume.labels.get(super::DEVICE_LABEL).map(String::as_str) != Some("1")
            || (made == Some(name) && claim != bytes)
        {
            return Err(unknown());
        }
        total = total.checked_add(claim).ok_or_else(unknown)?;
    }
    if !names.is_empty() {
        return Err(unknown());
    }
    Ok(total)
}

fn room(free: Option<u64>, required: u64) -> Result<(), HostError> {
    let Some(free) = free else {
        return Err(HostError::Setup("Cannot measure disk space at the local engine's data root. Check its storage on this Linux machine.".into()));
    };
    if free < required {
        return Err(HostError::Setup(format!(
            "Not enough disk space for Android data volumes: {free} bytes free, {required} needed including the disk floor. Free space on the container engine's disk."
        )));
    }
    Ok(())
}

/// Before a volume exists, count it once in addition to what's there. After creating it, require
/// the engine to report it. Racing workers therefore see at least the claims made before theirs.
pub(super) async fn check(
    engine: &Engine,
    root: &Path,
    bytes: u64,
    made: Option<&str>,
    available: fn(&Path) -> Option<u64>,
) -> Result<(), HostError> {
    if !root.is_absolute() || !root.is_dir() {
        return room(None, DISK_FLOOR);
    }
    let listed = engine
        .run(
            &[
                "volume",
                "ls",
                "--quiet",
                "--filter",
                &format!("label={LABEL}"),
            ],
            ASK,
        )
        .await?;
    let mut names = BTreeSet::new();
    for name in listed.lines() {
        if !is_worker_avd_name(name) || !names.insert(name) || names.len() > 1024 {
            return Err(unknown());
        }
    }
    let volumes = if names.is_empty() {
        Vec::new()
    } else {
        let mut args = vec!["volume", "inspect"];
        args.extend(names.iter().copied());
        let data = engine.run(&args, ASK).await?;
        serde_json::from_str(&data).map_err(|_| unknown())?
    };
    let required = needed(root, names, volumes, bytes, made)?;
    room(available(root), required)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::avd;

    fn volume(root: &Path, name: &str, bytes: u64) -> Volume {
        Volume {
            name: name.to_owned(),
            driver: "local".into(),
            scope: "local".into(),
            mountpoint: root.join("volumes").join(name).join("_data"),
            options: None,
            labels: BTreeMap::from([
                (super::super::DEVICE_LABEL.into(), "1".into()),
                (CLAIM.into(), bytes.to_string()),
            ]),
        }
    }

    #[test]
    fn one_claim_per_volume_even_during_start_or_after_a_restart() {
        let root = Path::new("/engine");
        let first = avd::new_name(true);
        let next = avd::new_name(true);
        let a = first.as_str();
        let b = next.as_str();
        let bytes = reserve(None).unwrap();
        assert_eq!(DISK_FLOOR + 2 * bytes, 5 << 30);
        assert_eq!(reserve(Some(OsStr::new("1024"))).unwrap(), 1024);
        for bad in ["", "0", "no", "-1", "18446744073709551615"] {
            assert!(reserve(Some(OsStr::new(bad))).is_err());
        }

        // A worker restarting with a different limit must keep the original outstanding claim.
        let before = needed(root, [a].into(), vec![volume(root, a, bytes)], 1024, None).unwrap();
        assert_eq!(before, DISK_FLOOR + bytes + 1024);
        for (mine, requested) in [(a, bytes), (b, 1024)] {
            let after = needed(
                root,
                [a, b].into(),
                vec![volume(root, a, bytes), volume(root, b, 1024)],
                requested,
                Some(mine),
            )
            .unwrap();
            assert_eq!(after, before);
            room(Some(after), after).unwrap();
            assert!(room(Some(after - 1), after).is_err());
            assert!(room(None, after).is_err());
        }
        // The old volume was reclaimed, leaving only the cost of a new one.
        assert_eq!(
            needed(root, BTreeSet::new(), vec![], 1024, None).unwrap(),
            DISK_FLOOR + 1024
        );
    }

    #[test]
    fn unknown_or_changed_storage_is_not_free_space() {
        let root = Path::new("/engine");
        let name = avd::new_name(true);
        let a = name.as_str();
        let claim = || volume(root, a, 10);
        let check = |volumes| needed(root, [a].into(), volumes, 10, Some(a));
        assert!(check(vec![]).is_err());
        assert!(check(vec![claim(), claim()]).is_err());
        assert!(check(vec![volume(root, a, 11)]).is_err());
        assert!(check(vec![volume(Path::new("/other"), a, 10)]).is_err());
        let mut old = claim();
        old.labels.remove(CLAIM);
        assert!(check(vec![old]).is_err());
        let mut other = claim();
        other.labels.remove(super::super::DEVICE_LABEL);
        assert!(check(vec![other]).is_err());
        let mut mounted = claim();
        mounted.options = Some(BTreeMap::from([("type".into(), "nfs".into())]));
        assert!(check(vec![mounted]).is_err());
        assert!(
            needed(
                root,
                [a].into(),
                vec![volume(root, a, u64::MAX - DISK_FLOOR)],
                1,
                None
            )
            .is_err()
        );
    }
}

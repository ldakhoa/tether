//! Saving the device somebody holds through the hub as a new version.
//!
//! The worker that has the device never seals it. It leaves one private file in its state folder
//! ([`FILE`]) that says which version the holder asked for and how far the worker came, and the
//! pool's supervisor, which owns the pool and the end of every slot, does the rest. The file is
//! written whole at each stage, so a worker or a Mac that stops in between leaves a stage that
//! can be told apart from a device that is ready to be sealed.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{version, write_whole};
use crate::protocol::event_word;

/// The request's name in the worker's state folder.
pub const FILE: &str = "FleetSave.json";
/// Its name once the supervisor began to seal the device: it does so at most once.
pub const TAKEN: &str = "FleetSave.taken.json";
/// The largest request that is read.
pub const LIMIT: u64 = 4096;
/// How the names of the automatic recipes begin ([`super::auto`]).
const AUTOMATIC: &str = "auto-";
/// The most names, or beginnings of names, a workers file lists.
pub const NAMES: usize = 32;

/// How far the worker came.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// The worker accepted it. Until the next stage there is nothing to seal.
    Accepted,
    /// The device was quiet, was shut down in order and waits to be sealed.
    Ready,
    /// The worker gave up ([`Request::reason`]) and deleted the device as after every hold.
    Failed,
}

/// Why a device was not saved. A short word that stands in the booking's receipt.
pub mod reason {
    /// The version exists already.
    pub const NAME_TAKEN: &str = "name_taken";
    /// The workers file no longer allows the name.
    pub const NOT_ALLOWED: &str = "not_allowed";
    /// The device was still busy after the longest wait.
    pub const NOT_QUIET: &str = "not_quiet";
    /// The device could not be shut down in order.
    pub const NOT_SHUT_DOWN: &str = "not_shut_down";
    /// The Mac has less free disk space than it keeps free.
    pub const NO_ROOM: &str = "no_room";
    /// The Simulator app shared the Mac's clipboard with the device.
    pub const PASTEBOARD_SYNC: &str = "pasteboard_sync";
    /// The runtime or system image of the device is no longer installed.
    pub const RUNTIME_GONE: &str = "runtime_gone";
    /// The worker, the supervisor or the Mac stopped before the device was sealed.
    pub const INTERRUPTED: &str = "interrupted";
    /// The request does not fit the device of its slot.
    pub const MISMATCH: &str = "mismatch";
    /// The files of the device could not be sealed.
    pub const NOT_SEALED: &str = "not_sealed";
    /// Every reason there is.
    pub const ALL: &[&str] = &[
        NAME_TAKEN,
        NOT_ALLOWED,
        NOT_QUIET,
        NOT_SHUT_DOWN,
        NO_ROOM,
        PASTEBOARD_SYNC,
        RUNTIME_GONE,
        INTERRUPTED,
        MISMATCH,
        NOT_SEALED,
    ];

    /// What a caller reads about `word`, which the hub may not know.
    pub fn sentence(word: Option<&str>) -> &'static str {
        match word {
            Some(NAME_TAKEN) => "The version exists already. Use the next number.",
            Some(NOT_ALLOWED) => "The Mac's workers file no longer allows this name.",
            Some(NOT_QUIET) => "The device was still busy after the longest wait.",
            Some(NOT_SHUT_DOWN) => "The device could not be shut down in order.",
            Some(NO_ROOM) => "The Mac has less free disk space than it keeps free.",
            Some(PASTEBOARD_SYNC) => {
                "The Simulator app shared the Mac's clipboard with the device. Someone at the Mac has to turn off Edit > Automatically Sync Pasteboard."
            }
            Some(RUNTIME_GONE) => {
                "The runtime or system image of the device is no longer installed."
            }
            Some(INTERRUPTED) => {
                "The worker, its supervisor or the Mac stopped before the device was saved."
            }
            Some(MISMATCH) => "The request did not fit the device of its slot.",
            Some(NOT_SEALED) => "The files of the device could not be saved.",
            _ => "The Mac gave no reason.",
        }
    }
}

/// What the worker leaves for the supervisor.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub version: u32,
    /// The version asked for, `name@version`.
    pub name: String,
    /// The hub's own id of the save, by which it finds the booking again.
    pub save: String,
    /// The device, by the ID its worker logged.
    pub device: String,
    /// The worker's own id, by which the pool knows its slot.
    pub generation: String,
    pub stage: Stage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl Request {
    fn valid(&self) -> bool {
        self.version == 1
            && version(&self.name).is_ok()
            && event_word(&self.save)
            && device(&self.device)
            && event_word(&self.generation)
            && self.reason.as_deref().is_none_or(word)
    }

    /// Reads what a file holds. None for anything that is not a request of this version.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        serde_json::from_slice::<Self>(bytes)
            .ok()
            .filter(Self::valid)
    }

    /// Writes the request whole into the worker's `state` folder, over the stage before it, and
    /// waits until it is on the disk.
    pub fn write(&self, state: &Path) -> Result<(), &'static str> {
        const NOT_WRITTEN: &str = "The Mac could not record the save.";
        if !self.valid() {
            return Err(NOT_WRITTEN);
        }
        let bytes = serde_json::to_vec(self).map_err(|_| NOT_WRITTEN)?;
        write_whole(state, FILE, &bytes)
            .then_some(())
            .ok_or(NOT_WRITTEN)
    }
}

/// The ID of a simulator or the name of an emulator, which is part of a path.
fn device(text: &str) -> bool {
    (1..=128).contains(&text.len())
        && !text.starts_with('.')
        && (text.bytes()).all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn word(text: &str) -> bool {
    (1..=32).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}

/// Whether `names` is what a workers file may say: names of baselines without a version, or
/// beginnings of names that end with `*`. A `*` alone allows every name but those of the automatic
/// recipes, which only the pool itself gives.
pub fn valid_names(names: &[String]) -> bool {
    names.len() <= NAMES
        && names.iter().all(|name| match name.strip_suffix('*') {
            _ if name.starts_with(AUTOMATIC) => false,
            Some("") => true,
            // What is before the star may end with `-`, which a whole name may not.
            Some(begin) => version(&format!("{begin}x@1")).is_ok(),
            None => version(&format!("{name}@1")).is_ok(),
        })
}

/// Whether `names` allows saving a device as the version `id`.
pub fn allows(names: &[String], id: &str) -> bool {
    let Ok((wanted, _)) = version(id) else {
        return false;
    };
    !wanted.starts_with(AUTOMATIC)
        && names.iter().any(|name| match name.strip_suffix('*') {
            Some(begin) => wanted.starts_with(begin),
            None => wanted == name,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    fn request() -> Request {
        Request {
            version: 1,
            name: "shop@1".into(),
            save: "5f2a".into(),
            device: "00000000-0000-0000-0000-00000000A001".into(),
            generation: "00000000-0000-0000-0000-00000000B001".into(),
            stage: Stage::Accepted,
            reason: None,
        }
    }

    #[test]
    fn a_workers_file_allows_whole_names_and_beginnings_and_nothing_by_default() {
        assert!(valid_names(&names(&["shop", "qa-*", "*"])));
        for bad in [
            "", "Shop", "shop@1", "auto-x", "qa-*-x", "-*", "a b", "../x",
        ] {
            assert!(!valid_names(&names(&[bad])), "{bad}");
        }
        assert!(!valid_names(&vec!["shop".into(); NAMES + 1]));
        let allowed = names(&["shop", "qa-*"]);
        assert!(allows(&allowed, "shop@1") && allows(&allowed, "qa-login@12"));
        for other in ["shop-2@1", "sho@1", "qa@1", "shop", "shop@0"] {
            assert!(!allows(&allowed, other), "{other}");
        }
        assert!(!allows(&[], "shop@1"));
        let every = names(&["*"]);
        assert!(allows(&every, "shop@1") && !allows(&every, "auto-iphone-17-27-0@2"));
    }

    #[test]
    fn every_reason_has_a_sentence_of_its_own() {
        let said: std::collections::HashSet<_> = (reason::ALL.iter())
            .map(|word| reason::sentence(Some(word)))
            .chain([reason::sentence(None)])
            .collect();
        assert_eq!(said.len(), reason::ALL.len() + 1);
        assert_eq!(reason::sentence(Some("other")), reason::sentence(None));
    }

    #[test]
    fn a_request_is_private_and_replaces_the_stage_before_it() {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let read = || Request::parse(&std::fs::read(root.path().join(FILE)).unwrap());
        request().write(root.path()).unwrap();
        assert_eq!(read(), Some(request()));
        let failed = Request {
            stage: Stage::Failed,
            reason: Some(reason::NOT_QUIET.into()),
            ..request()
        };
        failed.write(root.path()).unwrap();
        assert_eq!(read(), Some(failed));
        let mode = std::fs::metadata(root.path().join(FILE)).unwrap();
        assert_eq!(mode.permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn what_is_not_a_request_is_neither_written_nor_read() {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        for bad in [
            Request {
                version: 2,
                ..request()
            },
            Request {
                name: "shop".into(),
                ..request()
            },
            Request {
                save: "a/b".into(),
                ..request()
            },
            Request {
                device: "../x".into(),
                ..request()
            },
            Request {
                device: "..".into(),
                ..request()
            },
            Request {
                reason: Some("In words.".into()),
                ..request()
            },
        ] {
            assert!(bad.write(root.path()).is_err());
            assert_eq!(Request::parse(&serde_json::to_vec(&bad).unwrap()), None);
        }
        let mut more = serde_json::to_value(request()).unwrap();
        more["pool"] = "elsewhere".into();
        assert_eq!(Request::parse(&serde_json::to_vec(&more).unwrap()), None);
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }
}

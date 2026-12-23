//! What a Mac remembers between two runs so that its hub hears what changed meanwhile: which
//! settings its owner changed, and which devices were given up on after a hold.
//!
//! It is one private file in a folder of the Mac's own state, beside the events that wait for the
//! next connection ([`Memory::spool`]). A setting is kept as a keyed digest of its value, never as
//! the value: enough to see that it is another one. The file belongs to one hub. A Mac that joins
//! another starts with an empty one, and takes along no event meant for the first.
//!
//! Nothing here is needed for the Mac to work. A file that cannot be read counts as empty, and one
//! that cannot be written costs an event.

use std::collections::BTreeMap;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use ring::hmac;
use rustix::fs::{CWD, Mode, mkdirat};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};

use crate::baseline::{nonce, private_dir};
use crate::device_events::seconds_since_1970 as now;
use crate::protocol::{HostEvent, HostEventKind, KEYS_LIMIT, More, event_word};
use crate::spool::{Spool, private_bytes, replace};

/// The most settings remembered.
pub const SETTINGS: usize = 256;
/// The most devices remembered as given up on.
pub const DEVICES: usize = 64;
/// How long such a device is remembered.
pub const DEVICE_AGE: i64 = 90 * 24 * 60 * 60;
/// The most bytes the file has.
const BYTES: usize = 64 << 10;
const FILE: &str = "memory.json";
const NEXT: &str = "memory.new";

#[derive(Clone, Default, Deserialize, Serialize)]
struct Stored {
    version: u32,
    /// The key of the digests: a random word of this Mac's own.
    key: String,
    /// The hub, as a digest of its address.
    hub: String,
    /// A digest of each setting's value, by the setting's name. None before the first connection.
    #[serde(default)]
    settings: Option<BTreeMap<String, String>>,
    /// Since when Tether no longer cleans a device, by its ID, in seconds since 1970.
    #[serde(default)]
    abandoned: BTreeMap<String, i64>,
}

impl Stored {
    fn new(hub: &str) -> Self {
        let mut stored = Self {
            version: 1,
            key: nonce(),
            ..Self::default()
        };
        stored.hub = stored.digest("hub", hub);
        stored
    }

    fn digest(&self, name: &str, value: &str) -> String {
        let key = hmac::Key::new(hmac::HMAC_SHA256, self.key.as_bytes());
        let mut signed = hmac::Context::with_key(&key);
        signed.update(name.as_bytes());
        signed.update(&[0]);
        signed.update(value.as_bytes());
        (signed.sign().as_ref().iter().take(16))
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

/// The memory of the Mac that runs this program, for the hub it joins.
pub struct Memory {
    folder: PathBuf,
    stored: Mutex<Stored>,
    /// Held while the file is written, so that the last writer writes the newest state.
    writing: Mutex<()>,
}

impl Memory {
    /// The memory in `folder`, which is made when it is not there; the folder above it has to be.
    /// None when it cannot be a private folder of this account.
    pub fn open(folder: &Path, hub: &str) -> Option<Self> {
        match mkdirat(CWD, folder, Mode::RWXU) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(_) => return None,
        }
        let opened = private_dir(CWD, folder).ok()?;
        let memory = |stored| Self {
            folder: folder.to_owned(),
            stored: Mutex::new(stored),
            writing: Mutex::default(),
        };
        if let Some(mut stored) = read(&opened)
            && stored.hub == stored.digest("hub", hub)
        {
            let oldest = now() - DEVICE_AGE;
            stored.abandoned.retain(|_, since| *since >= oldest);
            return Some(memory(stored));
        }
        let new = memory(Stored::new(hub));
        // Before the file names this hub: what waits is not meant for it.
        new.spool().clear().ok()?;
        new.save()?;
        Some(new)
    }

    /// The Mac's own events that wait for the next connection.
    pub fn spool(&self) -> Spool {
        Spool::of_mac(self.folder.clone())
    }

    /// Compares `settings`, names and values, with those at the last connection and leaves one
    /// event for the hub when some differ. The first connection only remembers them. Returns
    /// whether this is done; if not, the next connection tries again.
    pub fn compare_settings(&self, settings: &[(String, String)], at: i64) -> bool {
        let digests: BTreeMap<_, _> = {
            let stored = self.lock();
            (settings.iter())
                .filter(|(name, _)| event_word(name))
                .take(SETTINGS)
                .map(|(name, value)| (name.clone(), stored.digest(name, value)))
                .collect()
        };
        let before = self.lock().settings.clone();
        let Some(before) = before else {
            self.lock().settings = Some(digests);
            return self.save().is_some();
        };
        let mut changed: Vec<_> = (before.keys().chain(digests.keys()))
            .filter(|name| before.get(*name) != digests.get(*name))
            .cloned()
            .collect();
        changed.sort();
        changed.dedup();
        if changed.is_empty() {
            return true;
        }
        let count = u32::try_from(changed.len()).ok();
        changed.truncate(KEYS_LIMIT);
        let event = HostEvent {
            count,
            more: Some(Box::new(More {
                keys: changed,
                ..More::default()
            })),
            ..HostEvent::new(HostEventKind::SettingsChanged, at)
        };
        // The event is safe before the comparison starts from the new values.
        if self.spool().add(&[event]).is_err() {
            return false;
        }
        self.lock().settings = Some(digests);
        self.save().is_some()
    }

    /// Remembers what `event` says about a device that was given up on, or is clean after all.
    /// Returns whether something changed; [`Self::save`] writes it.
    pub fn note(&self, event: &HostEvent) -> bool {
        let Some(device) = &event.device else {
            return false;
        };
        let mut stored = self.lock();
        match event.event {
            HostEventKind::CleanupAbandoned => {
                if stored.abandoned.contains_key(device) {
                    return false;
                }
                if stored.abandoned.len() >= DEVICES {
                    let oldest = (stored.abandoned.iter())
                        .min_by_key(|(_, since)| **since)
                        .map(|(id, _)| id.clone());
                    if let Some(id) = oldest {
                        stored.abandoned.remove(&id);
                    }
                }
                stored.abandoned.insert(device.clone(), event.at);
                true
            }
            HostEventKind::CleanupRecovered => stored.abandoned.remove(device).is_some(),
            _ => false,
        }
    }

    /// The devices given up on and not clean since: when that was, in seconds since 1970.
    pub fn abandoned(&self) -> Vec<(String, i64)> {
        self.lock().abandoned.clone().into_iter().collect()
    }

    /// Writes the file. It waits for the disk, so call it where nobody waits.
    pub fn save(&self) -> Option<()> {
        let _turn = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        let bytes = serde_json::to_vec(&*self.lock()).ok()?;
        let folder = private_dir(CWD, &self.folder).ok()?;
        (bytes.len() <= BYTES).then_some(())?;
        replace(&folder, NEXT, FILE, &bytes)
    }

    fn lock(&self) -> MutexGuard<'_, Stored> {
        self.stored.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn read(folder: &OwnedFd) -> Option<Stored> {
    let bytes = private_bytes(folder, FILE, BYTES).filter(|bytes| bytes.len() <= BYTES)?;
    serde_json::from_slice::<Stored>(&bytes)
        .ok()
        .filter(|stored| stored.version == 1 && !stored.key.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const HUB: &str = "https://fleet.example.com";

    fn settings(rows: &[(&str, &str)]) -> Vec<(String, String)> {
        rows.iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    }

    fn told(memory: &Memory) -> Vec<(Option<u32>, Vec<String>)> {
        (memory.spool().oldest(99).0.into_iter())
            .map(|event| {
                assert_eq!(event.event, HostEventKind::SettingsChanged);
                (event.count, event.more.unwrap().keys)
            })
            .collect()
    }

    fn event(kind: HostEventKind, device: &str, at: i64) -> HostEvent {
        HostEvent {
            device: Some(device.into()),
            ..HostEvent::new(kind, at)
        }
    }

    #[test]
    fn a_change_of_settings_is_told_once_by_name_and_no_value_is_kept() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("Hub");
        let memory = Memory::open(&folder, HUB).unwrap();
        let first = settings(&[("offer", "Test iPhone"), ("session-grace", "45s")]);
        assert!(memory.compare_settings(&first, 1));
        assert!(told(&memory).is_empty(), "the first connection");

        let memory = Memory::open(&folder, HUB).unwrap();
        assert!(memory.compare_settings(&first, 2));
        assert!(told(&memory).is_empty(), "nothing changed");
        // One other value, one that is gone and one that is new.
        let second = settings(&[("offer", "Test iPad"), ("tags", "ci"), ("a b", "no name")]);
        assert!(memory.compare_settings(&second, 3));
        assert!(memory.compare_settings(&second, 4));
        let keys = ["offer", "session-grace", "tags"]
            .map(String::from)
            .to_vec();
        assert_eq!(told(&memory), [(Some(3), keys)]);

        for file in ["memory.json", "events.json"] {
            let path = folder.join(file);
            let text = std::fs::read_to_string(&path).unwrap();
            for value in ["Test", "45s", "example"] {
                assert!(!text.contains(value), "{file}: {text}");
            }
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{file}");
        }
    }

    #[test]
    fn many_changes_name_as_many_settings_as_a_hub_keeps() {
        let root = tempfile::tempdir().unwrap();
        let memory = Memory::open(&root.path().join("Hub"), HUB).unwrap();
        assert!(memory.compare_settings(&[], 1));
        let many: Vec<_> = (0..SETTINGS + 9)
            .map(|n| (format!("setting-{n:03}"), "on".to_owned()))
            .collect();
        assert!(memory.compare_settings(&many, 2));
        let told = told(&memory);
        assert_eq!(told[0].0, Some(SETTINGS as u32));
        assert_eq!(told[0].1.len(), KEYS_LIMIT);
    }

    #[test]
    fn a_device_given_up_on_is_remembered_until_it_is_clean() {
        use HostEventKind::{CleanupAbandoned, CleanupRecovered, Stopped};
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("Hub");
        let memory = Memory::open(&folder, HUB).unwrap();
        let at = now();
        assert!(memory.note(&event(CleanupAbandoned, "sim-1", at - 60)));
        assert!(!memory.note(&event(CleanupAbandoned, "sim-1", at)));
        assert!(!memory.note(&event(Stopped, "sim-1", at)));
        assert!(memory.note(&event(CleanupAbandoned, "sim-2", at)));
        // So long ago that nobody waits for it.
        assert!(memory.note(&event(CleanupAbandoned, "sim-3", at - DEVICE_AGE - 60)));
        memory.save().unwrap();
        let memory = Memory::open(&folder, HUB).unwrap();
        assert!(memory.note(&event(CleanupRecovered, "sim-2", at)));
        assert!(!memory.note(&event(CleanupRecovered, "sim-9", at)));
        assert_eq!(memory.abandoned(), [("sim-1".to_owned(), at - 60)]);
        for n in 0..DEVICES as i64 + 5 {
            memory.note(&event(CleanupAbandoned, &format!("more-{n}"), at + n));
        }
        let kept = memory.abandoned();
        assert_eq!(kept.len(), DEVICES);
        assert!(!kept.iter().any(|(id, _)| id == "sim-1"), "the oldest");
    }

    #[test]
    fn another_hub_gets_nothing_of_the_first() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("Hub");
        let memory = Memory::open(&folder, HUB).unwrap();
        assert!(memory.compare_settings(&settings(&[("tags", "ci")]), 1));
        assert!(memory.compare_settings(&settings(&[("tags", "qa")]), 2));
        memory.note(&event(HostEventKind::CleanupAbandoned, "sim-1", now()));
        memory.save().unwrap();
        let other = Memory::open(&folder, "https://other.example.com").unwrap();
        assert!(other.spool().oldest(9).0.is_empty());
        assert!(other.abandoned().is_empty());
        assert!(other.compare_settings(&settings(&[("tags", "ci")]), 3));
        assert!(other.spool().oldest(9).0.is_empty(), "a first connection");
    }

    #[test]
    fn a_damaged_file_counts_as_empty_and_a_folder_of_others_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("Hub");
        let memory = Memory::open(&folder, HUB).unwrap();
        assert!(memory.compare_settings(&settings(&[("tags", "ci")]), 1));
        std::fs::write(folder.join(FILE), "{\"version\":1").unwrap();
        let memory = Memory::open(&folder, HUB).unwrap();
        assert!(memory.compare_settings(&settings(&[("tags", "qa")]), 2));
        assert!(memory.spool().oldest(9).0.is_empty());
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Memory::open(&folder, HUB).is_none());
        assert!(Memory::open(&root.path().join("none/Hub"), HUB).is_none());
    }
}

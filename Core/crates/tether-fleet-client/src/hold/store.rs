//! Where held devices live on this machine: one private folder with a lock, a status record, a
//! socket and a bounded log per name.
//!
//! A live holder keeps an exclusive `flock` on `<name>.lock` for its whole life. Anything else
//! decides whether a holder is alive by trying that lock, never by the age of a file, so the files
//! of a holder that crashed are recognised at once and a reused process number means nothing.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rustix::fs::{FlockOperation, flock};
use serde::{Deserialize, Serialize};

use crate::lease_channel::adb::Endpoint;

/// A Unix socket path must fit in `sun_path`, 104 bytes on macOS including the final zero.
pub(super) const MAX_SOCKET_PATH: usize = 103;
const MAX_NAME: usize = 40;
const MAX_RECORD: u64 = 64 * 1024;

/// What `device list` and `device status` show, written by the holder after every change.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct Record {
    pub name: String,
    /// `connecting`, `held` or `ended`.
    pub state: String,
    pub version: String,
    pub pid: u32,
    /// When that process started, so that a signal never reaches another one under its number.
    /// A record from an older holder has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid_started: Option<u64>,
    /// The origin of the hub the device was booked at. A record from an older holder has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub: Option<String>,
    /// When `connect` started, in Unix seconds.
    pub since: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connected_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub booking_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// The name the caller's agent gave itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// What the machine runs, when it is not a Mac.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_system: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_lease_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_ms: Option<u64>,
    /// The hub had no use for `--meta`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub metadata_ignored: bool,
    #[serde(default)]
    pub keep: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_seconds: Option<u64>,
    /// The Mac's own idle limit, where it is not the usual five minutes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_limit_seconds: Option<u64>,
    /// A lab phone, held without a booking.
    #[serde(default)]
    pub physical: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bound_pid: Option<u32>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_url: Option<String>,
    /// The adb server `device adb` opened for the held emulator. It ends with the hold, and can
    /// end before it when the lease channel is lost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adb: Option<Endpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_action: Option<LastAction>,
    /// Why the hub refused the last renewal, until one succeeds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renewal_problem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(super) struct LastAction {
    pub action: String,
    /// `done`, `failed`, `declined`, `refused` or `unknown`.
    pub outcome: String,
    pub at: i64,
}

pub(super) fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// A local label: letters, digits, `.`, `_` and `-`, starting with a letter or digit.
pub(super) fn valid_name(name: &str) -> bool {
    (1..=MAX_NAME).contains(&name.len())
        && name
            .bytes()
            .next()
            .is_some_and(|first| first.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

pub(super) fn name_rule() -> String {
    format!(
        "A device session name has 1 to {MAX_NAME} letters, digits, '.', '_' or '-', and starts with a letter or digit."
    )
}

pub(super) struct Store {
    dir: PathBuf,
}

/// The holder's exclusive lock. Dropping it (or the process ending) releases the name.
pub(super) struct NameLock(#[allow(dead_code)] File);

/// Why a session ended when its holder left no word.
pub const CRASHED: &str =
    "The holder stopped unexpectedly. The Mac releases the device when the connection drops.";

impl Store {
    /// `$XDG_STATE_HOME/tether/fleet-devices`, or `~/.local/state/tether/fleet-devices`.
    pub fn open() -> Result<Self, String> {
        let base = match std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
            Some(state) => PathBuf::from(state),
            None => {
                let home = std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .ok_or("Set HOME or XDG_STATE_HOME to keep device sessions.")?;
                Path::new(&home).join(".local/state")
            }
        };
        if !base.is_absolute() {
            return Err("XDG_STATE_HOME must be an absolute path.".into());
        }
        Self::at(base.join("tether").join("fleet-devices"))
    }

    pub fn at(dir: PathBuf) -> Result<Self, String> {
        match std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
        {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(_) => return Err(format!("Cannot create {}.", dir.display())),
        }
        let info = std::fs::symlink_metadata(&dir)
            .map_err(|_| format!("Cannot read {}.", dir.display()))?;
        if !info.is_dir() {
            return Err(format!(
                "{} must be a folder, not a link or a file.",
                dir.display()
            ));
        }
        if info.uid() != rustix::process::geteuid().as_raw() {
            return Err(format!(
                "{} belongs to another user. Device sessions need a folder of your own.",
                dir.display()
            ));
        }
        if info.mode() & 0o077 != 0 {
            return Err(format!(
                "{} can be opened by other users. Run chmod 700 on it and try again.",
                dir.display()
            ));
        }
        Ok(Self { dir })
    }

    pub fn socket(&self, name: &str) -> Result<PathBuf, String> {
        let path = self.dir.join(format!("{name}.sock"));
        if path.as_os_str().len() > MAX_SOCKET_PATH {
            return Err(format!(
                "The socket path for {name} would be longer than {MAX_SOCKET_PATH} bytes. Use a shorter name, or set XDG_STATE_HOME to a shorter folder."
            ));
        }
        Ok(path)
    }

    pub fn log(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.log"))
    }

    fn record_path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.json"))
    }

    fn temporary(&self, name: &str) -> PathBuf {
        self.dir.join(format!(".{name}.json.tmp"))
    }

    fn lock_file(&self, name: &str, create: bool) -> Option<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(create)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(self.dir.join(format!("{name}.lock")))
            .ok()
    }

    /// Takes the name for a new holder. A probe by `device list` holds a shared lock for a moment,
    /// so a busy lock is tried again for up to one second before the name counts as taken.
    pub fn lock(&self, name: &str) -> Result<NameLock, String> {
        let file = self
            .lock_file(name, true)
            .ok_or_else(|| format!("Cannot open the lock for {name}."))?;
        let mut file = file;
        for _ in 0..20 {
            match flock(&file, FlockOperation::NonBlockingLockExclusive) {
                // `prune` may have removed the file this lock is on: then it guards nothing,
                // and the name's current lock file is tried instead.
                Ok(()) if self.still_named(name, &file) => return Ok(NameLock(file)),
                Ok(()) => {
                    file = self
                        .lock_file(name, true)
                        .ok_or_else(|| format!("Cannot open the lock for {name}."))?;
                }
                Err(rustix::io::Errno::WOULDBLOCK) => std::thread::sleep(Duration::from_millis(50)),
                Err(_) => return Err(format!("Cannot lock {name}.")),
            }
        }
        Err(format!(
            "{name} is already held or connecting on this machine. Run tether-fleet device disconnect {name} first."
        ))
    }

    /// Whether `file` is still the one at the name's lock path.
    fn still_named(&self, name: &str, file: &File) -> bool {
        let (Ok(open), Ok(named)) = (
            file.metadata(),
            std::fs::symlink_metadata(self.dir.join(format!("{name}.lock"))),
        ) else {
            return false;
        };
        open.dev() == named.dev() && open.ino() == named.ino()
    }

    /// Removes the files of sessions that ended more than `age` seconds ago, so that a machine
    /// that connects a new name for every job keeps a short list. Live sessions are never touched.
    pub fn prune(&self, age: i64) -> usize {
        let mut removed = 0;
        for name in self.names() {
            let old = |record: &Option<Record>| {
                record.as_ref().is_some_and(|record| {
                    record.state == "ended" && record.ended_at.is_some_and(|end| now() - end > age)
                })
            };
            if self.alive(&name) || !old(&self.read(&name)) {
                continue;
            }
            // Created if missing, so a record without a lock file is fenced the same way.
            let Some(file) = self.lock_file(&name, true) else {
                continue;
            };
            if flock(&file, FlockOperation::NonBlockingLockExclusive).is_err()
                || !self.still_named(&name, &file)
                || !old(&self.read(&name))
            {
                continue;
            }
            for suffix in ["json", "log", "sock"] {
                let _ = std::fs::remove_file(self.dir.join(format!("{name}.{suffix}")));
            }
            let _ = std::fs::remove_file(self.temporary(&name));
            // Last, while still locked: a taker that locked this file sees that it is gone.
            let _ = std::fs::remove_file(self.dir.join(format!("{name}.lock")));
            removed += 1;
        }
        removed
    }

    /// Whether a holder owns the name right now.
    pub fn alive(&self, name: &str) -> bool {
        let Some(file) = self.lock_file(name, false) else {
            return false;
        };
        match flock(&file, FlockOperation::NonBlockingLockShared) {
            Ok(()) => {
                let _ = flock(&file, FlockOperation::Unlock);
                false
            }
            Err(_) => true,
        }
    }

    pub fn read(&self, name: &str) -> Option<Record> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(self.record_path(name))
            .ok()?;
        if file.metadata().ok()?.len() > MAX_RECORD {
            return None;
        }
        serde_json::from_reader(std::io::Read::take(file, MAX_RECORD)).ok()
    }

    /// Replaces the record atomically, readable only by this user.
    pub fn write(&self, record: &Record) -> std::io::Result<()> {
        let path = self.record_path(&record.name);
        // Only the owner of the name's lock writes, so one temporary name is enough and a crash
        // leaves at most one file, which the next write reuses.
        let temporary = self.temporary(&record.name);
        {
            let mut file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(&temporary)?;
            file.write_all(&serde_json::to_vec(record).map_err(std::io::Error::other)?)?;
        }
        std::fs::rename(&temporary, &path)
    }

    /// A record as the user should see it: a holder that is gone without saying why has ended.
    /// Marks such a record ended on disk, under the lock so that a new `connect` is not overwritten.
    pub fn current(&self, name: &str) -> Option<Record> {
        let mut record = self.read(name)?;
        if record.state != "ended" && !self.alive(name) {
            let Ok(lock) = self.lock(name) else {
                // A new holder took the name in between; its record is the current one.
                return self.read(name);
            };
            record = self.read(name)?;
            if record.state != "ended" {
                record.state = "ended".into();
                record.ended_at = Some(now());
                record.reason = Some(CRASHED.into());
                record.adb = None;
                if let Some(last) = &mut record.last_action
                    && last.outcome == "running"
                {
                    last.outcome = "unknown".into();
                }
                let _ = self.write(&record);
                let _ = std::fs::remove_file(self.dir.join(format!("{name}.sock")));
            }
            drop(lock);
        }
        Some(record)
    }

    /// Every name with a record, sorted. Never cut short, so that `list` and `disconnect --all`
    /// see every live session; `prune` keeps the folder small.
    pub fn names(&self) -> Vec<String> {
        let mut names = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let stem = name.strip_suffix(".json")?;
                valid_name(stem).then(|| stem.to_owned())
            })
            .collect::<Vec<_>>();
        names.sort();
        names
    }

    /// Opens the holder's log, replacing an earlier one.
    pub fn open_log(&self, name: &str) -> std::io::Result<File> {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(self.log(name))?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        Ok(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let root = tempfile::tempdir().unwrap();
        let store = Store::at(root.path().join("devices")).unwrap();
        (root, store)
    }

    #[test]
    fn names_are_short_local_labels() {
        for name in ["checkout-ios", "a", "Pixel.9_b", &"x".repeat(40)] {
            assert!(valid_name(name), "{name}");
        }
        for name in [
            "",
            "-lead",
            ".hidden",
            "has space",
            "../up",
            "a/b",
            &"x".repeat(41),
            "ü",
        ] {
            assert!(!valid_name(name), "{name}");
        }
    }

    #[test]
    fn a_loose_or_foreign_folder_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("loose");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let error = Store::at(dir.clone()).err().unwrap();
        assert!(error.contains("chmod 700"), "{error}");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(Store::at(dir.clone()).is_ok());
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        assert!(Store::at(link).err().unwrap().contains("not a link"));
    }

    #[test]
    fn a_dead_holder_is_recognised_by_its_lock_and_marked_ended() {
        let (_root, store) = store();
        let lock = store.lock("phone").unwrap();
        assert!(store.alive("phone"));
        assert!(store.lock("phone").is_err());
        let record = Record {
            name: "phone".into(),
            state: "held".into(),
            ..Record::default()
        };
        store.write(&record).unwrap();
        assert_eq!(store.current("phone").unwrap().state, "held");
        drop(lock);
        assert!(!store.alive("phone"));
        let ended = store.current("phone").unwrap();
        assert_eq!(ended.state, "ended");
        assert!(ended.reason.unwrap().contains("stopped unexpectedly"));
        assert_eq!(store.names(), ["phone"]);
        let mode = std::fs::metadata(store.record_path("phone"))
            .unwrap()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn old_ended_sessions_are_pruned_and_live_ones_are_never_cut() {
        let (_root, store) = store();
        let ended = |name: &str, age: i64| Record {
            name: name.into(),
            state: "ended".into(),
            ended_at: Some(now() - age),
            ..Record::default()
        };
        for index in 0..1100 {
            store
                .write(&ended(&format!("job-{index:04}"), 2 * 86_400))
                .unwrap();
        }
        store.write(&ended("recent", 60)).unwrap();
        // What a crash in the middle of a write leaves.
        std::fs::write(store.temporary("job-0000"), "{").unwrap();
        // A live session whose record still says ended (it is connecting) is never removed.
        let live = store.lock("zz-live").unwrap();
        store.write(&ended("zz-live", 2 * 86_400)).unwrap();
        assert_eq!(store.names().len(), 1102);
        assert!(store.names().contains(&"zz-live".to_owned()));
        assert_eq!(store.prune(86_400), 1100);
        assert_eq!(store.names(), ["recent", "zz-live"]);
        assert!(!store.temporary("job-0000").exists());
        assert!(store.alive("zz-live"));
        drop(live);

        // A lock taken on a file that was removed meanwhile is not a lock on the name.
        let (_other, store) = self::store();
        let stale = store.lock_file("phone", true).unwrap();
        std::fs::remove_file(store.dir.join("phone.lock")).unwrap();
        assert!(!store.still_named("phone", &stale));
        let lock = store.lock("phone").unwrap();
        assert!(store.still_named("phone", &lock.0));
        assert!(store.alive("phone"));
    }

    #[test]
    fn a_long_socket_path_is_refused_with_a_fix() {
        let root = tempfile::tempdir().unwrap();
        let deep = root.path().join("d".repeat(90));
        let store = Store::at(deep).unwrap();
        let error = store.socket(&"n".repeat(40)).unwrap_err();
        assert!(error.contains("XDG_STATE_HOME"), "{error}");
    }
}

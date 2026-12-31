//! The hub's state folder: the Macs and invites (`hub.json`, changed by the `host` and `invite`
//! commands, read by a running hub whenever it changes) and the members' sessions
//! (`sessions.json`, written by the running hub only).
//!
//! The folder is readable by its owner only (0700) and so are the files (0600). Every write goes
//! to a temporary file that is then renamed over the old one, so a reader never sees half a
//! file, and writers of `hub.json` take an exclusive lock on `hub.lock` first.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::device_tags::HubTags;

const FLEET_FILE: &str = "hub.json";
const SESSIONS_FILE: &str = "sessions.json";
const LOCK_FILE: &str = "hub.lock";

/// The Macs and invites of a fleet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fleet {
    #[serde(default, skip_serializing_if = "crate::accounts::Team::is_empty")]
    pub(crate) team: crate::accounts::Team,
    #[serde(default)]
    pub hosts: Vec<HostRecord>,
    #[serde(default)]
    pub invites: Vec<InviteRecord>,
    /// The links that wait for a Mac to join with them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) joins: Vec<JoinRecord>,
    /// The origin the hub last served under, for links the commands print.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_origin: Option<String>,
}

impl Fleet {
    pub fn has_accounts(&self) -> bool {
        !self.team.is_empty()
    }

    /// What a row of `device-pools.json` calls each Mac, by the hash of the Mac's token: the ID of
    /// that token when an account issued it, and the Mac's own id when nobody owns it.
    pub(crate) fn pool_macs(&self) -> impl Iterator<Item = (&str, &str)> {
        self.team.mac_token_ids().chain(self.macs_of_nobody())
    }

    /// As [`Self::pool_macs`], with the tokens that expired: their Macs are still listed.
    pub(crate) fn every_pool_mac(&self) -> impl Iterator<Item = (&str, &str)> {
        self.team.every_mac_token_id().chain(self.macs_of_nobody())
    }

    /// The Macs that `tether hub host add` and [`crate::lend`] made.
    fn macs_of_nobody(&self) -> impl Iterator<Item = (&str, &str)> {
        (self.hosts.iter())
            .filter(|record| !self.team.owns_mac(&record.token_hash))
            .map(|record| (record.token_hash.as_str(), record.id.as_str()))
    }

    /// The names of the parts that are not the same in `other`, never what is in them. Taking
    /// the record apart keeps a part that is added later from being forgotten here.
    pub(crate) fn changed_keys(&self, other: &Self) -> Vec<&'static str> {
        let Self {
            team,
            hosts,
            invites,
            joins,
            public_origin,
        } = self;
        let mut changed = team.changed_keys(&other.team);
        changed.extend(
            [
                ("hosts", *hosts != other.hosts),
                ("invites", *invites != other.invites),
                ("joins", *joins != other.joins),
                ("public_origin", *public_origin != other.public_origin),
            ]
            .into_iter()
            .filter_map(|(key, differs)| differs.then_some(key)),
        );
        changed
    }

    pub(crate) fn identities(&self) -> impl Iterator<Item = (&str, &str)> {
        self.team.identities().chain(
            self.invites
                .iter()
                .filter(|_| !self.has_accounts())
                .map(|invite| (invite.secret_hash.as_str(), invite.name.as_str())),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostRecord {
    /// Stop new automation and inspection grants until explicitly resumed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub drain_agents: bool,
    /// The name in addresses, `/h/<id>/`: lowercase letters, digits and dashes.
    pub id: String,
    /// The name as given.
    pub name: String,
    /// SHA-256 of the host token.
    pub token_hash: String,
    /// Seconds since 1970.
    pub created_at: i64,
    /// The tags an administrator gave its devices, by the id the Mac uses for each.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub device_tags: BTreeMap<String, HubTags>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteRecord {
    pub id: String,
    pub name: String,
    /// SHA-256 of the invite secret.
    pub secret_hash: String,
    pub created_at: i64,
}

/// A link that a Mac exchanges for the token of its entry, once
/// ([`tether_hub_link::mac_join`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct JoinRecord {
    /// The token hash of the entry it was made for. An entry that was removed, or added again
    /// under the same name, has another.
    pub(crate) host: String,
    /// SHA-256 of the link's secret.
    pub(crate) secret_hash: String,
    /// Seconds since 1970.
    pub(crate) expires_at: i64,
}

/// A member's browser session, as kept across restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    /// SHA-256 of the session cookie's value.
    pub hash: String,
    /// The invite the session was opened with; removing the invite ends the session.
    pub invite: String,
    /// Seconds since 1970.
    pub expires_at: i64,
    /// When a sign-in proxy's token opened the session, in seconds since 1970; none for a
    /// session opened with a password or an invite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_since: Option<i64>,
    /// The hash of the identity that token named. A proxy session an older hub saved has none and
    /// ends at start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_identity: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Sessions {
    #[serde(default)]
    sessions: Vec<SessionRecord>,
}

/// What identifies one version of `hub.json`: a rename gives a new inode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fingerprint {
    inode: u64,
    modified: i64,
    modified_nanos: i64,
    length: u64,
}

/// The state folder.
#[derive(Debug, Clone)]
pub struct StateDir {
    path: PathBuf,
}

impl StateDir {
    /// Opens the folder, creating it (0700) if it does not exist, and makes it private to its
    /// owner if it is not.
    pub fn open(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path = path.into();
        // Only a leaf created by this call belongs to us. An existing path
        // can be a checkout or contain the operator's own ignore rules.
        if let Some(parent) = path.parent() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)?;
        }
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => {
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(path.join(".gitignore"))?
                    .write_all(b"*\n")?;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => {}
            Err(e) => return Err(e),
        }
        let permissions = fs::metadata(&path)?.permissions();
        if permissions.mode() & 0o077 != 0 {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        }
        Ok(Self { path })
    }

    /// Opens an existing folder only to read it, as `status` does: nothing is created or
    /// changed, so a read-only folder, or a copy of one, can be read.
    pub fn open_to_read(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path = path.into();
        if !fs::metadata(&path)?.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                format!("{} is not a folder.", path.display()),
            ));
        }
        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The fleet as `hub.json` holds it now (empty when there is no file yet).
    pub fn load(&self) -> io::Result<Fleet> {
        Self::load_at(&self.path)
    }

    /// Read the roster for a startup check without creating a new state folder.
    pub(crate) fn load_at(folder: &Path) -> io::Result<Fleet> {
        read_json(&folder.join(FLEET_FILE))
    }

    /// The fleet and the fingerprint of the file it was read from.
    pub fn load_with_fingerprint(&self) -> io::Result<(Fleet, Option<Fingerprint>)> {
        // Read the fingerprint first: a change between the two reads is seen on the next check.
        let fingerprint = self.fingerprint();
        Ok((self.load()?, fingerprint))
    }

    /// The fingerprint of `hub.json` now, or None when there is none.
    pub fn fingerprint(&self) -> Option<Fingerprint> {
        let metadata = fs::metadata(self.path.join(FLEET_FILE)).ok()?;
        Some(Fingerprint {
            inode: metadata.ino(),
            modified: metadata.mtime(),
            modified_nanos: metadata.mtime_nsec(),
            length: metadata.len(),
        })
    }

    /// Reads, changes and writes `hub.json` under the lock, so that two commands run at once do
    /// not lose each other's changes. Nothing is written when `change` fails.
    pub fn update<T, E: From<io::Error>>(
        &self,
        change: impl FnOnce(&mut Fleet) -> Result<T, E>,
    ) -> Result<T, E> {
        let guard = self.lock()?;
        let mut fleet = self.load()?;
        let result = change(&mut fleet)?;
        self.save_locked(&guard, &fleet)?;
        Ok(result)
    }

    /// Publish the roster read and edited under this lock. Startup keeps the lock
    /// until it has also taken the fingerprint of the file it wrote.
    pub(crate) fn save_locked(&self, _guard: &Lock, fleet: &Fleet) -> io::Result<()> {
        write_json(&self.path.join(FLEET_FILE), fleet)
    }

    /// The folder's lock, held until the value drops: whoever changes a file of the folder that
    /// two commands might change at once takes it first.
    pub(crate) fn lock(&self) -> io::Result<Lock> {
        Lock::take(&self.path.join(LOCK_FILE))
    }

    pub fn load_sessions(&self) -> io::Result<Vec<SessionRecord>> {
        Ok(read_json::<Sessions>(&self.path.join(SESSIONS_FILE))?.sessions)
    }

    pub fn save_sessions(&self, sessions: Vec<SessionRecord>) -> io::Result<()> {
        write_json(&self.path.join(SESSIONS_FILE), &Sessions { sessions })
    }
}

fn read_json<T: DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    // A dangling link in a restored copy must never count as a missing roster.
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(T::default()),
        Err(error) => return Err(failed("read", path, error)),
    };
    let unreadable = |error| failed("read", path, error);
    if !file.metadata().map_err(unreadable)?.is_file() {
        return Err(unreadable(io::Error::other("expected a regular file")));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(unreadable)?;
    serde_json::from_slice(&bytes).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is not valid: {error}", path.display()),
        )
    })
}

/// `error`, met when doing `what` (read or write) to `file` in the state folder, as a sentence
/// that names the file, its folder and the cause, and what to do about it. The kind is kept.
pub(crate) fn failed(what: &str, file: &Path, error: io::Error) -> io::Error {
    let folder = file.parent().unwrap_or(Path::new("."));
    let name = file
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    let remedy = match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
            " The disk the folder is on is full: free some space on it and try again."
        }
        io::ErrorKind::ReadOnlyFilesystem => {
            " The disk the folder is on is read-only, and the hub needs to write there: choose a folder on another disk with --state-dir."
        }
        io::ErrorKind::PermissionDenied => {
            " The hub needs to write there: run it as the user that owns the folder, or choose another with --state-dir."
        }
        _ => "",
    };
    io::Error::new(
        error.kind(),
        format!(
            "Could not {what} {name} in the state folder {}: {error}.{remedy}",
            folder.display()
        ),
    )
}

#[cfg(test)]
thread_local! {
    /// An OS error number that every write in the state folder on this thread fails with, for
    /// tests of a full disk.
    static FAILING_WRITES: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
}

/// Makes every write in the state folder on this thread fail with OS error `errno` until the
/// returned value is dropped.
#[cfg(test)]
pub(crate) fn fail_writes(errno: i32) -> impl Drop {
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            FAILING_WRITES.with(|failing| failing.set(None));
        }
    }
    FAILING_WRITES.with(|failing| failing.set(Some(errno)));
    Restore
}

/// Writes `value` to a temporary file beside `path` (0600), syncs it and renames it over `path`.
pub(crate) fn write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    #[cfg(test)]
    if let Some(errno) = FAILING_WRITES.with(std::cell::Cell::get) {
        return Err(failed("write", path, io::Error::from_raw_os_error(errno)));
    }
    tether_hub_link::settings::write_json(path, value).map_err(|error| failed("write", path, error))
}

/// An exclusive `flock` on a lock file of the state folder, released when dropped.
pub(crate) struct Lock {
    _held: tether_hub_link::settings::Lock,
}

impl Lock {
    pub(crate) fn take(path: &Path) -> io::Result<Self> {
        tether_hub_link::settings::Lock::take(path)
            .map(|held| Self { _held: held })
            .map_err(|error| failed("write", path, error))
    }
}

/// What tells one version of a file from another: its inode, change time and length. None is no
/// file.
pub(crate) type Stamp = Option<(u64, i64, i64, u64)>;

pub(crate) fn stamp(path: &Path) -> Stamp {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path)
        .ok()
        .map(|meta| (meta.ino(), meta.ctime(), meta.ctime_nsec(), meta.len()))
}

/// `name` as an id for addresses: lowercase ASCII letters and digits, runs of anything else as
/// one dash, at most 32 characters. None when nothing is left.
pub fn slug(name: &str) -> Option<String> {
    let mut slug = String::new();
    for character in name.trim().chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.len() >= 32 {
            break;
        }
    }
    let slug = slug.trim_end_matches('-').to_owned();
    (!slug.is_empty()).then_some(slug)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "tether-hub-store-{name}-{}-{}",
            std::process::id(),
            &crate::secrets::random_secret()[..8]
        ));
        let _ = fs::remove_dir_all(&path);
        path
    }

    #[test]
    fn only_new_state_folders_get_a_private_gitignore() {
        let root = scratch("ignore");
        let path = root.join("nested/state");
        assert!(StateDir::open_to_read(&path).is_err());
        assert!(!root.exists());
        StateDir::open(&path).unwrap();
        let ignore = path.join(".gitignore");
        assert_eq!(fs::read(&ignore).unwrap(), b"*\n");
        assert_eq!(fs::metadata(&ignore).unwrap().mode() & 0o777, 0o600);
        assert!(!root.join("nested/.gitignore").exists());

        fs::write(&ignore, "mine").unwrap();
        StateDir::open(&path).unwrap();
        assert_eq!(fs::read(&ignore).unwrap(), b"mine");
        StateDir::open(&root).unwrap();
        assert!(!root.join(".gitignore").exists());
        std::os::unix::fs::symlink(&ignore, root.join(".gitignore")).unwrap();
        StateDir::open(&root).unwrap();
        assert_eq!(fs::read(&ignore).unwrap(), b"mine");
        assert!(root.join(".gitignore").is_symlink());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn writes_privately_and_atomically() {
        let path = scratch("write");
        let state = StateDir::open(&path).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(state.load().unwrap(), Fleet::default());
        assert_eq!(state.fingerprint(), None);
        state
            .update(|fleet| {
                fleet.hosts.push(HostRecord {
                    device_tags: Default::default(),
                    drain_agents: false,
                    id: "studio".into(),
                    name: "Studio".into(),
                    token_hash: "x".into(),
                    created_at: 0,
                });
                Ok::<_, io::Error>(())
            })
            .unwrap();
        let first = state.fingerprint().unwrap();
        let file = fs::metadata(path.join(FLEET_FILE)).unwrap();
        assert_eq!(file.permissions().mode() & 0o777, 0o600);
        assert_eq!(state.load().unwrap().hosts.len(), 1);
        // A failed change writes nothing.
        let failed: Result<(), io::Error> = state.update(|fleet| {
            fleet.hosts.clear();
            Err(io::Error::other("no"))
        });
        assert!(failed.is_err());
        assert_eq!(state.load().unwrap().hosts.len(), 1);
        state.update(|_| Ok::<_, io::Error>(())).unwrap();
        assert_ne!(state.fingerprint().unwrap(), first);
        // No temporary files are left behind.
        let names: Vec<_> = fs::read_dir(&path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.starts_with('.'))
            .collect();
        assert_eq!(names, [".gitignore"]);
        fs::remove_dir_all(&path).unwrap();
    }

    #[test]
    fn says_which_file_and_folder_it_could_not_write_and_why() {
        let path = scratch("unwritable");
        let state = StateDir::open(&path).unwrap();
        let folder = path.display().to_string();
        let change = || state.update(|_| Ok::<_, io::Error>(()));

        let full = {
            let _full = fail_writes(libc::ENOSPC);
            change().unwrap_err()
        };
        assert_eq!(full.kind(), io::ErrorKind::StorageFull);
        let text = full.to_string();
        assert!(
            text.starts_with(&format!(
                "Could not write hub.json in the state folder {folder}: "
            )),
            "{text}"
        );
        assert!(
            text.ends_with(
                "The disk the folder is on is full: free some space on it and try again."
            ),
            "{text}"
        );

        fs::set_permissions(&path, fs::Permissions::from_mode(0o500)).unwrap();
        let denied = change().unwrap_err();
        assert_eq!(denied.kind(), io::ErrorKind::PermissionDenied);
        let text = denied.to_string();
        assert!(text.contains(&folder), "{text}");
        assert!(text.contains("The hub needs to write there"), "{text}");
        assert!(text.contains("--state-dir"), "{text}");

        // Opening to read creates and changes nothing.
        assert!(StateDir::open_to_read(&path).is_ok());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        StateDir::open_to_read(&path).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o755
        );
        let missing = path.join("missing");
        assert!(StateDir::open_to_read(&missing).is_err());
        assert!(!missing.exists());
        fs::remove_dir_all(&path).unwrap();
    }

    #[test]
    fn makes_slugs() {
        assert_eq!(slug("Studio Mac").as_deref(), Some("studio-mac"));
        assert_eq!(slug("  QA / Lab #2 ").as_deref(), Some("qa-lab-2"));
        assert_eq!(slug("ü").as_deref(), None);
        assert_eq!(slug(&"a".repeat(40)).unwrap().len(), 32);
    }
}

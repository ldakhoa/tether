//! The enrollment file: `LabPhones.json` in the host's state folder, readable by its owner only
//! (0600). It holds, for each enrolled phone, the IDs a cleanup checks it by, what the hub may
//! show (model, OS, form, tags), the apps that were on it at enrollment, and the marker of a
//! hold or cleanup in progress.
//!
//! It never holds a phone number, an account, a person's name or any app's data. Every change
//! goes through [`LabStore::update`], under a lock shared by the `tether lab` commands and a
//! running host, and is written whole to a new file that replaces the old one, so a crash
//! leaves either the old file or the new one.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{Form, LabPlatform};

pub const FILE_NAME: &str = "LabPhones.json";
const LOCK_NAME: &str = "LabPhones.lock";
/// Held by the one host that offers this state folder's phones, for as long as it runs.
const HOST_LOCK_NAME: &str = "LabHost.lock";
/// The format this version writes. A newer file still opens: unknown fields are ignored.
pub const VERSION: u32 = 1;
/// More than any lab Mac can have plugged in.
pub const MAX_PHONES: usize = 64;
/// Apps remembered per phone.
pub const MAX_APPS: usize = 2000;
/// Phones unenrolled by hand, kept so that automatic enrollment leaves them alone.
const MAX_UNENROLLED: usize = 256;
const MAX_FILE: u64 = 64 * 1024 * 1024;

/// One enrolled phone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Phone {
    /// The ID Tether's tools use for it (CoreDevice's identifier, or the `adb` serial).
    pub id: String,
    /// What the hub and agents call it. Made at random at enrollment, so it says nothing about
    /// the phone, and kept while the phone stays enrolled.
    pub alias: String,
    pub platform: LabPlatform,
    /// The UDID of an iPhone or the serial number of an Android phone: checked before every
    /// hold and every cleanup, so that another phone under the same ID or address is never
    /// treated as this one.
    pub hardware: String,
    /// The network address of a phone enrolled with `--allow-network`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    pub model: String,
    pub os: String,
    pub form: Form,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Enrolled with `--allow-network`: it may be held while it is reached over the network.
    #[serde(default)]
    pub network: bool,
    /// The apps a cleanup leaves on the phone: those it could see at enrollment.
    #[serde(default)]
    pub apps: Vec<String>,
    /// Android: when each of those apps was first installed ([`super::Marks::installed_at`]), so
    /// that a cleanup notices another app under the same name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub installed_at: BTreeMap<String, i64>,
    /// Android: the phone took `adb` connections over the network when it was enrolled.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wireless_debugging: bool,
    /// Enrolled by `--auto-enroll` rather than by hand.
    #[serde(default)]
    pub automatic: bool,
    pub enrolled_at: i64,
    /// When the operator last enrolled it, also again, and so made sure of what is on it. Zero in
    /// a file from before this was kept.
    #[serde(default)]
    pub checked_at: i64,
}

/// What a phone is doing beyond being ready. Written before a hold starts and removed only
/// after a cleanup succeeded, so that a host that stops at any point finds it on its next start
/// and cleans the phone before it offers it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Held,
    Cleaning,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hold {
    pub phase: Phase,
    /// The holder: the lease's client ID on this Mac. Empty for a cleanup no hold started.
    #[serde(default)]
    pub lease: String,
    pub since: i64,
    /// Cleanups that failed so far.
    #[serde(default)]
    pub attempts: u32,
    /// When the next cleanup may run, in seconds since 1970; `i64::MAX` once the operator must
    /// act.
    #[serde(default)]
    pub next_try: i64,
    /// Apps the holder installed, so that the cleanup removes them even under an ID that was on
    /// the phone at enrollment.
    #[serde(default)]
    pub installed: Vec<String>,
    /// Why the last cleanup failed or why the hold ended early, as a typed word.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// A cleanup of this marker is running now. Only a host that holds the lab lock
    /// ([`HostLock`]) sets it, and a host that starts clears it: a cleanup that was running
    /// when its host stopped is not running any more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub running: bool,
    /// Since when this cleanup waits for an operation of an earlier hold that may still change the
    /// phone ([`super::SessionsGate::may_still_change`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_since: Option<i64>,
    /// The phone's tags when the hold began. The hub sees these until the hold ends, so that
    /// `tether lab tag` never changes a phone under a running job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
}

impl Hold {
    pub fn new(phase: Phase, lease: &str, since: i64) -> Self {
        Self {
            phase,
            lease: lease.to_owned(),
            since,
            attempts: 0,
            next_try: 0,
            installed: Vec::new(),
            reason: None,
            running: false,
            waiting_since: None,
            tags: None,
        }
    }

    /// A hold, a cleanup that runs now, or one that waits for an operation which may still put an
    /// app on the phone: none may lose its marker.
    pub fn busy(&self) -> bool {
        self.phase == Phase::Held || self.running || self.waiting_since.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabFile {
    #[serde(default = "version")]
    pub version: u32,
    /// Identifies this state folder in the machine's list of enrolled phones.
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub phones: Vec<Phone>,
    /// Markers by alias.
    #[serde(default)]
    pub holds: BTreeMap<String, Hold>,
    /// Hardware IDs of phones unenrolled by hand.
    #[serde(default)]
    pub unenrolled: Vec<String>,
}

fn version() -> u32 {
    VERSION
}

impl Default for LabFile {
    fn default() -> Self {
        Self {
            version: VERSION,
            folder: String::new(),
            phones: Vec::new(),
            holds: BTreeMap::new(),
            unenrolled: Vec::new(),
        }
    }
}

impl LabFile {
    pub fn phone(&self, id: &str) -> Option<&Phone> {
        self.phones.iter().find(|phone| phone.id == id)
    }

    pub fn by_alias(&self, alias: &str) -> Option<&Phone> {
        self.phones.iter().find(|phone| phone.alias == alias)
    }

    pub fn by_hardware(&self, hardware: &str) -> Option<&Phone> {
        self.phones.iter().find(|phone| phone.hardware == hardware)
    }

    /// Forgets a hand-unenrolled phone once it is enrolled again.
    pub fn remember_unenrolled(&mut self, hardware: &str) {
        if !self.unenrolled.iter().any(|known| known == hardware) {
            self.unenrolled.push(hardware.to_owned());
            let over = self.unenrolled.len().saturating_sub(MAX_UNENROLLED);
            self.unenrolled.drain(..over);
        }
    }

    fn check(&self) -> io::Result<()> {
        let bounded = self.phones.len() <= MAX_PHONES
            && self.phones.iter().all(|phone| {
                phone.apps.len() <= MAX_APPS
                    && (phone.platform == LabPlatform::Ios
                        || phone
                            .apps
                            .iter()
                            .all(|app| phone.installed_at.contains_key(app)))
                    && phone.tags.len() <= super::MAX_TAGS
                    && !phone.id.is_empty()
                    && !phone.alias.is_empty()
                    && !phone.hardware.is_empty()
            })
            && self.holds.len() <= MAX_PHONES;
        if bounded { Ok(()) } else { Err(invalid()) }
    }
}

/// An error of the kind `InvalidData` carries a sentence for the operator.
fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "The lab phone list in the state folder (LabPhones.json) is damaged. Stop tether serve, remove from the phones every app that does not belong there (enrolling keeps the apps a phone has), then move that file out of the folder and enroll the phones again.",
    )
}

/// Makes a new alias such as `lab-ios-3f9a0c1b`.
pub fn new_alias(platform: LabPlatform) -> String {
    let random = uuid::Uuid::new_v4().simple().to_string();
    format!("lab-{}-{}", platform.as_str(), &random[..8])
}

/// The enrollment file of one state folder.
#[derive(Debug, Clone)]
pub struct LabStore {
    dir: PathBuf,
}

impl LabStore {
    pub fn new(state_dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: state_dir.into(),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join(FILE_NAME)
    }

    /// The file as it is now; an empty list when there is none.
    pub fn read(&self) -> io::Result<LabFile> {
        read_file(&self.path())
    }

    /// When the file last changed, for a host to notice the `tether lab` commands.
    pub fn modified(&self) -> Option<std::time::SystemTime> {
        fs::metadata(self.path()).and_then(|m| m.modified()).ok()
    }

    /// Reads the file under the lock, lets `change` change it, and writes it back when `change`
    /// succeeds. Nothing is written when it fails.
    pub fn update<T, E: From<io::Error>>(
        &self,
        change: impl FnOnce(&mut LabFile) -> Result<T, E>,
    ) -> Result<T, E> {
        private_folder(&self.dir)?;
        let _lock = Lock::take(&self.dir.join(LOCK_NAME))?;
        let mut file = self.read()?;
        let before = file.clone();
        let result = change(&mut file)?;
        if file.folder.is_empty() {
            file.folder = uuid::Uuid::new_v4().simple().to_string();
        }
        if file != before {
            file.version = file.version.max(VERSION);
            file.check()?;
            write_file(&self.path(), &file)?;
        }
        Ok(result)
    }
}

fn read_file(path: &Path) -> io::Result<LabFile> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(LabFile::default()),
        Err(error) => return Err(error),
    };
    let mut data = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_FILE {
        return Err(invalid());
    }
    let parsed: LabFile = serde_json::from_slice(&data).map_err(|_| invalid())?;
    parsed.check()?;
    Ok(parsed)
}

fn write_file(path: &Path, file: &LabFile) -> io::Result<()> {
    let data = serde_json::to_vec_pretty(file).map_err(io::Error::other)?;
    if data.len() as u64 > MAX_FILE {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let temporary = path.with_extension(format!("json.{}", uuid::Uuid::new_v4().simple()));
    let result = (|| {
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        out.write_all(&data)?;
        out.sync_all()?;
        fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))?;
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Creates `dir` and any missing parent readable by its owner only (0700), as the daemon makes
/// its state folder. An existing folder keeps its mode, and is refused when other users of the
/// Mac may write to it: they could put another list in the place of this one.
fn private_folder(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    if fs::metadata(dir)?.permissions().mode() & 0o022 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Other users of this Mac can write to the state folder, so Tether keeps no lab phones there. Make it private (chmod 700) and try again.",
        ));
    }
    Ok(())
}

/// The lab of one state folder, held by the host that offers its phones for as long as it
/// runs: a second host on the same folder would clean a phone the first one has lent out.
/// The lock is an exclusive `flock` on `LabHost.lock`, which also names the holder's process.
/// The kernel releases it when the process ends, however it ends.
#[derive(Debug)]
pub struct HostLock {
    file: File,
    dir: PathBuf,
}

/// Why a host could not take the lab of a state folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostLockError {
    /// Another process holds it; its process ID when it wrote one.
    Held(Option<u32>),
    Io(String),
}

impl std::fmt::Display for HostLockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Held(Some(pid)) => write!(
                f,
                "Another Tether host (process {pid}) offers the lab phones of this state folder. Stop it, or give this one another --state-dir."
            ),
            Self::Held(None) => f.write_str(
                "Another Tether host offers the lab phones of this state folder. Stop it, or give this one another --state-dir.",
            ),
            Self::Io(message) => f.write_str(message),
        }
    }
}

impl HostLock {
    /// Takes the lab of `dir`, or says who has it. Each call opens the file again, so two calls
    /// in one process conflict just as two processes do; a process shares one lock through
    /// [`host_lock`].
    pub fn take(dir: &Path) -> Result<Self, HostLockError> {
        let io = |error: io::Error| {
            HostLockError::Io(if error.kind() == io::ErrorKind::InvalidData {
                error.to_string()
            } else {
                "Tether could not lock the lab phones of its state folder.".into()
            })
        };
        private_folder(dir).map_err(io)?;
        let path = dir.join(HOST_LOCK_NAME);
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path)
            .map_err(io)?;
        // SAFETY: a valid descriptor owned by `file` for the call.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let mut text = String::new();
            let _ = file.read_to_string(&mut text);
            return Err(HostLockError::Held(text.trim().parse().ok()));
        }
        file.set_len(0).map_err(io)?;
        let _ = write!(file, "{}", std::process::id());
        let _ = file.sync_all();
        Ok(Self {
            file,
            dir: fs::canonicalize(dir).unwrap_or_else(|_| dir.to_owned()),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for HostLock {
    fn drop(&mut self) {
        let _ = self.file.set_len(0);
        // SAFETY: as above; closing the file would release it too.
        unsafe {
            libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

/// The lab lock of `dir` for this process: taken the first time, then shared, so that the
/// daemon, which takes it before it serves anything, and its hub link hold the same one.
pub fn host_lock(dir: &Path) -> Result<std::sync::Arc<HostLock>, HostLockError> {
    use std::sync::{Arc, Mutex, Weak};
    static HELD: Mutex<Vec<Weak<HostLock>>> = Mutex::new(Vec::new());
    let mut held = HELD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    held.retain(|lock| lock.strong_count() > 0);
    let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_owned());
    if let Some(lock) = held
        .iter()
        .filter_map(Weak::upgrade)
        .find(|lock| lock.dir == canonical)
    {
        return Ok(lock);
    }
    let lock = Arc::new(HostLock::take(dir)?);
    held.push(Arc::downgrade(&lock));
    Ok(lock)
}

/// Whether a host offers the phones of `dir` now, as `tether lab unenroll` asks before it
/// removes a phone whose marker says a hold or cleanup is running.
pub fn host_running(dir: &Path) -> bool {
    if !dir.join(HOST_LOCK_NAME).exists() {
        return false;
    }
    matches!(HostLock::take(dir), Err(HostLockError::Held(_)))
}

/// An exclusive `flock` on the lock file, released when dropped.
struct Lock(File);

impl Lock {
    fn take(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)?;
        // SAFETY: a valid descriptor owned by `file` for the call.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(file))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // SAFETY: as above; closing the file would release it too.
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

/// Which state folder of this Mac enrolled which phone: one small file per phone, named by a
/// digest of its hardware ID, in a folder of the user's own. It lets `tether lab enroll` refuse a
/// phone that another state folder holds. A claim whose folder no longer lists the phone does
/// not count.
#[derive(Debug, Clone)]
pub struct Claims {
    dir: PathBuf,
}

impl Claims {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// `LabPhoneClaims` in the build's support folder (`~/Library/Application Support/Tether`
    /// for the release, `Tether Debug` for the Debug build), so the two builds keep their own.
    pub fn default_location(identity: &crate::identity::AppIdentity) -> Option<Self> {
        let home = std::env::var_os("HOME")?;
        Some(Self::new(
            identity
                .support_folder(Path::new(&home))
                .join("LabPhoneClaims"),
        ))
    }

    fn file(&self, hardware: &str) -> PathBuf {
        self.dir
            .join(format!("{:016x}", fnv1a(hardware.as_bytes())))
    }

    /// The other state folder that enrolled `hardware`, if one does and still lists it.
    pub fn other_folder(&self, hardware: &str, mine: &Path) -> Option<PathBuf> {
        let text = fs::read_to_string(self.file(hardware)).ok()?;
        let folder = PathBuf::from(text.trim());
        if folder.as_os_str().is_empty() || same_folder(&folder, mine) {
            return None;
        }
        let listed = read_file(&folder.join(FILE_NAME))
            .ok()?
            .by_hardware(hardware)
            .is_some();
        listed.then_some(folder)
    }

    pub fn claim(&self, hardware: &str, mine: &Path) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700))?;
        let path = self.file(hardware);
        let folder = fs::canonicalize(mine).unwrap_or_else(|_| mine.to_owned());
        let temporary = path.with_extension(uuid::Uuid::new_v4().simple().to_string());
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        out.write_all(folder.to_string_lossy().as_bytes())?;
        fs::rename(&temporary, path)
    }

    /// Removes this folder's claim on `hardware`, and only this folder's.
    pub fn release(&self, hardware: &str, mine: &Path) {
        let path = self.file(hardware);
        if fs::read_to_string(&path).is_ok_and(|text| same_folder(Path::new(text.trim()), mine)) {
            let _ = fs::remove_file(path);
        }
    }
}

fn same_folder(a: &Path, b: &Path) -> bool {
    let a = fs::canonicalize(a).unwrap_or_else(|_| a.to_owned());
    let b = fs::canonicalize(b).unwrap_or_else(|_| b.to_owned());
    a == b
}

/// FNV-1a, 64 bits: stable across versions, so a claim file keeps its name.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn phone(id: &str, hardware: &str) -> Phone {
        Phone {
            id: id.into(),
            alias: new_alias(LabPlatform::Ios),
            platform: LabPlatform::Ios,
            hardware: hardware.into(),
            address: None,
            model: "iPhone 18".into(),
            os: "27.2".into(),
            form: Form::Phone,
            tags: vec![],
            network: false,
            apps: vec!["com.example.keep".into()],
            installed_at: BTreeMap::new(),
            wireless_debugging: false,
            automatic: false,
            enrolled_at: 1,
            checked_at: 1,
        }
    }

    #[test]
    fn the_file_is_private_and_a_failed_change_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = LabStore::new(dir.path());
        assert!(store.read().unwrap().phones.is_empty());
        store
            .update(|file| {
                file.phones.push(phone("A", "HW-A"));
                Ok::<_, io::Error>(())
            })
            .unwrap();
        let mode = fs::metadata(store.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let before = fs::read(store.path()).unwrap();
        let refused: Result<(), io::Error> = store.update(|file| {
            file.phones.clear();
            Err(io::Error::other("refused"))
        });
        assert!(refused.is_err());
        assert_eq!(fs::read(store.path()).unwrap(), before);
        assert!(!store.read().unwrap().folder.is_empty());
    }

    #[test]
    fn a_newer_file_with_unknown_fields_still_opens_and_a_damaged_one_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let store = LabStore::new(dir.path());
        fs::write(
            store.path(),
            r#"{"version":9,"folder":"f","later":true,"phones":[{"id":"A","alias":"lab-ios-1","platform":"ios","hardware":"H","model":"M","os":"27","form":"phone","enrolled_at":1,"future":1}]}"#,
        )
        .unwrap();
        let file = store.read().unwrap();
        assert_eq!(file.phones[0].alias, "lab-ios-1");
        // Written before the last enrollment was kept.
        assert_eq!(file.phones[0].checked_at, 0);
        fs::write(store.path(), "{").unwrap();
        let error = store.read().unwrap_err();
        assert!(error.to_string().contains("damaged"));
        assert!(error.to_string().contains("Stop tether serve"));
        assert!(!error.to_string().contains('/'));
        // An Android phone whose kept apps could not be told from others under their names.
        fs::write(
            store.path(),
            r#"{"phones":[{"id":"A","alias":"lab-android-1","platform":"android","hardware":"H","model":"M","os":"16","form":"phone","apps":["com.example.a"],"enrolled_at":1}]}"#,
        )
        .unwrap();
        assert!(store.read().is_err());
    }

    #[test]
    fn a_state_folder_others_can_write_to_is_refused() {
        let root = tempfile::tempdir().unwrap();
        for mode in [0o777, 0o770, 0o702] {
            let dir = root.path().join(format!("{mode:o}"));
            fs::create_dir(&dir).unwrap();
            fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).unwrap();
            let store = LabStore::new(&dir);
            let refused: Result<(), io::Error> = store.update(|file| {
                file.phones.push(phone("A", "HW-A"));
                Ok(())
            });
            assert!(refused.unwrap_err().to_string().contains("chmod 700"));
            assert!(!store.path().exists());
            match HostLock::take(&dir).unwrap_err() {
                HostLockError::Io(message) => assert!(message.contains("chmod 700")),
                held => panic!("{held:?}"),
            }
        }
    }

    #[test]
    fn the_list_and_each_phone_are_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let store = LabStore::new(dir.path());
        let over: Result<(), io::Error> = store.update(|file| {
            for n in 0..=MAX_PHONES {
                file.phones.push(phone(&format!("P{n}"), &format!("H{n}")));
            }
            Ok(())
        });
        assert!(over.is_err());
        assert!(!store.path().exists());
        let mut many = phone("A", "H");
        many.apps = (0..=MAX_APPS)
            .map(|n| format!("com.example.a{n}"))
            .collect();
        let over: Result<(), io::Error> = store.update(|file| {
            file.phones.push(many);
            Ok(())
        });
        assert!(over.is_err());
    }

    #[test]
    fn a_claim_from_another_folder_counts_only_while_that_folder_lists_the_phone() {
        let root = tempfile::tempdir().unwrap();
        let claims = Claims::new(root.path().join("claims"));
        let one = root.path().join("one");
        let two = root.path().join("two");
        fs::create_dir_all(&one).unwrap();
        fs::create_dir_all(&two).unwrap();
        claims.claim("HW", &one).unwrap();
        // The folder named in the claim does not list the phone (yet): it does not count.
        assert!(claims.other_folder("HW", &two).is_none());
        LabStore::new(&one)
            .update(|file| {
                file.phones.push(phone("A", "HW"));
                Ok::<_, io::Error>(())
            })
            .unwrap();
        assert!(claims.other_folder("HW", &two).is_some());
        assert!(claims.other_folder("HW", &one).is_none());
        // Only the owner's release removes the claim.
        claims.release("HW", &two);
        assert!(claims.other_folder("HW", &two).is_some());
        claims.release("HW", &one);
        assert!(claims.other_folder("HW", &two).is_none());
        // The claim file is named by a digest, never by the hardware ID.
        claims.claim("HW-SECRET", &one).unwrap();
        for entry in fs::read_dir(root.path().join("claims")).unwrap() {
            assert!(
                !entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains("SECRET")
            );
        }
    }

    #[test]
    fn a_new_state_folder_is_private() {
        let root = tempfile::tempdir().unwrap();
        let store = LabStore::new(root.path().join("new/state"));
        store
            .update(|file| {
                file.phones.push(phone("A", "HW-A"));
                Ok::<_, io::Error>(())
            })
            .unwrap();
        for dir in [root.path().join("new"), root.path().join("new/state")] {
            let mode = fs::metadata(dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700);
        }
    }

    #[test]
    fn one_host_at_a_time_holds_the_lab_of_a_state_folder() {
        let root = tempfile::tempdir().unwrap();
        assert!(!host_running(root.path()));
        let first = HostLock::take(root.path()).unwrap();
        // A second open file description conflicts as a second process would, and names the
        // process that holds the lab.
        assert_eq!(
            HostLock::take(root.path()).unwrap_err(),
            HostLockError::Held(Some(std::process::id()))
        );
        assert!(host_running(root.path()));
        assert!(
            HostLock::take(root.path())
                .unwrap_err()
                .to_string()
                .contains(&std::process::id().to_string())
        );
        // Another state folder has its own lab.
        let other = root.path().join("other");
        assert!(HostLock::take(&other).is_ok());
        drop(first);
        assert!(!host_running(root.path()));
        // Within one process the daemon and its hub link share the lock.
        let shared = host_lock(root.path()).unwrap();
        let again = host_lock(root.path()).unwrap();
        assert!(std::sync::Arc::ptr_eq(&shared, &again));
        assert!(host_running(root.path()));
        drop((shared, again));
        assert!(!host_running(root.path()));
    }

    #[test]
    fn debug_and_release_builds_keep_their_own_claims() {
        let release = Claims::default_location(&crate::identity::AppIdentity::release()).unwrap();
        let debug = Claims::default_location(&crate::identity::AppIdentity::resolving(Some(
            "dev.tether.Tether.debug",
        )))
        .unwrap();
        assert_ne!(release.dir, debug.dir);
        assert!(release.dir.ends_with("Tether/LabPhoneClaims"));
        assert!(debug.dir.ends_with("Tether Debug/LabPhoneClaims"));
    }

    #[test]
    fn aliases_say_nothing_about_the_phone() {
        let one = new_alias(LabPlatform::Ios);
        let two = new_alias(LabPlatform::Ios);
        assert!(one.starts_with("lab-ios-") && one.len() == 16);
        assert_ne!(one, two);
        assert!(new_alias(LabPlatform::Android).starts_with("lab-android-"));
    }
}

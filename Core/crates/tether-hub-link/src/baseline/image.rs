//! The sealed data of a prepared device, saved once and copied for every lease.
//!
//! A saved device is one private folder, `.tether-images/<name@version>`, with its record
//! (`image.json`), the list of its files (`files.json`) and the files themselves (`data`). It is
//! written under a temporary name on the same volume and published with one exclusive rename, so a
//! version is either complete or not there. After that nothing here opens anything in it for
//! writing. A copy is made file by file with `clonefile`, or on Linux with a reflink (`FICLONE`,
//! which Btrfs and XFS offer and ext4 does not). Both give the copy blocks of its own on the first
//! write; never a hard link. Where the volume cannot clone, the bytes are copied.
//!
//! The record names the digest of the list, and the pin (`name@version#digest`) covers the record,
//! so a copy is checked against what was sealed while it is made: every name, kind, size, mode
//! and modification time.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Component, Path};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use ring::digest::{SHA256, digest};
use rustix::fs::{
    AtFlags, CWD, Dir, FileType, FlockOperation, Mode, OFlags, RenameFlags, Stat, Timespec,
    Timestamps, fchmod, flock, fstat, fstatvfs, fsync, futimens, mkdirat, openat, readlinkat,
    renameat_with, statat, symlinkat, unlinkat,
};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};

use super::{
    Baseline, EXISTS, Held, IMAGE_FORMAT, INVALID, Kind, Locked, MAX_SIZE, MISSING, Platform,
    REMOVE, SAVE, hex, lock_names, nonce, private_dir, private_file, private_store, read_all,
    store, version,
};

const STORE: &str = ".tether-images";
const RECORD: &str = "image.json";
const FILES: &str = "files.json";
const DATA: &str = "data";
const SEALING: &str = ".sealing-";
const REMOVING: &str = ".removing-";
const LIST_LIMIT: u64 = 128 << 20;
const MOST_ENTRIES: usize = 500_000;
const DEEPEST: usize = 64;
/// Free disk that must remain after a full copy, as before any other new guest.
const FREE_FLOOR: u64 = 4 << 30;
/// Folders of the system a link in a guest may point to. They are the same for every copy and
/// nothing in a guest can write to them.
const SYSTEM: [&str; 3] = ["/System/", "/Library/Developer/", "/usr/"];

const CHANGED: &str = "This saved device no longer matches its record, so no copy was made. Save it \
     again as a new version.";
const LINK: &str = "The device holds a link that leaves it, which every copy would share.";
const SPECIAL: &str = "The device holds something that is not a file, a folder or a link.";
const FOREIGN: &str = "The device holds a file of another account.";
const TOO_MANY: &str = "The device holds more files than a saved device can have.";
const READ: &str = "Cannot read the device's files.";
const WRITE: &str = "Cannot write the copy of the device's files. Check the free disk space.";
const MOVED: &str = "The device's files changed while they were saved.";
const BACKING: &str = "A disk of the Android device refers to another file by its full path, which \
     every copy would share.";
pub const NO_ROOM: &str = "This volume cannot clone files, and it has too little free space for a full \
     copy of the saved device.";
const TAKEN: &str = "The place for the copy is already in use.";

/// What the record says about the sealed data. No app, account or path of the device is in it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Image {
    /// The ID the prepared device had. A copy never keeps it.
    pub source: String,
    /// The build of the iOS runtime, or the revision of the Android system image.
    pub build: String,
    /// The simulator service tier the device was prepared with, when it was not the full one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    /// Whether the guest became quiet before it was shut down.
    pub quiet: bool,
    pub files: u32,
    pub bytes: u64,
    /// Seconds since 1970.
    pub created_at: u64,
    /// The version of Tether that saved it.
    pub tether: String,
    /// The SHA-256 of `files.json`.
    pub list: String,
}

fn word(text: &str, longest: usize) -> bool {
    !text.is_empty()
        && text.len() <= longest
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.+".contains(&b))
}

impl Image {
    pub(super) fn valid(&self) -> bool {
        word(&self.source, 64)
            && word(&self.build, 64)
            && self.tier.as_deref().is_none_or(|tier| word(tier, 32))
            && word(&self.tether, 48)
            && self.files > 0
            && self.list.len() == 64
            && self.list.bytes().all(|b| b.is_ascii_hexdigit())
    }
}

/// What a caller knows about the device it seals.
#[derive(Clone, Debug)]
pub struct Facts {
    pub source: String,
    pub build: String,
    pub tier: Option<String>,
    pub quiet: bool,
    pub tether: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    /// Relative to `data`, with `/` between the parts.
    p: String,
    /// `f`, `d` or `l`.
    k: char,
    #[serde(default, skip_serializing_if = "is_zero")]
    s: u64,
    /// Modification time of a file in nanoseconds since 1970.
    #[serde(default, skip_serializing_if = "is_zero_i")]
    t: i64,
    /// Permission bits of a file or folder.
    #[serde(default, skip_serializing_if = "is_zero_u")]
    m: u32,
    /// Where a link points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    l: Option<String>,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}
fn is_zero_i(value: &i64) -> bool {
    *value == 0
}
fn is_zero_u(value: &u32) -> bool {
    *value == 0
}

/// How a copy went, for the person or program that waits for it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Copied {
    pub files: u32,
    pub bytes: u64,
    /// False when the volume could not clone and every byte was copied.
    pub cloned: bool,
    pub ms: u64,
    /// The entries created directly in the destination.
    pub names: Vec<String>,
}

fn images(root: &Path, create: bool) -> Result<Option<OwnedFd>, &'static str> {
    private_store(root, STORE, create)
}

/// The version's folder, private to this account, or nothing when there is no such version.
pub(super) fn folder(root: &Path, id: &str) -> Result<Option<OwnedFd>, &'static str> {
    version(id)?;
    let Some(dir) = images(root, false)? else {
        return Ok(None);
    };
    match private_dir(&dir, Path::new(id)) {
        Ok(fd) => Ok(Some(fd)),
        Err(Errno::NOENT) => Ok(None),
        Err(_) => Err(INVALID),
    }
}

pub(super) fn exists(root: &Path, id: &str) -> Result<bool, &'static str> {
    Ok(folder(root, id)?.is_some())
}

fn read_record(dir: &OwnedFd, id: &str) -> Result<Baseline, &'static str> {
    let file = private_file(dir, RECORD).map_err(|_| INVALID)?;
    Baseline::parse(read_all(file, MAX_SIZE).ok_or(INVALID)?, id, Kind::Image)
}

pub(super) fn load(root: &Path, id: &str) -> Result<Option<Baseline>, &'static str> {
    folder(root, id)?
        .map(|dir| read_record(&dir, id))
        .transpose()
}

pub(super) fn list(root: &Path) -> Result<Vec<Baseline>, &'static str> {
    let Some(dir) = images(root, false)? else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for name in names(&dir).map_err(|_| INVALID)? {
        // A save or removal under way, or one that was killed. No version starts with a dot.
        if name.starts_with('.') {
            continue;
        }
        version(&name).map_err(|_| INVALID)?;
        // Another process may remove a version while this one lists them.
        match private_dir(&dir, Path::new(&name)) {
            Ok(folder) => found.push(read_record(&folder, &name)?),
            Err(Errno::NOENT) => {}
            Err(_) => return Err(INVALID),
        }
    }
    Ok(found)
}

/// The names in a folder, sorted, without `.` and `..`. A name that is not text is an error.
fn names(dir: &OwnedFd) -> Result<Vec<String>, Errno> {
    let mut found = Vec::new();
    for entry in Dir::read_from(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_str().map_err(|_| Errno::ILSEQ)?;
        if name != "." && name != ".." {
            found.push(name.to_owned());
        }
        if found.len() > MOST_ENTRIES {
            return Err(Errno::OVERFLOW);
        }
    }
    found.sort_unstable();
    Ok(found)
}

// The types of these fields differ between macOS and Linux.
#[allow(clippy::unnecessary_cast)]
fn modified(info: &Stat) -> i64 {
    (info.st_mtime as i64)
        .saturating_mul(1_000_000_000)
        .saturating_add(info.st_mtime_nsec as i64)
}

#[allow(clippy::useless_conversion)]
fn permissions(info: &Stat) -> u32 {
    u32::from(Mode::from_raw_mode(info.st_mode).bits() & 0o777)
}

/// Where a relative link in folder `within` (relative to the device) leads, if it stays inside.
fn stays_inside(within: &str, target: &str) -> bool {
    let mut depth = within.split('/').filter(|part| !part.is_empty()).count();
    for part in Path::new(target).components() {
        match part {
            Component::ParentDir if depth == 0 => return false,
            Component::ParentDir => depth -= 1,
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    true
}

/// The link as it is sealed: one inside the device stays or becomes relative, one to the system
/// stays, and any other is refused.
fn sealed_link(within: &str, target: &str, roots: &[String]) -> Result<String, &'static str> {
    if !target.starts_with('/') {
        return if stays_inside(within, target) {
            Ok(target.to_owned())
        } else {
            Err(LINK)
        };
    }
    for root in roots {
        let Some(rest) = target.strip_prefix(root.as_str()) else {
            continue;
        };
        if !rest.is_empty() && !rest.starts_with('/') {
            continue;
        }
        let ups = within.split('/').filter(|part| !part.is_empty()).count();
        let mut relative = "../".repeat(ups);
        relative.push_str(rest.trim_start_matches('/'));
        if relative.is_empty() {
            relative.push('.');
        }
        return if stays_inside(within, &relative) {
            Ok(relative)
        } else {
            Err(LINK)
        };
    }
    let clean = Path::new(target)
        .components()
        .all(|part| !matches!(part, Component::ParentDir));
    if clean && SYSTEM.iter().any(|folder| target.starts_with(folder)) {
        Ok(target.to_owned())
    } else {
        Err(LINK)
    }
}

/// What the walk copies and what it checks against.
struct Copier<'a> {
    /// Set when the source is already sealed: every entry must be the next one of this list.
    expected: Option<&'a [Entry]>,
    platform: Platform,
    /// The absolute paths under which the source knows itself.
    roots: Vec<String>,
    clone: bool,
    /// Bytes a full copy needs, when they are known before it starts.
    needs: u64,
    entries: Vec<Entry>,
    top: Vec<String>,
}

impl Copier<'_> {
    /// Files at the top of an Android device that the emulator writes afresh at each start, that
    /// belong to one run, or that a copy gets anew.
    fn skips(&self, prefix: &str, name: &str) -> bool {
        self.expected.is_none()
            && self.platform == Platform::Android
            && prefix.is_empty()
            && (matches!(
                name,
                "snapshots"
                    | "config.ini"
                    | "hardware-qemu.ini"
                    | "emu-launch-params.txt"
                    | "read-snapshot.txt"
            ) || name.ends_with(".lock")
                || name.starts_with('.'))
    }

    // CoreSimulator links to the host logs for this simulator. Leave that link out of
    // the image so a new simulator can use its own logs. Never follow the link.
    fn simulator_logs(&self, path: &str, target: &str) -> bool {
        let target = Path::new(target);
        self.expected.is_none()
            && self.platform == Platform::Ios
            && path == "data/Library/Logs"
            && target.is_absolute()
            && !target.components().any(|part| part == Component::ParentDir)
            && self.roots.iter().any(|root| {
                Path::new(root).file_name().is_some_and(|id| {
                    target.ends_with(Path::new("Library/Logs/CoreSimulator").join(id))
                })
            })
    }

    fn keep(&mut self, entry: Entry) -> Result<(), &'static str> {
        if self.entries.len() >= MOST_ENTRIES {
            return Err(TOO_MANY);
        }
        if let Some(expected) = self.expected
            && expected.get(self.entries.len()) != Some(&entry)
        {
            return Err(CHANGED);
        }
        self.entries.push(entry);
        Ok(())
    }

    fn walk(
        &mut self,
        from: &OwnedFd,
        to: &OwnedFd,
        prefix: &str,
        depth: usize,
    ) -> Result<(), &'static str> {
        if depth > DEEPEST {
            return Err(TOO_MANY);
        }
        for name in names(from).map_err(|_| READ)? {
            if self.skips(prefix, &name) {
                continue;
            }
            let info = statat(from, &name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| READ)?;
            if info.st_uid != rustix::process::geteuid().as_raw() {
                return Err(FOREIGN);
            }
            let path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            let mut entry = Entry {
                p: path.clone(),
                k: 'f',
                s: 0,
                t: 0,
                m: permissions(&info),
                l: None,
            };
            match FileType::from_raw_mode(info.st_mode) {
                FileType::Directory => {
                    entry.k = 'd';
                    self.keep(entry)?;
                    self.folder(from, to, &name, &path, permissions(&info), depth)?;
                }
                FileType::RegularFile => {
                    entry.s = info.st_size as u64;
                    entry.t = modified(&info);
                    if self.expected.is_some() && info.st_nlink != 1 {
                        return Err(CHANGED);
                    }
                    self.keep(entry)?;
                    self.file(from, to, &name, &info, prefix.is_empty())?;
                }
                FileType::Symlink => {
                    let target = readlinkat(from, &name, Vec::new()).map_err(|_| READ)?;
                    let target = target.to_str().map_err(|_| LINK)?;
                    if self.simulator_logs(&path, target) {
                        continue;
                    }
                    let sealed = sealed_link(prefix, target, &self.roots)?;
                    entry.k = 'l';
                    entry.m = 0;
                    entry.l = Some(sealed.clone());
                    self.keep(entry)?;
                    symlinkat(&sealed, to, &name).map_err(taken)?;
                }
                // The end of a connection to a process that no longer runs. It holds nothing.
                FileType::Socket | FileType::Fifo if self.expected.is_none() => continue,
                _ => return Err(SPECIAL),
            }
            if prefix.is_empty() {
                self.top.push(name);
            }
        }
        Ok(())
    }

    fn folder(
        &mut self,
        from: &OwnedFd,
        to: &OwnedFd,
        name: &str,
        path: &str,
        mode: u32,
        depth: usize,
    ) -> Result<(), &'static str> {
        let source = open_dir(from, name).map_err(|_| READ)?;
        mkdirat(to, name, Mode::RWXU).map_err(taken)?;
        let copy = open_dir(to, name).map_err(|_| WRITE)?;
        self.walk(&source, &copy, path, depth + 1)?;
        copy_attributes(&source, &copy)?;
        // Last, so that a folder its owner may not write to can still be filled.
        fchmod(&copy, Mode::from_raw_mode(mode as _)).map_err(|_| WRITE)
    }

    fn file(
        &mut self,
        from: &OwnedFd,
        to: &OwnedFd,
        name: &str,
        info: &Stat,
        top: bool,
    ) -> Result<(), &'static str> {
        let source = openat(
            from,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| READ)?;
        let same = |other: &Stat| {
            other.st_dev == info.st_dev
                && other.st_ino == info.st_ino
                && other.st_size == info.st_size
                && modified(other) == modified(info)
        };
        if !same(&fstat(&source).map_err(|_| READ)?) {
            return Err(MOVED);
        }
        if top && self.platform == Platform::Android && shares_a_disk(&source, name)? {
            return Err(BACKING);
        }
        if self.clone {
            match clone_file(&source, to, name, info) {
                Ok(()) => {}
                Err(Errno::EXIST) => return Err(TAKEN),
                Err(Errno::NOTSUP | Errno::XDEV | Errno::NOTTY | Errno::NOSYS) => {
                    self.clone = false;
                }
                Err(_) => return Err(WRITE),
            }
        }
        if !self.clone {
            self.has_room(to, info.st_size as u64)?;
            copy_file(&source, to, name, info)?;
        }
        // The source was not written to in the meantime, and the copy is a file of its own.
        let copy = statat(to, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| WRITE)?;
        if !same(&fstat(&source).map_err(|_| READ)?) {
            return Err(MOVED);
        }
        if copy.st_size != info.st_size
            || copy.st_nlink != 1
            || (copy.st_dev, copy.st_ino) == (info.st_dev, info.st_ino)
        {
            return Err(WRITE);
        }
        Ok(())
    }

    /// Asked before every full copy of a file: other work on this Mac fills the same disk.
    fn has_room(&mut self, to: &OwnedFd, size: u64) -> Result<(), &'static str> {
        let disk = fstatvfs(to).map_err(|_| WRITE)?;
        let free = disk.f_bavail.saturating_mul(disk.f_frsize);
        let needs = std::mem::take(&mut self.needs).max(size);
        if free < needs.saturating_add(FREE_FLOOR) {
            return Err(NO_ROOM);
        }
        Ok(())
    }
}

fn taken(error: Errno) -> &'static str {
    if error == Errno::EXIST { TAKEN } else { WRITE }
}

fn open_dir(parent: impl AsFd, name: &str) -> Result<OwnedFd, Errno> {
    openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
}

#[cfg(target_os = "macos")]
fn clone_file(source: &OwnedFd, to: &OwnedFd, name: &str, _: &Stat) -> Result<(), Errno> {
    rustix::fs::fclonefileat(source, to, name, rustix::fs::CloneFlags::NOOWNERCOPY)
}

/// A reflink. It fills a file that exists, so an empty one is made first and taken away again
/// when the volume cannot do it, which leaves the name free for a full copy.
#[cfg(target_os = "linux")]
fn clone_file(source: &OwnedFd, to: &OwnedFd, name: &str, info: &Stat) -> Result<(), Errno> {
    let copy = new_file(to, name)?;
    let made = rustix::fs::ioctl_ficlone(&copy, source).and_then(|()| same_mode(&copy, info));
    made.map_err(|error| {
        let _ = rustix::fs::unlinkat(to, name, AtFlags::empty());
        // What a volume that has no reflinks, or not for this file, may say.
        if error == Errno::INVAL || error == Errno::PERM {
            Errno::NOTSUP
        } else {
            error
        }
    })
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn clone_file(_: &OwnedFd, _: &OwnedFd, _: &str, _: &Stat) -> Result<(), Errno> {
    Err(Errno::NOTSUP)
}

fn new_file(to: &OwnedFd, name: &str) -> Result<OwnedFd, Errno> {
    openat(
        to,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
}

/// Gives a copy the permissions and the time of the file it was made from.
fn same_mode(copy: &OwnedFd, info: &Stat) -> Result<(), Errno> {
    fchmod(copy, Mode::from_raw_mode(info.st_mode))?;
    let time = Timespec {
        tv_sec: info.st_mtime as _,
        tv_nsec: info.st_mtime_nsec as _,
    };
    futimens(
        copy,
        &Timestamps {
            last_access: time,
            last_modification: time,
        },
    )
}

fn copy_file(source: &OwnedFd, to: &OwnedFd, name: &str, info: &Stat) -> Result<(), &'static str> {
    let copy = new_file(to, name).map_err(taken)?;
    let mut reader = File::from(source.try_clone().map_err(|_| READ)?);
    let mut writer = File::from(copy);
    reader.seek(SeekFrom::Start(0)).map_err(|_| READ)?;
    std::io::copy(&mut reader, &mut writer).map_err(|_| WRITE)?;
    let copy = OwnedFd::from(writer);
    copy_attributes(source, &copy)?;
    same_mode(&copy, info).map_err(|_| WRITE)
}

/// Copies extended attributes, which `clonefile` takes along for files but a new folder lacks.
#[cfg(target_os = "macos")]
fn copy_attributes(from: &OwnedFd, to: &OwnedFd) -> Result<(), &'static str> {
    use rustix::fs::{XattrFlags, fgetxattr, fgetxattr_query, flistxattr, fsetxattr};
    let mut list = vec![0u8; 64 << 10];
    let length = match flistxattr(from, &mut list[..]) {
        Ok(length) => length,
        Err(Errno::NOTSUP) => return Ok(()),
        Err(_) => return Err(READ),
    };
    for name in list[..length].split(|b| *b == 0).filter(|n| !n.is_empty()) {
        // macOS writes this one itself and lets no program set it.
        if name == b"com.apple.provenance" {
            continue;
        }
        let size = fgetxattr_query(from, name).map_err(|_| READ)?;
        if size > 16 << 20 {
            return Err(READ);
        }
        let mut value = vec![0u8; size.max(1)];
        if fgetxattr(from, name, &mut value[..]).map_err(|_| READ)? != size {
            return Err(READ);
        }
        fsetxattr(to, name, &value[..size], XattrFlags::empty()).map_err(|_| WRITE)?;
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn copy_attributes(_: &OwnedFd, _: &OwnedFd) -> Result<(), &'static str> {
    Ok(())
}

/// True when a qcow2 disk reads its unchanged blocks from anything but a file beside it.
fn shares_a_disk(file: &OwnedFd, name: &str) -> Result<bool, &'static str> {
    if !name.ends_with(".qcow2") {
        return Ok(false);
    }
    let mut file = File::from(file.try_clone().map_err(|_| READ)?);
    let mut header = [0u8; 20];
    file.seek(SeekFrom::Start(0)).map_err(|_| READ)?;
    if file.read_exact(&mut header).is_err() || header[..4] != *b"QFI\xfb" {
        return Ok(false);
    }
    let offset = u64::from_be_bytes(header[8..16].try_into().expect("eight bytes"));
    let length = u32::from_be_bytes(header[16..20].try_into().expect("four bytes"));
    if offset == 0 || length == 0 {
        return Ok(false);
    }
    if length > 1023 {
        return Ok(true);
    }
    let mut backing = vec![0u8; length as usize];
    file.seek(SeekFrom::Start(offset)).map_err(|_| READ)?;
    file.read_exact(&mut backing).map_err(|_| READ)?;
    Ok(backing.contains(&b'/') || backing == b"..")
}

/// Removes a folder and everything in it, from an open parent and without following a link.
fn remove_tree(parent: impl AsFd, name: &str, depth: usize) -> Result<(), Errno> {
    let info = match statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(info) => info,
        Err(Errno::NOENT) => return Ok(()),
        Err(error) => return Err(error),
    };
    if FileType::from_raw_mode(info.st_mode) != FileType::Directory {
        return unlinkat(&parent, name, AtFlags::empty());
    }
    if depth > DEEPEST + 4 {
        return Err(Errno::OVERFLOW);
    }
    let dir = open_dir(&parent, name)?;
    if permissions(&info) & 0o700 != 0o700 {
        fchmod(&dir, Mode::RWXU)?;
    }
    for entry in names(&dir)? {
        remove_tree(&dir, &entry, depth + 1)?;
    }
    unlinkat(&parent, name, AtFlags::REMOVEDIR)
}

/// The paths a guest may use for its own folder in an absolute link.
fn own_paths(path: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for path in [Some(path.to_owned()), std::fs::canonicalize(path).ok()]
        .into_iter()
        .flatten()
    {
        if let Some(text) = path.to_str() {
            let text = text.trim_end_matches('/').to_owned();
            if let Some(short) = text.strip_prefix("/private") {
                found.push(short.to_owned());
            }
            found.push(text);
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

/// Where a save has got to. Tests make it fail, or change something, between two of them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    Copied,
    Written,
    Publishing,
}

/// Seals the files of the stopped device in `device` as the saved device `id`. `like` is the
/// baseline it was prepared from: device type, runtime and hardware stay the same. The device is
/// only read. On any error there is no such version, and what was written is removed again.
pub fn seal(
    root: &Path,
    id: &str,
    like: &Baseline,
    device: &Path,
    facts: Facts,
) -> Result<Baseline, &'static str> {
    seal_with(root, id, like, device, facts, true, &mut |_| Ok(()))
}

pub fn seal_with(
    root: &Path,
    id: &str,
    like: &Baseline,
    device: &Path,
    facts: Facts,
    clone: bool,
    step: &mut dyn FnMut(Step) -> Result<(), &'static str>,
) -> Result<Baseline, &'static str> {
    version(id)?;
    if Baseline::load(root, id).err() != Some(MISSING) {
        return Err(EXISTS);
    }
    let images = images(root, true)?.ok_or(SAVE)?;
    sweep(&images);
    let source = open_dir(CWD, device.to_str().ok_or(READ)?).map_err(|_| READ)?;
    let temp = format!("{SEALING}{}", nonce());
    mkdirat(&images, &temp, Mode::RWXU).map_err(|_| SAVE)?;
    let result = (|| {
        let folder = private_dir(&images, Path::new(&temp)).map_err(|_| SAVE)?;
        // Held until this returns, so nobody takes the folder for one a killed save left.
        flock(&folder, FlockOperation::NonBlockingLockExclusive).map_err(|_| SAVE)?;
        let folder = Locked(folder);
        mkdirat(&folder.0, DATA, Mode::RWXU).map_err(|_| SAVE)?;
        let data = private_dir(&folder.0, Path::new(DATA)).map_err(|_| SAVE)?;
        let mut copier = Copier {
            expected: None,
            platform: like.platform(),
            roots: own_paths(device),
            clone,
            needs: 0,
            entries: Vec::new(),
            top: Vec::new(),
        };
        copier.walk(&source, &data, "", 0)?;
        step(Step::Copied)?;
        let entries = copier.entries;
        let files = entries.iter().filter(|entry| entry.k == 'f').count();
        let list = serde_json::to_vec(&entries).map_err(|_| SAVE)?;
        if list.len() as u64 > LIST_LIMIT {
            return Err(TOO_MANY);
        }
        let mut baseline = like.clone();
        baseline.format = IMAGE_FORMAT;
        baseline.id = id.to_owned();
        baseline.image = Some(Image {
            source: facts.source,
            build: facts.build,
            tier: facts.tier,
            quiet: facts.quiet,
            files: u32::try_from(files).map_err(|_| TOO_MANY)?,
            bytes: entries.iter().map(|entry| entry.s).sum(),
            created_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_secs()),
            tether: facts.tether,
            list: hex(digest(&SHA256, &list).as_ref()),
        });
        let record = baseline.bytes();
        if !baseline.valid(id, Kind::Image) || record.len() as u64 > MAX_SIZE {
            return Err(SAVE);
        }
        write_new(&folder.0, FILES, &list)?;
        // The clones share the prepared guest's blocks, which may still wait to be written.
        rustix::fs::sync();
        write_new(&folder.0, RECORD, &record)?;
        fsync(&data).map_err(|_| SAVE)?;
        fsync(&folder.0).map_err(|_| SAVE)?;
        step(Step::Written)?;
        let recipes = store(root, true)?.ok_or(SAVE)?;
        let _lock = lock_names(&recipes)?;
        if private_file(&recipes, &format!("{id}.json")).err() != Some(Errno::NOENT) {
            return Err(EXISTS);
        }
        step(Step::Publishing)?;
        renameat_with(&images, &temp, &images, id, RenameFlags::NOREPLACE)
            .map_err(|error| if error == Errno::EXIST { EXISTS } else { SAVE })?;
        let _ = fsync(&images);
        Ok(baseline)
    })();
    if result.is_err() {
        let _ = remove_tree(&images, &temp, 0);
    }
    result
}

fn write_new(dir: &OwnedFd, name: &str, bytes: &[u8]) -> Result<(), &'static str> {
    let fd = openat(
        dir,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .map_err(|_| SAVE)?;
    let mut file = File::from(fd);
    file.write_all(bytes).map_err(|_| SAVE)?;
    file.sync_all().map_err(|_| SAVE)
}

/// Removes what a killed save or removal left: folders under names only this module gives, that
/// no process holds.
fn sweep(images: &OwnedFd) {
    for name in names(images).unwrap_or_default() {
        if !name.starts_with(SEALING) && !name.starts_with(REMOVING) {
            continue;
        }
        if let Ok(folder) = private_dir(images, Path::new(&name))
            && flock(&folder, FlockOperation::NonBlockingLockExclusive).is_ok()
        {
            let _ = remove_tree(images, &name, 0);
        }
    }
}

/// Removes what killed saves and removals left in the pool, now and not at the next save.
pub fn sweep_unfinished(root: &Path) {
    if let Ok(Some(images)) = images(root, false) {
        sweep(&images);
    }
}

/// Removes the version's folder that `lock` holds exclusively. It leaves the list of versions
/// with one rename before anything in it is deleted.
pub(super) fn delete(root: &Path, id: &str, lock: &OwnedFd) -> Result<(), &'static str> {
    let images = images(root, false)?.ok_or(MISSING)?;
    let held = fstat(lock).map_err(|_| REMOVE)?;
    let now = statat(&images, id, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| MISSING)?;
    if (held.st_dev, held.st_ino) != (now.st_dev, now.st_ino) {
        return Err(REMOVE);
    }
    let gone = format!("{REMOVING}{}", nonce());
    renameat_with(&images, id, &images, &gone, RenameFlags::NOREPLACE).map_err(|_| REMOVE)?;
    remove_tree(&images, &gone, 0)
        .map_err(|_| "The version is gone, but some of its files could not be deleted yet. The next save or removal in this pool tries again.")
}

impl Held {
    fn sealed(&self) -> Result<(OwnedFd, Vec<Entry>), &'static str> {
        let image = self.baseline.image().ok_or(INVALID)?;
        let folder = folder(&self.root, self.baseline.id())?.ok_or(MISSING)?;
        // The record again, from the folder that is about to be read.
        if read_record(&folder, self.baseline.id())?.pin() != self.baseline.pin() {
            return Err(CHANGED);
        }
        let mut found = names(&folder).map_err(|_| INVALID)?;
        found.retain(|name| name != ".DS_Store");
        if found != [DATA, FILES, RECORD] {
            return Err(CHANGED);
        }
        let list = private_file(&folder, FILES).map_err(|_| INVALID)?;
        let list = read_all(list, LIST_LIMIT).ok_or(INVALID)?;
        if hex(digest(&SHA256, &list).as_ref()) != image.list {
            return Err(CHANGED);
        }
        let entries = serde_json::from_slice::<Vec<Entry>>(&list).map_err(|_| INVALID)?;
        let data = private_dir(&folder, Path::new(DATA)).map_err(|_| CHANGED)?;
        Ok((data, entries))
    }

    /// Copies the saved device's files into `to`, which must be a private folder that does not
    /// hold any of them yet. With `create`, `to` itself is new. Nothing of the saved device is
    /// opened for writing. On an error, what was copied is removed again.
    pub fn copy_to(&self, to: &Path, create: bool) -> Result<Copied, &'static str> {
        self.copy_with(to, create, true)
    }

    pub fn copy_with(&self, to: &Path, create: bool, clone: bool) -> Result<Copied, &'static str> {
        let began = Instant::now();
        let (data, expected) = self.sealed()?;
        let parent = to.parent().ok_or(WRITE)?;
        let name = to.file_name().and_then(|name| name.to_str()).ok_or(WRITE)?;
        let parent = private_dir(CWD, parent).map_err(|_| WRITE)?;
        if create {
            mkdirat(&parent, name, Mode::RWXU).map_err(taken)?;
        }
        let target = open_dir(&parent, name).map_err(|_| WRITE)?;
        let bytes = expected.iter().map(|entry| entry.s).sum();
        let mut copier = Copier {
            expected: Some(&expected),
            platform: self.baseline.platform(),
            roots: Vec::new(),
            clone,
            needs: bytes,
            entries: Vec::with_capacity(expected.len()),
            top: Vec::new(),
        };
        let mut result = copier.walk(&data, &target, "", 0);
        if result.is_ok() && copier.entries.len() != expected.len() {
            result = Err(CHANGED);
        }
        if let Err(error) = result {
            if create {
                let _ = remove_tree(&parent, name, 0);
            } else {
                // Exactly the entries this copy made: the last of them may be half done.
                let done = copier.entries.last().map(|entry| entry.p.clone());
                let last = done.and_then(|path| path.split('/').next().map(str::to_owned));
                let made = copier.top.iter().cloned().chain(
                    last.filter(|_| error != TAKEN)
                        .filter(|last| !copier.top.contains(last)),
                );
                for name in made {
                    let _ = remove_tree(&target, &name, 0);
                }
            }
            return Err(error);
        }
        Ok(Copied {
            files: self.baseline.image().map_or(0, |image| image.files),
            bytes,
            cloned: copier.clone,
            ms: u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX),
            names: copier.top,
        })
    }

    /// Checks every file of the saved device against its list without copying anything.
    pub fn verify(&self) -> Result<(), &'static str> {
        let (data, expected) = self.sealed()?;
        let mut position = 0;
        check(&data, "", 0, &expected, &mut position)?;
        if position == expected.len() {
            Ok(())
        } else {
            Err(CHANGED)
        }
    }
}

fn check(
    dir: &OwnedFd,
    prefix: &str,
    depth: usize,
    expected: &[Entry],
    position: &mut usize,
) -> Result<(), &'static str> {
    if depth > DEEPEST {
        return Err(CHANGED);
    }
    for name in names(dir).map_err(|_| READ)? {
        let info = statat(dir, &name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| READ)?;
        let entry = expected.get(*position).ok_or(CHANGED)?;
        *position += 1;
        let path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let same = entry.p == path
            && info.st_uid == rustix::process::geteuid().as_raw()
            && match FileType::from_raw_mode(info.st_mode) {
                FileType::Directory => entry.k == 'd' && entry.m == permissions(&info),
                FileType::RegularFile => {
                    entry.k == 'f'
                        && entry.s == info.st_size as u64
                        && entry.t == modified(&info)
                        && entry.m == permissions(&info)
                        && info.st_nlink == 1
                }
                FileType::Symlink => {
                    entry.k == 'l'
                        && readlinkat(dir, &name, Vec::new())
                            .ok()
                            .and_then(|target| target.into_string().ok())
                            == entry.l
                }
                _ => false,
            };
        if !same {
            return Err(CHANGED);
        }
        if entry.k == 'd' {
            let folder = open_dir(dir, &name).map_err(|_| READ)?;
            check(&folder, &path, depth + 1, expected, position)?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "image_tests.rs"]
mod tests;

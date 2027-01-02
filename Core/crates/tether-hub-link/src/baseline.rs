//! Pool-local, versioned baselines for disposable devices. A recipe names a device type and a
//! catalog image; every start makes a fresh guest from it. A saved device ([`image`]) also holds
//! the sealed data of one prepared guest; every start makes a copy of it. Nothing here reads a
//! running device or starts a provider.

pub mod auto;
pub mod image;
pub mod installed;
pub mod kinds;
pub mod removal;
pub mod report;
pub mod save;

use ring::digest::{SHA256, digest};
use rustix::fs::{
    AtFlags, CWD, Dir, FileType, FlockOperation, Mode, OFlags, RenameFlags, flock, fstat, mkdirat,
    openat, renameat, renameat_with, unlinkat,
};
use rustix::io::Errno;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::path::Path;

use crate::protocol::valid_catalog_image;
pub use image::Image;

const STORE: &str = ".tether-baselines";
const BAD_POOL: &str = "Use an absolute path to a private worker pool with private numbered slots.";
const BAD_ID: &str = "Use a lowercase baseline name and a positive version, for example phone@1.";
const BAD_DEVICE: &str = "Choose a supported device type and an exact catalog image.";
/// What the image of an Android baseline begins with when it is a container image.
const CONTAINER: &str = "container/";
const INVALID: &str = "Cannot read this private baseline. Check ownership, format and permissions.";
pub const MISSING: &str = "No such baseline version in this pool.";
const SAVE: &str = "Could not save a complete baseline. Check the local pool before trying again.";
const MAX_SIZE: u64 = 2048;
pub const EXISTS: &str = "This version already exists. Choose a new version.";

pub fn private_dir(parent: impl AsFd, path: &Path) -> rustix::io::Result<OwnedFd> {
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

fn pool(root: &Path) -> Result<OwnedFd, &'static str> {
    if !root.is_absolute() {
        return Err(BAD_POOL);
    }
    let pool = private_dir(CWD, root).map_err(|_| BAD_POOL)?;
    let mut found = false;
    for index in 1..=16 {
        match private_dir(&pool, Path::new(&index.to_string())) {
            Ok(_) => found = true,
            Err(Errno::NOENT) => {}
            Err(_) => return Err(BAD_POOL),
        }
    }
    if !found {
        return Err(BAD_POOL);
    }
    Ok(pool)
}

/// Opens one of the pool's private stores, creating it first with `create`.
fn private_store(root: &Path, name: &str, create: bool) -> Result<Option<OwnedFd>, &'static str> {
    let pool = pool(root)?;
    if create {
        match mkdirat(&pool, name, Mode::RWXU) {
            Ok(()) | Err(Errno::EXIST) => (),
            Err(_) => return Err(SAVE),
        }
    }
    match private_dir(&pool, Path::new(name)) {
        Ok(fd) => Ok(Some(fd)),
        Err(Errno::NOENT) if !create => Ok(None),
        Err(_) => Err(INVALID),
    }
}

fn store(root: &Path, create: bool) -> Result<Option<OwnedFd>, &'static str> {
    private_store(root, STORE, create)
}

/// Splits `name@version` and refuses anything else, so an id is safe as a file name.
pub fn version(id: &str) -> Result<(&str, u32), &'static str> {
    let (name, raw) = id.split_once('@').ok_or(BAD_ID)?;
    let number = raw.parse::<u32>().map_err(|_| BAD_ID)?;
    if number == 0
        || number.to_string() != raw
        || name.len() > 48
        || !name.starts_with(|c: char| c.is_ascii_lowercase())
        || name.ends_with('-')
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    {
        return Err(BAD_ID);
    }
    Ok((name, number))
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Android,
    Ios,
}

/// Only reproducible provider inputs. Reject unknown fields, even from disk.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Baseline {
    format: u8,
    id: String,
    platform: Platform,
    spec: String,
    /// Optional Android hardware. Absent fields are not written, so a recipe without them keeps
    /// the bytes, and the pin, it had before these fields existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cores: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    memory_mb: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gpu: Option<String>,
    /// Set for a saved device: what was sealed and how to check it. A version of Tether from
    /// before saved devices refuses this field and `format` 2, so it can never take a saved
    /// device for a recipe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image: Option<Image>,
}

/// `registry.example.com/android@sha256:<digest>`. A tag alone could name another image tomorrow.
fn valid_container(image: &str) -> bool {
    let Some((name, digest)) = image.split_once("@sha256:") else {
        return false;
    };
    let plain = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-/:".contains(&c);
    name.len() <= 255
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name.bytes().all(plain)
        && digest.len() == 64
        && digest
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// A version is identified by the whole digest of its baseline record.
pub fn valid_digest(digest: &str) -> bool {
    digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Whether a baseline is a recipe or the sealed data of a prepared device.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Recipe,
    Image,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Recipe => "recipe",
            Self::Image => "image",
        }
    }
}

const RECIPE_FORMAT: u8 = 1;
const IMAGE_FORMAT: u8 = 2;

/// Hardware an Android recipe may ask for. The ranges are the emulator's; whether this Mac can
/// give that much is checked where the recipe is saved and again where the emulator is made.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Hardware {
    pub cores: Option<u8>,
    pub memory_mb: Option<u32>,
    pub gpu: Option<String>,
}

pub const CORES: std::ops::RangeInclusive<u8> = 1..=16;
pub const MEMORY_MB: std::ops::RangeInclusive<u32> = 512..=65_536;
pub const GPU_MODES: [&str; 3] = ["auto", "host", "swiftshader_indirect"];
const BAD_HARDWARE: &str = "Hardware applies to Android recipes only: 1 to 16 cores, 512 to 65536 MB \
     of memory, and a GPU mode of auto, host or swiftshader_indirect.";

impl Hardware {
    fn is_empty(&self) -> bool {
        self.cores.is_none() && self.memory_mb.is_none() && self.gpu.is_none()
    }

    fn valid(&self) -> bool {
        self.cores.is_none_or(|n| CORES.contains(&n))
            && self.memory_mb.is_none_or(|n| MEMORY_MB.contains(&n))
            && self
                .gpu
                .as_deref()
                .is_none_or(|mode| GPU_MODES.contains(&mode))
    }

    /// The daemon's `--fleet-emulator-hardware` value, for example `cores=4,memory=4096`.
    pub fn argument(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(n) = self.cores {
            parts.push(format!("cores={n}"));
        }
        if let Some(n) = self.memory_mb {
            parts.push(format!("memory={n}"));
        }
        if let Some(mode) = &self.gpu {
            parts.push(format!("gpu={mode}"));
        }
        (!parts.is_empty()).then(|| parts.join(","))
    }
}

impl Baseline {
    pub fn hardware(&self) -> Hardware {
        Hardware {
            cores: self.cores,
            memory_mb: self.memory_mb,
            gpu: self.gpu.clone(),
        }
    }

    fn valid_hardware(&self) -> bool {
        let hardware = self.hardware();
        hardware.is_empty() || (self.platform == Platform::Android && hardware.valid())
    }

    fn valid_spec(&self) -> bool {
        let Some((model, image)) = self.spec.split_once('@') else {
            return false;
        };
        match self.platform {
            Platform::Android => {
                if !matches!(
                    model,
                    "phone"
                        | "phone-live"
                        | "pixel-9"
                        | "small-phone"
                        | "tablet"
                        | "foldable-pixel"
                        | "foldable-book"
                        | "foldable-flip"
                ) {
                    return false;
                }
                if let Some(container) = image.strip_prefix(CONTAINER) {
                    return model != "phone-live" && valid_container(container);
                }
                let Some(image) = image
                    .strip_prefix("system-images/")
                    .and_then(|s| s.strip_suffix('/'))
                else {
                    return false;
                };
                !image.contains('.')
                    && valid_catalog_image("emulator", "android", &image.replace('/', "."))
            }
            Platform::Ios => {
                let Some(model) = model.strip_prefix("com.apple.CoreSimulator.SimDeviceType.")
                else {
                    return false;
                };
                (model.starts_with("iPhone-") || model.starts_with("iPad-"))
                    && model.len() <= 92
                    && !model.ends_with('-')
                    && model
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-.".contains(&c))
                    && valid_catalog_image("simulator", "iOS", image)
            }
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn platform(&self) -> Platform {
        self.platform
    }
    pub fn spec(&self) -> &str {
        &self.spec
    }
    /// The device type or profile, and the runtime or system image.
    pub fn model_and_image(&self) -> (&str, &str) {
        self.spec.split_once('@').unwrap_or((&self.spec, ""))
    }
    /// The container image this baseline starts Android from, when it is no system image of the
    /// Android SDK. Only a Linux machine runs one.
    pub fn container(&self) -> Option<&str> {
        self.model_and_image().1.strip_prefix(CONTAINER)
    }
    pub fn image(&self) -> Option<&Image> {
        self.image.as_ref()
    }
    pub fn kind(&self) -> Kind {
        if self.image.is_some() {
            Kind::Image
        } else {
            Kind::Recipe
        }
    }
    fn new(id: &str, platform: Platform, spec: &str, hardware: Hardware) -> Self {
        Self {
            format: RECIPE_FORMAT,
            id: id.to_owned(),
            platform,
            spec: spec.to_owned(),
            cores: hardware.cores,
            memory_mb: hardware.memory_mb,
            gpu: hardware.gpu,
            image: None,
        }
    }

    /// Well-formed and exactly what this version writes for `id`.
    fn valid(&self, id: &str, kind: Kind) -> bool {
        self.id == id
            && self.kind() == kind
            && self.format
                == match kind {
                    Kind::Recipe => RECIPE_FORMAT,
                    Kind::Image => IMAGE_FORMAT,
                }
            && self.valid_spec()
            && self.valid_hardware()
            && self.image.as_ref().is_none_or(Image::valid)
    }

    fn bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("plain baseline data")
    }

    /// Pins can travel in operator configuration without depending on a local path.
    pub fn pin(&self) -> String {
        format!("{}#{}", self.id, self.digest())
    }

    /// The digest in the pin: of the whole record, which for a saved device names the digest of
    /// its list of files.
    pub fn digest(&self) -> String {
        hex(digest(&SHA256, &self.bytes()).as_ref())
    }

    pub fn create(
        root: &Path,
        id: &str,
        platform: Platform,
        spec: &str,
    ) -> Result<Self, &'static str> {
        Self::create_with(root, id, platform, spec, Hardware::default())
    }

    pub fn create_with(
        root: &Path,
        id: &str,
        platform: Platform,
        spec: &str,
        hardware: Hardware,
    ) -> Result<Self, &'static str> {
        version(id)?;
        if spec.len() > 256 {
            return Err(BAD_DEVICE);
        }
        let recipe = Self::new(id, platform, spec, hardware);
        if !recipe.valid_hardware() {
            return Err(BAD_HARDWARE);
        }
        if !recipe.valid_spec() {
            return Err(BAD_DEVICE);
        }
        if !cfg!(target_os = "linux") && recipe.model_and_image().0 == "phone-live" {
            return Err("The phone-live profile needs a Linux emulator worker.");
        }
        let dir = store(root, true)?.ok_or(SAVE)?;
        // One name and version is either a recipe or a saved device. `save` takes the same lock.
        let _lock = lock_names(&dir)?;
        if image::exists(root, id)? {
            return Err(EXISTS);
        }
        // Write in the same private directory. A simultaneous creator or
        // existing link cannot replace an earlier version, even after a crash.
        let temp = format!(".creating-{}", nonce());
        let mut file = File::from(
            openat(
                &dir,
                &temp,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
                Mode::RUSR | Mode::WUSR,
            )
            .map_err(|_| SAVE)?,
        );
        let result = (|| {
            file.write_all(&recipe.bytes()).map_err(|_| SAVE)?;
            file.sync_all().map_err(|_| SAVE)?;
            renameat_with(
                &dir,
                &temp,
                &dir,
                format!("{id}.json"),
                RenameFlags::NOREPLACE,
            )
            .map_err(|error| if error == Errno::EXIST { EXISTS } else { SAVE })
        })();
        if let Err(error) = result {
            let _ = unlinkat(&dir, &temp, AtFlags::empty());
            return Err(error);
        }
        Ok(recipe)
    }

    fn read(dir: &OwnedFd, id: &str) -> Result<Self, &'static str> {
        version(id)?;
        let fd = private_file(dir, &format!("{id}.json"))
            .map_err(|e| if e == Errno::NOENT { MISSING } else { INVALID })?;
        Self::parse(read_all(fd, MAX_SIZE).ok_or(INVALID)?, id, Kind::Recipe)
    }

    fn parse(bytes: Vec<u8>, id: &str, kind: Kind) -> Result<Self, &'static str> {
        let value: Self = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        if !value.valid(id, kind) || value.bytes() != bytes {
            return Err(INVALID);
        }
        Ok(value)
    }

    pub fn load(root: &Path, selection: &str) -> Result<Self, &'static str> {
        let id = selection.split_once('#').map_or(selection, |(id, _)| id);
        version(id)?;
        let recipe = match store(root, false)? {
            Some(dir) => match Self::read(&dir, id) {
                Err(MISSING) => None,
                other => Some(other?),
            },
            None => None,
        };
        let found = match (recipe, image::load(root, id)?) {
            (Some(one), None) | (None, Some(one)) => one,
            (None, None) => return Err(MISSING),
            // An older Tether does not know saved devices and can add a recipe with the same
            // name. Neither may silently stand for the other.
            (Some(_), Some(_)) => return Err(TWICE),
        };
        if selection != id && found.pin() != selection {
            return Err("The selected baseline does not match the pinned recipe.");
        }
        Ok(found)
    }

    /// Every recipe and saved device of the pool, by name and version.
    pub fn list(root: &Path) -> Result<Vec<Self>, &'static str> {
        let mut found = image::list(root)?;
        if let Some(dir) = store(root, false)? {
            for entry in Dir::read_from(&dir).map_err(|_| INVALID)? {
                let entry = entry.map_err(|_| INVALID)?;
                let name = entry.file_name().to_str().map_err(|_| INVALID)?;
                if name == "." || name == ".." || name.starts_with(".creating-") {
                    continue;
                }
                let id = name.strip_suffix(".json").ok_or(INVALID)?;
                found.push(Self::read(&dir, id)?);
            }
        }
        found.sort_by(|a, b| version(a.id()).cmp(&version(b.id())));
        Ok(found)
    }

    /// Deletes a recipe. The caller holds what [`hold`] returned for it, exclusively.
    fn unlink_recipe(root: &Path, id: &str) -> Result<(), &'static str> {
        version(id)?;
        let dir = store(root, false)?.ok_or(MISSING)?;
        unlinkat(&dir, format!("{id}.json"), AtFlags::empty()).map_err(|_| REMOVE)
    }
}

const TWICE: &str = "This pool holds both a recipe and a saved device with this name and version. \
     Remove one of them first: tether-fleet baseline remove <pool> <name@version> --recipe|--image.";
const REMOVE: &str = "Could not remove this baseline. Check the local pool before trying again.";
pub const IN_USE: &str = "A worker, a preparation or a supervisor on this Mac uses this baseline. Stop \
     it, or give it another version first.";

/// A baseline that cannot be removed while this lives: every worker keeps one for the baseline it
/// runs, and a supervisor for each of its targets. The lock goes with the process.
pub struct Held {
    pub baseline: Baseline,
    root: std::path::PathBuf,
    #[allow(dead_code)]
    lock: Locked,
}

/// A file with a `flock` on it, which ends with this value.
struct Locked(OwnedFd);

impl Drop for Locked {
    /// Closing the file is not enough: a program that another thread is starting at this moment has
    /// a copy of it until it runs, and the baseline would still count as in use.
    fn drop(&mut self) {
        let _ = flock(&self.0, FlockOperation::Unlock);
    }
}

fn lock_target(root: &Path, baseline: &Baseline) -> Result<OwnedFd, &'static str> {
    match baseline.kind() {
        Kind::Image => image::folder(root, baseline.id())?.ok_or(MISSING),
        Kind::Recipe => {
            let dir = store(root, false)?.ok_or(MISSING)?;
            private_file(&dir, &format!("{}.json", baseline.id())).map_err(|_| MISSING)
        }
    }
}

/// Loads a baseline and keeps it from being removed.
pub fn hold(root: &Path, selection: &str) -> Result<Held, &'static str> {
    let baseline = Baseline::load(root, selection)?;
    let lock = lock_target(root, &baseline)?;
    flock(&lock, FlockOperation::NonBlockingLockShared).map_err(|_| MISSING)?;
    let lock = Locked(lock);
    // Read again under the lock: a removal between the two reads takes the version away.
    let again = Baseline::load(root, &baseline.pin())?;
    Ok(Held {
        baseline: again,
        root: root.to_owned(),
        lock,
    })
}

/// Removes one version, the recipe or the saved device `kind` names, or whichever exists. With
/// `apply` false it only checks that nothing on this Mac holds it. A saved device whose data no
/// longer matches its record is removed too: its folder is found by its name in the private
/// store, never by anything the record says.
pub fn remove(
    root: &Path,
    id: &str,
    kind: Option<Kind>,
    apply: bool,
) -> Result<Kind, &'static str> {
    version(id)?;
    let recipe = store(root, false)?.and_then(|dir| private_file(&dir, &format!("{id}.json")).ok());
    let saved = image::folder(root, id)?;
    let (kind, lock) = match (kind, recipe, saved) {
        (None, Some(_), Some(_)) => return Err(TWICE),
        (None | Some(Kind::Recipe), Some(fd), _) => (Kind::Recipe, fd),
        (None | Some(Kind::Image), _, Some(fd)) => (Kind::Image, fd),
        _ => return Err(MISSING),
    };
    flock(&lock, FlockOperation::NonBlockingLockExclusive).map_err(|_| IN_USE)?;
    let lock = Locked(lock);
    if apply {
        match kind {
            Kind::Recipe => Baseline::unlink_recipe(root, id)?,
            Kind::Image => image::delete(root, id, &lock.0)?,
        }
    }
    Ok(kind)
}

/// Held for a short change of something that belongs to the pool and not to one slot.
#[derive(Debug)]
pub struct Changing {
    _lock: OwnedFd,
}

/// Waits until no other process changes the pool's baselines or its list of workers files.
pub fn changing(root: &Path) -> Result<Changing, &'static str> {
    let recipes = store(root, true)?.ok_or(SAVE)?;
    Ok(Changing {
        _lock: lock_names(&recipes)?,
    })
}

/// Serializes publishing one name as a recipe or as a saved device. Held for one short check and
/// one rename.
fn lock_names(dir: &OwnedFd) -> Result<OwnedFd, &'static str> {
    let fd = openat(
        dir,
        ".",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| SAVE)?;
    flock(&fd, FlockOperation::LockExclusive).map_err(|_| SAVE)?;
    Ok(fd)
}

/// Opens a private regular file with no other name, without following a link.
fn private_file(dir: impl AsFd, name: &str) -> Result<OwnedFd, Errno> {
    let fd = openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::empty(),
    )?;
    let info = fstat(&fd)?;
    if FileType::from_raw_mode(info.st_mode) != FileType::RegularFile
        || info.st_uid != rustix::process::geteuid().as_raw()
        || info.st_mode & 0o077 != 0
        || info.st_nlink != 1
    {
        return Err(Errno::ACCESS);
    }
    Ok(fd)
}

/// The whole file, or nothing when it is longer than `limit`.
fn read_all(fd: OwnedFd, limit: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    File::from(fd)
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Writes a private file whole into the private `folder`, over the one before it, and waits until
/// it is on the disk. False when nothing changed.
fn write_whole(folder: &Path, name: &str, bytes: &[u8]) -> bool {
    let Ok(dir) = private_dir(CWD, folder) else {
        return false;
    };
    let temp = format!(".{name}.{}", nonce());
    let written = openat(
        &dir,
        &temp,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .ok()
    .and_then(|fd| {
        let mut file = File::from(fd);
        file.write_all(bytes).and_then(|()| file.sync_all()).ok()
    })
    .and_then(|()| renameat(&dir, &temp, &dir, name).ok());
    if written.is_none() {
        let _ = unlinkat(&dir, &temp, AtFlags::empty());
        return false;
    }
    let _ = rustix::fs::fsync(&dir);
    true
}

/// Makes a private folder in the pool that its supervisor shares with its workers. False when it
/// is not there afterwards, or is not private.
fn open_folder(folder: &Path) -> bool {
    match mkdirat(CWD, folder, Mode::RWXU) {
        Ok(()) | Err(Errno::EXIST) => private_dir(CWD, folder).is_ok(),
        Err(_) => false,
    }
}

/// Removes such a folder with what is in it.
fn close_folder(folder: &Path) {
    // Never follows a link: something else under this name is left alone.
    if std::fs::symlink_metadata(folder).is_ok_and(|found| found.is_dir()) {
        let _ = std::fs::remove_dir_all(folder);
    }
}

/// Reads one of the files of such a folder. None for what is not there, not private or not
/// readable as what it should be.
fn read_json<T: DeserializeOwned>(folder: &Path, name: &str, limit: u64) -> Option<T> {
    let dir = private_dir(CWD, folder).ok()?;
    let bytes = read_all(private_file(&dir, name).ok()?, limit)?;
    serde_json::from_slice(&bytes).ok()
}

/// A name nobody else picks, for a temporary file or folder in a private store.
pub fn nonce() -> String {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 16];
    // Without randomness the exclusive create still refuses a name that is taken.
    let _ = ring::rand::SystemRandom::new().fill(&mut bytes);
    hex(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: &str = "pixel-9@system-images/android-36/google_apis/arm64-v8a/";

    #[test]
    fn a_recipe_without_hardware_keeps_the_pin_it_had_before_hardware_existed() {
        // Recorded from the recipe format before the hardware fields were added.
        let before = "phone@1#507dc8c8fae474b8283053cea5e780e53795079fa0caeddd5d531ed735993d53";
        let recipe = Baseline::new("phone@1", Platform::Android, SPEC, Hardware::default());
        assert_eq!(recipe.pin(), before);
        assert_eq!(
            String::from_utf8(recipe.bytes()).unwrap(),
            format!(r#"{{"format":1,"id":"phone@1","platform":"android","spec":"{SPEC}"}}"#)
        );
        assert_eq!(recipe.hardware().argument(), None);
    }

    #[test]
    fn a_live_phone_names_a_distinct_emulator_recipe() {
        let android =
            |spec: &str| Baseline::new("phone@1", Platform::Android, spec, Hardware::default());
        let live = android(&SPEC.replace("pixel-9", "phone-live"));
        assert!(live.valid_spec());
        assert_eq!(live.model_and_image().0, "phone-live");
        assert_ne!(live.pin(), android(&SPEC.replace("pixel-9", "phone")).pin());
        assert!(!android(&SPEC.replace("pixel-9", "tablet-live")).valid_spec());
        let digest = "0123456789abcdef".repeat(4);
        let container = format!("phone-live@container/android@sha256:{digest}");
        assert!(!android(&container).valid_spec());
    }

    #[test]
    fn a_container_image_is_named_by_its_digest() {
        let spec = |image: &str| format!("phone@container/{image}");
        let valid = |spec: &str| {
            Baseline::new("phone@1", Platform::Android, spec, Hardware::default()).valid_spec()
        };
        let digest = "0123456789abcdef".repeat(4);
        for name in [
            "android",
            "team/android",
            "registry.example.com:5000/a/android:15",
        ] {
            let image = format!("{name}@sha256:{digest}");
            assert!(valid(&spec(&image)), "{image}");
            let baseline = Baseline::new(
                "phone@1",
                Platform::Android,
                &spec(&image),
                Hardware::default(),
            );
            assert_eq!(baseline.container(), Some(image.as_str()));
        }
        for image in [
            "android".to_owned(),
            "android:15".into(),
            format!("android@sha256:{}", &digest[1..]),
            format!("android@sha256:{}", digest.to_uppercase()),
            format!("--privileged@sha256:{digest}"),
            format!("a b@sha256:{digest}"),
            format!("@sha256:{digest}"),
            format!("android@sha256:{digest}/"),
        ] {
            assert!(!valid(&spec(&image)), "{image}");
        }
        assert!(!valid(&format!("fridge@container/android@sha256:{digest}")));
        let system = Baseline::new("phone@1", Platform::Android, SPEC, Hardware::default());
        assert_eq!(system.container(), None);
    }

    #[test]
    fn hardware_changes_the_pin_and_reaches_the_daemon_argument() {
        let hardware = Hardware {
            cores: Some(4),
            memory_mb: Some(4096),
            gpu: Some("host".into()),
        };
        let recipe = Baseline::new("phone@1", Platform::Android, SPEC, hardware.clone());
        assert!(recipe.valid_hardware());
        assert_ne!(
            recipe.pin(),
            Baseline::new("phone@1", Platform::Android, SPEC, Hardware::default()).pin()
        );
        assert_eq!(
            recipe.hardware().argument().as_deref(),
            Some("cores=4,memory=4096,gpu=host")
        );
        let read: Baseline = serde_json::from_slice(&recipe.bytes()).unwrap();
        assert_eq!(read.hardware(), hardware);
    }

    #[test]
    fn hardware_outside_the_emulator_ranges_or_on_ios_is_refused() {
        let android = |hardware| Baseline::new("phone@1", Platform::Android, SPEC, hardware);
        for bad in [
            Hardware {
                cores: Some(0),
                ..Hardware::default()
            },
            Hardware {
                cores: Some(17),
                ..Hardware::default()
            },
            Hardware {
                memory_mb: Some(511),
                ..Hardware::default()
            },
            Hardware {
                memory_mb: Some(65_537),
                ..Hardware::default()
            },
            Hardware {
                gpu: Some("guest".into()),
                ..Hardware::default()
            },
            Hardware {
                gpu: Some("host,cores=16".into()),
                ..Hardware::default()
            },
        ] {
            assert!(!android(bad.clone()).valid_hardware(), "{bad:?}");
        }
        let ios = Baseline::new(
            "phone@1",
            Platform::Ios,
            "com.apple.CoreSimulator.SimDeviceType.iPhone-17@x",
            Hardware {
                cores: Some(2),
                ..Hardware::default()
            },
        );
        assert!(!ios.valid_hardware());
        let unknown = br#"{"format":1,"id":"phone@1","platform":"android","spec":"x","cpus":2}"#;
        assert!(serde_json::from_slice::<Baseline>(unknown).is_err());
    }
}

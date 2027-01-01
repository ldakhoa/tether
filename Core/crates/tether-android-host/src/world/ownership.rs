//! A prepared AVD outlives its process. Keep its identity outside the
//! replaceable AVD and pointer, including while recovery retries a deletion.
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{World, is_worker_avd_name, owner_requirement};
use crate::HostError;
use crate::avd::Avd;

#[derive(Debug, Deserialize, Serialize, PartialEq)]
struct Identity {
    device: u64,
    inode: u64,
    created: Option<SystemTime>,
}

impl From<fs::Metadata> for Identity {
    fn from(meta: fs::Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            created: meta.created().ok(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
pub(super) struct Owner {
    name: String,
    folder: Identity,
    pointer: Identity,
    contents: [u8; 32],
}

fn changed() -> HostError {
    HostError::Setup(
        "The prepared Android device changed. Its files were kept for inspection.".into(),
    )
}

fn read_file(path: &Path) -> Result<(File, Vec<u8>), HostError> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || meta.len() > 4096 {
        return Err(changed());
    }
    let mut bytes = Vec::new();
    (&file).take(4097).read_to_end(&mut bytes)?;
    if bytes.len() > 4096 {
        return Err(changed());
    }
    Ok((file, bytes))
}

impl Owner {
    pub(super) fn check_folder(&self, folder: &Path) -> Result<(), HostError> {
        let meta = folder.symlink_metadata()?;
        if !meta.is_dir() || Identity::from(meta) != self.folder {
            return Err(changed());
        }
        Ok(())
    }

    pub(super) fn check_pointer(&self, pointer: &Path) -> Result<(), HostError> {
        let (file, bytes) = read_file(pointer)?;
        if Identity::from(file.metadata()?) != self.pointer
            || self.contents != <[u8; 32]>::from(Sha256::digest(&bytes))
        {
            return Err(changed());
        }
        Ok(())
    }
}

/// Holding both open also prevents inode reuse where birth times are unavailable.
#[derive(Debug)]
pub(crate) struct AvdFiles {
    owner: Owner,
    _folder: File,
    _pointer: File,
}

impl AvdFiles {
    pub(crate) fn current(&self, avd: &Avd) -> bool {
        self.owner.name == avd.name
            && self.owner.check_folder(&avd.folder).is_ok()
            && self
                .owner
                .check_pointer(&avd.folder.with_extension("ini"))
                .is_ok()
    }
}

impl World {
    fn ownership_dir(&self, name: &str) -> PathBuf {
        self.home().join(format!(".tether-avd-{name}"))
    }

    // Early builds put the requirement in XDG_RUNTIME_DIR. Read that
    // location for compatibility, but write only to the durable slot root.
    fn requirements(&self, name: &str) -> [PathBuf; 2] {
        let file = owner_requirement(name);
        [self.run().join(&file), self.root.join(file)]
    }

    fn unrecorded(&self, name: &str) -> bool {
        self.requirements(name).iter().all(|path| {
            path.symlink_metadata()
                .is_err_and(|e| e.kind() == ErrorKind::NotFound)
        })
    }

    /// Reserve a record before creating any files. An incomplete record must
    /// never be mistaken for a device made before ownership was recorded.
    pub(crate) fn reserve_avd(&self, name: &str) -> Result<(), HostError> {
        if !is_worker_avd_name(name) || !self.unrecorded(name) {
            return Err(changed());
        }
        DirBuilder::new()
            .mode(0o700)
            .create(self.ownership_dir(name))?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(self.root.join(owner_requirement(name)))?
            .sync_all()?;
        File::open(&self.root)?.sync_all()?;
        Ok(())
    }

    pub(crate) fn pin_avd(&self, avd: &Avd) -> Result<Arc<AvdFiles>, HostError> {
        let folder = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
            .open(&avd.folder)?;
        let (pointer, bytes) = read_file(&avd.folder.with_extension("ini"))?;
        let owner = Owner {
            name: avd.name.clone(),
            folder: folder.metadata()?.into(),
            pointer: pointer.metadata()?.into(),
            contents: Sha256::digest(&bytes).into(),
        };
        let mut record = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(self.ownership_dir(&avd.name).join("identity"))?;
        record.write_all(&serde_json::to_vec(&owner).map_err(|_| changed())?)?;
        record.sync_all()?;
        let files = Arc::new(AvdFiles {
            owner,
            _folder: folder,
            _pointer: pointer,
        });
        *self.prepared.lock().unwrap_or_else(|p| p.into_inner()) = Some(files.clone());
        Ok(files)
    }

    /// Unrecorded one-shot leases, containers and older workers retain
    /// their own recovery rules. A damaged record always stops recovery.
    pub(super) fn owner(&self, name: &str) -> Result<Option<Owner>, HostError> {
        if !is_worker_avd_name(name) {
            return Err(changed());
        }
        let held = self.prepared.lock().unwrap_or_else(|p| p.into_inner());
        let live = held.as_ref().filter(|files| files.owner.name == name);
        let dir = self.ownership_dir(name);
        match dir.symlink_metadata() {
            Err(e)
                if e.kind() == ErrorKind::NotFound && live.is_none() && self.unrecorded(name) =>
            {
                return Ok(None);
            }
            Ok(meta) if meta.is_dir() && meta.mode() & 0o077 == 0 => {}
            _ => return Err(changed()),
        }
        let (_, bytes) = read_file(&dir.join("identity"))?;
        let owner: Owner = serde_json::from_slice(&bytes).map_err(|_| changed())?;
        if owner.name != name
            || match live {
                Some(files) => files.owner != owner,
                None => owner.folder.created.is_none() || owner.pointer.created.is_none(),
            }
        {
            return Err(changed());
        }
        Ok(Some(owner))
    }

    pub(super) fn forget_avd(&self, name: &str) -> Result<(), HostError> {
        let dir = self.ownership_dir(name);
        fs::remove_file(dir.join("identity"))?;
        fs::remove_dir(dir)?;
        // Remove the durable requirement last. A recorded installation may
        // also predate either location and have just the identity.
        for path in self.requirements(name) {
            match fs::remove_file(path) {
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        let mut held = self.prepared.lock().unwrap_or_else(|p| p.into_inner());
        if held.as_ref().is_some_and(|files| files.owner.name == name) {
            *held = None;
        }
        Ok(())
    }
}

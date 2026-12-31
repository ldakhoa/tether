//! What `tether-fleet join` keeps: the hub, the machine's entries there and what was chosen.

use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, CWD, Mode, mkdirat, unlinkat};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use tether_hub_link::baseline::private_dir;
use tether_service::{Home, files};

use crate::workers::config::{MAX_FILE, WorkersFile};
use crate::workers::{marker, paths, store};

pub(super) const FILE: &str = "join.json";
const LIMIT: u64 = 64 * 1024;
const VERSION: u32 = 1;

/// The folder with everything of a joined machine.
#[derive(Clone, Debug)]
pub struct Folder(pub PathBuf);

/// The service manager and worker cleanup can both take minutes. The next step
/// must still be operating on the same files and the same private roots.
#[derive(PartialEq, Eq)]
pub struct Layout {
    identities: Vec<marker::Identity>,
    workers: Vec<u8>,
}

/// A drain left by an interrupted leave. Reopen only this pool, never a replacement.
pub struct Drain {
    pool: OwnedFd,
    marker: marker::Identity,
}

impl Drain {
    pub fn resume(&self) -> Result<(), String> {
        let current = private_dir(&self.pool, Path::new(paths::POOL_DRAIN))
            .and_then(|fd| marker::identity(&fd));
        if current != Ok(self.marker) {
            return Err("The pool drain changed. Inspect the worker pool before resuming.".into());
        }
        unlinkat(&self.pool, paths::POOL_DRAIN, AtFlags::REMOVEDIR)
            .map_err(|_| "Cannot reopen the drained worker pool.".into())
    }

    pub fn restore(&self) -> Result<(), String> {
        match mkdirat(&self.pool, paths::POOL_DRAIN, Mode::RWXU) {
            Ok(()) | Err(Errno::EXIST) => Ok(()),
            Err(_) => Err(
                "Cannot drain the original worker pool again. Inspect it before continuing.".into(),
            ),
        }
    }
}

impl Folder {
    /// `$XDG_STATE_HOME/tether-joined`, or `~/.local/state/tether-joined`.
    pub fn of(home: &Home) -> Self {
        Self(home.default_hub_state().with_file_name("tether-joined"))
    }

    pub fn workers(&self) -> PathBuf {
        self.0.join("workers.json")
    }

    pub fn pool(&self) -> PathBuf {
        self.0.join("pool")
    }

    pub fn state(&self) -> PathBuf {
        self.0.join("state")
    }

    pub fn tokens(&self) -> PathBuf {
        self.0.join("tokens")
    }

    pub fn token(&self, slot: usize) -> PathBuf {
        self.tokens().join(slot.to_string())
    }

    pub fn drain(&self) -> Result<Option<Drain>, String> {
        if std::fs::symlink_metadata(self.pool().join(paths::POOL_DRAIN))
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            return Ok(None);
        }
        let pool = private_dir(CWD, &self.pool()).map_err(|_| "Cannot open the joined pool.")?;
        let marker = private_dir(&pool, Path::new(paths::POOL_DRAIN))
            .and_then(|fd| marker::identity(&fd))
            .map_err(|_| "Cannot confirm the joined pool's drain marker.")?;
        Ok(Some(Drain { pool, marker }))
    }

    pub fn workers_for(&self, record: Option<&Record>) -> Result<Option<WorkersFile>, String> {
        let path = self.workers();
        if std::fs::symlink_metadata(&path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            return Ok(None);
        }
        let record = record.ok_or(
            "The workers file has no join record. Restore join.json before joining again.",
        )?;
        let file = WorkersFile::load(&path)?;
        if file.hub != record.hub
            || file.pool != self.pool()
            || file.tokens != self.tokens()
            || file.state != self.state()
        {
            return Err("The workers file does not match this machine's join. Restore the original workers file first.".into());
        }
        Ok(Some(file))
    }

    pub fn for_leave(&self, record: &Record) -> Result<(WorkersFile, Layout), String> {
        let changed = "The joined files changed. Inspect them and try leaving again.";
        let mut identities = Vec::new();
        for path in [
            &self.0,
            &self.pool(),
            &self.tokens(),
            &self.state(),
            &self.state().join("slots"),
        ] {
            let identity = private_dir(CWD, path).and_then(|fd| marker::identity(&fd))
                .map_err(|_| "A joined folder is missing, linked or no longer private. Inspect it before leaving.")?;
            identities.push(identity);
        }
        for path in [self.workers(), self.0.join(FILE)] {
            identities.push(marker::path_identity(&path).ok_or(changed)?);
        }
        if Record::load(self)?.as_ref() != Some(record) {
            return Err(changed.into());
        }
        // A link exchange can finish before join.json records its new host.
        // Only the recorded hosts' tokens belong to this leave.
        for token in std::fs::read_dir(self.tokens()).map_err(|_| changed)? {
            let name = token.map_err(|_| changed)?.file_name();
            let name = name.to_str().ok_or(changed)?;
            if !(1..=record.devices.len()).any(|slot| name == slot.to_string()) {
                return Err("The tokens folder has an entry with no host in join.json. Keep the tokens and check the join record before leaving.".into());
            }
        }
        let file = self.workers_for(Some(record))?.ok_or(changed)?;
        let workers = store::read_private(&self.workers(), MAX_FILE)?.ok_or(changed)?;
        Ok((
            file,
            Layout {
                identities,
                workers,
            },
        ))
    }
}

/// What the machine lends, as the person chose it.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    /// The packages of the system images.
    pub android: Vec<String>,
    /// What else the fleet may do, as the words of `--allow`.
    #[serde(default)]
    pub allowed: Vec<String>,
    /// Whether a service runs it.
    #[serde(default)]
    pub at_login: bool,
}

/// An entry of the hub: one device at a time, with the token of the same number.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub version: u32,
    /// Where the hub answers.
    pub hub: String,
    pub devices: Vec<Device>,
    /// The previous service may still be lending with its old settings.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restart_pending: bool,
    #[serde(flatten)]
    pub choice: Choice,
}

impl Record {
    pub fn new(hub: String) -> Self {
        Self {
            version: VERSION,
            hub,
            devices: Vec::new(),
            restart_pending: false,
            choice: Choice::default(),
        }
    }

    /// “Windows PC” and “Windows PC 2”.
    pub fn names(&self) -> String {
        let names: Vec<String> = (self.devices.iter())
            .map(|device| format!("“{}”", device.name))
            .collect();
        names.join(" and ")
    }

    pub fn load(folder: &Folder) -> Result<Option<Self>, String> {
        let path = folder.0.join(FILE);
        if files::inspect(&folder.0, true).is_some() {
            return Err("The joined folder must be private to this account and not a link.".into());
        }
        let Some(bytes) = store::read_private(&path, LIMIT)? else {
            return Ok(None);
        };
        let record: Self = serde_json::from_slice(&bytes).map_err(|_| {
            format!(
                "{} is damaged. Keep the workers file and tokens. Restore the original join.json before trying again.",
                path.display()
            )
        })?;
        if record.version != VERSION {
            return Err(format!(
                "{} is from another version of tether-fleet. Use that version, or update this one.",
                path.display()
            ));
        }
        Ok(Some(record))
    }

    pub fn save(&self, folder: &Folder) -> Result<(), String> {
        files::private_folder(&folder.0)?;
        let text = serde_json::to_string_pretty(self).map_err(|error| error.to_string())?;
        files::write_private(&folder.0.join(FILE), &text)
    }
}

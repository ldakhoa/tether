//! What `tether-fleet join` keeps: the hub, the machine's entries there and what was chosen.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tether_service::{Home, files};

const FILE: &str = "join.json";
const LIMIT: u64 = 64 * 1024;
const VERSION: u32 = 1;

/// The folder with everything of a joined machine.
#[derive(Clone, Debug)]
pub struct Folder(pub PathBuf);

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

    /// Deletes what a joined machine has, and only that. The record goes last, so that a run that
    /// was cut off can be repeated.
    pub fn delete(&self) -> Result<(), String> {
        for folder in [self.pool(), self.state(), self.tokens()] {
            match std::fs::remove_dir_all(&folder) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("Could not delete {}: {error}", folder.display()));
                }
                _ => {}
            }
        }
        files::remove(&self.workers())?;
        files::remove(&self.0.join(FILE))?;
        // Anything else in it is not ours; then the folder stays.
        let _ = std::fs::remove_dir(&self.0);
        Ok(())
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
    #[serde(flatten)]
    pub choice: Choice,
}

impl Record {
    pub fn new(hub: String) -> Self {
        Self {
            version: VERSION,
            hub,
            devices: Vec::new(),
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
        let Some(text) = files::read_own(&path, LIMIT)? else {
            return Ok(None);
        };
        let record: Self = serde_json::from_str(&text).map_err(|_| {
            format!(
                "{} is damaged. Delete it and join again with a new link.",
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

//! What `tether lend` made, so that a later run changes only that, and `remove` deletes nothing
//! else. It is written before anything is made: a run that was stopped is continued by the next.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tether_service::files;

const FILE: &str = "lend.json";
const LIMIT: u64 = 64 * 1024;
const VERSION: u32 = 1;

/// The folder with everything the workers of `tether lend` use.
#[derive(Clone, Debug)]
pub struct Folder(pub PathBuf);

impl Folder {
    /// `$XDG_STATE_HOME/tether-lend`, or `~/.local/state/tether-lend`.
    pub fn of(home: &tether_service::Home) -> Self {
        Self(home.default_hub_state().with_file_name("tether-lend"))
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
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub version: u32,
    /// Where the hub answers. Empty until that is known.
    #[serde(default)]
    pub hub: String,
    /// The state folder of a hub on this Mac; None for a hub elsewhere.
    #[serde(default)]
    pub hub_folder: Option<PathBuf>,
    /// The port of the hub that was made here; None for one that was there before.
    #[serde(default)]
    pub made_hub: Option<u16>,
    /// The hub's id of the Mac that each slot joins as, on a hub on this Mac.
    #[serde(default)]
    pub slots: Vec<String>,
    /// The id of the token `tether borrow` uses here.
    #[serde(default)]
    pub access: Option<String>,
    /// Whether the saved address of this user's hub was saved by this.
    #[serde(default)]
    pub saved_origin: bool,
}

impl Record {
    pub fn new(hub: String, hub_folder: Option<PathBuf>) -> Self {
        Self {
            version: VERSION,
            hub,
            hub_folder,
            made_hub: None,
            slots: Vec::new(),
            access: None,
            saved_origin: false,
        }
    }

    pub fn load(folder: &Folder) -> Result<Option<Self>, String> {
        let path = folder.0.join(FILE);
        let Some(text) = files::read_own(&path, LIMIT)? else {
            return Ok(None);
        };
        let damaged = || format!("{} is damaged.", path.display());
        let record: Self = serde_json::from_str(&text).map_err(|_| damaged())?;
        if record.version != VERSION {
            return Err(format!(
                "{} is from another version of tether. Use that version, or update this one.",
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

    pub fn delete(folder: &Folder) -> Result<(), String> {
        files::remove(&folder.0.join(FILE)).map(|_| ())
    }

    /// Whether the hub is on this Mac, in `folder`.
    pub fn is_hub_in(&self, folder: &Path) -> bool {
        self.hub_folder.as_deref() == Some(folder)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_is_read_back_and_a_foreign_one_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let folder = Folder(root.path().join("tether-lend"));
        assert_eq!(Record::load(&folder), Ok(None));
        let mut record = Record::new(String::new(), Some("/Users/someone/hub".into()));
        record.made_hub = Some(48_640);
        record.save(&folder).unwrap();
        assert_eq!(Record::load(&folder), Ok(Some(record.clone())));
        assert!(record.is_hub_in(Path::new("/Users/someone/hub")));
        assert_eq!(files::inspect(&folder.0.join(FILE), false), None);
        assert_eq!(files::inspect(&folder.0, true), None);

        record.version = 2;
        record.save(&folder).unwrap();
        assert!(
            Record::load(&folder)
                .unwrap_err()
                .contains("another version")
        );
        std::fs::write(folder.0.join(FILE), "{").unwrap();
        assert!(Record::load(&folder).unwrap_err().contains("damaged"));
        Record::delete(&folder).unwrap();
        assert_eq!(Record::load(&folder), Ok(None));
    }
}

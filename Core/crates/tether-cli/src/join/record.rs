//! What `tether join` keeps: the hub this Mac joined, what it offers there, and the token.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tether_service::{Home, files};

use super::allowed;

const FILE: &str = "join.json";
const LIMIT: u64 = 64 * 1024;
const VERSION: u32 = 1;

/// The folder with everything of a joined Mac. It has a socket and a state folder of its own, so
/// that it runs beside the Tether app and beside a `tether serve` in a terminal.
#[derive(Clone, Debug)]
pub struct Folder(pub PathBuf);

impl Folder {
    /// `joined`, beside the state folder of `tether serve`.
    pub fn of(home: &Home) -> Self {
        Self(home.default_mac_state().with_file_name("joined"))
    }

    pub fn state(&self) -> PathBuf {
        self.0.join("state")
    }

    pub fn token(&self) -> PathBuf {
        self.0.join("token")
    }

    pub fn socket(&self) -> PathBuf {
        self.0.join("mac.sock")
    }
}

/// What the Mac offers, as the person chose it.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    /// The ids of the simulators and emulators. Empty offers all of them, later ones included.
    pub devices: Vec<String>,
    /// What else the fleet may do, as the words of [`super::allowed`].
    #[serde(default)]
    pub allowed: Vec<String>,
    /// Whether a service runs it, from now on and after each login.
    #[serde(default)]
    pub at_login: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub version: u32,
    /// Where the hub answers.
    pub hub: String,
    /// This Mac's id and name there.
    pub id: String,
    pub name: String,
    #[serde(flatten)]
    pub choice: Choice,
}

impl Record {
    pub fn new(hub: String, id: String, name: String, choice: Choice) -> Self {
        Self {
            version: VERSION,
            hub,
            id,
            name,
            choice,
        }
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

    /// The options of `tether serve` that run this Mac.
    pub fn options(&self, folder: &Folder) -> Result<Vec<String>, String> {
        let (token, state, socket) = (folder.token(), folder.state(), folder.socket());
        let mut words: Vec<String> = [
            "--hub",
            &self.hub,
            "--hub-token-file",
            files::text(&token)?,
            "--state-dir",
            files::text(&state)?,
            "--socket",
            files::text(&socket)?,
            // The hub serves the page and reaches this one through the link, so any port will do.
            "--web-api-only",
            "--port",
            "0",
            "--no-real-devices",
        ]
        .map(str::to_owned)
        .into();
        // Said in any case, so that no variable or settings file decides it.
        let offer = match self.choice.devices.as_slice() {
            [] => "all".to_owned(),
            ids => ids.join(","),
        };
        words.extend(["--offer".to_owned(), offer]);
        words.extend(allowed::options(&self.choice.allowed));
        Ok(words)
    }

    /// Deletes what [`Folder`] holds. The state folder has browsers' pairings, which mean nothing
    /// without the hub.
    pub fn delete(folder: &Folder) -> Result<(), String> {
        for file in [folder.token(), folder.0.join(FILE), folder.socket()] {
            files::remove(&file)?;
        }
        match std::fs::remove_dir_all(&folder.0) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("Could not delete {}: {error}", folder.0.display()))
            }
            _ => Ok(()),
        }
    }
}

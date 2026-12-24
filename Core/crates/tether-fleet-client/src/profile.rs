//! The hub this user talks to when a command names none: one private file beside the other
//! settings, which `tether-fleet login` writes. Beside it, on a computer that lends devices to
//! its own user, the token `tether lend` made for that hub ([`Saved::token`]).

use std::env;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

use rustix::fs::{Mode, OFlags, open};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

const MISSING: &str = "set TETHER_HUB_URL, pass --hub <origin>, or run tether-fleet login <origin>";
const INVALID: &str = "invalid or unsafe fleet profile; run tether-fleet login <origin>";
const TOKEN_INVALID: &str =
    "the saved token is damaged or not private; run tether lend again, or set TETHER_HUB_API_TOKEN";
const ORIGIN: &str = "fleet-origin";
const TOKEN: &str = "fleet-token";

/// The token file: a token and the one hub it is for.
#[derive(Deserialize, Serialize)]
struct SavedToken {
    origin: String,
    token: String,
}

/// The folder with what is saved for this user.
#[derive(Clone, Debug)]
pub struct Saved(PathBuf);

impl Saved {
    /// `$XDG_CONFIG_HOME/tether`, or `~/.config/tether`.
    pub fn of_user() -> Result<Self, String> {
        let folder = env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .filter(|folder| folder.is_absolute())
            .ok_or("set HOME or XDG_CONFIG_HOME to an absolute directory")?;
        Ok(Self(folder.join("tether")))
    }

    pub fn at(folder: impl Into<PathBuf>) -> Self {
        Self(folder.into())
    }

    pub fn token_file(&self) -> PathBuf {
        self.0.join(TOKEN)
    }

    /// The saved origin.
    pub fn origin(&self) -> Result<Option<String>, String> {
        read_private(&self.0.join(ORIGIN)).map_err(|()| INVALID.into())
    }

    /// Keeps `origin` for later commands.
    pub fn save_origin(&self, origin: &str) -> Result<(), String> {
        self.write(ORIGIN, origin)
    }

    pub fn forget_origin(&self) -> Result<(), String> {
        self.remove(ORIGIN)
    }

    /// The token saved for the hub at `origin`. It goes to that hub and to no other: for any
    /// other origin there is none.
    pub fn token(&self, origin: &str) -> Result<Option<String>, String> {
        let Some(text) = read_private(&self.0.join(TOKEN)).map_err(|()| TOKEN_INVALID)? else {
            return Ok(None);
        };
        let saved: SavedToken = serde_json::from_str(&text).map_err(|_| TOKEN_INVALID)?;
        Ok((saved.origin == origin.trim_end_matches('/')).then_some(saved.token))
    }

    /// Keeps `token` for the hub at `origin`, in a file only this user can read.
    pub fn save_token(&self, origin: &str, token: &str) -> Result<(), String> {
        let saved = SavedToken {
            origin: origin.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
        };
        let text = serde_json::to_string(&saved).map_err(|_| "cannot write the token")?;
        self.write(TOKEN, &text)
    }

    /// Removes the saved token if it is the one for `origin`.
    pub fn forget_token(&self, origin: &str) -> Result<(), String> {
        match self.token(origin)? {
            Some(_) => self.remove(TOKEN),
            None => Ok(()),
        }
    }

    fn write(&self, name: &str, text: &str) -> Result<(), String> {
        let folder = &self.0;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)
            .map_err(|_| "cannot create fleet profile directory")?;
        let info = fs::symlink_metadata(folder).map_err(|_| INVALID)?;
        if !info.is_dir()
            || info.uid() != rustix::process::geteuid().as_raw()
            || info.mode() & 0o022 != 0
        {
            return Err(INVALID.into());
        }
        let mut file = NamedTempFile::new_in(folder).map_err(|_| "cannot create fleet profile")?;
        file.write_all(text.as_bytes())
            .map_err(|_| "cannot write fleet profile")?;
        file.persist(folder.join(name))
            .map_err(|_| "cannot save fleet profile")?;
        Ok(())
    }

    fn remove(&self, name: &str) -> Result<(), String> {
        match fs::remove_file(self.0.join(name)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("cannot remove fleet profile".into()),
        }
    }
}

/// Reads a small file that only this user may read. None when there is none.
fn read_private(path: &Path) -> Result<Option<String>, ()> {
    let file = match open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    ) {
        Ok(file) => File::from(file),
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(_) => return Err(()),
    };
    let info = file.metadata().map_err(|_| ())?;
    if !info.is_file()
        || info.uid() != rustix::process::geteuid().as_raw()
        || info.mode() & 0o077 != 0
    {
        return Err(());
    }
    let mut text = String::new();
    file.take(4097).read_to_string(&mut text).map_err(|_| ())?;
    if text.is_empty() || text.len() > 4096 {
        return Err(());
    }
    Ok(Some(text))
}

/// The origin a command talks to: the one given, else that of the environment, else the saved one.
pub fn origin(explicit: Option<&str>) -> Result<String, String> {
    if let Some(origin) = explicit {
        return Ok(origin.to_owned());
    }
    if let Some(value) = env::var_os("TETHER_HUB_URL") {
        return value
            .into_string()
            .map_err(|_| "invalid TETHER_HUB_URL".into());
    }
    Saved::of_user()?.origin()?.ok_or_else(|| MISSING.into())
}

/// The token saved for exactly the hub at `origin`.
pub fn token(origin: &str) -> Result<Option<String>, String> {
    Saved::of_user()?.token(origin)
}

/// Keeps `origin` for later commands.
pub fn save(origin: &str) -> Result<(), String> {
    Saved::of_user()?.save_origin(origin)
}

/// Removes the saved origin.
pub fn forget() -> Result<(), String> {
    Saved::of_user()?.forget_origin()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const HUB: &str = "http://127.0.0.1:48640";

    #[test]
    fn a_saved_token_goes_to_its_own_hub_and_to_no_other() {
        let root = tempfile::tempdir().unwrap();
        let saved = Saved::at(root.path().join("tether"));
        assert_eq!(saved.token(HUB), Ok(None));
        saved.save_token(HUB, "thub_api_x").unwrap();
        assert_eq!(saved.token(HUB), Ok(Some("thub_api_x".into())));
        assert_eq!(
            saved.token("http://127.0.0.1:48640/"),
            Ok(Some("thub_api_x".into()))
        );
        for other in [
            "https://fleet.example.com",
            "http://127.0.0.1:48641",
            "http://127.0.0.1:48640.example.com",
            "http://localhost:48640",
            "",
        ] {
            assert_eq!(saved.token(other), Ok(None), "{other}");
        }
        let mode = saved.token_file().metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        saved.forget_token("https://fleet.example.com").unwrap();
        assert!(saved.token(HUB).unwrap().is_some());
        saved.forget_token(HUB).unwrap();
        assert_eq!(saved.token(HUB), Ok(None));
        saved.forget_token(HUB).unwrap();
    }

    #[test]
    fn a_token_that_others_could_read_is_not_used() {
        let root = tempfile::tempdir().unwrap();
        let saved = Saved::at(root.path().join("tether"));
        saved.save_token(HUB, "thub_api_x").unwrap();
        fs::set_permissions(saved.token_file(), fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(saved.token(HUB), Err(TOKEN_INVALID.into()));
        fs::remove_file(saved.token_file()).unwrap();
        let elsewhere = root.path().join("elsewhere");
        fs::write(&elsewhere, "{}").unwrap();
        std::os::unix::fs::symlink(&elsewhere, saved.token_file()).unwrap();
        assert!(saved.token(HUB).is_err(), "a link");
    }
}

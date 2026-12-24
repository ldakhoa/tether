//! The token a command sends to the hub: from the environment, or from a private file that is
//! read again after a refusal, so that a replaced token works without a restart.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use tether_hub_link::operator_file::{self, Refused};

use crate::spec::Opt;

pub const VARIABLE: &str = "TETHER_HUB_API_TOKEN";
pub const FILE_VARIABLE: &str = "TETHER_HUB_API_TOKEN_FILE";
pub const FILE_OPTION: &str = "--token-file";
/// The longest file read: a token and its line ending.
const MAX_FILE: u64 = 4098;
/// The option every fleet command takes.
pub const OPTION: Opt = Opt::value(
    "token-file",
    "path",
    "Read the token from this private file (chmod 600) and not from the environment.",
);
/// How many tokens of the file are remembered as its own.
const REMEMBERED: usize = 8;

/// A file that holds one token.
struct TokenFile {
    path: PathBuf,
    /// The tokens read from it, latest last. Only these are ever replaced, so a token given
    /// another way, such as the one that records runs, keeps its place.
    read: Mutex<VecDeque<String>>,
}

impl TokenFile {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            read: Mutex::new(VecDeque::new()),
        }
    }

    fn token(&self, setting: &str) -> Result<String, String> {
        let bytes = operator_file::read(&self.path, true, MAX_FILE).map_err(|refused| {
            let why = match refused {
                Refused::Unreadable => "cannot be read. Give the absolute path of an existing file",
                Refused::Kind => "is a link, a folder or too long. Give a file with only the token",
                Refused::Owner => "belongs to someone else. Create it with your own account",
                Refused::Open => "can be read or changed by other accounts. Run chmod 600 on it",
            };
            format!("the file named by {setting} {why}")
        })?;
        let token = String::from_utf8(bytes)
            .ok()
            .map(|text| text.trim_end_matches(['\r', '\n']).to_owned())
            .filter(|token| crate::remote_connect::authorization(token).is_ok())
            .ok_or_else(|| {
                format!("the file named by {setting} does not hold one token and nothing else")
            })?;
        let mut read = self.read.lock().unwrap_or_else(PoisonError::into_inner);
        if !read.contains(&token) {
            if read.len() == REMEMBERED {
                read.pop_front();
            }
            read.push_back(token.clone());
        }
        Ok(token)
    }

    fn replacement(&self, used: &str) -> Option<String> {
        let own = self
            .read
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|token| token == used);
        if !own {
            return None;
        }
        self.token(FILE_VARIABLE).ok().filter(|token| token != used)
    }
}

/// What the environment said about the token when the program started.
#[derive(Clone, Default)]
pub struct Given {
    pub value: Option<String>,
    pub file: Option<OsString>,
}

impl Given {
    pub fn from_environment() -> Self {
        Self {
            value: std::env::var(VARIABLE).ok(),
            file: std::env::var_os(FILE_VARIABLE).filter(|path| !path.is_empty()),
        }
    }

    /// The token of this command: the file of `--token-file`, else the token in the environment,
    /// else the file the environment names. A file is remembered for [`replacement`].
    pub fn resolve(&self, option: Option<&str>) -> Result<Option<String>, String> {
        self.resolve_named(option, FILE_VARIABLE)
    }

    /// The token of a command that talks to the hub at `origin`: as [`Self::resolve`], else the
    /// one saved for exactly that hub. Without an origin nothing saved is looked at.
    pub fn resolve_for(
        &self,
        option: Option<&str>,
        origin: Option<&str>,
    ) -> Result<Option<String>, String> {
        match (self.resolve(option)?, origin) {
            (None, Some(origin)) => crate::profile::token(origin),
            (given, _) => Ok(given),
        }
    }

    /// The same for a token that has variables of its own; `file_variable` is named in errors.
    pub fn resolve_named(
        &self,
        option: Option<&str>,
        file_variable: &'static str,
    ) -> Result<Option<String>, String> {
        resolve(option, self.value.clone(), self.file.clone(), file_variable)
    }
}

static FILE: OnceLock<TokenFile> = OnceLock::new();

fn resolve(
    option: Option<&str>,
    value: Option<String>,
    file: Option<OsString>,
    file_variable: &'static str,
) -> Result<Option<String>, String> {
    let (path, setting) = match (option, value, file) {
        (Some(path), _, _) => (
            std::path::absolute(path)
                .map_err(|_| format!("{FILE_OPTION} needs the path of a file"))?,
            FILE_OPTION,
        ),
        (None, Some(token), _) => return Ok(Some(token)),
        (None, None, Some(path)) => (PathBuf::from(path), file_variable),
        (None, None, None) => return Ok(None),
    };
    let file = FILE.get_or_init(|| TokenFile::new(path.clone()));
    if file.path != path {
        return Err("only one token file can be used".into());
    }
    file.token(setting).map(Some)
}

/// The file `token` came from, for a process this one starts.
pub(crate) fn file_of(token: &str) -> Option<&'static Path> {
    let file = FILE.get()?;
    file.read
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .any(|read| read == token)
        .then_some(&file.path)
}

/// The token to use in place of `token`: the last one read from its file, or `token` itself when
/// it did not come from there.
pub(crate) fn current(token: &str) -> String {
    let latest = || {
        let read = FILE
            .get()?
            .read
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        read.iter()
            .any(|own| own == token)
            .then(|| read.back().cloned())
            .flatten()
    };
    latest().unwrap_or_else(|| token.to_owned())
}

/// What the token file holds now, after the hub refused `used`. None when `used` did not come
/// from the file, or the file holds nothing else.
pub(crate) fn replacement(used: &str) -> Option<String> {
    FILE.get()?.replacement(used)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn write(path: &Path, text: &str, mode: u32) {
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn a_replaced_file_gives_its_new_token_only_for_one_it_gave_before() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("token");
        write(&path, "first-token\n", 0o600);
        let file = TokenFile::new(path.clone());
        assert_eq!(file.token(FILE_VARIABLE).unwrap(), "first-token");
        assert_eq!(file.replacement("first-token"), None);
        write(&path, "second-token", 0o600);
        assert_eq!(file.replacement("run-token"), None);
        assert_eq!(
            file.replacement("first-token").as_deref(),
            Some("second-token")
        );
        for number in 0..20 {
            write(&path, &format!("token-{number}"), 0o600);
            file.token(FILE_VARIABLE).unwrap();
        }
        assert_eq!(file.read.lock().unwrap().len(), REMEMBERED);
    }

    #[test]
    fn a_file_others_can_read_or_that_holds_more_than_a_token_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("token");
        write(&path, "example-token", 0o644);
        let error = TokenFile::new(path.clone())
            .token(FILE_VARIABLE)
            .unwrap_err();
        assert!(error.contains(FILE_VARIABLE) && error.contains("chmod 600"));
        assert!(!error.contains("example-token") && !error.contains("/token"));
        for text in ["", "two words", "one\ntwo\n"] {
            write(&path, text, 0o600);
            assert!(TokenFile::new(path.clone()).token(FILE_VARIABLE).is_err());
        }
    }

    #[test]
    fn the_environment_s_token_wins_over_the_file_it_names() {
        let token = resolve(
            None,
            Some("from-value".into()),
            Some("/nowhere".into()),
            FILE_VARIABLE,
        );
        assert_eq!(token.unwrap().as_deref(), Some("from-value"));
        assert_eq!(resolve(None, None, None, FILE_VARIABLE).unwrap(), None);
    }
}

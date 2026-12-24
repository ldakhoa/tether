//! A program's settings file, and the commands that show and change it.
//!
//! The hub (`tether hub config …`) and a Mac (`tether serve config …`) each keep their settings
//! in one private JSON file in their state folder. This module holds what the two share: how one
//! [`Setting`] is described, how the file is read, checked and written, and the `config`
//! commands. Each program brings a [`SettingsFile`] with its own table.
//!
//! A setting comes from the first of these that gives it: its option, its environment variable,
//! the file, its default. The file looks like
//!
//! ```json
//! { "version": 1, "settings": { "lease-max": "2h", "queue-per-mac": 64 } }
//! ```
//!
//! Every value is written as the option takes it: text, or a whole number for a count. A setting
//! that takes a list may be written as a list of texts. The file
//! is private to its owner (0600), written atomically under a lock, and refused when it holds a
//! key the table does not know, a value of the wrong type, or a newer version.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

/// The version of the file's layout. A file with a higher one was written by a newer program.
pub const VERSION: u64 = 1;
/// The largest file that is read.
const MAX_BYTES: u64 = 64 * 1024;

/// When a changed setting takes effect on a running program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Apply {
    /// At once, for the next grant or renewal; nothing that runs is ended.
    Live,
    /// After the program restarts.
    Restart,
}

impl Apply {
    pub fn word(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Restart => "restart",
        }
    }
}

/// Where a setting's value comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Option,
    Variable,
    File,
    Default,
}

impl Source {
    pub fn word(self) -> &'static str {
        match self {
            Self::Option => "option",
            Self::Variable => "variable",
            Self::File => "file",
            Self::Default => "default",
        }
    }
}

/// What the value of a setting is, for whoever draws a control for it. The check decides what is
/// taken; a test holds the two together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// Text that only its check knows.
    Text,
    /// A whole number, from the first to the second.
    Count(u64, u64),
    /// A length of time in seconds, from the first to the second, such as `90s`, `5m` or `2h`.
    Span(u64, u64),
    /// Whole days with a `d`, from the first to the second, such as `30d`.
    Days(u64, u64),
    /// Bytes, from the first to the second, such as `500MiB`.
    Size(u64, u64),
    /// One of [`Setting::words`] and nothing else.
    Choice,
    /// `on` or `off`.
    Flag,
    /// Entries with commas between them.
    List,
    /// Where a file or a folder is.
    Path,
    /// Where something is reached, or who may stand in front of it.
    Address,
    /// A program the hub runs.
    Program,
}

impl Form {
    pub fn word(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Count(..) => "count",
            Self::Span(..) => "span",
            Self::Days(..) => "days",
            Self::Size(..) => "size",
            Self::Choice => "choice",
            Self::Flag => "flag",
            Self::List => "list",
            Self::Path => "path",
            Self::Address => "address",
            Self::Program => "program",
        }
    }
}

/// One setting.
pub struct Setting {
    /// The name in the file and `config`; the option is `--` and then the key.
    pub key: &'static str,
    /// The environment variable, if there is one.
    pub variable: Option<&'static str>,
    /// What the setting is when nothing gives it, as the option would take it.
    pub default: &'static str,
    pub apply: Apply,
    /// Whether the file may hold it.
    pub file: bool,
    /// Whether its value is a path, which `status` leaves out.
    pub path: bool,
    /// Whether the file writes it as a number when it is one.
    pub number: bool,
    /// Whether the file may write it as a list of texts. Its value is then the list as JSON.
    pub list: bool,
    /// What its value is.
    pub form: Form,
    /// The words it takes: all of them for a choice, else those beside what `form` says, such as
    /// `off` for a count that can be left out.
    pub words: &'static [&'static str],
    /// Whether only the computer the program runs on may change it. It names a path, an address
    /// or a program there.
    pub local_only: bool,
    /// Whether another computer may turn it off and not on again.
    pub off_only: bool,
    /// One line of help.
    pub help: &'static str,
    /// Checks a value and explains what is wrong with it. The second argument is how the message
    /// names the setting: `--lease-max`, or `lease-max in settings.json`.
    pub check: fn(&str, &str) -> Result<(), String>,
}

impl Setting {
    /// A setting the file may hold, whose value is neither a path nor a number.
    pub const fn new(
        key: &'static str,
        variable: Option<&'static str>,
        default: &'static str,
        apply: Apply,
        help: &'static str,
        check: fn(&str, &str) -> Result<(), String>,
    ) -> Self {
        Self {
            key,
            variable,
            default,
            apply,
            file: true,
            path: false,
            number: false,
            list: false,
            form: Form::Text,
            words: &[],
            local_only: false,
            off_only: false,
            help,
            check,
        }
    }

    /// Only an option or a variable gives it.
    pub const fn local(mut self) -> Self {
        self.file = false;
        self
    }

    pub const fn path(mut self) -> Self {
        self.path = true;
        self
    }

    pub const fn number(mut self) -> Self {
        self.number = true;
        self
    }

    /// The file may also hold a list of texts.
    pub const fn list(mut self) -> Self {
        self.list = true;
        self
    }

    pub const fn form(mut self, form: Form) -> Self {
        self.form = form;
        self
    }

    pub const fn words(mut self, words: &'static [&'static str]) -> Self {
        self.words = words;
        self
    }

    /// Only the computer the program runs on may change it.
    pub const fn local_only(mut self) -> Self {
        self.local_only = true;
        self
    }

    /// Another computer may turn it off, and not on again.
    pub const fn off_only(mut self) -> Self {
        self.off_only = true;
        self
    }

    pub fn option(&self) -> String {
        format!("--{}", self.key)
    }
}

/// The text of a setting and the words that name it in a message, by key.
pub type Lookup<'a> = &'a dyn Fn(&str) -> Option<(String, String)>;

/// The settings file of one program.
pub struct SettingsFile {
    /// Its name in the state folder.
    pub name: &'static str,
    /// The program that writes it, as a message names it: `tether-hub`.
    pub program: &'static str,
    /// The one that reads it, in the middle of a sentence: `the hub`.
    pub reader: &'static str,
    pub table: &'static [Setting],
    /// Checks the settings that are only right together.
    pub together: fn(Lookup) -> Result<(), String>,
}

impl SettingsFile {
    pub fn find(&self, key: &str) -> Option<&'static Setting> {
        self.table.iter().find(|setting| setting.key == key)
    }

    /// The setting `key`, or the sentence that says which ones there are.
    pub fn known(&self, key: &str) -> Result<&'static Setting, String> {
        self.find(key).ok_or_else(|| {
            let keys: Vec<&str> = self
                .table
                .iter()
                .filter(|s| s.file)
                .map(|s| s.key)
                .collect();
            format!(
                "There is no setting “{key}”. The settings are {}.",
                keys.join(", ")
            )
        })
    }

    /// Where the file is.
    pub fn path(&self, folder: &Path) -> PathBuf {
        folder.join(self.name)
    }

    /// How a message names the value of `key` in the file.
    pub fn label(&self, key: &str) -> String {
        format!("{key} in {}", self.name)
    }

    /// The values the file holds, each as the text its option takes. Nothing when the folder has
    /// no file. A file that is damaged, shared, a link, newer than this program, or holds a key or
    /// a value the table refuses is an error that names it.
    pub fn read(&self, folder: &Path) -> Result<BTreeMap<String, String>, String> {
        self.read_with(folder, true)
    }

    /// [`Self::read`], or with `strict` false the file's entries as they stand, including a key
    /// this program does not know or a value it refuses: what `config set` and `config unset` need
    /// to repair them. The trust checks on the file itself are the same.
    fn read_with(&self, folder: &Path, strict: bool) -> Result<BTreeMap<String, String>, String> {
        let path = self.path(folder);
        let name = path.display().to_string();
        match path.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(error) if error.kind() == io::ErrorKind::NotADirectory => {
                return Err(format!(
                    "{} is not a folder. Give the state folder with --state-dir.",
                    folder.display()
                ));
            }
            Err(error) => return Err(format!("Could not read {name}: {error}.")),
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(format!(
                    "{name} is a symbolic link. Replace it with a regular file that only you can read."
                ));
            }
            Ok(meta) if !meta.is_file() => {
                return Err(format!(
                    "{name} is not a regular file. Remove it or replace it with one."
                ));
            }
            Ok(_) => {}
        }
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)
            .map_err(|error| format!("Could not read {name}: {error}."))?;
        let meta = file
            .metadata()
            .map_err(|error| format!("Could not read {name}: {error}."))?;
        if meta.uid() != effective_user() {
            return Err(format!(
                "{name} belongs to another user. {} reads settings only from a file its own user owns.",
                capitalized(self.reader)
            ));
        }
        if meta.mode() & 0o077 != 0 {
            return Err(format!(
                "{name} can be read or changed by other users. Check what it says, then run chmod 600 on it."
            ));
        }
        let mut data = Vec::new();
        (&mut file)
            .take(MAX_BYTES + 1)
            .read_to_end(&mut data)
            .map_err(|error| format!("Could not read {name}: {error}."))?;
        if data.len() as u64 > MAX_BYTES {
            return Err(format!("{name} is larger than {} KiB.", MAX_BYTES / 1024));
        }
        self.parse(&data, &name, strict)
    }

    fn parse(
        &self,
        data: &[u8],
        name: &str,
        strict: bool,
    ) -> Result<BTreeMap<String, String>, String> {
        let damaged = |why: String| {
            format!("{name} is not valid: {why}. Fix it, or remove it to use the defaults.")
        };
        let value: Value =
            serde_json::from_slice(data).map_err(|error| damaged(error.to_string()))?;
        let Value::Object(mut top) = value else {
            return Err(damaged("it must be a JSON object".into()));
        };
        let version = top
            .remove("version")
            .and_then(|version| version.as_u64())
            .ok_or_else(|| damaged("it has no version number".into()))?;
        if version > VERSION {
            return Err(format!(
                "{name} was written by a newer {} (settings version {version}; this one reads {VERSION}). Update this program, or use the one that wrote it.",
                self.program
            ));
        }
        if version == 0 {
            return Err(damaged("its version must be 1 or more".into()));
        }
        let Some(Value::Object(settings)) = top.remove("settings") else {
            return Err(damaged("it needs a \"settings\" object".into()));
        };
        if let Some(extra) = top.keys().next() {
            return Err(damaged(format!("it has the unknown entry “{extra}”")));
        }
        let mut values = BTreeMap::new();
        for (key, raw) in settings {
            let known = self.find(&key).filter(|setting| setting.file);
            if strict {
                let setting = self
                    .find(&key)
                    .ok_or_else(|| damaged(format!("there is no setting “{key}”")))?;
                if !setting.file {
                    return Err(damaged(format!(
                        "“{key}” cannot be set in the file; give it with --{key} or {}",
                        setting.variable.unwrap_or("an option")
                    )));
                }
            }
            let text = match raw {
                Value::String(text) => text,
                Value::Number(number) if number.is_u64() => number.to_string(),
                Value::Array(items)
                    if known.is_some_and(|setting| setting.list)
                        && items.iter().all(Value::is_string) =>
                {
                    Value::Array(items).to_string()
                }
                _ => {
                    return Err(damaged(format!("“{key}” must be text or a whole number")));
                }
            };
            if strict && let Some(setting) = known {
                (setting.check)(&text, &self.label(&key))
                    .map_err(|error| format!("{name}: {}", sentence(&error)))?;
            }
            values.insert(key, text);
        }
        Ok(values)
    }

    /// The entries of the file for `keys` only, checked: the file must be one that can be trusted,
    /// but a wrong value of another setting does not matter to the command that asks.
    pub fn read_keys(
        &self,
        folder: &Path,
        keys: &[&str],
    ) -> Result<BTreeMap<String, String>, String> {
        let mut values = self.read_with(folder, false)?;
        values.retain(|key, _| keys.contains(&key.as_str()));
        for (key, text) in &values {
            if let Some(setting) = self.find(key).filter(|setting| setting.file) {
                (setting.check)(text, &self.label(key)).map_err(|error| {
                    format!("{}: {}", self.path(folder).display(), sentence(&error))
                })?;
            }
        }
        Ok(values)
    }

    /// Checks the entries of `values` as the program reads them, and those that belong together.
    /// An entry in `touched` must be valid. The others are the file's earlier content: one this
    /// program refuses is left out of the combined check, so that a file with several faults can
    /// be repaired one at a time, and `config check` still names each.
    fn check_values(
        &self,
        values: &BTreeMap<String, String>,
        touched: &[String],
    ) -> Result<(), String> {
        let mut usable = BTreeMap::new();
        for (key, text) in values {
            let checked = self
                .find(key)
                .filter(|setting| setting.file)
                .ok_or_else(|| format!("There is no setting “{key}”."))
                .and_then(|setting| {
                    (setting.check)(text, &self.label(key)).map_err(|error| sentence(&error))
                });
            match checked {
                Ok(()) => {
                    usable.insert(key.clone(), text.clone());
                }
                Err(error) if touched.contains(key) => return Err(error),
                Err(_) => {}
            }
        }
        (self.together)(&|key| usable.get(key).map(|text| (text.clone(), self.label(key))))
    }

    /// Whether the state folder belongs to the user running this command. A command run as another
    /// user (with sudo, say) would create a file the program then refuses; say so before it does.
    pub fn own_folder(&self, folder: &Path) -> Result<(), String> {
        match std::fs::metadata(folder) {
            Ok(meta) if meta.uid() != effective_user() => Err(format!(
                "The state folder {} belongs to another user, and a settings file written by this one would be refused by {reader}. Run this command as the user that runs {reader}.",
                folder.display(),
                reader = self.reader
            )),
            _ => Ok(()),
        }
    }

    /// The file's text for `values`.
    fn render(&self, values: &BTreeMap<String, String>) -> Value {
        let mut settings = Map::new();
        for (key, text) in values {
            let setting = self.find(key);
            let number = setting.is_some_and(|setting| setting.number);
            let list = setting
                .filter(|setting| setting.list)
                .and_then(|_| serde_json::from_str::<Vec<String>>(text).ok());
            let value = match (list, text.parse::<u64>()) {
                (Some(list), _) => json!(list),
                (None, Ok(n)) if number && text.bytes().all(|b| b.is_ascii_digit()) => json!(n),
                _ => json!(text),
            };
            settings.insert(key.clone(), value);
        }
        json!({"version": VERSION, "settings": settings})
    }

    /// Changes the file in `folder` and writes it atomically (0600). The caller holds the folder's
    /// lock, so two commands run at once do not lose each other's change. Nothing is written when
    /// `change` or the check of the whole result fails. Returns the values the file now holds.
    pub fn update_locked(
        &self,
        folder: &Path,
        change: impl FnOnce(&mut BTreeMap<String, String>) -> Result<(), String>,
        write: impl FnOnce(&Path, &Value) -> io::Result<()>,
    ) -> Result<BTreeMap<String, String>, String> {
        let mut values = self.read_with(folder, false)?;
        let before = values.clone();
        change(&mut values)?;
        let touched: Vec<String> = values
            .iter()
            .filter(|(key, text)| before.get(*key) != Some(*text))
            .map(|(key, _)| key.clone())
            .collect();
        self.check_values(&values, &touched)?;
        write(&self.path(folder), &self.render(&values)).map_err(|error| error.to_string())?;
        Ok(values)
    }

    /// What identifies the file as it is now, to tell later whether it changed.
    pub fn fingerprint(&self, folder: &Path) -> Fingerprint {
        Fingerprint(
            std::fs::symlink_metadata(self.path(folder))
                .ok()
                .map(|meta| (meta.ino(), meta.ctime(), meta.ctime_nsec(), meta.len())),
        )
    }
}

/// What identifies one version of the file, to tell whether it changed: its number, when it last
/// changed, and its length. The time is the one that a new owner or mode moves as well as a write,
/// since either can make a refused file usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fingerprint(Option<(u64, i64, i64, u64)>);

fn effective_user() -> u32 {
    // SAFETY: geteuid has no arguments and cannot fail.
    unsafe { libc::geteuid() }
}

/// `text` as a sentence: with one full stop, not two.
pub fn sentence(text: &str) -> String {
    if text.ends_with('.') {
        text.to_owned()
    } else {
        format!("{text}.")
    }
}

fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

// MARK: Writing in a state folder

/// Writes `value` to a temporary file beside `path` (0600), syncs it and renames it over `path`,
/// so a reader never sees half a file.
pub fn write_json<T: serde::Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let folder = path.parent().unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("state");
    let mut bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    bytes.push(b'\n');
    // Removed when it is dropped before the rename.
    let mut file = tempfile::Builder::new()
        .prefix(&format!(".{name}."))
        .tempfile_in(folder)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    // The rename itself is durable once the folder is synced.
    File::open(folder)?.sync_all()
}

/// An exclusive `flock` on a lock file, released when dropped.
pub struct Lock(File);

impl Lock {
    /// Waits until the lock is free.
    pub fn take(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)?;
        // SAFETY: flock on a descriptor this function owns; it only blocks until the lock is free.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(file))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // SAFETY: unlocks the descriptor this value owns.
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

// MARK: The config commands

/// What `config` does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Config {
    List { json: bool },
    Get(String),
    Set { key: String, value: String },
    Unset(String),
    Check,
    Path,
}

impl Config {
    /// Reads the words after `config`; a value may be several words, which are joined with spaces.
    pub fn parse(words: &[&str]) -> Option<Self> {
        Some(match words {
            [] | ["list"] => Self::List { json: false },
            ["get", key] => Self::Get((*key).to_owned()),
            ["set", key, value @ ..] if !value.is_empty() => Self::Set {
                key: (*key).to_owned(),
                value: value.join(" "),
            },
            ["unset", key] => Self::Unset((*key).to_owned()),
            ["check"] => Self::Check,
            ["path"] => Self::Path,
            _ => return None,
        })
    }
}

/// What an option or a variable gave, by key.
pub type Given = BTreeMap<&'static str, (String, Source)>;

/// Changes the file under the state folder's lock.
pub type Update<'a> =
    &'a dyn Fn(&mut dyn FnMut(&mut BTreeMap<String, String>)) -> Result<(), String>;

/// What the `config` commands of one program work on.
pub struct Configured<'a> {
    pub file: &'a SettingsFile,
    pub folder: &'a Path,
    /// What this command's own options and environment give.
    pub given: &'a Given,
    /// Opens the state folder, takes its lock and changes the file.
    pub update: Update<'a>,
    /// What follows a change of a setting that applies at once, or after a restart.
    pub applies: &'a dyn Fn(Apply) -> String,
    /// Starts the sentence of a change that a faulty file keeps from being used.
    pub unused: &'a str,
}

impl Configured<'_> {
    /// The value of `key` with where it comes from: its option, its variable or the file's.
    fn effective<'v>(
        &'v self,
        values: &'v BTreeMap<String, String>,
        key: &str,
    ) -> Option<(&'v str, Source)> {
        if let Some((value, source)) = self.given.get(key) {
            return Some((value, *source));
        }
        values.get(key).map(|value| (value.as_str(), Source::File))
    }

    fn text_and_label(
        &self,
        values: &BTreeMap<String, String>,
        key: &str,
    ) -> Option<(String, String)> {
        let (value, source) = self.effective(values, key)?;
        let label = match source {
            Source::File => self.file.label(key),
            _ => format!("--{key}"),
        };
        Some((value.to_owned(), label))
    }

    pub fn run(&self, config: &Config, out: &mut impl Write) -> Result<(), String> {
        let written = |error: io::Error| error.to_string();
        let name = self.file.name;
        match config {
            Config::Path => {
                writeln!(out, "{}", self.file.path(self.folder).display()).map_err(written)
            }
            Config::Check => {
                let values = self.file.read(self.folder)?;
                for setting in self.file.table {
                    if let Some((value, label)) = self.text_and_label(&values, setting.key) {
                        (setting.check)(&value, &label)?;
                    }
                }
                (self.file.together)(&|key| self.text_and_label(&values, key))?;
                writeln!(out, "The settings are valid ({} in {name}).", values.len())
                    .map_err(written)
            }
            Config::Get(key) => {
                let setting = self.file.known(key)?;
                let values = self.file.read(self.folder)?;
                let value = self
                    .effective(&values, setting.key)
                    .map_or(setting.default, |(value, _)| value);
                writeln!(out, "{value}").map_err(written)
            }
            Config::List { json } => {
                let values = self.file.read(self.folder)?;
                let rows = self.rows(&values);
                if *json {
                    let rows: Vec<_> = rows.iter().map(Row::json).collect();
                    writeln!(
                        out,
                        "{}",
                        serde_json::to_string_pretty(&json!({"settings": rows}))
                            .unwrap_or_default()
                    )
                    .map_err(written)
                } else {
                    write_table(&rows, name, out).map_err(written)
                }
            }
            Config::Set { key, value } => {
                let setting = self.file.known(key)?;
                if !setting.file {
                    return Err(format!(
                        "{} cannot be set in {name}. Give it with --{} or {}.",
                        setting.key,
                        setting.key,
                        setting.variable.unwrap_or("an option")
                    ));
                }
                (setting.check)(value, &setting.option())?;
                // The program may be started from another folder than this command.
                let value = if setting.path && !setting.list {
                    std::path::absolute(value)
                        .map_err(written)?
                        .to_string_lossy()
                        .into_owned()
                } else {
                    value.clone()
                };
                self.file.own_folder(self.folder)?;
                (self.update)(&mut |values| {
                    values.insert(setting.key.to_owned(), value.clone());
                })?;
                writeln!(
                    out,
                    "Set {} to {value}. {}",
                    setting.key,
                    self.outcome(Some(setting))
                )
                .map_err(written)?;
                self.hidden_note(setting, out).map_err(written)
            }
            Config::Unset(key) => {
                // A key this program does not know can still be removed: it is what another version
                // left behind, and the file is refused until it goes.
                let known = self.file.find(key);
                let shown = known.map_or(key.as_str(), |setting| setting.key);
                if !self.folder.is_dir() {
                    self.file.known(key)?;
                    return writeln!(out, "{shown} was not set in {name}.").map_err(written);
                }
                self.file.own_folder(self.folder)?;
                let mut removed = false;
                (self.update)(&mut |values| removed = values.remove(shown).is_some())?;
                if !removed {
                    self.file.known(key)?;
                    return writeln!(out, "{shown} was not set in {name}.").map_err(written);
                }
                let outcome = self.outcome(known);
                writeln!(
                    out,
                    "{}",
                    format!("Removed {shown} from {name}. {outcome}").trim_end()
                )
                .map_err(written)?;
                match known {
                    Some(setting) => self.hidden_note(setting, out).map_err(written),
                    None => Ok(()),
                }
            }
        }
    }

    /// What the change to `setting` just written does. A file with another fault is still refused
    /// as a whole, so nothing takes the change until that is repaired too.
    fn outcome(&self, setting: Option<&Setting>) -> String {
        match self.file.read(self.folder) {
            Ok(_) => setting.map_or_else(String::new, |setting| (self.applies)(setting.apply)),
            Err(why) => format!("{}: {why}", self.unused),
        }
    }

    /// A line when an option or a variable of this command's own environment hides the file.
    fn hidden_note(&self, setting: &Setting, out: &mut impl Write) -> io::Result<()> {
        match self.given.get(setting.key) {
            Some((_, Source::Variable)) => writeln!(
                out,
                "{} is set in this environment and wins over the file where it is set.",
                setting.variable.unwrap_or(setting.key)
            ),
            Some((_, Source::Option)) => {
                writeln!(out, "--{} on this command wins over the file.", setting.key)
            }
            _ => Ok(()),
        }
    }

    fn rows(&self, values: &BTreeMap<String, String>) -> Vec<Row> {
        self.file
            .table
            .iter()
            .map(|setting| {
                let (value, source) = self
                    .effective(values, setting.key)
                    .unwrap_or((setting.default, Source::Default));
                Row {
                    setting,
                    value: value.to_owned(),
                    source,
                    hidden: values
                        .get(setting.key)
                        .filter(|_| matches!(source, Source::Option | Source::Variable))
                        .cloned(),
                }
            })
            .collect()
    }
}

struct Row {
    setting: &'static Setting,
    value: String,
    source: Source,
    /// The file's value when an option or a variable hides it.
    hidden: Option<String>,
}

impl Row {
    fn json(&self) -> Value {
        json!({
            "key": self.setting.key,
            "value": self.value,
            "source": self.source.word(),
            "default": self.setting.default,
            "applies": self.setting.apply.word(),
            "file": self.setting.file,
            "help": self.setting.help,
            "hidden_file_value": self.hidden,
        })
    }
}

fn write_table(rows: &[Row], name: &str, out: &mut impl Write) -> io::Result<()> {
    let key = rows
        .iter()
        .map(|row| row.setting.key.len())
        .max()
        .unwrap_or(0);
    writeln!(
        out,
        "{:<key$}  {:<10}  {:<8}  {:<8}  HELP",
        "KEY", "VALUE", "FROM", "APPLIES"
    )?;
    for row in rows {
        writeln!(
            out,
            "{:<key$}  {:<10}  {:<8}  {:<8}  {}",
            row.setting.key,
            row.value,
            row.source.word(),
            row.setting.apply.word(),
            row.setting.help,
        )?;
        if let Some(hidden) = &row.hidden {
            writeln!(
                out,
                "{:<key$}  {hidden} in {name} is hidden by the {}",
                "",
                row.source.word()
            )?;
        }
    }
    Ok(())
}

//! `tether-fleet setup agent`: connects a coding agent on this machine to a hub.
//!
//! It shows what it would change in the client's own configuration and skill folder, and changes
//! them only with `--write`. No token is ever written: the entry names the variable or the file
//! that holds it. Every file and folder comes from [`Places`], so a test works in a folder of its
//! own and never reads this machine's configuration.
//!
//! The formats below are the ones the clients' public documentation gave on 2026-12-22.

use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use tether_fleet_client::http_client::HttpClient;
use tether_fleet_client::session::exit;
use tether_fleet_client::spec::{self, FleetDeviceAccess, Opt, Parsed};
use tether_fleet_client::token::{self, Given};
use tether_fleet_client::{caller, fleet_mcp, skill};
use tether_hub_link::service_headers::FLEET_VARIABLE as HEADERS_VARIABLE;

use super::edit;
use crate::profile;

/// The server's name in every client.
const NAME: &str = "tether-fleet";
const JSON_SECTION: &str = "mcpServers";
const TOML_SECTION: &str = "mcp_servers";
/// Added to a file's name for the copy of what it held before.
const BACKUP: &str = ".tether-backup";
/// The longest configuration file changed.
const MAX_CONFIG: u64 = 32 * 1024 * 1024;
/// How a skill folder says that this command wrote it, before the version.
const BY_SETUP: &str = "tether-fleet setup ";

const HELP: &str =
    "Usage: tether-fleet setup agent <claude-code|codex|antigravity|cursor|vscode|json> [options]
Shows the change to the agent's MCP configuration and skill folder, and makes it with --write.
No token is written: the entry names the variable or the file that holds it.
Use the switches of `tether-fleet mcp`. Build requests need --build-project. Device access needs --allow-devices.";

const OWN: &[Opt] = &[
    Opt::value(
        "scope",
        "user|project",
        "Set up your own account (the default) or the project in this folder.",
    ),
    Opt::flag("write", "Make the change that is shown."),
    Opt::flag("remove", "Take the entry and the skill out again."),
    Opt::value(
        "home",
        "folder",
        "Use this folder as your home folder, to try the command out.",
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Client {
    ClaudeCode,
    Codex,
    Antigravity,
    Cursor,
    VsCode,
    /// Any other client: printed, never written.
    Json,
}

impl Client {
    const ALL: [Client; 6] = [
        Client::ClaudeCode,
        Client::Codex,
        Client::Antigravity,
        Client::Cursor,
        Client::VsCode,
        Client::Json,
    ];

    fn word(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
            Self::Cursor => "cursor",
            Self::VsCode => "vscode",
            Self::Json => "json",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::Cursor => "Cursor",
            Self::VsCode => "VS Code",
            Self::Json => "Any client",
        }
    }

    /// How an entry of this client refers to a variable of the environment.
    fn reference(self, variable: &str) -> Option<String> {
        match self {
            // code.claude.com/docs/en/mcp, "Environment variable expansion in .mcp.json".
            // code.visualstudio.com/docs/agents/reference/mcp-configuration.
            Self::ClaudeCode | Self::VsCode => Some(format!("${{{variable}}}")),
            // cursor.com/docs/mcp, "Config interpolation".
            Self::Cursor => Some(format!("${{env:{variable}}}")),
            Self::Codex | Self::Antigravity | Self::Json => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    User,
    Project,
}

/// The folders that decide which files are read and written.
struct Places {
    home: PathBuf,
    project: PathBuf,
    codex_home: Option<PathBuf>,
    /// `CLAUDE_CONFIG_DIR` is set.
    claude_config_dir: bool,
    copilot_home: Option<PathBuf>,
}

impl Places {
    /// With `--home` the variables that move a client's folder are not read, so that nothing
    /// outside that folder is.
    fn of(home: Option<&str>) -> Result<Self, String> {
        let absolute = |path: PathBuf| {
            std::path::absolute(path).map_err(|_| String::from("cannot resolve a folder"))
        };
        let project = std::env::current_dir().map_err(|_| "cannot read the current folder")?;
        if let Some(home) = home {
            return Ok(Self {
                home: absolute(home.into())?,
                project,
                codex_home: None,
                claude_config_dir: false,
                copilot_home: None,
            });
        }
        let variable = |name: &str| {
            std::env::var_os(name)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        let home = variable("HOME")
            .filter(|home| home.is_absolute())
            .ok_or("set HOME to your home folder")?;
        Ok(Self {
            home,
            project,
            codex_home: variable("CODEX_HOME").map(absolute).transpose()?,
            claude_config_dir: variable("CLAUDE_CONFIG_DIR").is_some(),
            copilot_home: variable("COPILOT_HOME").map(absolute).transpose()?,
        })
    }

    /// The client's configuration file and skill folder, where its documents name them.
    fn files(&self, client: Client, scope: Scope) -> (Option<PathBuf>, Option<PathBuf>) {
        let user = scope == Scope::User;
        let root = if user { &self.home } else { &self.project };
        let pair = |config: PathBuf, skills: PathBuf| {
            (
                Some(config),
                Some(skills.join("skills").join(skill::FOLDER)),
            )
        };
        match client {
            // code.claude.com/docs/en/mcp ("MCP installation scopes") and /en/skills. The
            // documents do not say where user servers go when CLAUDE_CONFIG_DIR is set.
            Client::ClaudeCode if user && self.claude_config_dir => (None, None),
            Client::ClaudeCode => pair(
                root.join(if user { ".claude.json" } else { ".mcp.json" }),
                root.join(".claude"),
            ),
            // developers.openai.com/codex/mcp, /codex/skills and /codex/config-advanced.
            Client::Codex => {
                let folder = match (&self.codex_home, user) {
                    (Some(folder), true) => folder.clone(),
                    _ => root.join(".codex"),
                };
                pair(folder.join("config.toml"), root.join(".agents"))
            }
            // antigravity.google/docs/mcp and /docs/skills.
            Client::Antigravity => {
                let folder = if user {
                    self.home.join(".gemini").join("config")
                } else {
                    self.project.join(".agents")
                };
                pair(folder.join("mcp_config.json"), folder)
            }
            // cursor.com/docs/mcp and /docs/skills.
            Client::Cursor => pair(root.join(".cursor").join("mcp.json"), root.join(".cursor")),
            // code.visualstudio.com/docs/agents/reference/mcp-configuration and
            // agent-skills-reference. The older `.vscode/mcp.json` is deprecated there.
            Client::VsCode if user => {
                let folder = self
                    .copilot_home
                    .clone()
                    .unwrap_or_else(|| self.home.join(".copilot"));
                pair(folder.join("mcp-config.json"), folder)
            }
            Client::VsCode => pair(self.project.join(".mcp.json"), self.project.join(".github")),
            Client::Json => (None, None),
        }
    }
}

/// What the entry has to run.
struct Server {
    command: String,
    args: Vec<String>,
    /// The variables of the client's environment the server needs.
    variables: Vec<&'static str>,
    token_file: Option<String>,
    /// The `mcp` switches among `args`.
    switches: Vec<String>,
}

fn server(parsed: &Parsed, given: &Given) -> Result<Server, String> {
    FleetDeviceAccess::parse(parsed)?;
    fleet_mcp::build_project(parsed)?;
    if parsed.value("agent-label").is_some() {
        caller::label(parsed)?;
    }
    let origin = profile::origin(parsed.value("hub"))?;
    // Checks the address the way the server will; nothing is sent.
    let origin = HttpClient::hub(&origin, "--hub", Some("setup-check"))?.hub_origin();
    let token_file = parsed
        .value("token-file")
        .map(|path| {
            std::path::absolute(path)
                .ok()
                .filter(|path| path.is_file())
                .and_then(|path| path.into_os_string().into_string().ok())
                .ok_or("--token-file needs an existing file")
        })
        .transpose()?;
    let mut switches = Vec::new();
    for option in fleet_mcp::OPTIONS {
        if parsed.has(option.long) {
            switches.push(format!("--{}", option.long));
        } else if let Some(value) = parsed.value(option.long) {
            let value = match option.long {
                // The client starts the server somewhere else.
                "allow-files" => FleetDeviceAccess::folder(parsed)?
                    .and_then(|folder| folder.into_os_string().into_string().ok())
                    .ok_or("--allow-files needs an existing folder")?,
                "allow-hosts" => FleetDeviceAccess::hosts(parsed)?
                    .map(|hosts| hosts.to_string())
                    .unwrap_or_default(),
                _ => value.to_owned(),
            };
            switches.extend([format!("--{}", option.long), value]);
        }
    }
    // The server finds the token `tether lend` saved for this hub by itself.
    let saved = token_file.is_none()
        && given.value.is_none()
        && given.file.is_none()
        && profile::token(&origin)?.is_some();
    let mut args = vec!["mcp".to_owned(), "--hub".to_owned(), origin];
    if let Some(path) = &token_file {
        args.extend([token::FILE_OPTION.to_owned(), path.clone()]);
    }
    args.extend(switches.iter().cloned());
    let mut variables = Vec::new();
    if token_file.is_none() && !saved {
        variables.push(if given.value.is_none() && given.file.is_some() {
            token::FILE_VARIABLE
        } else {
            token::VARIABLE
        });
    }
    if std::env::var_os(HEADERS_VARIABLE).is_some_and(|value| !value.is_empty()) {
        variables.push(HEADERS_VARIABLE);
    }
    Ok(Server {
        command: program()?,
        args,
        variables,
        token_file,
        switches,
    })
}

/// The path the client runs: the `tether-fleet` on PATH when it is this program, because that
/// one keeps its name through an update, and this program's own path otherwise.
fn program() -> Result<String, String> {
    let current = std::env::current_exe().map_err(|_| "cannot find this program's path")?;
    let real = current.canonicalize().unwrap_or_else(|_| current.clone());
    let found = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .filter(|folder| folder.is_absolute())
            .map(|folder| folder.join(NAME))
            .find(|candidate| candidate.canonicalize().is_ok_and(|file| file == real))
    });
    found
        .unwrap_or(current)
        .into_os_string()
        .into_string()
        .map_err(|_| "the path of tether-fleet is not UTF-8".into())
}

/// A string that names a variable rather than holding a value. `${NAME:-text}`, which holds a
/// value for when the variable is missing, does not count.
fn is_reference(value: &Value) -> bool {
    let name = value
        .as_str()
        .and_then(|text| text.strip_prefix("${")?.strip_suffix('}'));
    name.is_some_and(|name| {
        let (name, input) = match (name.strip_prefix("env:"), name.strip_prefix("input:")) {
            (Some(name), _) => (name, false),
            (None, Some(name)) => (name, true),
            (None, None) => (name, false),
        };
        let plain = |ch: char| ch.is_ascii_alphanumeric() || ch == '_' || (input && ch == '-');
        !name.is_empty() && name.chars().all(plain)
    })
}

/// The entry's fields this command sets, merged with the entry that is there.
struct Fields {
    fields: Vec<(&'static str, Value)>,
    /// The entry names a token file of its own, which stays.
    keeps_file: bool,
}

fn fields(client: Client, server: &Server, existing: Option<&Value>) -> Result<Fields, String> {
    let old = |key: &str| existing.and_then(|entry| entry.get(key));
    if ["url", "serverUrl", "httpUrl"]
        .iter()
        .any(|key| old(key).is_some())
    {
        return Err(format!(
            "already has a {NAME} server reached over the network; remove or rename it first"
        ));
    }
    let environment = old("env").and_then(Value::as_object);
    let value_of = |name: &str| environment.and_then(|environment| environment.get(name));
    // Codex has no references inside `env`: what stands there is the value itself.
    let literal = |value: &Value| client == Client::Codex || !is_reference(value);
    if value_of(token::VARIABLE).is_some_and(literal) {
        return Err(format!(
            "holds a token in its {NAME} entry; remove it there and run this again"
        ));
    }
    let keeps_file =
        server.token_file.is_none() && value_of(token::FILE_VARIABLE).is_some_and(literal);
    let managed = [token::VARIABLE, token::FILE_VARIABLE];
    let wanted = server
        .variables
        .iter()
        .copied()
        .filter(|name| !(keeps_file && managed.contains(name)));
    let replaced = |name: &str| !keeps_file && managed.contains(&name);

    let mut fields = Vec::new();
    if matches!(client, Client::ClaudeCode | Client::Cursor | Client::VsCode) {
        fields.push(("type", json!("stdio")));
    }
    fields.push(("command", json!(server.command)));
    fields.push(("args", json!(server.args)));
    if client == Client::Codex {
        // `env_vars` names variables Codex passes on from its own environment.
        let old_names = old("env_vars").and_then(Value::as_array);
        let mut names = old_names.cloned().unwrap_or_default();
        names.retain(|entry| {
            let name = entry
                .as_str()
                .or_else(|| entry.get("name").and_then(Value::as_str));
            name.is_none_or(|name| !replaced(name))
        });
        for variable in wanted {
            let there = names.iter().any(|entry| {
                entry.as_str() == Some(variable)
                    || entry.get("name").and_then(Value::as_str) == Some(variable)
            });
            if !there {
                names.push(json!(variable));
            }
        }
        if !names.is_empty() || old_names.is_some() {
            fields.push(("env_vars", Value::Array(names)));
        }
    } else if client.reference("").is_some() {
        let mut values = environment.cloned().unwrap_or_default();
        values.retain(|name, _| !replaced(name));
        for variable in wanted {
            if let Some(reference) = client.reference(variable) {
                values.insert(variable.to_owned(), json!(reference));
            }
        }
        if !values.is_empty() || environment.is_some() {
            fields.push(("env", Value::Object(values)));
        }
    }
    // A server without a list of tools offers none in this file's format.
    if client == Client::VsCode && old("tools").is_none() {
        fields.push(("tools", json!(["*"])));
    }
    Ok(Fields { fields, keeps_file })
}

/// An entry as it may be shown: values written into it stay out of the terminal.
fn hidden(mut entry: Value) -> Value {
    if let Some(entry) = entry.as_object_mut() {
        for (key, value) in entry.iter_mut() {
            match (key.as_str(), value) {
                ("env" | "headers" | "http_headers", Value::Object(values)) => {
                    for value in values.values_mut() {
                        if !is_reference(value) {
                            *value = json!("(hidden)");
                        }
                    }
                }
                ("bearer_token" | "authorization", value) => *value = json!("(hidden)"),
                _ => (),
            }
        }
    }
    entry
}

/// A configuration file as it is and as it would be.
struct Config {
    path: PathBuf,
    old: Option<String>,
    new: String,
    mode: u32,
    before: Option<Value>,
    after: Option<Value>,
    keeps_file: bool,
}

impl Config {
    fn changes(&self) -> bool {
        self.new != self.old.as_deref().unwrap_or_default()
    }

    /// `server` is `None` to take the entry out.
    fn plan(
        client: Client,
        scope: Scope,
        path: PathBuf,
        server: Option<&Server>,
    ) -> Result<Self, String> {
        let fresh = if scope == Scope::User { 0o600 } else { 0o644 };
        let (old, mode) = read(&path, fresh)?;
        let shown = path.display().to_string();
        let refused = |why: String| format!("{shown} {why}. Nothing was changed.");
        let text = old.as_deref().unwrap_or_default();
        let toml = client == Client::Codex;
        let entry = |text: &str| {
            if toml {
                edit::toml_entry(text, TOML_SECTION, NAME)
            } else {
                edit::json_entry(text, JSON_SECTION, NAME)
            }
        };
        let before = entry(text).map_err(refused)?;
        let mut keeps_file = false;
        let new = match server {
            Some(server) => {
                let merged = fields(client, server, before.as_ref()).map_err(refused)?;
                keeps_file = merged.keeps_file;
                if toml {
                    edit::toml_put(text, TOML_SECTION, NAME, &merged.fields)
                } else {
                    edit::json_put(text, JSON_SECTION, NAME, &merged.fields)
                }
            }
            None => {
                // An entry over the network is not one this command wrote.
                if before.as_ref().is_some_and(|entry| {
                    entry.get("url").is_some() || entry.get("serverUrl").is_some()
                }) {
                    return Err(refused(format!(
                        "has a {NAME} server this command did not write"
                    )));
                }
                if toml {
                    edit::toml_take(text, TOML_SECTION, NAME)
                } else {
                    edit::json_take(text, JSON_SECTION, NAME)
                }
            }
        }
        .map_err(refused)?;
        let after = entry(&new).map_err(refused)?;
        let config = Self {
            path,
            old,
            new,
            mode,
            before,
            after,
            keeps_file,
        };
        if config.changes() && config.mode & 0o200 == 0 {
            return Err(refused("is read-only".into()));
        }
        Ok(config)
    }

    fn backup(&self) -> PathBuf {
        let mut name = self.path.clone().into_os_string();
        name.push(BACKUP);
        name.into()
    }

    /// Writes the new text beside the file and moves it over, after keeping a copy of the old.
    fn write(&self, scope: Scope) -> Result<(), String> {
        let folder = self.path.parent().ok_or("the file has no folder")?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(if scope == Scope::User { 0o700 } else { 0o755 })
            .create(folder)
            .map_err(|_| format!("cannot create {}", folder.display()))?;
        let unchanged = || {
            let (now, _) = read(&self.path, self.mode)?;
            if now == self.old {
                Ok(())
            } else {
                Err(format!(
                    "{} changed while it was read. Nothing was changed; run this again.",
                    self.path.display()
                ))
            }
        };
        unchanged()?;
        if let Some(old) = &self.old {
            replace(&self.backup(), old, self.mode)?;
            unchanged()?;
        }
        replace(&self.path, &self.new, self.mode)
    }
}

/// The text and mode of an ordinary file of this account, or `None` and `fresh` when it is not
/// there.
fn read(path: &Path, fresh: u32) -> Result<(Option<String>, u32), String> {
    let refused = |why: &str| Err(format!("{} {why}. Nothing was changed.", path.display()));
    let info = match fs::symlink_metadata(path) {
        Ok(info) => info,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok((None, fresh)),
        Err(_) => return refused("cannot be looked at"),
    };
    if info.file_type().is_symlink() {
        return refused("is a link; change the file it points to yourself");
    }
    if !info.is_file() {
        return refused("is not a file");
    }
    if info.uid() != rustix::process::geteuid().as_raw() {
        return refused("belongs to another account");
    }
    if info.len() > MAX_CONFIG {
        return refused("is too large to change");
    }
    match fs::read_to_string(path) {
        Ok(text) => Ok((Some(text), info.permissions().mode() & 0o777)),
        Err(_) => refused("cannot be read as text"),
    }
}

/// A private temporary file moved over `path`, which keeps `mode`.
fn replace(path: &Path, text: &str, mode: u32) -> Result<(), String> {
    let cannot = |_| format!("cannot write {}", path.display());
    let folder = path.parent().ok_or("the file has no folder")?;
    let mut file = tempfile::Builder::new()
        .prefix(".tether-")
        .tempfile_in(folder)
        .map_err(cannot)?;
    file.write_all(text.as_bytes()).map_err(cannot)?;
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))
        .map_err(cannot)?;
    file.as_file().sync_all().map_err(cannot)?;
    file.persist(path)
        .map_err(|_| format!("cannot write {}", path.display()))?;
    Ok(())
}

/// What happens to the skill's folder.
struct Skill {
    folder: PathBuf,
    state: String,
    write: Vec<(&'static str, &'static str)>,
    delete: Vec<String>,
    manifest: Option<String>,
    /// The manifest goes, and the folder when it is then empty.
    forget: bool,
}

impl Skill {
    fn left(folder: PathBuf, state: impl Into<String>) -> Self {
        Self {
            folder,
            state: state.into(),
            write: Vec::new(),
            delete: Vec::new(),
            manifest: None,
            forget: false,
        }
    }

    fn changes(&self) -> bool {
        !self.write.is_empty() || !self.delete.is_empty() || self.manifest.is_some() || self.forget
    }

    /// Files edited since they were written are kept.
    fn install(folder: PathBuf, client: Client) -> Result<Self, String> {
        let old = match skill::inspect(&folder)? {
            skill::State::Absent => None,
            skill::State::Ours(_) => skill::read_manifest(&folder),
            skill::State::Foreign(files) => {
                return Err(format!(
                    "{} already holds {}, which Tether did not write. Move it away and run this \
                     again. Nothing was changed.",
                    folder.display(),
                    files.join(", ")
                ));
            }
            skill::State::Blocked(why) => return Err(why),
        };
        // A folder `tether skill install` wrote stays that command's to remove.
        let by = match &old {
            Some(manifest) if !manifest.installed_by.starts_with(BY_SETUP) => {
                manifest.installed_by.clone()
            }
            _ => format!("{BY_SETUP}{}", env!("CARGO_PKG_VERSION")),
        };
        let mut write = Vec::new();
        let mut kept = Vec::new();
        let mut digests = BTreeMap::new();
        for (name, content) in skill::FILES {
            let recorded = old.as_ref().and_then(|old| old.digests.get(*name));
            let wanted = skill::digest(content.as_bytes());
            match fs::read(folder.join(name)) {
                Ok(now) if now == content.as_bytes() => (),
                Ok(now) if recorded == Some(&skill::digest(&now)) => {
                    write.push((*name, *content));
                }
                Ok(_) => {
                    kept.push(*name);
                    if let Some(recorded) = recorded {
                        digests.insert((*name).to_owned(), recorded.clone());
                    }
                    continue;
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    write.push((*name, *content));
                }
                Err(_) => {
                    return Err(format!("cannot read {}", folder.join(name).display()));
                }
            }
            digests.insert((*name).to_owned(), wanted);
        }
        let mut agents = old
            .as_ref()
            .map(|old| old.agents.clone())
            .unwrap_or_default();
        if !agents.iter().any(|agent| agent == client.word()) {
            agents.push(client.word().to_owned());
        }
        let text = skill::manifest_text(&by, &digests, &agents);
        let manifest = (fs::read_to_string(folder.join(skill::MANIFEST))
            .ok()
            .as_deref()
            != Some(text.as_str()))
        .then_some(text);
        let mut state = String::from(match &old {
            None => "will be installed",
            Some(_) if write.is_empty() && manifest.is_none() => "up to date",
            Some(_) => "will be updated",
        });
        if !kept.is_empty() {
            state.push_str(&format!("; keeps {}, edited here", kept.join(" and ")));
        }
        Ok(Self {
            folder,
            state,
            write,
            delete: Vec::new(),
            manifest,
            forget: false,
        })
    }

    /// Only what this command wrote and nobody edited goes.
    fn remove(folder: PathBuf, client: Client) -> Result<Self, String> {
        match skill::inspect(&folder)? {
            skill::State::Absent => return Ok(Self::left(folder, "not installed")),
            skill::State::Ours(_) => (),
            _ => return Ok(Self::left(folder, "left in place: Tether did not write it")),
        }
        let Some(manifest) = skill::read_manifest(&folder) else {
            return Ok(Self::left(folder, "left in place: Tether did not write it"));
        };
        if !manifest.installed_by.starts_with(BY_SETUP) {
            return Ok(Self::left(
                folder,
                "left in place: `tether skill uninstall` removes it",
            ));
        }
        let others = manifest
            .agents
            .iter()
            .filter(|agent| *agent != client.word())
            .cloned()
            .collect::<Vec<_>>();
        if !others.is_empty() {
            let mut left = Self::left(folder, format!("stays for {}", others.join(", ")));
            if others != manifest.agents {
                left.manifest = Some(skill::manifest_text(
                    &manifest.installed_by,
                    &manifest.digests,
                    &others,
                ));
            }
            return Ok(left);
        }
        let mut delete = Vec::new();
        let mut kept = Vec::new();
        for name in &manifest.files {
            match fs::read(folder.join(name)) {
                Ok(now) if manifest.digests.get(name) == Some(&skill::digest(&now)) => {
                    delete.push(name.clone());
                }
                Ok(_) => kept.push(name.clone()),
                Err(_) => (),
            }
        }
        let mut removed = Self::left(folder, "will be removed");
        removed.delete = delete;
        if kept.is_empty() {
            removed.forget = true;
        } else {
            removed.state = format!("keeps {}, edited here", kept.join(" and "));
            // The folder stays known as Tether's.
            removed.manifest = Some(skill::manifest_text(
                &manifest.installed_by,
                &manifest.digests,
                &[],
            ));
        }
        Ok(removed)
    }

    fn apply(&self) -> Result<(), String> {
        if !self.write.is_empty() || self.manifest.is_some() {
            fs::create_dir_all(&self.folder)
                .map_err(|_| format!("cannot create {}", self.folder.display()))?;
        }
        for (name, content) in &self.write {
            skill::write_atomically(&self.folder, name, content)?;
        }
        if let Some(manifest) = &self.manifest {
            skill::write_atomically(&self.folder, skill::MANIFEST, manifest)?;
        }
        let remove = |name: &str| match fs::remove_file(self.folder.join(name)) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(format!(
                "cannot remove {}",
                self.folder.join(name).display()
            )),
            _ => Ok(()),
        };
        for name in &self.delete {
            remove(name)?;
        }
        if self.forget {
            remove(skill::MANIFEST)?;
            // Stays when something else is in it.
            let _ = fs::remove_dir(&self.folder);
        }
        Ok(())
    }
}

/// Everything one run shows, and does with `--write`.
struct Plan<'a> {
    client: Client,
    scope: Scope,
    server: Option<&'a Server>,
    /// `None` when the client's file is not known: the entry is printed.
    config: Option<Config>,
    skill: Option<Skill>,
}

impl<'a> Plan<'a> {
    /// Reads and checks everything before anything is written. `server` is `None` to remove.
    fn new(
        client: Client,
        scope: Scope,
        places: &Places,
        server: Option<&'a Server>,
    ) -> Result<Self, String> {
        let (config, folder) = places.files(client, scope);
        let config = config
            .map(|path| Config::plan(client, scope, path, server))
            .transpose()?;
        let skill = folder
            .map(|folder| match server {
                Some(_) => Skill::install(folder, client),
                None => Skill::remove(folder, client),
            })
            .transpose()?;
        Ok(Self {
            client,
            scope,
            server,
            config,
            skill,
        })
    }

    fn changes(&self) -> bool {
        self.config.as_ref().is_some_and(Config::changes)
            || self.skill.as_ref().is_some_and(Skill::changes)
    }

    fn write(&self) -> Result<(), String> {
        let Some(config) = &self.config else {
            let instead = if self.server.is_some() {
                "Run it without --write and copy the entry it shows."
            } else {
                "Take the entry out yourself."
            };
            return Err(format!(
                "there is no file this command can write for {}. {instead}",
                self.client.name()
            ));
        };
        if config.changes() {
            config.write(self.scope)?;
        }
        match &self.skill {
            Some(skill) if skill.changes() => skill.apply(),
            _ => Ok(()),
        }
    }

    fn entry_after(&self) -> Result<Option<Value>, String> {
        match (&self.config, self.server) {
            (Some(config), _) => Ok(config.after.clone()),
            (None, Some(server)) => Ok(Some(Value::Object(
                fields(self.client, server, None)?
                    .fields
                    .into_iter()
                    .map(|(key, value)| (key.to_owned(), value))
                    .collect::<Map<_, _>>(),
            ))),
            (None, None) => Ok(None),
        }
    }

    fn token_from(&self) -> Option<String> {
        let server = self.server?;
        if let Some(path) = &server.token_file {
            return Some(format!("the file {path}"));
        }
        if self.config.as_ref().is_some_and(|config| config.keeps_file) {
            return Some("the file the entry already names".into());
        }
        let named = [token::VARIABLE, token::FILE_VARIABLE];
        let Some(variable) = (server.variables.iter()).find(|name| named.contains(name)) else {
            return Some("the one tether lend saved for this user".into());
        };
        Some(match self.client {
            Client::Antigravity => format!("the variable {variable}, if Antigravity passes it on"),
            Client::Json => format!("the variable {variable} in the server's environment"),
            client => format!("the variable {variable} where {} starts", client.name()),
        })
    }

    fn notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        let variables = self
            .server
            .filter(|_| !self.config.as_ref().is_some_and(|config| config.keeps_file))
            .map(|server| server.variables.as_slice())
            .unwrap_or_default();
        match (self.client, self.scope) {
            (Client::ClaudeCode, Scope::User) if self.config.is_none() => notes.push(format!(
                "CLAUDE_CONFIG_DIR is set, and the documents do not say which file holds your \
                 servers then. {} yourself, or use --scope project.",
                if self.server.is_some() {
                    "Add the entry"
                } else {
                    "Take the entry out"
                }
            )),
            (Client::ClaudeCode, Scope::User) => {
                notes.push("Quit Claude Code first: it rewrites this file while it runs.".into());
            }
            (Client::ClaudeCode, Scope::Project) => notes.push(
                "Claude Code asks you to approve a server from .mcp.json the first time.".into(),
            ),
            (Client::Codex, Scope::Project) => notes
                .push("Codex reads a project's configuration only in a project you trust.".into()),
            (Client::VsCode, _) => notes.push(
                "This is the file GitHub Copilot reads. An older .vscode/mcp.json stays as it is."
                    .into(),
            ),
            (Client::Antigravity, _) if !variables.is_empty() => notes.push(format!(
                "Antigravity does not say how a server gets variables. If it reports that {} is \
                 missing, run this again with --token-file.",
                variables.join(" or ")
            )),
            (Client::Json, _) if !variables.is_empty() => notes.push(format!(
                "Give the server {} the way your client passes variables on.",
                variables.join(" and ")
            )),
            _ => (),
        }
        if self.client == Client::Cursor && !variables.is_empty() {
            notes.push(
                "If Cursor reports that the token is missing, run this again with --token-file."
                    .into(),
            );
        }
        if self.scope == Scope::Project
            && self
                .config
                .as_ref()
                .is_some_and(|config| config.changes() && config.old.is_some())
        {
            notes.push(format!("Do not commit the {BACKUP} copy beside the file."));
        }
        notes
    }

    fn json(&self, written: bool) -> Result<Value, String> {
        let path = |path: &Path| path.display().to_string();
        Ok(json!({
            "client": self.client.word(),
            "scope": if self.scope == Scope::User { "user" } else { "project" },
            "file": self.config.as_ref().map(|config| path(&config.path)),
            "entry": {
                "before": self.config.as_ref().and_then(|config| config.before.clone()).map(hidden),
                "after": self.entry_after()?.map(hidden),
            },
            "skill": self.skill.as_ref().map(|skill| {
                json!({"folder": path(&skill.folder), "state": skill.state})
            }),
            "switches": self.server.map(|server| server.switches.as_slice()),
            "tokenFrom": self.token_from(),
            "notes": self.notes(),
            "changed": self.changes(),
            "written": written && self.changes(),
        }))
    }

    /// An entry as its own file would show it.
    fn shown(&self, entry: Option<Value>) -> String {
        let Some(entry) = entry.map(hidden) else {
            return format!("  (no {NAME} entry)\n");
        };
        let text = match (self.client, &entry) {
            (Client::Codex, Value::Object(keys)) => {
                let mut text = format!("[{TOML_SECTION}.{NAME}]");
                for (key, value) in keys {
                    text.push_str(&format!("\n{key} = {}", edit::toml_value(value)));
                }
                text
            }
            _ => format!(
                "\"{NAME}\": {}",
                serde_json::to_string_pretty(&entry).unwrap_or_default()
            ),
        };
        text.lines().map(|line| format!("  {line}\n")).collect()
    }

    fn text(&self, written: bool) -> Result<String, String> {
        let scope = if self.scope == Scope::User {
            "your account"
        } else {
            "this project"
        };
        let mut text = format!("{}, {scope}\n", self.client.name());
        if let Some(config) = &self.config {
            text.push_str(&format!("File: {}\n", config.path.display()));
            text.push_str("Now:\n");
            text.push_str(&self.shown(config.before.clone()));
        }
        text.push_str(if self.server.is_some() {
            "Entry:\n"
        } else {
            "After:\n"
        });
        text.push_str(&self.shown(self.entry_after()?));
        if let Some(skill) = &self.skill {
            text.push_str(&format!(
                "Skill: {} ({})\n",
                skill.folder.display(),
                skill.state
            ));
        }
        if let Some(server) = self.server {
            let switches = if server.switches.is_empty() {
                "none; the server only reads fleet records".into()
            } else {
                server.switches.join(" ")
            };
            text.push_str(&format!("Switches: {switches}\n"));
        }
        if let Some(from) = self.token_from() {
            text.push_str(&format!("Token: {from}. It is not written.\n"));
        }
        for note in self.notes() {
            text.push_str(&note);
            text.push('\n');
        }
        let last = if written && self.changes() {
            let backup = self
                .config
                .as_ref()
                .filter(|config| config.changes() && config.old.is_some())
                .map(|config| format!(" The earlier file is {}.", config.backup().display()))
                .unwrap_or_default();
            format!(
                "Written.{backup} Restart {} to load it.\n",
                self.client.name()
            )
        } else if self.config.is_none() {
            String::new()
        } else if self.changes() {
            "Nothing was changed. Run this again with --write to make the change.\n".into()
        } else {
            "Already as asked. Nothing to change.\n".into()
        };
        text.push_str(&last);
        Ok(text)
    }
}

fn listed<'a>(options: impl IntoIterator<Item = &'a Opt>) -> String {
    options
        .into_iter()
        .map(|option| {
            let value = option
                .value
                .map(|value| format!(" <{value}>"))
                .unwrap_or_default();
            format!("  --{}{value}\n      {}\n", option.long, option.help)
        })
        .collect()
}

/// The options `setup agent` adds to those of every command.
pub fn options_help() -> String {
    listed(OWN.iter().chain(fleet_mcp::OPTIONS))
}

/// `tether-fleet setup agent …`, with every argument of the command line.
pub fn run(args: &[String], common: &[Opt], given: &Given) -> Result<i32, String> {
    let options = common
        .iter()
        .chain(fleet_mcp::OPTIONS)
        .chain(OWN)
        .collect::<Vec<_>>();
    let parsed = spec::parse(args, &options)?;
    if parsed.has("help") {
        print!("{HELP}\n\n{}", listed(options));
        return Ok(exit::OK);
    }
    if let Some(option) = options
        .iter()
        .find(|option| parsed.values(option.long).len() > 1)
    {
        return Err(format!("pass --{} only once", option.long));
    }
    let words = parsed
        .positionals
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let ["setup", "agent", word] = words.as_slice() else {
        return Err("name one client: tether-fleet setup agent --help".into());
    };
    if !parsed.rest.is_empty() {
        return Err("unexpected arguments; try tether-fleet setup agent --help".into());
    }
    let client = Client::ALL
        .into_iter()
        .find(|client| client.word() == *word)
        .ok_or("the client is claude-code, codex, antigravity, cursor, vscode or json")?;
    let scope = match parsed.value("scope") {
        None | Some("user") => Scope::User,
        Some("project") => Scope::Project,
        Some(_) => return Err("--scope is user or project".into()),
    };
    let remove = parsed.has("remove");
    if remove && client == Client::Json {
        return Err("there is nothing to remove for json".into());
    }
    let places = Places::of(parsed.value("home"))?;
    let server = (!remove).then(|| server(&parsed, given)).transpose()?;
    let plan = Plan::new(client, scope, &places, server.as_ref())?;
    // The report is made before the change and printed after it, so it says what was done.
    let written = parsed.has("write");
    let json = parsed.has("json").then(|| plan.json(written)).transpose()?;
    let text = plan.text(written)?;
    if written {
        plan.write()?;
    }
    match json {
        Some(json) => println!("{json}"),
        None => print!("{text}"),
    }
    Ok(exit::OK)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    const WRITABLE: [Client; 5] = [
        Client::ClaudeCode,
        Client::Codex,
        Client::Antigravity,
        Client::Cursor,
        Client::VsCode,
    ];
    const SCOPES: [Scope; 2] = [Scope::User, Scope::Project];

    fn places(folder: &Path) -> Places {
        let (home, project) = (folder.join("home"), folder.join("project"));
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&project).unwrap();
        Places {
            home,
            project,
            codex_home: None,
            claude_config_dir: false,
            copilot_home: None,
        }
    }

    fn server() -> Server {
        Server {
            command: "/usr/local/bin/tether-fleet".into(),
            args: ["mcp", "--hub", "https://hub.example.com", "--allow-devices"]
                .map(str::to_owned)
                .to_vec(),
            variables: vec![token::VARIABLE],
            token_file: None,
            switches: vec!["--allow-devices".into()],
        }
    }

    fn set_up(places: &Places, client: Client, scope: Scope) {
        let server = server();
        Plan::new(client, scope, places, Some(&server))
            .unwrap()
            .write()
            .unwrap();
    }

    fn take_out(places: &Places, client: Client, scope: Scope) {
        Plan::new(client, scope, places, None)
            .unwrap()
            .write()
            .unwrap();
    }

    fn config(places: &Places, client: Client, scope: Scope) -> PathBuf {
        places.files(client, scope).0.unwrap()
    }

    fn folder(places: &Places, client: Client, scope: Scope) -> PathBuf {
        places.files(client, scope).1.unwrap()
    }

    fn put(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn refusal(places: &Places, client: Client, scope: Scope) -> String {
        let server = server();
        match Plan::new(client, scope, places, Some(&server)) {
            Ok(_) => panic!("{client:?} was not refused"),
            Err(why) => why,
        }
    }

    #[test]
    fn every_client_and_scope_is_shown_first_written_once_and_removed() {
        for client in WRITABLE {
            for scope in SCOPES {
                let temporary = tempfile::tempdir().unwrap();
                let places = places(temporary.path());
                let server = server();
                let path = config(&places, client, scope);
                let skill_file = folder(&places, client, scope).join("SKILL.md");

                let plan = Plan::new(client, scope, &places, Some(&server)).unwrap();
                let text = plan.text(false).unwrap();
                assert!(text.contains("Nothing was changed"), "{text}");
                assert!(text.contains(&path.display().to_string()), "{text}");
                assert!(!path.exists() && !skill_file.exists(), "{client:?}");

                plan.write().unwrap();
                let written = fs::read_to_string(&path).unwrap();
                assert!(written.contains("tether-fleet"), "{written}");
                assert!(written.contains("https://hub.example.com"), "{written}");
                let expected = if scope == Scope::User { 0o600 } else { 0o644 };
                assert_eq!(mode(&path), expected, "{client:?} {scope:?}");
                assert!(skill_file.is_file());

                let again = Plan::new(client, scope, &places, Some(&server)).unwrap();
                assert!(!again.changes(), "{client:?} {scope:?}");
                let text = again.text(false).unwrap();
                assert!(text.contains("Already as asked"), "{text}");
                again.write().unwrap();
                assert!(!again.config.as_ref().unwrap().backup().exists());

                take_out(&places, client, scope);
                assert!(
                    !fs::read_to_string(&path)
                        .unwrap()
                        .contains("hub.example.com")
                );
                assert!(!skill_file.exists(), "{client:?}");
                assert!(!folder(&places, client, scope).exists(), "{client:?}");
                assert!(!Plan::new(client, scope, &places, None).unwrap().changes());
            }
        }
    }

    #[test]
    fn each_client_names_the_token_variable_its_own_way_and_no_value() {
        let temporary = tempfile::tempdir().unwrap();
        let places = places(temporary.path());
        let entry = |client| {
            set_up(&places, client, Scope::User);
            let text = fs::read_to_string(config(&places, client, Scope::User)).unwrap();
            if client == Client::Codex {
                edit::toml_entry(&text, TOML_SECTION, NAME)
                    .unwrap()
                    .unwrap()
            } else {
                edit::json_entry(&text, JSON_SECTION, NAME)
                    .unwrap()
                    .unwrap()
            }
        };
        let claude = entry(Client::ClaudeCode);
        assert_eq!(claude["type"], "stdio");
        assert_eq!(
            claude["env"]["TETHER_HUB_API_TOKEN"],
            "${TETHER_HUB_API_TOKEN}"
        );
        let cursor = entry(Client::Cursor);
        assert_eq!(
            cursor["env"]["TETHER_HUB_API_TOKEN"],
            "${env:TETHER_HUB_API_TOKEN}"
        );
        let vscode = entry(Client::VsCode);
        assert_eq!(
            vscode["env"]["TETHER_HUB_API_TOKEN"],
            "${TETHER_HUB_API_TOKEN}"
        );
        assert_eq!(vscode["tools"], json!(["*"]));
        let codex = entry(Client::Codex);
        assert_eq!(codex["env_vars"], json!(["TETHER_HUB_API_TOKEN"]));
        assert_eq!(codex.get("env"), None);
        let antigravity = entry(Client::Antigravity);
        assert_eq!(antigravity.get("env"), None);
        assert_eq!(antigravity["args"][3], "--allow-devices");
    }

    #[test]
    fn other_servers_comments_and_settings_stay_and_one_backup_is_kept() {
        let temporary = tempfile::tempdir().unwrap();
        let places = places(temporary.path());
        let path = config(&places, Client::Cursor, Scope::User);
        let text = "{\n  // mine\n  \"mcpServers\": {\n    \"search\": {\"command\": \"search\"}\n  }\n}\n";
        put(&path, text);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        set_up(&places, Client::Cursor, Scope::User);
        let written = fs::read_to_string(&path).unwrap();
        assert!(written.contains("// mine"), "{written}");
        assert!(
            written.contains("\"search\": {\"command\": \"search\"},"),
            "{written}"
        );
        assert_eq!(mode(&path), 0o640);
        let mut backup = path.clone().into_os_string();
        backup.push(BACKUP);
        assert_eq!(fs::read_to_string(&backup).unwrap(), text);
        assert_eq!(mode(Path::new(&backup)), 0o640);
        take_out(&places, Client::Cursor, Scope::User);
        assert_eq!(fs::read_to_string(&backup).unwrap(), written);

        let path = config(&places, Client::Codex, Scope::User);
        let text = "model = \"example\" # mine\n\n[mcp_servers.search]\ncommand = \"search\"\n";
        put(&path, text);
        set_up(&places, Client::Codex, Scope::User);
        assert!(fs::read_to_string(&path).unwrap().starts_with(text));
        take_out(&places, Client::Codex, Scope::User);
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }

    #[test]
    fn a_reference_with_a_value_of_its_own_counts_as_a_value() {
        for text in ["${TOKEN}", "${env:TOKEN}", "${input:hub-token}"] {
            assert!(is_reference(&json!(text)), "{text}");
        }
        for text in [
            "",
            "secret",
            "${}",
            "${env:}",
            "${TOKEN:-secret}",
            "${A}${B}",
        ] {
            assert!(!is_reference(&json!(text)), "{text}");
        }
        let entry = hidden(json!({"env": {"A": "${TOKEN:-secret}", "B": "${TOKEN}"}}));
        assert_eq!(entry["env"], json!({"A": "(hidden)", "B": "${TOKEN}"}));
    }

    #[test]
    fn an_older_entry_keeps_what_the_command_does_not_set() {
        let temporary = tempfile::tempdir().unwrap();
        let places = places(temporary.path());
        let path = config(&places, Client::ClaudeCode, Scope::User);
        put(
            &path,
            r#"{"mcpServers":{"tether-fleet":{"command":"old","timeout":9,"env":{"A":"b"}}}}"#,
        );
        let server = server();
        let plan = Plan::new(Client::ClaudeCode, Scope::User, &places, Some(&server)).unwrap();
        let text = plan.text(false).unwrap();
        assert!(
            text.contains("\"old\"") && text.contains("(hidden)"),
            "{text}"
        );
        assert!(!text.contains("\"b\""), "{text}");
        plan.write().unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let entry = edit::json_entry(&text, JSON_SECTION, NAME)
            .unwrap()
            .unwrap();
        assert_eq!(entry["timeout"], 9);
        assert_eq!(entry["env"]["A"], "b");
        assert_eq!(entry["command"], "/usr/local/bin/tether-fleet");
    }

    #[test]
    fn a_token_file_is_named_and_one_the_entry_already_names_stays() {
        let temporary = tempfile::tempdir().unwrap();
        let places = places(temporary.path());
        let path = config(&places, Client::Cursor, Scope::User);
        put(
            &path,
            r#"{"mcpServers":{"tether-fleet":{"env":{"TETHER_HUB_API_TOKEN_FILE":"/p/token"}}}}"#,
        );
        set_up(&places, Client::Cursor, Scope::User);
        let text = fs::read_to_string(&path).unwrap();
        let entry = edit::json_entry(&text, JSON_SECTION, NAME)
            .unwrap()
            .unwrap();
        assert_eq!(
            entry["env"],
            json!({"TETHER_HUB_API_TOKEN_FILE": "/p/token"})
        );

        let with_file = Server {
            variables: Vec::new(),
            token_file: Some("/p/other".into()),
            ..server()
        };
        Plan::new(Client::Cursor, Scope::User, &places, Some(&with_file))
            .unwrap()
            .write()
            .unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let entry = edit::json_entry(&text, JSON_SECTION, NAME)
            .unwrap()
            .unwrap();
        assert_eq!(entry["env"], json!({}));
    }

    #[test]
    fn a_saved_token_needs_no_variable_and_the_plan_says_where_it_is() {
        let temporary = tempfile::tempdir().unwrap();
        let places = places(temporary.path());
        let saved = Server {
            variables: vec![HEADERS_VARIABLE],
            token_file: None,
            ..server()
        };
        let plan = Plan::new(Client::Cursor, Scope::User, &places, Some(&saved)).unwrap();
        assert!(plan.token_from().unwrap().contains("tether lend"));
        plan.write().unwrap();
        let text = fs::read_to_string(config(&places, Client::Cursor, Scope::User)).unwrap();
        assert!(!text.contains(token::VARIABLE), "{text}");
        let named = server();
        let plan = Plan::new(Client::Cursor, Scope::User, &places, Some(&named)).unwrap();
        assert!(plan.token_from().unwrap().contains(token::VARIABLE));
    }

    #[test]
    fn a_file_that_cannot_be_changed_safely_is_left_as_it_is_and_nothing_else_is_written() {
        for (name, text, why) in [
            ("damaged", "{\"mcpServers\": ", "not valid JSON"),
            (
                "a token",
                r#"{"mcpServers":{"tether-fleet":{"env":{"TETHER_HUB_API_TOKEN":"tfl_secret"}}}}"#,
                "holds a token",
            ),
            (
                "a network server",
                r#"{"mcpServers":{"tether-fleet":{"url":"https://example.com/mcp"}}}"#,
                "over the network",
            ),
        ] {
            let temporary = tempfile::tempdir().unwrap();
            let places = places(temporary.path());
            let path = config(&places, Client::ClaudeCode, Scope::User);
            put(&path, text);
            let refused = refusal(&places, Client::ClaudeCode, Scope::User);
            assert!(refused.contains(why), "{name}: {refused}");
            assert!(!refused.contains("tfl_secret"), "{refused}");
            assert_eq!(fs::read_to_string(&path).unwrap(), text, "{name}");
            assert!(!folder(&places, Client::ClaudeCode, Scope::User).exists());
        }
    }

    #[test]
    fn a_link_a_folder_and_a_read_only_file_are_refused() {
        let temporary = tempfile::tempdir().unwrap();
        let places = places(temporary.path());
        let path = config(&places, Client::Cursor, Scope::User);
        let elsewhere = temporary.path().join("elsewhere.json");
        fs::write(&elsewhere, "{}").unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        symlink(&elsewhere, &path).unwrap();
        assert!(refusal(&places, Client::Cursor, Scope::User).contains("is a link"));
        assert_eq!(fs::read_to_string(&elsewhere).unwrap(), "{}");

        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(refusal(&places, Client::Cursor, Scope::User).contains("is not a file"));

        fs::remove_dir(&path).unwrap();
        fs::write(&path, "{}").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
        assert!(refusal(&places, Client::Cursor, Scope::User).contains("read-only"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
    }

    #[test]
    fn a_file_that_changes_between_the_look_and_the_write_is_not_replaced() {
        let temporary = tempfile::tempdir().unwrap();
        let places = places(temporary.path());
        let path = config(&places, Client::Cursor, Scope::User);
        put(&path, "{}");
        let server = server();
        let plan = Plan::new(Client::Cursor, Scope::User, &places, Some(&server)).unwrap();
        fs::write(&path, "{\"theirs\": 1}").unwrap();
        assert!(plan.write().unwrap_err().contains("changed while"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\"theirs\": 1}");
    }

    #[test]
    fn a_skill_folder_of_someone_else_stops_everything_and_an_edited_file_is_kept() {
        let temporary = tempfile::tempdir().unwrap();
        let places = places(temporary.path());
        let skill_folder = folder(&places, Client::ClaudeCode, Scope::User);
        put(&skill_folder.join("SKILL.md"), "mine");
        assert!(refusal(&places, Client::ClaudeCode, Scope::User).contains("did not write"));
        assert!(!config(&places, Client::ClaudeCode, Scope::User).exists());

        fs::remove_dir_all(&skill_folder).unwrap();
        set_up(&places, Client::ClaudeCode, Scope::User);
        fs::write(skill_folder.join("SKILL.md"), "edited").unwrap();
        set_up(&places, Client::ClaudeCode, Scope::User);
        assert_eq!(
            fs::read_to_string(skill_folder.join("SKILL.md")).unwrap(),
            "edited"
        );
        take_out(&places, Client::ClaudeCode, Scope::User);
        assert_eq!(
            fs::read_to_string(skill_folder.join("SKILL.md")).unwrap(),
            "edited"
        );
        assert!(!skill_folder.join("reference.md").exists());
    }

    #[test]
    fn two_agents_that_share_a_skill_folder_keep_it_until_both_are_removed() {
        let temporary = tempfile::tempdir().unwrap();
        let places = places(temporary.path());
        let shared = folder(&places, Client::Codex, Scope::Project);
        assert_eq!(shared, folder(&places, Client::Antigravity, Scope::Project));
        set_up(&places, Client::Codex, Scope::Project);
        set_up(&places, Client::Antigravity, Scope::Project);
        take_out(&places, Client::Codex, Scope::Project);
        assert!(shared.join("SKILL.md").is_file());
        take_out(&places, Client::Antigravity, Scope::Project);
        assert!(!shared.exists());
    }

    #[test]
    fn a_skill_installed_by_tether_is_not_removed_here() {
        let temporary = tempfile::tempdir().unwrap();
        let places = places(temporary.path());
        let shared = folder(&places, Client::ClaudeCode, Scope::User);
        for (name, content) in skill::FILES {
            put(&shared.join(name), content);
        }
        put(
            &shared.join(skill::MANIFEST),
            &skill::manifest_text("tether 1.0.0", &skill::digests(), &[]),
        );
        set_up(&places, Client::ClaudeCode, Scope::User);
        take_out(&places, Client::ClaudeCode, Scope::User);
        assert!(shared.join("SKILL.md").is_file());
        assert_eq!(
            skill::read_manifest(&shared).unwrap().installed_by,
            "tether 1.0.0"
        );
    }

    #[test]
    fn a_client_without_a_known_file_is_printed_and_never_written() {
        let temporary = tempfile::tempdir().unwrap();
        let mut places = places(temporary.path());
        places.claude_config_dir = true;
        let server = server();
        for client in [Client::Json, Client::ClaudeCode] {
            let plan = Plan::new(client, Scope::User, &places, Some(&server)).unwrap();
            let text = plan.text(false).unwrap();
            assert!(text.contains("\"command\""), "{text}");
            assert!(plan.write().unwrap_err().contains("no file"));
        }
        let removal = Plan::new(Client::ClaudeCode, Scope::User, &places, None).unwrap();
        let text = removal.text(false).unwrap();
        assert!(text.contains("Take the entry out yourself"), "{text}");
        assert!(!text.contains("Add the entry"), "{text}");
        assert!(removal.write().unwrap_err().contains("Take the entry out"));
        assert_eq!(fs::read_dir(&places.home).unwrap().count(), 0);
    }
}

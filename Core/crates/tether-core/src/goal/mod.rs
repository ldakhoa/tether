//! `run_goal`: an agent names a goal in words, and Tether drives the device toward it itself,
//! with a small, fast model writing the commands of [`step_text`](crate::tools::step_text).
//!
//! No vendor API key is involved. The model is reached through the command-line program of the
//! agent that is calling, logged in as the person already is, in an empty working folder, and
//! asked to answer in text alone: no tools, no MCP servers. How far each program can be held to
//! that differs, and each driver's comment says how far ([`claude`] checks it has no tools;
//! [`codex`] turns off what it can name; [`antigravity`] stops at the first tool call). Which
//! program follows from the name the agent gives when it connects
//! ([`ModelSource::for_client`]); an agent Tether does not recognise is not offered the tool.
//!
//! The tool is off until the person turns it on ([`Goals::set_enabled`]), and it is listed only
//! while the calling agent's program can be found ([`Goals::source_for`]). What runs where:
//!
//! - [`Goals`]: the setting, the table of programs and models, and the overrides file;
//! - [`locate`]: finding a program without a login shell's `PATH`;
//! - [`model`]: the conversation with a model, over [`process`] and one driver per program
//!   ([`claude`], [`codex`], [`antigravity`]), each a small state machine over the lines the
//!   program writes, tested against recorded output;
//! - [`prompt`]: what the model is told;
//! - the loop itself is in the tool session (`tools/session/goal_runner.rs`), next to `run_steps`,
//!   whose runner it shares.

pub mod antigravity;
pub mod claude;
pub mod codex;
pub mod locate;
pub mod model;
pub mod process;
pub mod prompt;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Deserialize;

pub use model::{Conversation, ModelError, ModelSetup, ModelStarter, Piece};

/// The command-line program a goal's model runs in: the one of the agent that called.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModelSource {
    ClaudeCode,
    Codex,
    Antigravity,
}

/// What a source runs by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceDefaults {
    pub source: ModelSource,
    /// The `clientInfo.name` its agent sends, in the MCP `initialize` request or in each
    /// request's `_meta`.
    pub client_name: &'static str,
    /// The program's file name, looked for by [`locate`].
    pub program: &'static str,
    /// Names the same program is also installed under, looked for after `program`.
    pub other_names: &'static [&'static str],
    pub model: &'static str,
    /// The reasoning effort, for a program that takes one.
    pub effort: Option<&'static str>,
}

/// The one table of agents Tether recognises and the model each one's goals run on. A model or
/// effort here can be replaced without a rebuild, in the overrides file ([`Goals`]).
pub const SOURCES: [SourceDefaults; 3] = [
    SourceDefaults {
        source: ModelSource::ClaudeCode,
        client_name: "claude-code",
        program: "claude",
        other_names: &[],
        model: "haiku",
        effort: Some("medium"),
    },
    SourceDefaults {
        source: ModelSource::Codex,
        client_name: "codex-mcp-client",
        program: "codex",
        other_names: &[],
        model: "gpt-6.1-terra",
        effort: Some("medium"),
    },
    SourceDefaults {
        source: ModelSource::Antigravity,
        client_name: "antigravity-client",
        program: "agy",
        other_names: &["antigravity"],
        model: "gemini-4-hydrogen-low",
        effort: None,
    },
];

impl ModelSource {
    pub const ALL: [Self; 3] = [Self::ClaudeCode, Self::Codex, Self::Antigravity];

    /// The source of the agent that named its software `client_name` when it connected
    /// (`clientInfo.name`, not the display title). Anything else has none.
    pub fn for_client(client_name: &str) -> Option<Self> {
        let name = client_name.trim();
        SOURCES
            .iter()
            .find(|row| row.client_name.eq_ignore_ascii_case(name))
            .map(|row| row.source)
    }

    pub fn defaults(self) -> &'static SourceDefaults {
        SOURCES
            .iter()
            .find(|row| row.source == self)
            .expect("every source has a row")
    }

    /// Its name in the overrides file and in settings: `claude_code`, `codex`, `antigravity`.
    pub fn key(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude_code",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
        }
    }

    /// The program's name for people.
    pub fn title(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
        }
    }

    /// Whether the instructions point this agent at `run_goal` for multi-step goals. Claude Code
    /// keeps driving the device with the tools itself; for the others a goal is faster.
    pub fn prefers_goals(self) -> bool {
        !matches!(self, Self::ClaudeCode)
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|source| source.key() == key)
    }

    /// How a person names the source on a command line: `claude-code`, `codex`, `antigravity`.
    pub fn word(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
        }
    }

    /// The source a person or a script names: its key, with `-` or `_` between the words
    /// (`claude-code`, `codex`, `antigravity`), in any case.
    pub fn named(word: &str) -> Option<Self> {
        Self::from_key(&word.trim().to_ascii_lowercase().replace('-', "_"))
    }

    /// The source an `initialize` request names in [`AGENT_CAPABILITY`], if it names one.
    pub fn declared(capabilities: &rmcp::model::ClientCapabilities) -> Option<Self> {
        capabilities
            .experimental
            .as_ref()?
            .get(AGENT_CAPABILITY)?
            .get("source")?
            .as_str()
            .and_then(Self::named)
    }
}

/// The experimental client capability by which a client that is not itself an agent, such as the
/// `tether` command, says which agent's model `run_goal` should use: `{"source": "<key>"}`, with
/// a key of [`ModelSource::named`]. It names the agent that runs the command, or the one the person
/// chose; it never widens what is offered beyond the three agents of [`SOURCES`].
pub const AGENT_CAPABILITY: &str = "dev.tether/agent";

/// The most replies a goal's model writes when the caller names no limit.
pub const DEFAULT_STEPS: usize = 15;

/// The most replies a caller may allow.
pub const MOST_STEPS: usize = 40;

/// What the person reads next to the setting, in the app and the browser page.
pub const SETTING_TITLE: &str = "Let Agents Hand Goals to a Model";

pub const SETTING_DESCRIPTION: &str = "Offers run_goal to Claude Code, Codex and Gemini in Antigravity: the agent names a goal, and Tether drives the device toward it with a small, fast model of the same agent, through the agent's own command-line program and the subscription it is signed in with. The text of each screen the model works on goes to that program's vendor as part of your use of it. That use counts against your plan and comes under the vendor's terms, which may not allow another tool to run its program this way: check them before you turn this on. Off by default; an agent Tether does not recognise is never offered it.";

/// The environment variable that names the overrides file, ahead of the host's own path.
pub const CONFIG_ENVIRONMENT: &str = "TETHER_RUN_GOAL_CONFIG";

/// The overrides file's name in Tether's Application Support folder.
pub const CONFIG_FILE_NAME: &str = "run-goal.json";

/// One source's overrides, all optional.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceOverride {
    /// The program to run, as a full path.
    pub program: Option<PathBuf>,
    pub model: Option<String>,
    /// The reasoning effort; an empty string sends none.
    pub effort: Option<String>,
}

/// The overrides file: an object with a key per source (`claude_code`, `codex`, `antigravity`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Overrides {
    #[serde(default)]
    pub claude_code: SourceOverride,
    #[serde(default)]
    pub codex: SourceOverride,
    #[serde(default)]
    pub antigravity: SourceOverride,
}

impl Overrides {
    pub fn parse(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|error| error.to_string())
    }

    pub fn for_source(&self, source: ModelSource) -> &SourceOverride {
        match source {
            ModelSource::ClaudeCode => &self.claude_code,
            ModelSource::Codex => &self.codex,
            ModelSource::Antigravity => &self.antigravity,
        }
    }
}

/// How one source would run now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceStatus {
    pub source: ModelSource,
    /// The program found, or `None` when it cannot be found.
    pub program: Option<PathBuf>,
    pub model: String,
    pub effort: Option<String>,
    /// Why the source cannot run, for the person: the program is missing, or the overrides file
    /// cannot be read.
    pub problem: Option<String>,
}

/// The `run_goal` setting and what a goal runs on, shared by every connection of a server.
pub struct Goals {
    enabled: AtomicBool,
    /// The overrides file the host names; [`CONFIG_ENVIRONMENT`] comes first.
    config: Mutex<Option<PathBuf>>,
    home: Mutex<PathBuf>,
    /// The folders a program is looked for in, before `PATH`; `None`: [`locate::default_folders`].
    folders: Mutex<Option<Vec<PathBuf>>>,
    /// Replaces the programs, for tests.
    starter: Mutex<Option<Arc<dyn ModelStarter>>>,
}

impl Default for Goals {
    fn default() -> Self {
        Self::new(
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/")),
        )
    }
}

impl Goals {
    pub fn new(home: PathBuf) -> Self {
        Self {
            enabled: AtomicBool::new(false),
            config: Mutex::new(None),
            home: Mutex::new(home),
            folders: Mutex::new(None),
            starter: Mutex::new(None),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// Turns `run_goal` on or off. A connection sees the change at its next `tools/list`; a goal
    /// already running finishes.
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn set_home(&self, home: PathBuf) {
        *lock(&self.home) = home;
    }

    /// The overrides file the host keeps (the app's own Application Support folder).
    pub fn set_config_path(&self, path: Option<PathBuf>) {
        *lock(&self.config) = path;
    }

    /// Where programs are looked for before `PATH`, in place of the usual folders.
    pub fn set_search_folders(&self, folders: Option<Vec<PathBuf>>) {
        *lock(&self.folders) = folders;
    }

    /// Runs every goal's model through `starter` instead of a program: for tests, and for a
    /// host that reaches a model another way. Every source then counts as available.
    pub fn set_starter(&self, starter: Option<Arc<dyn ModelStarter>>) {
        *lock(&self.starter) = starter;
    }

    /// The starter [`Goals::set_starter`] set, if any.
    pub fn starter(&self) -> Option<Arc<dyn ModelStarter>> {
        lock(&self.starter).clone()
    }

    /// The overrides file in use: [`CONFIG_ENVIRONMENT`], else the host's path.
    pub fn config_path(&self) -> Option<PathBuf> {
        std::env::var_os(CONFIG_ENVIRONMENT)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| lock(&self.config).clone())
    }

    /// The overrides, read now so a change needs no restart. A missing file is no overrides.
    pub fn overrides(&self) -> Result<Overrides, String> {
        let Some(path) = self.config_path() else {
            return Ok(Overrides::default());
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => Overrides::parse(&text)
                .map_err(|error| format!("{} cannot be read: {error}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Overrides::default()),
            Err(error) => Err(format!("{} cannot be read: {error}", path.display())),
        }
    }

    /// How `source` would run now.
    pub fn status(&self, source: ModelSource) -> SourceStatus {
        let defaults = source.defaults();
        let (overrides, problem) = match self.overrides() {
            Ok(overrides) => (overrides.for_source(source).clone(), None),
            Err(problem) => (SourceOverride::default(), Some(problem)),
        };
        let model = overrides
            .model
            .clone()
            .filter(|model| !model.trim().is_empty())
            .unwrap_or_else(|| defaults.model.to_owned());
        let effort = match overrides.effort.clone() {
            Some(effort) if effort.trim().is_empty() => None,
            Some(effort) => Some(effort),
            None => defaults.effort.map(str::to_owned),
        };
        if problem.is_some() {
            return SourceStatus {
                source,
                program: None,
                model,
                effort,
                problem,
            };
        }
        if self.starter().is_some() {
            return SourceStatus {
                source,
                program: Some(PathBuf::from(defaults.program)),
                model,
                effort,
                problem: None,
            };
        }
        let home = lock(&self.home).clone();
        let folders = lock(&self.folders)
            .clone()
            .unwrap_or_else(|| locate::default_folders(&home));
        let names: Vec<&str> = std::iter::once(defaults.program)
            .chain(defaults.other_names.iter().copied())
            .collect();
        let found = locate::find(
            &names,
            overrides.program.as_deref(),
            &folders,
            std::env::var_os("PATH").as_deref(),
        );
        let (program, problem) = match found {
            Ok(path) => (Some(path), None),
            Err(problem) => (None, Some(problem)),
        };
        SourceStatus {
            source,
            program,
            model,
            effort,
            problem,
        }
    }

    /// The source `run_goal` uses for an agent that named its software `client_name`, when the
    /// tool is on and that source can run. Otherwise why not, for the refusal.
    pub fn source_for(&self, client_name: Option<&str>) -> Result<SourceStatus, String> {
        if !self.is_enabled() {
            return Err(format!(
                "run_goal is off. The person turns it on in Tether's Settings ▸ Agents (\"{SETTING_TITLE}\"), in the Settings of the browser page of `tether serve`, or with `tether serve --run-goal`."
            ));
        }
        let Some(source) = client_name.and_then(ModelSource::for_client) else {
            return Err(format!(
                "run_goal runs only for Claude Code, Codex and Gemini in Antigravity, on a model of the calling agent; this agent ({}) is not one of them. Use run_steps, or call the device tools yourself.",
                client_name.unwrap_or("unnamed")
            ));
        };
        let status = self.status(source);
        match &status.problem {
            Some(problem) => Err(format!(
                "run_goal cannot run for {}: {problem}",
                source.title()
            )),
            None => Ok(status),
        }
    }

    /// The home folder a goal's model runs with.
    pub fn home(&self) -> PathBuf {
        lock(&self.home).clone()
    }
}

/// The default overrides file of an app whose Application Support folder is `support`.
pub fn config_path_in(support: &Path) -> PathBuf {
    support.join(CONFIG_FILE_NAME)
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_agent_is_recognised_by_the_software_name_it_sends() {
        assert_eq!(
            ModelSource::for_client("claude-code"),
            Some(ModelSource::ClaudeCode)
        );
        assert_eq!(
            ModelSource::for_client("codex-mcp-client"),
            Some(ModelSource::Codex)
        );
        assert_eq!(
            ModelSource::for_client("antigravity-client"),
            Some(ModelSource::Antigravity)
        );
        // Case and surrounding space do not matter; anything else is not recognised.
        assert_eq!(
            ModelSource::for_client(" Claude-Code "),
            Some(ModelSource::ClaudeCode)
        );
        for other in ["", "claude", "Claude Code", "codex", "cursor", "tether-cli"] {
            assert_eq!(ModelSource::for_client(other), None, "{other}");
        }
    }

    #[test]
    fn a_client_that_is_not_an_agent_names_the_agent_in_a_capability() {
        let declaring = |value: serde_json::Value| -> rmcp::model::ClientCapabilities {
            serde_json::from_value(serde_json::json!({"experimental": {AGENT_CAPABILITY: value}}))
                .unwrap()
        };
        assert_eq!(
            ModelSource::declared(&declaring(serde_json::json!({"source": "claude-code"}))),
            Some(ModelSource::ClaudeCode)
        );
        assert_eq!(
            ModelSource::declared(&declaring(serde_json::json!({"source": "Codex"}))),
            Some(ModelSource::Codex)
        );
        assert_eq!(
            ModelSource::declared(&declaring(serde_json::json!({"source": "antigravity"}))),
            Some(ModelSource::Antigravity)
        );
        for other in [
            serde_json::json!({"source": "cursor"}),
            serde_json::json!({"source": 3}),
            serde_json::json!({}),
        ] {
            assert_eq!(
                ModelSource::declared(&declaring(other.clone())),
                None,
                "{other}"
            );
        }
        assert_eq!(
            ModelSource::declared(&rmcp::model::ClientCapabilities::default()),
            None
        );
    }

    #[test]
    fn each_agent_runs_its_own_program_and_small_model_by_default() {
        let claude = ModelSource::ClaudeCode.defaults();
        assert_eq!(
            (claude.program, claude.model, claude.effort),
            ("claude", "haiku", Some("medium"))
        );
        let codex = ModelSource::Codex.defaults();
        assert_eq!(
            (codex.program, codex.model, codex.effort),
            ("codex", "gpt-6.1-terra", Some("medium"))
        );
        let antigravity = ModelSource::Antigravity.defaults();
        assert_eq!(
            (antigravity.program, antigravity.model, antigravity.effort),
            ("agy", "gemini-4-hydrogen-low", None)
        );
        assert_eq!(antigravity.other_names, ["antigravity"]);
        for source in ModelSource::ALL {
            assert_eq!(ModelSource::from_key(source.key()), Some(source));
            assert_eq!(ModelSource::named(source.word()), Some(source));
        }
    }

    #[test]
    fn the_overrides_file_replaces_a_model_and_an_effort_and_refuses_unknown_keys() {
        let folder = std::env::temp_dir().join(format!("tether-goal-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();
        let program = folder.join("claude");
        std::fs::write(&program, "#!/bin/sh\n").unwrap();
        make_executable(&program);
        let config = folder.join(CONFIG_FILE_NAME);
        std::fs::write(
            &config,
            format!(
                "{{\"claude_code\": {{\"model\": \"sonnet\", \"effort\": \"\", \"program\": {:?}}}}}",
                program.display().to_string()
            ),
        )
        .unwrap();
        let goals = Goals::new(folder.clone());
        goals.set_config_path(Some(config.clone()));
        goals.set_search_folders(Some(vec![]));
        let status = goals.status(ModelSource::ClaudeCode);
        assert_eq!(status.model, "sonnet");
        assert_eq!(status.effort, None);
        assert_eq!(status.program.as_deref(), Some(program.as_path()));
        assert_eq!(status.problem, None);
        // Codex keeps its defaults.
        let codex = goals.status(ModelSource::Codex);
        assert_eq!(codex.model, "gpt-6.1-terra");
        assert_eq!(codex.effort.as_deref(), Some("medium"));

        std::fs::write(&config, "{\"claude\": {}}").unwrap();
        let broken = goals.status(ModelSource::ClaudeCode);
        assert!(
            broken
                .problem
                .as_deref()
                .is_some_and(|p| p.contains("unknown field")),
            "{broken:?}"
        );
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_goal_source_is_offered_only_when_on_and_for_a_recognised_agent() {
        let goals = Goals::new(PathBuf::from("/nonexistent"));
        goals.set_search_folders(Some(vec![]));
        let off = goals.source_for(Some("claude-code")).unwrap_err();
        assert!(off.contains("run_goal is off"), "{off}");
        goals.set_enabled(true);
        let unknown = goals.source_for(Some("some-editor")).unwrap_err();
        assert!(
            unknown.contains("(some-editor) is not one of them"),
            "{unknown}"
        );
        goals.set_starter(Some(Arc::new(model::tests::NoModel)));
        assert_eq!(
            goals.source_for(Some("claude-code")).unwrap().source,
            ModelSource::ClaudeCode
        );
    }

    #[cfg(unix)]
    fn make_executable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

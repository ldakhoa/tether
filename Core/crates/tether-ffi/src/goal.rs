//! The `run_goal` setting for the app and the daemon: turning it on and off while the server
//! runs, what Settings shows beside it, and how each agent's model would run now.

use tether_core::goal::{
    CONFIG_FILE_NAME, ModelSource, SETTING_DESCRIPTION, SETTING_TITLE, SourceStatus,
};
use tether_core::identity::AppIdentity;

use crate::server::FfiAgentServer;

/// How `run_goal` would run for one agent now, for Settings.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRunGoalSource {
    /// `claude_code`, `codex` or `antigravity`.
    pub key: String,
    /// "Claude Code", "Codex" or "Antigravity".
    pub title: String,
    /// The program found, or `None` when it was not.
    pub program: Option<String>,
    pub model: String,
    pub effort: Option<String>,
    /// Why this agent's goals cannot run, for the person: the program is missing, or the
    /// overrides file cannot be read. `None` when they can.
    pub problem: Option<String>,
}

impl From<SourceStatus> for FfiRunGoalSource {
    fn from(status: SourceStatus) -> Self {
        Self {
            key: status.source.key().to_owned(),
            title: status.source.title().to_owned(),
            program: status
                .program
                .map(|path| path.to_string_lossy().into_owned()),
            model: status.model,
            effort: status.effort,
            problem: status.problem,
        }
    }
}

/// The setting's title, as Settings and the browser page show it.
#[uniffi::export]
pub fn run_goal_setting_title() -> String {
    SETTING_TITLE.to_owned()
}

/// The line under the setting: what it does and where the screen text goes.
#[uniffi::export]
pub fn run_goal_setting_description() -> String {
    SETTING_DESCRIPTION.to_owned()
}

/// The overrides file Tether reads when the host names none: `run-goal.json` in the release
/// app's Application Support folder. The Debug app passes its own folder's.
pub(crate) fn default_config_path(home: &std::path::Path) -> std::path::PathBuf {
    AppIdentity::release()
        .bundle_support_folder(home)
        .join(CONFIG_FILE_NAME)
}

#[uniffi::export]
impl FfiAgentServer {
    /// Turns `run_goal` on or off while the server runs. Agents see the change at their next
    /// `tools/list`; a goal already running finishes.
    pub fn set_run_goal_enabled(&self, enabled: bool) {
        self.tool_host().goals.set_enabled(enabled);
    }

    pub fn run_goal_enabled(&self) -> bool {
        self.tool_host().goals.is_enabled()
    }

    /// The overrides file in use (`TETHER_RUN_GOAL_CONFIG` first), whether or not it exists.
    pub fn run_goal_config_path(&self) -> Option<String> {
        self.tool_host()
            .goals
            .config_path()
            .map(|path| path.to_string_lossy().into_owned())
    }

    /// How each agent's goals would run now: the program found, the model and effort, or why
    /// they cannot. It looks for the programs each time, so call it when Settings opens.
    pub fn run_goal_sources(&self) -> Vec<FfiRunGoalSource> {
        let host = self.tool_host();
        ModelSource::ALL
            .into_iter()
            .map(|source| host.goals.status(source).into())
            .collect()
    }
}

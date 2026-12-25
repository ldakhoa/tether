//! The MCP server object Swift owns.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tether_core::build::XcodeBuilder;
use tether_core::build_history::{BuildHistory, HistoryConfig};
use tether_core::device::DeviceRegistry;
use tether_core::review::ReviewStore;
use tether_core::server::AgentServer;
use tether_core::server::socket::SocketError;
use tether_core::tools::{HostPaths, ToolHost};

use crate::app_host::{AppHostAdapter, FfiAppHost};
use crate::browser_host::{BrowserHostAdapter, FfiBrowserHost};
use crate::device_holds::{DeviceHoldsAdapter, FfiDeviceHolds};
use crate::hosts::*;
use crate::lookin::{FfiLookinHost, LookinHostAdapter};
use crate::network::{FfiNetworkHost, NetworkHostAdapter};
use crate::prompts::{FfiPromptHost, PromptHostAdapter};
use crate::review::{FfiReviewHost, ReviewHostAdapter};
use crate::types::{FfiUiNode, optional_path, ui_tree_from_nodes};
use crate::webinspector::{FfiWebInspectorHost, WebInspectorHostAdapter};
use crate::window::{FfiWindowHost, WindowHostAdapter};
use crate::{on_runtime, runtime};

/// Everything about a server that is not a host object. Optional fields keep their defaults.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiServerConfig {
    pub socket_path: String,
    /// Reported to agents in the MCP handshake.
    pub server_version: String,
    /// How long an approval waits for an answer (two minutes by default).
    pub approval_timeout: Option<Duration>,
    /// `save_screenshot`'s default folder (`~/Pictures/Tether`).
    pub screenshots_folder: Option<String>,
    /// `download_app_data`'s default folder (`~/Downloads`).
    pub downloads_folder: Option<String>,
    /// `/usr/bin/xcodebuild` by default.
    pub xcodebuild_path: Option<String>,
    /// `~/Library/Caches/dev.tether.Tether/Builds` by default.
    pub derived_data_root: Option<String>,
    /// Where Tether keeps what it saves for an agent that is not a screenshot or a download (the
    /// copies `write_app_file` keeps, the files `read_app_file` saves). `None`: the default.
    pub caches_folder: Option<String>,
    /// Tether runs headless (`tether headless`): the instructions tell agents nobody sees a
    /// mirror. False by default.
    #[uniffi(default = false)]
    pub headless: bool,
    /// The longest one command on a device may take. `None`: only the tools' own limits.
    #[uniffi(default = None)]
    pub command_timeout: Option<Duration>,
    /// The `build_history` store, shared with the app's Build tab. `None`:
    /// `~/Library/Application Support/dev.tether.Tether/BuildHistory/builds.jsonl`.
    #[uniffi(default = None)]
    pub build_history_store: Option<String>,
    /// The host chooses the review store for this build or standalone instance.
    pub reviews_folder: String,
    /// Offer `run_goal` to the agents that have a model of their own (Settings ▸ Agents, or
    /// `tether serve --run-goal`). False by default; change it later with
    /// `set_run_goal_enabled`.
    #[uniffi(default = false)]
    pub run_goal: bool,
    /// The `run_goal` overrides file. `None`:
    /// `~/Library/Application Support/dev.tether.Tether/run-goal.json`.
    #[uniffi(default = None)]
    pub run_goal_config: Option<String>,
    /// The host starts the server as soon as it is ready, so the state file says "starting" until
    /// then instead of "off". False by default.
    #[uniffi(default = false)]
    pub starts_listening: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiServerError {
    #[error("{message}")]
    PathTooLong {
        path: String,
        length: u32,
        message: String,
    },
    #[error("{message}")]
    AlreadyRunning { path: String, message: String },
    #[error("{message}")]
    NotASocket { path: String, message: String },
    #[error("{message}")]
    System { message: String },
}

impl From<SocketError> for FfiServerError {
    fn from(error: SocketError) -> Self {
        let message = error.to_string();
        match error {
            SocketError::PathTooLong { path, length } => Self::PathTooLong {
                path,
                length: u32::try_from(length).unwrap_or(u32::MAX),
                message,
            },
            SocketError::AlreadyRunning(path) => Self::AlreadyRunning { path, message },
            SocketError::NotASocket(path) => Self::NotASocket { path, message },
            SocketError::System(_) => Self::System { message },
        }
    }
}

/// Writes beside `socket_path` that this Mac takes no local commands and lends its devices to the
/// hub at `hub`, for `tether` and the MCP helper to say. `false` when it could not be written.
#[uniffi::export]
pub fn note_local_use_off(socket_path: String, hub: String) -> bool {
    tether_core::statefile::write_local_use_off(std::path::Path::new(&socket_path), &hub).is_ok()
}

/// Removes that note, if this process wrote it.
#[uniffi::export]
pub fn clear_local_use_off(socket_path: String) {
    tether_core::statefile::clear_local_use_off(std::path::Path::new(&socket_path));
}

/// Serves Tether's tools to agents over a Unix socket. Creating it records "server off", or
/// "starting" with `starts_listening`, in the state file; dropping it stops the server.
#[derive(uniffi::Object)]
pub struct FfiAgentServer {
    server: Arc<AgentServer>,
}

#[uniffi::export]
impl FfiAgentServer {
    #[uniffi::constructor]
    // One host object per optional capability, as the foreign API wants them.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: FfiServerConfig,
        devices: Arc<dyn FfiDeviceHost>,
        approvals: Arc<dyn FfiApprovalHost>,
        handoff: Option<Arc<dyn FfiHandoffHost>>,
        unlock: Option<Arc<dyn FfiUnlockHost>>,
        recording: Option<Arc<dyn FfiRecordingHost>>,
        rolling_buffer: Option<Arc<dyn FfiRollingBufferHost>>,
        observer: Arc<dyn FfiServerObserver>,
        lookin: Option<Arc<dyn FfiLookinHost>>,
        network: Option<Arc<dyn FfiNetworkHost>>,
        prompts: Option<Arc<dyn FfiPromptHost>>,
        web_inspector: Option<Arc<dyn FfiWebInspectorHost>>,
        window: Option<Arc<dyn FfiWindowHost>>,
        app: Option<Arc<dyn FfiAppHost>>,
        browser: Option<Arc<dyn FfiBrowserHost>>,
        holds: Option<Arc<dyn FfiDeviceHolds>>,
        reviews: Option<Arc<dyn FfiReviewHost>>,
    ) -> Arc<Self> {
        let _runtime = runtime().enter();
        let registry = DeviceRegistry::new(vec![Arc::new(DeviceHostBackend(devices))]);
        let mut host = ToolHost::new(
            registry,
            Arc::new(ApprovalAdapter(approvals)),
            Arc::new(ObserverAdapter(observer)),
        );
        host.handoff = handoff.map(|h| Arc::new(HandoffAdapter(h)) as _);
        host.unlock = unlock.map(|u| Arc::new(UnlockAdapter(u)) as _);
        host.rolling_buffer =
            rolling_buffer.map(|buffer| Arc::new(RollingBufferAdapter(buffer)) as _);
        host.recording = recording.map(|r| Arc::new(RecordingAdapter(r)) as _);
        host.lookin = lookin.map(|l| Arc::new(LookinHostAdapter(l)) as _);
        host.network = network.map(|n| Arc::new(NetworkHostAdapter(n)) as _);
        host.prompts = prompts.map(|p| Arc::new(PromptHostAdapter(p)) as _);
        host.webinspector = web_inspector.map(|w| Arc::new(WebInspectorHostAdapter(w)) as _);
        host.window = window.map(|w| Arc::new(WindowHostAdapter(w)) as _);
        host.app = app.map(|a| Arc::new(AppHostAdapter(a)) as _);
        host.browser = browser.map(|b| Arc::new(BrowserHostAdapter(b)) as _);
        host.holds = holds.map(|h| Arc::new(DeviceHoldsAdapter(h)) as _);
        host.review_host = reviews.map(|r| Arc::new(ReviewHostAdapter(r)) as _);
        host.headless = config.headless;
        host.command_timeout = config.command_timeout;
        if let Some(timeout) = config.approval_timeout {
            host.approval_timeout = timeout;
        }
        let defaults = HostPaths::from_environment();
        host.paths = HostPaths {
            screenshots: optional_path(config.screenshots_folder).unwrap_or(defaults.screenshots),
            downloads: optional_path(config.downloads_folder).unwrap_or(defaults.downloads),
            caches: optional_path(config.caches_folder).unwrap_or(defaults.caches),
            home: defaults.home,
        };
        host.builder = XcodeBuilder::new(&host.paths.home);
        if let Some(path) = optional_path(config.xcodebuild_path) {
            host.builder.xcodebuild = path;
        }
        if let Some(path) = optional_path(config.derived_data_root) {
            host.builder.derived_data_root = path;
        }
        // The same history the app's Build tab shows (one per store file in this process).
        let mut history =
            HistoryConfig::for_home(&host.paths.home, &host.builder.derived_data_root);
        if let Some(store) = optional_path(config.build_history_store) {
            history.store = store;
        }
        host.build_history = Some(BuildHistory::shared(history));
        host.reviews = ReviewStore::shared(PathBuf::from(config.reviews_folder));
        host.goals.set_home(host.paths.home.clone());
        host.goals.set_config_path(Some(
            optional_path(config.run_goal_config)
                .unwrap_or_else(|| crate::goal::default_config_path(&host.paths.home)),
        ));
        host.goals.set_enabled(config.run_goal);
        let socket_path = PathBuf::from(config.socket_path);
        let server = if config.starts_listening {
            AgentServer::starting(host, socket_path, config.server_version)
        } else {
            AgentServer::new(host, socket_path, config.server_version)
        };
        Arc::new(Self {
            server: Arc::new(server),
        })
    }

    /// Starts listening. Does nothing when already running.
    pub async fn start(&self) -> Result<(), FfiServerError> {
        let server = self.server.clone();
        Ok(on_runtime(async move { server.start().await }).await?)
    }

    /// Closes every connection, cancelling their calls, and removes the socket.
    pub async fn stop(&self) {
        let server = self.server.clone();
        on_runtime(async move { server.stop().await }).await;
    }

    /// Closes every agent connection, cancelling their calls and withdrawing their questions to
    /// the person, and keeps listening: the agents can connect again.
    pub async fn disconnect_all(&self) {
        let server = self.server.clone();
        on_runtime(async move { server.disconnect_all().await }).await;
    }

    pub fn status(&self) -> FfiServerStatus {
        self.server.status().into()
    }

    pub fn socket_path(&self) -> String {
        self.server.socket_path().to_string_lossy().into_owned()
    }

    /// The Mac deleted the device outside the agent's tool pipeline.
    pub fn retire_device_refs(&self, device_id: String) {
        self.server.host().retire_device_refs(&device_id);
    }

    pub fn retire_device(&self, device_id: String) {
        self.server.host().retire_device(&device_id);
    }

    /// Freezes review anchors as a JSON array. The refs become live for the agents when
    /// the person saves the review with elements.
    pub fn snapshot_ui_refs(&self, device_id: String, nodes: Vec<FfiUiNode>) -> String {
        let Ok(tree) = ui_tree_from_nodes(nodes) else {
            return "[]".into();
        };
        let host = self.server.host();
        let anchors = host.snapshot_review_elements(&device_id, tree);
        serde_json::to_string(&anchors).unwrap_or_else(|_| "[]".into())
    }
}

impl FfiAgentServer {
    /// The tool host every connection of this server shares.
    pub(crate) fn tool_host(&self) -> std::sync::Arc<ToolHost> {
        std::sync::Arc::clone(self.server.host())
    }
}

impl Drop for FfiAgentServer {
    fn drop(&mut self) {
        let server = self.server.clone();
        runtime().spawn(async move { server.stop().await });
    }
}

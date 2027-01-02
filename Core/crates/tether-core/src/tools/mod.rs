//! The tools agents call: catalog, argument validation, execution and the per-agent pipeline
//! (validate → resolve device → approve → take the device's turn → run → report).

pub mod accessibility;
pub mod alert;
pub mod app_actions;
pub mod app_files;
pub mod args;
pub mod browser;
pub mod buffer;
pub mod build_history;
pub mod call;
pub mod camera;
pub mod catalog;
pub mod clipboard;
pub mod defaults;
pub mod device_control;
pub mod device_list;
pub mod emulator_events;
pub mod exec;
mod gesture;
pub mod guest;
pub mod language;
pub mod lease_operation;
mod left_running;
mod lifecycle;
pub mod locks;
mod look;
pub mod lookin;
pub mod navigation;
pub mod network;
mod pending_file;
mod person_input;
mod picker;
pub mod reach;
mod receipts;
pub mod remote;
pub mod restore;
pub mod review;
mod routing;
mod scroll;
pub mod session;
pub mod settings;
mod settle;
mod simulator_controls;
pub mod simulators;
pub mod snapshots;
pub mod standalone;
pub mod step_text;
mod steps;
mod tap;
pub mod targeting;
pub mod tether_app;
mod timeline;
pub mod unlock;
pub mod user_defaults;
pub mod utilities;
pub mod watch;
pub mod webview;
pub mod window;

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::app_host::AppHost;
use crate::browser_host::BrowserHost;
use crate::build::XcodeBuilder;
use crate::device::DeviceRegistry;
use crate::host::{
    ApprovalProvider, HandoffProvider, RecordingService, ServerObserver, UnlockProvider,
};
use crate::lookin::LookinHost;
use crate::model::DeviceError;
use crate::network::NetworkHost;
use crate::prompts::PromptHost;
use crate::review::{ReviewHost, ReviewStore};
use crate::webinspector::WebInspectorHost;
use crate::window::WindowHost;

pub use catalog::Tool;
pub use session::ToolSession;

/// Why a call did not produce a normal result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolFailure {
    /// Malformed call: a JSON-RPC "invalid params" error.
    Invalid(String),
    /// The tool ran and failed: a result with `isError: true` the agent should read.
    Failed(String),
    /// The user declined: an `isError` result, recorded as denied.
    Denied(String),
    /// The call was cancelled.
    Cancelled,
}

/// How the failure of a command ends that ran into [`ToolHost::command_timeout`].
const STOPPED_AT_LIMIT: &str = "It may have taken effect: look at the device before you repeat it.";

impl ToolFailure {
    /// Whether the command was stopped at the time limit the Mac's owner set.
    pub fn stopped_at_limit(&self) -> bool {
        matches!(self, Self::Failed(message) if message.ends_with(STOPPED_AT_LIMIT))
    }
}

impl fmt::Display for ToolFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Failed(message) | Self::Denied(message) => {
                f.write_str(message)
            }
            Self::Cancelled => f.write_str("Cancelled."),
        }
    }
}

impl From<DeviceError> for ToolFailure {
    fn from(error: DeviceError) -> Self {
        match error {
            DeviceError::Cancelled => Self::Cancelled,
            other => Self::Failed(other.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Text(String),
    Image {
        data: Vec<u8>,
        mime_type: &'static str,
    },
}

/// What a tool produced: content for the agent and, optionally, a more specific activity line
/// than the one shown while the call was running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutput {
    pub content: Vec<Content>,
    pub summary: Option<String>,
    /// Set by `batch` when a step failed: the result carries the steps that ran.
    pub is_error: bool,
}

impl ToolOutput {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![Content::Text(text.into())],
            summary: None,
            is_error: false,
        }
    }

    pub fn with_summary(mut self, summary: impl Into<String>) -> Self {
        self.summary = Some(summary.into());
        self
    }

    /// All text content, joined by newlines.
    pub fn joined_text(&self) -> String {
        self.content
            .iter()
            .filter_map(|c| {
                if let Content::Text(text) = c {
                    Some(text.as_str())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Folders the tools write to on this Mac.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPaths {
    pub home: PathBuf,
    /// Where `save_screenshot` writes without a path.
    pub screenshots: PathBuf,
    /// Where `download_app_data` writes without a destination.
    pub downloads: PathBuf,
    /// Tether's own folder under the user's Caches: where `write_app_file` keeps a file it replaced
    /// (`Replaced/<device>/<bundle id>/<time>/…`) and `read_app_file` saves files that are not text.
    pub caches: PathBuf,
}

impl HostPaths {
    pub fn for_home(home: PathBuf) -> Self {
        Self {
            screenshots: home.join("Pictures/Tether"),
            downloads: home.join("Downloads"),
            // The release's; the app passes its own build's folder.
            caches: crate::identity::AppIdentity::release().caches_folder(&home),
            home,
        }
    }

    /// From `$HOME`.
    pub fn from_environment() -> Self {
        Self::for_home(
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/")),
        )
    }
}

/// What every connection of one server shares.
pub struct ToolHost {
    /// Per-host nonce. A restarted server must never inherit a local comparison.
    pub(crate) instance: uuid::Uuid,
    pub(crate) receipts: receipts::Receipts,
    pub registry: DeviceRegistry,
    pub approvals: Arc<dyn ApprovalProvider>,
    pub handoff: Option<Arc<dyn HandoffProvider>>,
    /// Types a passcode on a real iPhone's or iPad's lock screen; with `None`, `unlock_device` can
    /// only ask the person to unlock the device.
    pub unlock: Option<Arc<dyn UnlockProvider>>,
    /// Visual review store shared by the MCP server, paired browsers, and the app UI.
    pub reviews: Arc<ReviewStore>,
    /// Presents `request_review` to the person watching Tether; `None` when headless.
    pub review_host: Option<Arc<dyn ReviewHost>>,
    pub rolling_buffer: Option<Arc<dyn buffer::RollingBufferHost>>,
    pub recording: Option<Arc<dyn RecordingService>>,
    /// Reads and changes views of apps that embed LookinServer; `None` disables the `lookin_*` tools.
    pub lookin: Option<Arc<dyn LookinHost>>,
    /// Reads and answers a device's permission prompts and alerts; `None` disables `get_alert` and
    /// `handle_alert`.
    pub prompts: Option<Arc<dyn PromptHost>>,
    /// Reads and evaluates in a simulator's web views; `None` disables the web view tools
    /// (`list_webviews` and the rest).
    pub webinspector: Option<Arc<dyn WebInspectorHost>>,
    /// Records a device's HTTP and HTTPS traffic; `None` disables the `network_*` tools.
    pub network: Option<Arc<dyn NetworkHost>>,
    /// Tether's window; `None` disables the tools that change what it shows (`select_device`,
    /// the mirroring tools, `remove_device_from_list` and `unpair_device`).
    pub window: Option<Arc<dyn WindowHost>>,
    /// Tether's own settings and diagnostics; `None` disables `get_tether_settings`,
    /// `set_tether_setting` and `export_diagnostics`. Offered headless too: they need no window.
    pub app: Option<Arc<dyn AppHost>>,
    /// Remote control in a web browser; `None` disables `start_browser_pairing`.
    pub browser: Option<Arc<dyn BrowserHost>>,
    /// The sessions of a remote control that keeps one person per device: an agent connection's
    /// calls on a device ask here first. `None` (sessions off) disables `release_device`.
    pub holds: Option<Arc<dyn crate::device_holds::DeviceHolds>>,
    agent_owners: session::AgentOwners,
    /// The network captures the agents started, whose conditions they may set.
    pub(crate) agent_captures: Arc<left_running::AgentCaptures>,
    pub builder: XcodeBuilder,
    /// Every Xcode build on this Mac; `None` disables the `build_history` tool.
    pub build_history: Option<Arc<crate::build_history::BuildHistory>>,
    pub observer: Arc<dyn ServerObserver>,
    pub locks: locks::DeviceLocks,
    /// Every device's refs, diff baselines and tap hints, each its reader's own.
    pub(crate) ax_refs: Arc<crate::ax_refs::RefStore>,
    /// What people did on each device, and what the agents had seen of it.
    pub(crate) person_input: person_input::PersonInput,
    /// The temporary simulators agents made, and which connection made each.
    pub temporary: crate::temporary::TemporarySimulators,
    /// The simulators each paired browser made, which bound how many it may make.
    pub remote_simulators: remote::RemoteSimulators,
    /// The emulator snapshots each paired browser saved, which bound how many it may save.
    pub remote_snapshots: remote::RemoteSnapshots,
    /// How long an approval question waits for an answer before the call gives up.
    pub approval_timeout: Duration,
    /// The longest one command on a device may take once it is approved (`tether serve
    /// --command-timeout`). `None`: only the tools' own limits count.
    pub command_timeout: Option<Duration>,
    pub paths: HostPaths,
    /// Tether runs headless (`tether headless`): nobody sees its window or a mirror, so the
    /// instructions ask agents to show the person a screenshot when a task ends or fails.
    pub headless: bool,
    /// The `run_goal` setting and what a goal's model runs on ([`crate::goal`]).
    pub goals: Arc<crate::goal::Goals>,
}

impl ToolHost {
    pub const DEFAULT_APPROVAL_TIMEOUT: Duration = Duration::from_secs(120);

    /// Whether `tools/list` offers `tool`: the `lookin_*` tools need a Lookin host, the
    /// `network_*` tools a network host, the alert tools a prompt host, the web view tools a
    /// web inspector host, the window tools a window host, the Tether tools an app host
    /// (`export_diagnostics` one that writes diagnostics, the device control tools one that sets
    /// up control), `start_browser_pairing` a browser host and `release_device` device
    /// sessions.
    pub fn offers(&self, tool: Tool) -> bool {
        (self.lookin.is_some() || !tool.is_lookin())
            && (self.prompts.is_some() || !tool.is_alert())
            && (self.webinspector.is_some() || !tool.is_webview())
            && (self.network.is_some() || !tool.is_network())
            && (self.build_history.is_some() || tool != Tool::BuildHistory)
            && (self.window.is_some() || !tool.is_window())
            && match &self.app {
                Some(app) => {
                    (tool != Tool::ExportDiagnostics || app.exports_diagnostics())
                        && (!tool.is_device_control() || app.offers_device_control())
                }
                None => !tool.is_tether_app() && !tool.is_device_control(),
            }
            && (self.rolling_buffer.is_some() || !tool.is_buffer())
            && (self.browser.is_some() || tool != Tool::StartBrowserPairing)
            && (self.holds.is_some() || tool != Tool::ReleaseDevice)
            && (tool != Tool::RunGoal || self.goals.is_enabled())
            && (tool != Tool::ManageBrowserClients
                || self.browser.as_ref().is_some_and(|b| b.manages_clients()))
    }

    pub fn new(
        registry: DeviceRegistry,
        approvals: Arc<dyn ApprovalProvider>,
        observer: Arc<dyn ServerObserver>,
    ) -> Self {
        let paths = HostPaths::from_environment();
        let reviews = ReviewStore::shared(
            crate::identity::AppIdentity::release().reviews_folder(&paths.home),
        );
        Self {
            instance: uuid::Uuid::new_v4(),
            receipts: Default::default(),
            registry,
            approvals,
            handoff: None,
            unlock: None,
            reviews,
            review_host: None,
            recording: None,
            rolling_buffer: None,
            lookin: None,
            prompts: None,
            webinspector: None,
            network: None,
            window: None,
            app: None,
            browser: None,
            holds: None,
            agent_owners: Default::default(),
            agent_captures: Default::default(),
            builder: XcodeBuilder::new(&paths.home),
            build_history: None,
            observer,
            locks: locks::DeviceLocks::default(),
            ax_refs: Default::default(),
            person_input: Default::default(),
            temporary: crate::temporary::TemporarySimulators::default(),
            remote_simulators: remote::RemoteSimulators::default(),
            remote_snapshots: remote::RemoteSnapshots::default(),
            approval_timeout: Self::DEFAULT_APPROVAL_TIMEOUT,
            command_timeout: None,
            goals: Arc::new(crate::goal::Goals::new(paths.home.clone())),
            paths,
            headless: false,
        }
    }

    /// Forget the device's live screens, including a draft still open in the Mac app.
    pub fn retire_device_refs(&self, device_id: &str) {
        self.ax_refs.retire(device_id);
    }

    /// Called synchronously when a virtual device leaves the host's registry.
    pub fn retire_device(&self, device_id: &str) {
        self.reviews.withdraw_device(device_id);
        self.retire_device_refs(device_id);
    }

    /// Gives a Mac review draft anchors for the frozen screen. Only the screen the person
    /// submits with elements becomes the local agents' next diff baseline.
    pub fn snapshot_review_elements(
        &self,
        device_id: &str,
        tree: crate::model::UiElement,
    ) -> Vec<crate::review::ElementAnchor> {
        let (draft, snapshot) =
            self.ax_refs
                .review(device_id, &crate::ax_refs::RefOwner::Agents, tree);
        let elements = review::anchors(snapshot);
        draft.stage(&self.reviews, &elements);
        elements
    }
}

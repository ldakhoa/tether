//! What the server needs from its host (the app): people to ask, a recorder, and someone to
//! tell what is going on. Mirrors `TetherCore`'s `Agent.swift` and `Services.swift`.

use std::path::PathBuf;
use std::time::SystemTime;

use async_trait::async_trait;

use crate::model::Recording;

/// One connected agent (an MCP client such as Claude Code).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AgentClient {
    /// Identifies the connection, not the product: two Claude Code windows are two clients.
    pub id: String,
    pub name: String,
    pub version: Option<String>,
}

impl AgentClient {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.into(),
            version: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ActivityOutcome {
    Running,
    Succeeded,
    Failed(String),
    /// The user refused the approval prompt (or the handoff).
    Denied,
}

/// One tool call. Published when the call starts, then again with the same `id` when it ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentActivity {
    pub id: String,
    pub client: AgentClient,
    pub tool: String,
    /// One line a person can scan, e.g. `Tap "Sign In" at (201, 295)`.
    pub summary: String,
    pub device_id: Option<String>,
    pub started_at: SystemTime,
    pub finished_at: Option<SystemTime>,
    pub outcome: ActivityOutcome,
}

/// A tool call that needs the user's permission before it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRequest {
    pub id: String,
    pub client: AgentClient,
    pub tool: String,
    /// The question, e.g. "Install Notes.app on iPhone 17?"
    pub title: String,
    pub detail: Option<String>,
    pub device_id: Option<String>,
    /// The call erases data ([`crate::tools::Tool::erases_data`]). Such an action is asked about
    /// every time: a provider must not remember or answer it ahead of time.
    pub erases_data: bool,
    /// The call is asked about every time ([`crate::tools::Tool::asking`]): the data-erasing
    /// calls, and the calls the person may stop being asked about (`evaluate_webview_js`,
    /// `write_app_file` with `source`). A provider must not answer it from the session's
    /// choices, an earlier Allow Once, or the questions being off; only a "Don't ask again" for
    /// this agent and `action_key` covers one that is not `erases_data`.
    pub asked_every_time: bool,
    /// What an agent and action are remembered by: the tool's name, except that
    /// `write_app_file` with `source` has a key of its own ([`crate::tools::Tool::action_key`]).
    pub action_key: String,
    /// The person may save "Don't ask again" for this agent and `action_key`
    /// ([`crate::tools::Asking::can_stop_asking`]): only for `evaluate_webview_js` and
    /// `write_app_file` with `source`. False for a call that erases data, for opening browser
    /// pairing and for a fleet hold's commands, which a provider must never save or answer from a
    /// saved choice.
    pub can_stop_asking: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ApprovalDecision {
    AllowOnce,
    /// Allow this tool for this client until it disconnects.
    AllowForSession,
    /// The provider remembers it; to the server it means the same as `AllowForSession`.
    AllowAlways,
    Deny,
    /// The provider answered without asking, because the person allowed this agent and action
    /// earlier. Runs the call once; the activity list says why it ran.
    AllowedEarlier,
    /// The provider answered without asking, because the person turned off the questions for
    /// risky actions. Runs the call once; the activity list says why it ran. Never for a request
    /// with `asked_every_time`.
    AllowedWithoutAsking,
    /// Nobody is there to ask, and no earlier choice or launch option answers the request: a
    /// standalone daemon with no terminal, for example. Not a refusal: the server then asks the
    /// caller's own terminal if it has one ([`crate::terminal`]), and otherwise fails the call
    /// saying that nobody was there, never that the person declined.
    NobodyToAsk,
}

/// Asks the user. Dropping the future withdraws the question (the server does that when the
/// agent goes away or nobody answers in time). A provider with nobody to ask answers
/// [`ApprovalDecision::NobodyToAsk`], not `Deny`.
#[async_trait]
pub trait ApprovalProvider: Send + Sync {
    async fn decide(&self, request: ApprovalRequest) -> ApprovalDecision;
}

/// Answers every request the same way. For tests and headless use.
pub struct FixedApprovals(pub ApprovalDecision);

#[async_trait]
impl ApprovalProvider for FixedApprovals {
    async fn decide(&self, _request: ApprovalRequest) -> ApprovalDecision {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HandoffReason {
    /// The agent asked for the user.
    AgentRequest,
    DeviceLocked,
    /// Face ID, Touch ID or a passcode prompt.
    Authentication,
}

/// A step only a person can do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffRequest {
    pub id: String,
    pub client: Option<AgentClient>,
    pub device_id: Option<String>,
    pub reason: HandoffReason,
    /// What the user is asked to do, e.g. "Approve the purchase with Face ID".
    pub message: String,
    pub created_at: SystemTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HandoffOutcome {
    Done,
    Declined,
    Cancelled,
    /// Nobody is there to take over (a standalone daemon with no terminal). As with
    /// [`ApprovalDecision::NobodyToAsk`], the server then tries the caller's own terminal.
    NobodyThere,
}

/// Asks the user to take over. Dropping the future withdraws the request.
#[async_trait]
pub trait HandoffProvider: Send + Sync {
    async fn request_user(&self, request: HandoffRequest) -> HandoffOutcome;
}

pub struct FixedHandoff(pub HandoffOutcome);

#[async_trait]
impl HandoffProvider for FixedHandoff {
    async fn request_user(&self, _request: HandoffRequest) -> HandoffOutcome {
        self.0
    }
}

/// Records a device's display to a movie. The app's service, shared with its window.
#[async_trait]
pub trait RecordingService: Send + Sync {
    /// With no `path` the service picks a file in its default folder. The error is a sentence.
    async fn start_recording(
        &self,
        device_id: &str,
        path: Option<PathBuf>,
    ) -> Result<Recording, String>;
    async fn start_recording_with_index(
        &self,
        device_id: &str,
        path: Option<PathBuf>,
        write_index: bool,
    ) -> Result<Recording, String> {
        if write_index {
            return Err("Recording indexes are unavailable.".into());
        }
        self.start_recording(device_id, path).await
    }
    async fn stop_recording_with_index(
        &self,
        device_id: &str,
    ) -> Result<(PathBuf, Option<PathBuf>), String> {
        self.stop_recording(device_id)
            .await
            .map(|path| (path, None))
    }
    async fn recording_status(&self, _device_id: &str) -> Result<bool, String> {
        Err("Recording status is unavailable.".into())
    }
    /// Finishes the movie and returns where it is.
    async fn stop_recording(&self, device_id: &str) -> Result<PathBuf, String>;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ServerStatus {
    Stopped,
    Running { client_count: u32 },
    Failed(String),
}

/// Told about every status change and every activity, in order, from the server's tasks.
/// Implementations must return quickly (hand the value to a stream and go).
pub trait ServerObserver: Send + Sync {
    fn status_changed(&self, status: ServerStatus);
    fn activity(&self, activity: AgentActivity);
}

/// An observer that drops everything.
pub struct NoObserver;

impl ServerObserver for NoObserver {
    fn status_changed(&self, _status: ServerStatus) {}
    fn activity(&self, _activity: AgentActivity) {}
}

//! One agent's view of the tools: who it is, what it may do without asking again, and the
//! call pipeline (validate → resolve device → approve → take the device's turn → run → report).

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use serde_json::{Map, Value};

use super::call::{BatchStep, ParsedCall, ToolCall, last_component};
use super::catalog::Asking;
use super::exec::Executor;
use super::review::ReviewCall;
use super::tether_app::TetherCall;
use super::watch::WatchRuns;
use super::{Content, Tool, ToolFailure, ToolHost, ToolOutput, steps};
use crate::activity::ActivityRecorder;
use crate::device::current_cancellation;
use crate::host::{
    ActivityOutcome, AgentClient, ApprovalDecision, ApprovalRequest, HandoffOutcome, HandoffReason,
    HandoffRequest,
};
use crate::model::{DeviceDescriptor, DeviceKind, DevicePlatform, UiElement};
use crate::review::{ReviewHostOutcome, ReviewRequest, build_review_tool_output};
use crate::terminal::{CallerTerminal, NOBODY_HERE_PREFIX, Question, Reply};
use crate::window::WindowAction;

pub struct ToolSession {
    host: Arc<ToolHost>,
    client: Mutex<AgentClient>,
    /// Tools the user allowed for the rest of this connection.
    approved: Mutex<HashSet<Tool>>,
    /// Tools the caller confirmed with the person itself, which run without a question here even
    /// when they erase data: see [`ToolSession::confirmed_by_caller`].
    confirmed: Mutex<HashSet<Tool>>,
    /// This connection, as the owner of the temporary simulators it makes.
    owner: crate::temporary::Owner,
    /// Set by [`ToolSession::return_app_files`].
    returns_app_files: AtomicBool,
    virtual_only: bool,
    /// The person at the caller's own terminal, asked when the host has nobody to ask. Set only
    /// for an agent connection whose client declared one ([`crate::terminal`]); never for a
    /// paired browser.
    terminal: Mutex<Option<Arc<dyn CallerTerminal>>>,
    /// This connection's runs of `watch_frame` calls, each one activity entry.
    watching: WatchRuns,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Awaits `future` unless the current call is cancelled first.
pub(super) async fn unless_cancelled<F: Future>(future: F) -> Result<F::Output, ToolFailure> {
    match current_cancellation() {
        Some(token) => tokio::select! {
            output = future => Ok(output),
            _ = token.cancelled() => Err(ToolFailure::Cancelled),
        },
        None => Ok(future.await),
    }
}

/// "2 minutes", "90 seconds", "250 ms".
pub fn describe_duration(duration: Duration) -> String {
    if duration < Duration::from_secs(1) {
        return format!("{} ms", duration.as_millis());
    }
    let seconds = duration.as_secs();
    match seconds {
        60 => "1 minute".into(),
        s if s >= 60 && s % 60 == 0 => format!("{} minutes", s / 60),
        1 => "1 second".into(),
        s => format!("{s} seconds"),
    }
}

/// What the activity list says of a failed call whose failure text could repeat typed text.
const HIDDEN_FAILURE: &str = "Failed. The details are hidden because they could repeat typed text.";

/// A question to put to the user before a call runs.
struct Approval {
    title: String,
    detail: String,
    /// Completes "The user declined to …".
    what: String,
}

impl ToolSession {
    /// Whether `tools/list` should show `tool` to this agent.
    pub fn offers(&self, tool: Tool) -> bool {
        self.host.offers(tool)
    }

    /// The tools `tools/list` shows now: what the host offers, less the tools no known device
    /// can use (see [`Tool::is_offered_for`]).
    pub async fn offered_tools(&self) -> Vec<Tool> {
        // As `resolve` does: an empty cache means nobody has asked yet, not that there is nothing.
        let mut devices = self.host.registry.devices(false).await;
        if devices.is_empty() {
            devices = self.host.registry.devices(true).await;
        }
        Tool::ALL
            .into_iter()
            .filter(|tool| self.offers(*tool) && tool.is_offered_for(&devices))
            .collect()
    }

    pub fn new(host: Arc<ToolHost>, client: AgentClient) -> Self {
        let owner = host.temporary.new_owner();
        let watching = WatchRuns::new(host.observer.clone());
        Self {
            host,
            client: Mutex::new(client),
            approved: Mutex::new(HashSet::new()),
            confirmed: Mutex::new(HashSet::new()),
            owner,
            returns_app_files: AtomicBool::new(false),
            virtual_only: false,
            terminal: Mutex::new(None),
            watching,
        }
    }

    /// Lets this session ask the person at the caller's terminal when the host has nobody to ask.
    /// Only the MCP connection does this, for a client that declared
    /// [`crate::terminal::CAPABILITY`].
    pub fn attach_terminal(&self, terminal: Arc<dyn CallerTerminal>) {
        *locked(&self.terminal) = Some(terminal);
    }

    /// Whether a caller's terminal is attached.
    pub fn has_terminal(&self) -> bool {
        locked(&self.terminal).is_some()
    }

    /// Puts `question` to the caller's terminal, within the approval timeout. `None` when there
    /// is no terminal or nobody answered it after all.
    async fn ask_terminal(&self, question: Question) -> Result<Option<Reply>, ToolFailure> {
        let Some(terminal) = locked(&self.terminal).clone() else {
            return Ok(None);
        };
        let timeout = self.host.approval_timeout;
        match unless_cancelled(tokio::time::timeout(timeout, terminal.ask(question))).await? {
            Ok(reply) => Ok(reply),
            Err(_) => Err(ToolFailure::Failed(format!(
                "Nobody answered in the terminal within {}, so it did not run.",
                describe_duration(timeout)
            ))),
        }
    }

    /// Makes `read_app_file` hand a file's content back instead of saving it on this Mac, for a
    /// caller that cannot see this Mac (a paired browser).
    pub fn return_app_files(&self) {
        self.returns_app_files.store(true, Ordering::Relaxed);
    }

    /// Lets `tool` run in this session without asking, as if the person had allowed it for the
    /// session. For a caller whose permission was given another way: a remote `network_start`
    /// is allowed by the host's network-capture setting.
    pub fn allow_without_asking(&self, tool: Tool) {
        locked(&self.approved).insert(tool);
    }

    /// Lets `tool` run in this session without the question it would put to the person at the
    /// Mac, because the caller asked its own person first. Unlike [`Self::allow_without_asking`]
    /// it covers the tools that erase data, which an answer for the session never does, so it is
    /// only for a session made for one call: a paired browser's `delete_simulator` and
    /// `wipe_emulator_data`, confirmed in the page's own dialog (see `RemoteTools::call`). The
    /// tool's own refusals (a real device, a running emulator) still come first, and the activity
    /// list notes that nobody was asked here.
    pub fn confirmed_by_caller(&self, tool: Tool) {
        locked(&self.confirmed).insert(tool);
    }

    pub(super) fn restrict_to_virtual_devices(&mut self) {
        self.virtual_only = true;
    }

    /// The connection is over: deletes the temporary simulators it made, by id. Returns their ids.
    pub async fn close(&self) -> Vec<String> {
        self.watching.end_all();
        self.host
            .temporary
            .delete_owned_by(&self.host.registry, self.owner)
            .await
    }

    pub fn client(&self) -> AgentClient {
        locked(&self.client).clone()
    }

    /// Records who is on the other end, from the MCP `initialize` request.
    pub fn identify(&self, name: &str, version: Option<&str>) {
        let mut client = locked(&self.client);
        client.name = name.to_owned();
        client.version = version.map(str::to_owned);
    }

    /// Runs one `tools/call`. Run it inside [`crate::device::with_cancellation`] so that
    /// cancelling the request stops gestures and withdraws questions to the user.
    pub async fn call(
        &self,
        name: &str,
        arguments: &Map<String, Value>,
    ) -> Result<ToolOutput, ToolFailure> {
        let _span = crate::trace::call(name);
        let mut recorder = ActivityRecorder::new(self.host.observer.clone(), self.client(), name);
        let Some(tool) = Tool::from_name(name) else {
            recorder.begin(format!("Unknown tool {name}"), None);
            recorder.finish(ActivityOutcome::Failed("Unknown tool".into()), None);
            return Err(ToolFailure::Invalid(format!("Unknown tool \"{name}\".")));
        };
        let parsed = match ParsedCall::parse(tool, arguments, &self.host.paths.home) {
            Ok(parsed) => parsed,
            Err(error) => {
                recorder.begin(format!("{name} (invalid arguments)"), None);
                recorder.finish(ActivityOutcome::Failed(error.to_string()), None);
                return Err(error);
            }
        };
        let device = if parsed.needs_device() {
            match self.host.registry.resolve(parsed.device.as_deref()).await {
                Ok(device) => Some(device),
                Err(error) => {
                    recorder.begin(parsed.call.summary(), None);
                    let failure = ToolFailure::from(error);
                    return Err(Self::finish_failure(&mut recorder, failure, false));
                }
            }
        } else {
            None
        };
        if let (ToolCall::WatchFrame(_), Some(device)) = (&parsed.call, &device) {
            // Never begun, so dropping it publishes nothing: the frame is part of a run.
            drop(recorder);
            return self.watch_frame(&parsed, device).await;
        }
        recorder.begin(parsed.call.summary(), device.as_ref().map(|d| d.id.clone()));

        let result = match &parsed.call {
            ToolCall::RequestUser { message, reason } => {
                self.request_user(message, *reason, device.as_ref()).await
            }
            ToolCall::Review(ReviewCall::Request { message, json }) => {
                self.request_review(message, *json, device.as_ref()).await
            }
            ToolCall::Review(call) => {
                super::review::run(&self.host, &self.client(), device.as_ref(), call).await
            }
            ToolCall::Batch { steps, return_ui } => {
                self.batch(steps, device.as_ref(), *return_ui).await
            }
            _ => {
                let recorder = Mutex::new(&mut recorder);
                let progress = |line: String| locked(&recorder).progress(line);
                let note = |line: String| locked(&recorder).note(line);
                self.run_one(&parsed, device.as_ref(), false, &progress, &note)
                    .await
            }
        };
        match result {
            Ok(output) => {
                let outcome = if output.is_error {
                    ActivityOutcome::Failed(
                        output.summary.clone().unwrap_or_else(|| "Failed".into()),
                    )
                } else {
                    ActivityOutcome::Succeeded
                };
                recorder.finish(outcome, output.summary.clone());
                Ok(output)
            }
            Err(failure) => Err(Self::finish_failure(
                &mut recorder,
                failure,
                parsed.call.carries_typed_text(),
            )),
        }
    }

    /// One `watch_frame` call, as part of this connection's run on `device` (see
    /// [`super::watch`]): the run is in the activity list before the frame is taken, and a frame
    /// that fails ends it with the failure. A cancelled frame (the viewer quit) is not one.
    async fn watch_frame(
        &self,
        parsed: &ParsedCall,
        device: &DeviceDescriptor,
    ) -> Result<ToolOutput, ToolFailure> {
        let frame = self.watching.frame(&self.client(), &device.id);
        let result = self
            .run_one(parsed, Some(device), false, &|_| {}, &|_| {})
            .await;
        match &result {
            Ok(_) | Err(ToolFailure::Cancelled) => {}
            Err(failure) => frame.failed(failure.to_string()),
        }
        result
    }

    /// Ends the call in the activity list. `hides_details` is for a call whose arguments are text
    /// the person may have typed: its failure text can repeat that text (a device's own error, the
    /// fields filled before the one that failed), and the list must not. The agent still gets the
    /// whole failure.
    fn finish_failure(
        recorder: &mut ActivityRecorder,
        failure: ToolFailure,
        hides_details: bool,
    ) -> ToolFailure {
        let outcome = match &failure {
            ToolFailure::Denied(_) => ActivityOutcome::Denied,
            ToolFailure::Cancelled => ActivityOutcome::Failed("Cancelled".into()),
            ToolFailure::Invalid(_) | ToolFailure::Failed(_) if hides_details => {
                ActivityOutcome::Failed(HIDDEN_FAILURE.into())
            }
            ToolFailure::Invalid(message) | ToolFailure::Failed(message) => {
                ActivityOutcome::Failed(message.clone())
            }
        };
        recorder.finish(outcome, None);
        failure
    }

    /// Approval, the device's turn when the tool needs it, then the tool.
    async fn run_one(
        &self,
        parsed: &ParsedCall,
        device: Option<&DeviceDescriptor>,
        holds_turn: bool,
        progress: &(dyn Fn(String) + Send + Sync),
        note: &(dyn Fn(String) + Send + Sync),
    ) -> Result<ToolOutput, ToolFailure> {
        let tool = parsed.tool;
        let call = &parsed.call;
        if self.virtual_only && !device.is_some_and(|d| d.kind != DeviceKind::Physical) {
            return Err(ToolFailure::Invalid(format!(
                "{} is only available on a simulator or emulator from a browser.",
                tool.name()
            )));
        }
        self.require_approval(tool, call, device, note).await?;
        if current_cancellation().is_some_and(|t| t.is_cancelled()) {
            return Err(ToolFailure::Cancelled);
        }
        let executor = Executor {
            host: &self.host,
            owner: self.owner,
            returns_app_files: self.returns_app_files.load(Ordering::Relaxed),
        };
        match device {
            Some(device)
                if !holds_turn
                    && (tool.is_serialized()
                        || matches!(call, ToolCall::DescribeUi { refs: true, .. })) =>
            {
                let _turn = unless_cancelled(self.host.locks.lock(&device.id)).await?;
                executor.execute(parsed, Some(device), true, progress).await
            }
            _ => executor.execute(parsed, device, holds_turn, progress).await,
        }
    }

    // MARK: Approval

    fn approval(
        &self,
        call: &ToolCall,
        device: &DeviceDescriptor,
    ) -> Result<Option<Approval>, ToolFailure> {
        let client = locked(&self.client).name.clone();
        let device_descriptor = device;
        let device = &device.name;
        Ok(Some(match call {
            ToolCall::Utility(call) => {
                call.check(device_descriptor)?;
                let what = call.summary();
                Approval {
                    title: format!("{what} on {device}?"),
                    detail: format!(
                        "{client} requests this operation. {}",
                        call.tool.description()
                    ),
                    what,
                }
            }
            ToolCall::InstallApp { path } => {
                if !Path::new(path).exists() {
                    return Err(ToolFailure::Failed(format!(
                        "There is no file or folder at {path}."
                    )));
                }
                let name = last_component(path);
                check_install_file(&name, device_descriptor)?;
                Approval {
                    title: format!("Install {name} on {device}?"),
                    detail: format!("{client} wants to install {path}."),
                    what: format!("install {name}"),
                }
            }
            ToolCall::UninstallApp { bundle_id } => Approval {
                title: format!("Uninstall {bundle_id} from {device}?"),
                detail: format!("{client} wants to remove the app and its data."),
                what: format!("uninstall {bundle_id}"),
            },
            ToolCall::OpenUrl { url } => Approval {
                title: format!("Open {url} on {device}?"),
                detail: format!("{client} wants to open this URL."),
                what: format!("open {url}"),
            },
            ToolCall::DownloadAppData { bundle_id, .. } => Approval {
                title: format!("Download the data of {bundle_id} from {device}?"),
                detail: format!(
                    "{client} wants a copy of the app's documents, preferences and caches on this Mac."
                ),
                what: format!("download the data of {bundle_id}"),
            },
            ToolCall::BuildAndRun {
                project, scheme, ..
            } => {
                let path = project.to_string_lossy();
                let name = scheme.clone().unwrap_or_else(|| last_component(&path));
                Approval {
                    title: format!("Build and run {name} on {device}?"),
                    detail: format!(
                        "{client} wants to build {path} with Xcode and run it on the device."
                    ),
                    what: format!("build and run {name}"),
                }
            }
            ToolCall::Lookin(call) => {
                let Some((title, detail, what)) = call.approval(&client, device) else {
                    return Ok(None);
                };
                Approval {
                    title,
                    detail,
                    what,
                }
            }
            ToolCall::Network(call) => {
                let Some((title, detail, what)) = call.approval(&client, device) else {
                    return Ok(None);
                };
                Approval {
                    title,
                    detail,
                    what,
                }
            }
            ToolCall::Simulators(call) => {
                let Some((title, detail, what)) = call.approval(&client, device_descriptor)? else {
                    return Ok(None);
                };
                Approval {
                    title,
                    detail,
                    what,
                }
            }
            ToolCall::Snapshots(call) => {
                let Some((title, detail, what)) = call.approval(&client, device_descriptor)? else {
                    return Ok(None);
                };
                Approval {
                    title,
                    detail,
                    what,
                }
            }
            ToolCall::AppActions(call) => {
                let Some((title, detail, what)) = call.approval(&client, device) else {
                    return Ok(None);
                };
                Approval {
                    title,
                    detail,
                    what,
                }
            }
            ToolCall::Web(call) => {
                // A device the web tools do not work on gets their error, not a question.
                if !super::webview::supports(device_descriptor) {
                    return Ok(None);
                }
                let Some((title, detail, what)) = call.approval(&client, device) else {
                    return Ok(None);
                };
                Approval {
                    title,
                    detail,
                    what,
                }
            }
            ToolCall::AppFiles(call) => {
                // A real device gets the one-sentence error, not a question about a write that
                // cannot happen.
                if device_descriptor.kind == DeviceKind::Physical {
                    return Ok(None);
                }
                let Some((title, detail, what)) = call.approval(&client, device) else {
                    return Ok(None);
                };
                Approval {
                    title,
                    detail,
                    what,
                }
            }
            ToolCall::SimulatorControls(super::simulator_controls::Call::Paste {
                insert, ..
            }) => {
                if device_descriptor.platform == DevicePlatform::Android {
                    let insertion = if *insert { " and paste it" } else { "" };
                    Approval {
                        title: format!("Write to the clipboard on {device}?"),
                        detail: format!(
                            "{client} wants to put UTF-8 text on the device’s clipboard{insertion}."
                        ),
                        what: "write text to the device's clipboard".into(),
                    }
                } else if device_descriptor.kind == DeviceKind::Physical {
                    let insertion = if *insert { " and press Cmd+V" } else { "" };
                    Approval {
                        title: format!("Write to the pasteboard on {device}?"),
                        detail: format!(
                            "{client} wants to put UTF-8 text on the device’s pasteboard{insertion}, replacing what was copied there."
                        ),
                        what: "write text to the device's pasteboard".into(),
                    }
                } else {
                    let insertion = if *insert { " and press Cmd+V" } else { "" };
                    Approval {
                        title: format!("Write to the simulator pasteboard on {device}?"),
                        detail: format!(
                            "{client} wants to write UTF-8 text to the simulator pasteboard{insertion}. Xcode pasteboard sync may copy it to this Mac’s clipboard."
                        ),
                        what: "write text to the simulator pasteboard".into(),
                    }
                }
            }
            ToolCall::SimulatorControls(super::simulator_controls::Call::ReadPasteboard) => {
                Approval {
                    title: format!("Read the pasteboard on {device}?"),
                    detail: format!(
                        "{client} wants to read the text on the device’s pasteboard, which may hold something copied there, such as a password."
                    ),
                    what: "read the device's pasteboard".into(),
                }
            }
            ToolCall::Camera(call) => {
                let Some((title, detail, what)) = call.approval(&client, device) else {
                    return Ok(None);
                };
                Approval {
                    title,
                    detail,
                    what,
                }
            }
            ToolCall::Window(call) => {
                // Only unpairing asks; a device it cannot apply to gets the one-sentence error,
                // not a question about something that cannot happen.
                if call.action != WindowAction::UnpairDevice
                    || super::window::refusal(call.action, device_descriptor).is_some()
                {
                    return Ok(None);
                }
                Approval {
                    title: format!("Unpair {device} from this Mac?"),
                    detail: format!(
                        "{client} wants this Mac to stop trusting {device}. To use it again, connect it with a cable and tap Trust on the device. Tether cannot undo this."
                    ),
                    what: format!("unpair {device}"),
                }
            }
            ToolCall::Control(call) => {
                // A device it cannot apply to gets the one-sentence error, not a question.
                if super::device_control::refusal(device_descriptor).is_some() {
                    return Ok(None);
                }
                let (title, detail, what) = call.approval(&client, device);
                Approval {
                    title,
                    detail,
                    what,
                }
            }
            _ => return Ok(None),
        }))
    }

    /// The question for a call that takes no device: changing one of Tether's own settings,
    /// which names the setting, its old value and the new one (nothing to ask when the value
    /// would not change), or opening browser pairing.
    async fn approval_without_device(
        &self,
        call: &ToolCall,
    ) -> Result<Option<Approval>, ToolFailure> {
        if let ToolCall::ManageBrowser(action) = call {
            if matches!(action, crate::browser_host::BrowserManagement::Clients) {
                return Ok(None);
            }
            let what = action.summary();
            let client = locked(&self.client).name.clone();
            return Ok(Some(Approval {
                title: format!("{what}?"),
                detail: format!("{client} requests this change. {}", action.effect()),
                what: what.to_lowercase(),
            }));
        }
        if let ToolCall::Browser(call) = call {
            let client = locked(&self.client).name.clone();
            let (title, detail, what) = call.approval(&client);
            return Ok(Some(Approval {
                title,
                detail,
                what,
            }));
        }
        let ToolCall::Tether(call @ TetherCall::SetSetting { spec, .. }) = call else {
            return Ok(None);
        };
        let current = super::tether_app::current_value(&self.host, spec).await?;
        let client = locked(&self.client).name.clone();
        Ok(call
            .approval(&client, &current)
            .map(|(title, detail, what)| Approval {
                title,
                detail,
                what,
            }))
    }

    async fn require_approval(
        &self,
        tool: Tool,
        call: &ToolCall,
        device: Option<&DeviceDescriptor>,
        note: &(dyn Fn(String) + Send + Sync),
    ) -> Result<(), ToolFailure> {
        if !tool.needs_approval() {
            return Ok(());
        }
        // A temporary simulator this connection made may be deleted early without asking: it was
        // made for this session and holds nothing of the person's.
        if tool == Tool::DeleteSimulator
            && device.is_some_and(|d| self.host.temporary.is_owned_by(self.owner, &d.id))
        {
            note("deleted without asking: this connection made it as temporary".into());
            return Ok(());
        }
        let approval = match device {
            Some(device) => self.approval(call, device)?,
            None => self.approval_without_device(call).await?,
        };
        let Some(approval) = approval else {
            return Ok(());
        };
        if locked(&self.confirmed).contains(&tool) {
            note("not asked here: confirmed in the paired browser".into());
            return Ok(());
        }
        // An answer for the session covers only a call that is remembered (`Tool::asking`):
        // allowing one deletion must not allow the next, which may name another simulator or
        // app, and allowing one script or Mac file copy must not allow the next.
        let copies_mac_file = matches!(call, ToolCall::AppFiles(files) if files.copies_mac_file());
        let asking = tool.asking(copies_mac_file);
        let remembered = asking == Asking::Remembered;
        if remembered && locked(&self.approved).contains(&tool) {
            return Ok(());
        }
        let request = ApprovalRequest {
            id: uuid::Uuid::new_v4().to_string(),
            client: self.client(),
            tool: tool.name().to_owned(),
            title: approval.title.clone(),
            detail: Some(approval.detail.clone()),
            device_id: device.map(|d| d.id.clone()),
            erases_data: tool.erases_data(),
            asked_every_time: !remembered,
            action_key: tool.action_key(copies_mac_file).to_owned(),
            can_stop_asking: asking.can_stop_asking(),
        };
        let allow_hint = launch_allow_hint(&request, tool);
        let question = Question::Approve {
            client: request.client.name.clone(),
            tool: request.tool.clone(),
            title: approval.title,
            detail: Some(approval.detail),
            erases_data: request.erases_data,
        };
        let timeout = self.host.approval_timeout;
        // Dropping the provider's future withdraws the question, on timeout and on cancel alike.
        let answer = unless_cancelled(tokio::time::timeout(
            timeout,
            self.host.approvals.decide(request),
        ))
        .await?;
        match answer {
            Err(_) => Err(ToolFailure::Failed(format!(
                "Nobody answered the request to {} within {}, so it did not run.",
                approval.what,
                describe_duration(timeout)
            ))),
            Ok(ApprovalDecision::Deny) => Err(ToolFailure::Denied(format!(
                "The user declined to {}.",
                approval.what
            ))),
            Ok(ApprovalDecision::AllowForSession | ApprovalDecision::AllowAlways) => {
                if remembered {
                    locked(&self.approved).insert(tool);
                }
                Ok(())
            }
            Ok(ApprovalDecision::AllowOnce) => Ok(()),
            Ok(ApprovalDecision::AllowedEarlier) => {
                note("allowed by an earlier choice".into());
                Ok(())
            }
            Ok(ApprovalDecision::AllowedWithoutAsking) => {
                note("allowed because Ask Before Risky Actions is off".into());
                Ok(())
            }
            // Asked once and answered once: a yes in the terminal is never remembered, so it
            // cannot stand for a later call from another client of the same host.
            Ok(ApprovalDecision::NobodyToAsk) => match self.ask_terminal(question).await? {
                Some(Reply::Yes) => {
                    note("allowed in the caller's terminal".into());
                    Ok(())
                }
                Some(Reply::No) => Err(ToolFailure::Denied(format!(
                    "The user declined to {}.",
                    approval.what
                ))),
                None => Err(ToolFailure::Failed(nobody_to_approve(
                    &approval.what,
                    allow_hint.as_deref(),
                ))),
            },
        }
    }

    // MARK: Handoff

    async fn request_user(
        &self,
        message: &str,
        reason: HandoffReason,
        device: Option<&DeviceDescriptor>,
    ) -> Result<ToolOutput, ToolFailure> {
        let request = HandoffRequest {
            id: uuid::Uuid::new_v4().to_string(),
            client: Some(self.client()),
            device_id: device.map(|d| d.id.clone()),
            reason,
            message: message.to_owned(),
            created_at: SystemTime::now(),
        };
        // No timeout: a person may take a while. The agent cancels the call to withdraw it.
        let mut outcome = match self.host.handoff.as_ref() {
            Some(handoff) => unless_cancelled(handoff.request_user(request)).await?,
            None => HandoffOutcome::NobodyThere,
        };
        let terminal = locked(&self.terminal).clone();
        if outcome == HandoffOutcome::NobodyThere
            && let Some(terminal) = terminal
        {
            let question = Question::HandOver {
                client: self.client().name,
                device: device.map(|d| d.name.clone()),
                message: message.to_owned(),
            };
            outcome = match unless_cancelled(terminal.ask(question)).await? {
                Some(Reply::Yes) => HandoffOutcome::Done,
                Some(Reply::No) => HandoffOutcome::Declined,
                None => HandoffOutcome::NobodyThere,
            };
        }
        match outcome {
            HandoffOutcome::Done => Ok(ToolOutput::text(
                "The user says it is done. Take a screenshot or read the UI to see where things are now.",
            )
            .with_summary("The user took over")),
            HandoffOutcome::Declined => Err(ToolFailure::Denied(
                "The user declined to do this. Ask them how they want to continue before trying again.".into(),
            )),
            HandoffOutcome::Cancelled => {
                Err(ToolFailure::Failed("The request was withdrawn before the user answered.".into()))
            }
            HandoffOutcome::NobodyThere => Err(ToolFailure::Failed(format!(
                "{NOBODY_HERE_PREFIX}take over: nobody is watching Tether, and this connection has no terminal to ask in. Ask the person yourself, or have them run `tether serve` in a terminal they watch."
            ))),
        }
    }

    // MARK: Visual review

    async fn request_review(
        &self,
        message: &str,
        as_json: bool,
        device: Option<&DeviceDescriptor>,
    ) -> Result<ToolOutput, ToolFailure> {
        let device = device.ok_or_else(|| {
            ToolFailure::Failed("No device is booted to review. Boot one first.".into())
        })?;
        let request = ReviewRequest {
            id: uuid::Uuid::new_v4().to_string(),
            client: Some(self.client()),
            device_id: device.id.clone(),
            device_name: device.name.clone(),
            message: message.to_owned(),
            created_at: SystemTime::now(),
        };
        let mut pending_rx = self.host.reviews.register_pending(&request);
        struct PendingGuard<'a> {
            store: &'a crate::review::ReviewStore,
            id: String,
        }
        impl Drop for PendingGuard<'_> {
            fn drop(&mut self) {
                self.store.clear_pending(&self.id);
            }
        }
        let _guard = PendingGuard {
            store: &self.host.reviews,
            id: request.id.clone(),
        };

        // Wait on the Mac app UI (`review_host`) while also letting a paired browser answer the
        // pending request through `save_review(request_id=...)`.
        let mut outcome = match self.host.review_host.as_ref() {
            Some(review_host) => {
                let host_fut = review_host.request_review(request);
                let raced = async {
                    tokio::select! {
                        out = host_fut => out,
                        Ok(out) = &mut pending_rx => out,
                    }
                };
                unless_cancelled(raced).await?
            }
            None => ReviewHostOutcome::NobodyThere,
        };

        let terminal = locked(&self.terminal).clone();
        if outcome == ReviewHostOutcome::NobodyThere
            && let Some(terminal) = terminal
        {
            let question = Question::HandOver {
                client: self.client().name,
                device: Some(device.name.clone()),
                message: format!("Review screen: {message}"),
            };
            outcome = match unless_cancelled(terminal.ask(question)).await? {
                Some(Reply::Yes) => ReviewHostOutcome::Approved,
                Some(Reply::No) => ReviewHostOutcome::Declined,
                None => ReviewHostOutcome::NobodyThere,
            };
        }

        match outcome {
            ReviewHostOutcome::Approved => Ok(ToolOutput::text(
                "The user approved the screen with no notes.",
            )
            .with_summary("Approved screen")),
            ReviewHostOutcome::Submitted { review_id } => {
                let review = self.host.reviews.get(&review_id, None).ok_or_else(|| {
                    ToolFailure::Failed(format!(
                        "Review \"{review_id}\" was submitted but could not be read from disk."
                    ))
                })?;
                let folder = self.host.reviews.review_dir(&review.id);
                Ok(build_review_tool_output(&review, &folder, as_json, true))
            }
            ReviewHostOutcome::Declined => Err(ToolFailure::Denied(
                "The user declined to review the screen.".into(),
            )),
            ReviewHostOutcome::Cancelled => Err(ToolFailure::Failed(
                "The review request was withdrawn before the user answered.".into(),
            )),
            ReviewHostOutcome::NobodyThere => Err(ToolFailure::Failed(format!(
                "{NOBODY_HERE_PREFIX}review the screen: nobody is watching Tether, and this connection has no terminal to ask in. Open Tether's window to review visually, or use screenshot and describe_ui."
            ))),
        }
    }

    // MARK: Batch

    /// Runs the steps in order on one device, holding its turn throughout, and stops at the
    /// first step that fails. Each step asks for approval and shows in the feed on its own.
    async fn batch(
        &self,
        steps: &[BatchStep],
        device: Option<&DeviceDescriptor>,
        return_ui: bool,
    ) -> Result<ToolOutput, ToolFailure> {
        let _turn = match device {
            Some(device) => Some(unless_cancelled(self.host.locks.lock(&device.id)).await?),
            None => None,
        };
        let total = steps.len();
        let mut content = Vec::new();
        let mut skipped = Vec::new();
        for (index, step) in steps.iter().enumerate() {
            let number = index + 1;
            let last = number == total;
            let name = step.parsed.tool.name();
            let mut recorder =
                ActivityRecorder::new(self.host.observer.clone(), self.client(), name);
            recorder.begin(step.parsed.call.summary(), device.map(|d| d.id.clone()));
            let result = {
                let recorder = Mutex::new(&mut recorder);
                let progress = |line: String| locked(&recorder).progress(line);
                let note = |line: String| locked(&recorder).note(line);
                self.batch_step(step, device, &progress, &note).await
            };
            let outcome = match result {
                Ok(outcome) => outcome,
                Err(ToolFailure::Cancelled) => {
                    Self::finish_failure(&mut recorder, ToolFailure::Cancelled, false);
                    return Err(ToolFailure::Cancelled);
                }
                Err(failure) => {
                    let message = failure.to_string();
                    Self::finish_failure(
                        &mut recorder,
                        failure,
                        step.parsed.call.carries_typed_text(),
                    );
                    content.push(Content::Text(format!(
                        "Stopped at step {number} of {total} ({name}): {message}"
                    )));
                    return Ok(ToolOutput {
                        content,
                        summary: Some(format!("Batch stopped at step {number} of {total}")),
                        is_error: true,
                    });
                }
            };
            let output = match outcome {
                StepOutcome::Ran(output) => {
                    recorder.finish(ActivityOutcome::Succeeded, output.summary.clone());
                    // The last action already acquired the matching tree under the
                    // device lock. Forward its JSON unchanged, without a second read.
                    if return_ui && last {
                        let mut result = output;
                        result.content.extend(content);
                        return Ok(result);
                    }
                    output
                }
                StepOutcome::Skipped { reason, tree } => {
                    let text = format!("Skipped: {reason}.");
                    recorder.finish(ActivityOutcome::Succeeded, Some(text.clone()));
                    skipped.push(number);
                    if return_ui && last {
                        // Nothing was sent after the read that decided the skip, so that read
                        // is the screen as it is now.
                        let device = device.expect("a step with when has a device");
                        let action = format!("Step {number} ({name}) skipped: {reason}.");
                        let mut screen = vec![Content::Text(steps::final_screen(
                            &self.host,
                            &device.id,
                            tree,
                            step.ui_interactive_only,
                            &action,
                            true,
                        ))];
                        screen.extend(content);
                        return Ok(ToolOutput {
                            content: screen,
                            summary: None,
                            is_error: false,
                        });
                    }
                    content.push(Content::Text(format!("Step {number} ({name}): {text}")));
                    continue;
                }
                StepOutcome::Repeated { output, tree } => {
                    let text = output.joined_text();
                    recorder.finish(ActivityOutcome::Succeeded, Some(text.clone()));
                    if return_ui && last {
                        let device = device.expect("a repeated step has a device");
                        let mut screen = vec![Content::Text(steps::final_screen(
                            &self.host,
                            &device.id,
                            tree,
                            step.ui_interactive_only,
                            &text,
                            false,
                        ))];
                        screen.extend(content);
                        return Ok(ToolOutput {
                            content: screen,
                            summary: output.summary,
                            is_error: false,
                        });
                    }
                    output
                }
            };
            let text = output.joined_text();
            content.push(Content::Text(format!("Step {number} ({name}): {text}")));
            if step.include_image {
                content.extend(
                    output
                        .content
                        .into_iter()
                        .filter(|c| matches!(c, Content::Image { .. })),
                );
            }
        }
        let header = match (total, skipped.len()) {
            (1, 0) => "Ran 1 step.".into(),
            (_, 0) => format!("Ran all {total} steps."),
            (_, count) => {
                let list = skipped
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                let noun = if count == 1 { "step" } else { "steps" };
                format!(
                    "Ran {} of {total} steps; skipped {noun} {list}, whose when condition did not hold.",
                    total - count
                )
            }
        };
        content.insert(0, Content::Text(header));
        Ok(ToolOutput {
            content,
            summary: None,
            is_error: false,
        })
    }

    /// One step of a batch: its `when` judged on a live read, then the step itself, once or
    /// under `repeat_until`.
    async fn batch_step(
        &self,
        step: &BatchStep,
        device: Option<&DeviceDescriptor>,
        progress: &(dyn Fn(String) + Send + Sync),
        note: &(dyn Fn(String) + Send + Sync),
    ) -> Result<StepOutcome, ToolFailure> {
        if step.when.is_none() && step.repeat_until.is_none() {
            return self
                .run_one(&step.parsed, device, true, progress, note)
                .await
                .map(StepOutcome::Ran);
        }
        let device = device.ok_or_else(|| {
            ToolFailure::Invalid("when and repeat_until need a device to read.".into())
        })?;
        let session = steps::live_session(&self.host, device).await?;
        let session = session.as_ref();
        let mut judged = None;
        if let Some(condition) = &step.when {
            let (held, tree) = steps::judge(session, condition).await?;
            if !held {
                let waited = if condition.timeout_ms > 0 {
                    format!(" within {} ms", condition.timeout_ms)
                } else {
                    String::new()
                };
                let reason = format!("{}{waited}", steps::describe_unmet(condition));
                return Ok(StepOutcome::Skipped { reason, tree });
            }
            judged = Some(tree);
        }
        let Some(repeat) = &step.repeat_until else {
            return self
                .run_one(&step.parsed, Some(device), true, progress, note)
                .await
                .map(StepOutcome::Ran);
        };
        let condition = &repeat.condition;
        let wanted = steps::describe(condition);
        let mut before = match judged {
            Some(tree) => tree,
            None => steps::read(session).await?,
        };
        if steps::holds(condition, &before) {
            return Ok(StepOutcome::Repeated {
                output: ToolOutput::text(format!("Ran 0 times: {wanted} already.")),
                tree: before,
            });
        }
        let max = usize::from(repeat.max_times);
        let mut last = String::new();
        for run in 1..=max {
            progress(format!(
                "{} (run {run} of at most {max})",
                step.parsed.call.summary()
            ));
            let output = self
                .run_one(&step.parsed, Some(device), true, progress, note)
                .await
                .map_err(|failure| match failure {
                    ToolFailure::Failed(message) => {
                        ToolFailure::Failed(format!("Run {run}: {message}"))
                    }
                    other => other,
                })?;
            last = output.joined_text();
            if output.is_error {
                return Err(ToolFailure::Failed(format!("Run {run}: {last}")));
            }
            match steps::after_run(session, &before, condition, run).await? {
                steps::AfterRun::Met(tree) => {
                    let ran = if run == 1 {
                        "Ran once".to_owned()
                    } else {
                        format!("Ran {run} times")
                    };
                    return Ok(StepOutcome::Repeated {
                        output: ToolOutput::text(format!(
                            "{ran}, until {wanted}. Last run: {last}"
                        ))
                        .with_summary(format!("{ran} until {wanted}")),
                        tree,
                    });
                }
                steps::AfterRun::Unchanged => {
                    return Err(ToolFailure::Failed(format!(
                        "Run {run} left the screen unchanged, so it was not sent again; {wanted} still does not hold. Last run: {last}"
                    )));
                }
                steps::AfterRun::Changed(tree) => before = tree,
            }
        }
        Err(ToolFailure::Failed(format!(
            "Ran {max} times (max_times) and {wanted} still does not hold. Last run: {last}"
        )))
    }
}

/// What one batch step did.
enum StepOutcome {
    Ran(ToolOutput),
    /// Its `when` did not hold on `tree`, the live read that judged it.
    Skipped {
        reason: String,
        tree: UiElement,
    },
    /// It ran under `repeat_until`, and `tree` is the live read on which the condition held.
    Repeated {
        output: ToolOutput,
        tree: UiElement,
    },
}

/// The launch option that answers `request` ahead of time on a host that takes one (the standalone
/// daemon's and `tether headless`'s `--allow`), or `None` when only a person may allow it, each
/// time. Mirrors the daemon's policy: a remembered tool is allowed by its name (or `all`); of the
/// tools asked about every time, only those the person may stop being asked about, and browser
/// pairing, by their action key; never one that erases data.
fn launch_allow_hint(request: &ApprovalRequest, tool: Tool) -> Option<String> {
    if request.erases_data {
        return None;
    }
    if !request.asked_every_time {
        return Some(format!("--allow {} (or --allow all)", request.tool));
    }
    (request.can_stop_asking
        || matches!(tool, Tool::StartBrowserPairing | Tool::ManageBrowserClients))
    .then(|| format!("--allow {}", request.action_key))
}

/// Why a call that needs approval did not run when nobody could be asked. Never says the person
/// declined.
fn nobody_to_approve(what: &str, allow_hint: Option<&str>) -> String {
    let start = format!(
        "{NOBODY_HERE_PREFIX}approve the request to {what}: nobody is watching Tether, and this connection has no terminal to ask in."
    );
    match allow_hint {
        Some(hint) => format!(
            "{start} Run the command yourself in a terminal, where you are asked, or start Tether's daemon with {hint}."
        ),
        None => format!(
            "{start} Only a person can allow this, each time: run the command yourself in a terminal, where you are asked."
        ),
    }
}

/// One sentence when `name` is the wrong kind of file for the device: an `.apk` installs on
/// Android only, a `.app` bundle or `.ipa` on Apple devices only. Checked before the person is
/// asked, so they are never asked to approve something that cannot work.
fn check_install_file(name: &str, device: &DeviceDescriptor) -> Result<(), ToolFailure> {
    let extension = Path::new(name.trim_end_matches('/'))
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let android = device.platform == DevicePlatform::Android;
    let wrong = if android {
        (extension != "apk").then(|| {
            let kind = if device.kind == DeviceKind::Emulator {
                "an Android emulator"
            } else {
                "an Android device"
            };
            let found = match extension.as_str() {
                "ipa" => "an .ipa, which is for Apple devices".to_owned(),
                "app" => "a .app bundle, which is for Apple devices".to_owned(),
                _ => "not an .apk".to_owned(),
            };
            format!(
                "{name} is {found}, and {} is {kind}: install an .apk instead.",
                device.name
            )
        })
    } else {
        (extension == "apk").then(|| {
            let kind = match device.kind {
                DeviceKind::Simulator => "a simulator",
                _ => "an Apple device",
            };
            format!(
                "{name} is an .apk, which is for Android devices, and {} is {kind}: install a .app bundle or an .ipa instead.",
                device.name
            )
        })
    };
    match wrong {
        Some(message) => Err(ToolFailure::Failed(message)),
        None => Ok(()),
    }
}

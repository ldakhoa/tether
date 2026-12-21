//! One agent's view of the tools: who it is, what it may do without asking again, and the
//! call pipeline (validate → resolve device → approve → take the device's turn → run → report).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime};

use serde_json::{Map, Value};

use super::call::{BatchStep, ParsedCall, ToolCall, last_component};
use super::catalog::Asking;
use super::exec::{self, Executor};
use super::review::ReviewCall;
use super::tether_app::TetherCall;
use super::watch::WatchRuns;
use super::{Content, Tool, ToolFailure, ToolHost, ToolOutput, steps};

mod goal_runner;
#[cfg(test)]
mod lease_tests;
mod step_runner;
use crate::activity::ActivityRecorder;
use crate::ax_refs::RefOwner;
use crate::device::current_cancellation;
use crate::device_holds::{DeviceHolds, StartTurn, WorkPermit};
use crate::host::{
    ActivityOutcome, AgentClient, ApprovalDecision, ApprovalRequest, HandoffOutcome, HandoffReason,
    HandoffRequest,
};
use crate::model::{DeviceDescriptor, DeviceKind, DevicePlatform, UiElement};
use crate::review::{ReviewHostOutcome, ReviewRequest, build_review_tool_output};
use crate::settings::{DeviceSetting, SettingKey};
use crate::terminal::{CallerNotice, CallerTerminal, NOBODY_HERE_PREFIX, Question, Reply};
use crate::window::WindowAction;

/// A batch admits all its operations under the same grant, even when a later step
/// waits for approval or repeats.
fn needs_work_permit(call: &ParsedCall) -> bool {
    match &call.call {
        ToolCall::Batch { steps, .. } => steps.iter().any(|step| needs_work_permit(&step.parsed)),
        _ => matches!(
            call.tool,
            Tool::StartRecording
                | Tool::StopRecording
                | Tool::NetworkStart
                | Tool::NetworkStop
                | Tool::NetworkSetConditions
                | Tool::BufferStart
                | Tool::BufferStop
        ),
    }
}

/// The original session admits each local call once, before it can wait or read a screen.
/// Each attempt reports only its own input and observations, even when a step repeats.
struct CallContext<'a> {
    session: &'a ToolSession,
    work: Option<&'a Arc<dyn WorkPermit>>,
    report: exec::CallReport,
}

impl<'a> CallContext<'a> {
    fn new(session: &'a ToolSession, work: Option<&'a Arc<dyn WorkPermit>>) -> Self {
        Self {
            session,
            work,
            report: exec::CallReport::default(),
        }
    }

    async fn check(
        &self,
        device: Option<&DeviceDescriptor>,
    ) -> Result<Result<(), String>, ToolFailure> {
        match device {
            Some(device) => exec::HolderCheck::ask_again(self, &device.id).await,
            None => Ok(Ok(())),
        }
    }
}

/// Recheck the same local hold or the pinned lease. A fresh claim could silently
/// join the next session after a person took the device and gave it back.
#[async_trait::async_trait]
impl exec::HolderCheck for CallContext<'_> {
    async fn ask_again(&self, device_id: &str) -> Result<Result<(), String>, ToolFailure> {
        let Some(permit) = self.work else {
            return match &self.session.virtual_device {
                Some((_, lease)) => unless_cancelled(lease.agent_call(device_id)).await,
                None => Ok(Ok(())),
            };
        };
        let answer = super::left_running::still_held(permit).await?;
        if answer.is_err() {
            self.session
                .host
                .ax_refs
                .forget(device_id, &self.session.refs);
        }
        Ok(answer)
    }
}

#[derive(Default)]
pub(super) struct AgentOwners {
    locks: super::locks::DeviceLocks,
    devices: Mutex<HashMap<String, HashSet<crate::temporary::Owner>>>,
}

impl AgentOwners {
    pub(super) async fn release(
        &self,
        device: &str,
        holds: &dyn crate::device_holds::DeviceHolds,
    ) -> bool {
        let _turn = self.locks.lock(device).await;
        locked(&self.devices).remove(device);
        holds.release(device).await
    }
}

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
    /// Whose refs, diff baseline and tap hints this session's calls read and use: the local
    /// agents, a pinned session's lease or a person.
    refs: RefOwner,
    /// Set by [`ToolSession::return_app_files`].
    returns_app_files: AtomicBool,
    /// Set by [`ToolSession::show_session_since`].
    session_since: OnceLock<SystemTime>,
    /// Only a browser call collects the host receipt for session cleanup.
    pub(super) remote_work: Option<Arc<super::remote::RemoteWork>>,
    virtual_only: bool,
    /// The person at the caller's own terminal, asked when the host has nobody to ask. Set only
    /// for an agent connection whose client declared one ([`crate::terminal`]); never for a
    /// paired browser.
    terminal: Mutex<Option<Arc<dyn CallerTerminal>>>,
    /// Told when a question about one of this connection's calls goes to the host's person.
    notice: Mutex<Option<Arc<dyn CallerNotice>>>,
    /// This connection's runs of `watch_frame` calls, each one activity entry.
    watching: WatchRuns,
    /// Set by [`ToolSession::installs_sent_file`].
    sent_file: OnceLock<String>,
    /// Set by [`ToolSession::keep_to_device_holds`].
    keeps_holds: AtomicBool,
    /// Set by [`ToolSession::leave_out_of_activity`].
    unlisted: AtomicBool,
    /// Set by [`ToolSession::remember_slim_choice`].
    remembers_slim_choice: AtomicBool,
    release_on_close: AtomicBool,
    virtual_device: Option<(String, Arc<dyn DeviceHolds>)>,
    service_start: Option<(String, bool)>,
    /// The software name the agent sent (`clientInfo.name`), which picks a goal's model.
    software: Mutex<Option<String>>,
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

/// `message` with the folder of the file at `path` taken out of it, so the file is named alone.
pub(super) fn without_folder(message: String, path: &str) -> String {
    let Some(folder) = Path::new(path).parent() else {
        return message;
    };
    let folder = format!("{}/", folder.display());
    if folder == "/" {
        return message;
    }
    // Some programs name the folder by the path its symlink leads to.
    message
        .replace(&format!("/private{folder}"), "")
        .replace(&folder, "")
}

fn failure_without_folder(failure: ToolFailure, path: &str) -> ToolFailure {
    match failure {
        ToolFailure::Invalid(message) => ToolFailure::Invalid(without_folder(message, path)),
        ToolFailure::Failed(message) => ToolFailure::Failed(without_folder(message, path)),
        ToolFailure::Denied(message) => ToolFailure::Denied(without_folder(message, path)),
        ToolFailure::Cancelled => ToolFailure::Cancelled,
    }
}

/// What the activity list says of a failed call whose failure text could repeat typed text.
const HIDDEN_FAILURE: &str = "Failed. The details are hidden because they could repeat typed text.";

/// Why a run stopped when the device's holder refused it partway (see
/// [`CallContext::check`]), followed by the holder's own sentence ("Test iPhone is in
/// use by Ana."). Starts in lower case, to follow a colon.
pub(super) fn no_longer_held(sentence: &str) -> String {
    let sentence = sentence.trim();
    let mut why = "the device is no longer the agents' to use.".to_owned();
    if !sentence.is_empty() {
        why.push(' ');
        why.push_str(sentence);
        if !sentence.ends_with(['.', '!', '?']) {
            why.push('.');
        }
    }
    why
}

/// [`no_longer_held`] as a sentence of its own.
pub(super) fn no_longer_held_alone(sentence: &str) -> String {
    let mut why = no_longer_held(sentence);
    why[..1].make_ascii_uppercase();
    why
}

/// The activity list's words for a run its device's holder stopped.
pub(super) const NO_LONGER_HELD: &str = "the device is no longer the agents'";

/// What a run returns in place of the screen once the device's holder refused it: nothing of the
/// device is read for the agents after that.
pub(super) const SCREEN_NOT_SHOWN: &str =
    "The screen is not shown: the device is no longer the agents'.";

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
    /// can use (see [`Tool::is_offered_for`]), and `run_goal` unless it can run for this agent
    /// (see [`crate::goal::Goals::source_for`]).
    pub async fn offered_tools(&self) -> Vec<Tool> {
        // As `resolve` does: an empty cache means nobody has asked yet, not that there is nothing.
        let mut devices = self.host.registry.devices(false).await;
        if devices.is_empty() {
            devices = self.host.registry.devices(true).await;
        }
        Tool::ALL
            .into_iter()
            .filter(|tool| self.offers(*tool) && tool.is_offered_for(&devices))
            .filter(|tool| *tool != Tool::RunGoal || self.goal_source().is_ok())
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
            refs: RefOwner::Agents,
            returns_app_files: AtomicBool::new(false),
            session_since: OnceLock::new(),
            remote_work: None,
            virtual_only: false,
            terminal: Mutex::new(None),
            notice: Mutex::new(None),
            watching,
            sent_file: OnceLock::new(),
            keeps_holds: AtomicBool::new(false),
            unlisted: AtomicBool::new(false),
            remembers_slim_choice: AtomicBool::new(false),
            release_on_close: AtomicBool::new(false),
            virtual_device: None,
            service_start: None,
            software: Mutex::new(None),
        }
    }

    /// Makes this session an agent's in the host's device sessions ([`ToolHost::holds`]): each
    /// call on a device asks there first, and is refused on a device a person holds. Only the
    /// MCP connection does this; a paired browser's calls are checked by the remote control.
    pub fn keep_to_device_holds(&self) {
        self.keeps_holds.store(true, Ordering::Relaxed);
    }

    /// Pins the session to the virtual device `id`, which an agent leases with `lease` (a fleet
    /// hub's agent, say): every call asks the lease first. What the session reads from the device
    /// is the lease's own, under its client's id, until the lease refuses it or the session
    /// closes.
    pub fn pin_virtual_device(mut self, id: String, lease: Arc<dyn DeviceHolds>) -> Self {
        self.refs = RefOwner::Lease(locked(&self.client).id.clone());
        let lease = Arc::new(ForgetsOnRefusal {
            host: self.host.clone(),
            lease,
            owner: self.refs.clone(),
        });
        self.virtual_device = Some((id, lease));
        self
    }

    /// [`ToolSession::pin_virtual_device`] for a person's own calls (a browser's flow replay):
    /// what they read is the person's, never an agent's.
    pub(crate) fn pin_device_for_person(mut self, id: String, lease: Arc<dyn DeviceHolds>) -> Self {
        self.reads_for_person();
        self.virtual_device = Some((id, lease));
        self
    }

    /// A paired browser's reads belong to the person. Saving a review with elements
    /// takes a separate snapshot for the agents.
    pub(crate) fn reads_for_person(&mut self) {
        self.refs = RefOwner::Person;
    }

    /// Whose refs this session's calls read and use (see [`RefOwner`]).
    pub(crate) fn ref_owner(&self) -> &RefOwner {
        &self.refs
    }

    pub async fn prepare_flow_network(&self) -> Result<(), ToolFailure> {
        self.prepare_flow(false).await
    }

    pub async fn prepare_flow_capture(&self) -> Result<(), ToolFailure> {
        self.prepare_flow(true).await
    }

    async fn prepare_flow(&self, capture: bool) -> Result<(), ToolFailure> {
        let Some((id, lease)) = &self.virtual_device else {
            return Err(ToolFailure::Denied(
                "A fleet device hold is required.".into(),
            ));
        };
        let _turn = unless_cancelled(self.host.locks.lock(id)).await?;
        let check = async || {
            unless_cancelled(lease.agent_call(id))
                .await?
                .map_err(ToolFailure::Denied)?;
            let device = unless_cancelled(self.host.registry.exact_virtual_device(id)).await?;
            if current_cancellation().is_some_and(|token| token.is_cancelled()) {
                return Err(ToolFailure::Cancelled);
            }
            device
                .filter(DeviceDescriptor::is_booted)
                .ok_or_else(|| ToolFailure::Denied("A running virtual device is required.".into()))
        };
        let device = check().await?;
        let keyboard = match (device.kind, device.platform) {
            (DeviceKind::Simulator, DevicePlatform::Ios | DevicePlatform::IpadOs) if capture => {
                true
            }
            (DeviceKind::Simulator, platform) if platform != DevicePlatform::Android => {
                return Ok(());
            }
            (DeviceKind::Emulator, DevicePlatform::Android) => false,
            _ => {
                return Err(ToolFailure::Denied(
                    "A supported virtual device is required.".into(),
                ));
            }
        };
        let unavailable =
            || ToolFailure::Failed("Cannot confirm the device setting for replay.".into());
        if Tool::GetDeviceSettings.needs_approval() || Tool::SetDeviceSetting.needs_approval() {
            return Err(unavailable());
        }
        let session = unless_cancelled(self.host.registry.session(id)).await??;
        if session.device() != device
            || (!keyboard
                && !unless_cancelled(session.settings_support())
                    .await?
                    .is_supported(SettingKey::AirplaneMode))
        {
            return Err(unavailable());
        }
        let read = async || {
            let needs_reset = if keyboard {
                unless_cancelled(session.has_recent_keyboard()).await??
            } else {
                unless_cancelled(session.settings())
                    .await??
                    .airplane_mode
                    .ok_or_else(unavailable)?
            };
            if check().await? != device {
                return Err(ToolFailure::Denied("The virtual device changed.".into()));
            }
            Ok(needs_reset)
        };
        if read().await? {
            if keyboard {
                unless_cancelled(session.reset_recent_keyboard()).await??;
            } else {
                unless_cancelled(session.apply_setting(DeviceSetting::AirplaneMode(false)))
                    .await??;
            }
            if read().await? {
                return Err(unavailable());
            }
        }
        Ok(())
    }

    pub async fn start_with_services(
        &self,
        profile: String,
        restart: bool,
    ) -> Result<ToolOutput, ToolFailure> {
        let Some((id, lease)) = &self.virtual_device else {
            return Err(ToolFailure::Denied(
                "A fleet device hold is required.".into(),
            ));
        };
        // The lease is already the one that forgets on a refusal.
        let mut session = Self::new(self.host.clone(), self.client());
        session.virtual_device = Some((id.clone(), lease.clone()));
        session.service_start = Some((profile, restart));
        let tool = if restart {
            Tool::RestartDevice
        } else {
            Tool::BootDevice
        };
        session
            .call(
                tool.name(),
                &Map::from_iter([("device".into(), Value::String(id.clone()))]),
            )
            .await
    }

    pub(crate) fn release_on_close(&self) {
        self.release_on_close.store(true, Ordering::Relaxed);
    }

    /// Admit one call. Later checks renew this grant without claiming another one.
    /// A pinned session's lease answers through [`ForgetsOnRefusal`]. A refusal
    /// invalidates the caller's refs for this device alone.
    async fn claim(
        &self,
        device: &str,
        holds: &Arc<dyn DeviceHolds>,
    ) -> Result<Option<Arc<dyn WorkPermit>>, String> {
        if self.virtual_device.is_some() {
            return holds.agent_call(device).await.map(|()| None);
        }
        let owners = &self.host.agent_owners;
        let _turn = owners.locks.lock(device).await;
        let answer = holds.clone().claim_work(device).await.map(Some);
        if answer.is_err() {
            self.host.ax_refs.forget(device, &self.refs);
        }
        let permit = answer?;
        locked(&owners.devices)
            .entry(device.to_owned())
            .or_default()
            .insert(self.owner);
        Ok(permit)
    }

    async fn leave_devices(&self) {
        let Some(holds) = self.device_holds() else {
            return;
        };
        let owners = &self.host.agent_owners;
        let devices = locked(&owners.devices)
            .iter()
            .filter(|(_, members)| members.contains(&self.owner))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for device in devices {
            let _turn = owners.locks.lock(&device).await;
            let last = {
                let mut devices = locked(&owners.devices);
                let Some(members) = devices.get_mut(&device) else {
                    continue;
                };
                members.remove(&self.owner);
                if !members.is_empty() {
                    continue;
                }
                devices.remove(&device);
                self.release_on_close.load(Ordering::Relaxed)
            };
            if last {
                holds.release(&device).await;
            }
        }
    }

    /// The device sessions this session's calls ask, when it keeps to them.
    fn device_holds(&self) -> Option<&Arc<dyn crate::device_holds::DeviceHolds>> {
        if let Some((_, lease)) = &self.virtual_device {
            Some(lease)
        } else if self.keeps_holds.load(Ordering::Relaxed) {
            self.host.holds.as_ref()
        } else {
            None
        }
    }

    /// Lets this session ask the person at the caller's terminal when the host has nobody to ask.
    /// Only the MCP connection does this, for a client that declared
    /// [`crate::terminal::CAPABILITY`].
    pub fn attach_terminal(&self, terminal: Arc<dyn CallerTerminal>) {
        *locked(&self.terminal) = Some(terminal);
    }

    /// Tells the MCP connection when a question about one of its calls goes out
    /// ([`crate::terminal::ASKING`]).
    pub fn attach_notice(&self, notice: Arc<dyn CallerNotice>) {
        *locked(&self.notice) = Some(notice);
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

    /// Makes `restart_device` with `slim` the way Tether starts the simulator from then on, as
    /// the Mac's Restart as Slim (or Full) Simulator does: for the person's own button in the
    /// browser page. An agent's `restart_device` chooses for that one boot only.
    pub fn remember_slim_choice(&self) {
        self.remembers_slim_choice.store(true, Ordering::Relaxed);
    }

    /// Keeps this session's calls out of the activity list: for the browser page reading a
    /// simulator's status on its own while its Info tab is open.
    pub fn leave_out_of_activity(&self) {
        self.unlisted.store(true, Ordering::Relaxed);
    }

    /// Makes `read_app_file` hand a file's content back instead of saving it on this Mac, for a
    /// caller that cannot see this Mac (a paired browser).
    pub fn return_app_files(&self) {
        self.returns_app_files.store(true, Ordering::Relaxed);
    }

    /// Show and count only this session's network requests, log entries and reports.
    /// For a paired browser, `since` is the start of the
    /// person's session, so they never read what someone else's session recorded.
    pub fn show_session_since(&self, since: SystemTime) {
        let _ = self.session_since.set(since);
    }

    /// Says that `path` is the copy the host keeps of a file the caller sent. Its folder says
    /// nothing about the file, so the question and the activity list name the file alone, and the
    /// question says where it came from. For a session made for one `install_app` of that file.
    pub(super) fn installs_sent_file(&self, path: &str) {
        let _ = self.sent_file.set(path.to_owned());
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
        self.leave_devices().await;
        // A lease's refs end with its session; the agents' outlive any one connection.
        if matches!(self.refs, RefOwner::Lease(_)) {
            self.host.ax_refs.forget_everywhere(&self.refs);
        }
        self.host
            .temporary
            .delete_owned_by(&self.host.registry, self.owner)
            .await
    }

    pub fn client(&self) -> AgentClient {
        locked(&self.client).clone()
    }

    /// Records who is on the other end, from the MCP `initialize` request or from a request's
    /// `_meta` when the client sends none.
    pub fn identify(&self, name: &str, version: Option<&str>) {
        let mut client = locked(&self.client);
        client.name = name.to_owned();
        client.version = version.map(str::to_owned);
    }

    /// Records the software name the agent sent (`clientInfo.name`, which
    /// `identify` does not keep when there is a display title).
    pub fn identify_software(&self, name: &str) {
        *locked(&self.software) = Some(name.to_owned());
    }

    pub fn client_software(&self) -> Option<String> {
        locked(&self.software).clone()
    }

    /// The model source `run_goal` uses for this agent, or why it cannot run.
    pub fn goal_source(&self) -> Result<crate::goal::SourceStatus, String> {
        self.host
            .goals
            .source_for(self.client_software().as_deref())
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
        if self.unlisted.load(Ordering::Relaxed) {
            recorder = recorder.unlisted();
        }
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
        let device = if let Some((id, _)) = &self.virtual_device {
            let staged_install = matches!(&parsed.call, ToolCall::InstallApp { path }
                if self.sent_file.get() == Some(path));
            let posture = matches!(
                &parsed.call,
                ToolCall::Settings(super::settings::SettingsCall::Fold(
                    crate::model::FoldRequest::Posture(_)
                ))
            );
            if !parsed.needs_device()
                || parsed.device.as_ref() != Some(id)
                || !(staged_install
                    || posture
                    || (tool == Tool::RestartDevice && self.service_start.is_some())
                    || matches!(
                        tool,
                        Tool::BootDevice
                            | Tool::ShutdownDevice
                            | Tool::DescribeUi
                            | Tool::Screenshot
                            | Tool::WatchFrame
                            | Tool::Tap
                            | Tool::DoubleTap
                            | Tool::LongPress
                            | Tool::Swipe
                            | Tool::Pinch
                            | Tool::Scroll
                            | Tool::Settle
                            | Tool::GoBack
                            | Tool::Rotate
                            | Tool::TypeText
                            | Tool::HideKeyboard
                            | Tool::ToggleKeyboard
                            | Tool::PressKey
                            | Tool::PressButton
                            | Tool::LaunchApp
                            | Tool::ClearAppData
                    ))
            {
                return Err(ToolFailure::Denied(
                    "Not available on this connection.".into(),
                ));
            }
            Some(
                self.host
                    .registry
                    .exact_virtual_device(id)
                    .await
                    .ok_or_else(|| {
                        ToolFailure::Denied("The virtual device is no longer available.".into())
                    })?,
            )
        } else if tool == Tool::ClearAppData {
            let id = parsed.device.as_deref().ok_or_else(|| {
                ToolFailure::Invalid("Specify the exact device ID to clear app data.".into())
            })?;
            Some(
                self.host
                    .registry
                    .exact_virtual_device(id)
                    .await
                    .ok_or_else(|| {
                        ToolFailure::Denied(
                            "Clearing app data requires an exact simulator or emulator ID.".into(),
                        )
                    })?,
            )
        } else if parsed.needs_device() {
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
        if self.refs == RefOwner::Person
            && tool.requires_exact_browser_id()
            && device.as_ref().is_none_or(|device| {
                arguments.get("device").and_then(Value::as_str) != Some(device.id.as_str())
            })
        {
            recorder.begin(parsed.call.summary(), None);
            let failure = ToolFailure::Invalid(
                "Select the exact device ID for recording or network capture.".into(),
            );
            return Err(Self::finish_failure(&mut recorder, failure, false));
        }
        if tool == Tool::ClearAppData && !device.as_ref().is_some_and(DeviceDescriptor::is_booted) {
            return Err(ToolFailure::Denied(
                "Start the device before clearing app data.".into(),
            ));
        }
        // A Fleet call nests the whole tool pipeline under the ref, cancellation,
        // gesture and start scopes. Keep its large future off the worker stack.
        let call = Box::pin(self.call_on(&parsed, device.as_ref(), recorder));
        let Some(device) = &device else {
            return call.await;
        };
        let owner = if tool == Tool::SaveReview {
            super::review::recipient(&self.refs)
        } else {
            &self.refs
        };
        self.host.ax_refs.during_call(&device.id, owner, call).await
    }

    async fn call_on(
        &self,
        parsed: &ParsedCall,
        device: Option<&DeviceDescriptor>,
        mut recorder: ActivityRecorder,
    ) -> Result<ToolOutput, ToolFailure> {
        let tool = parsed.tool;
        // One person per device: a person's device is not the agents' to read or drive. Releasing
        // asks nothing, since it only gives the device back.
        let work = if let (Some(device), Some(holds)) = (device, self.device_holds())
            && tool != Tool::ReleaseDevice
        {
            match unless_cancelled(self.claim(&device.id, holds)).await? {
                Ok(permit) => permit,
                Err(sentence) => {
                    recorder.begin(parsed.call.summary(), Some(device.id.clone()));
                    return Err(Self::finish_failure(
                        &mut recorder,
                        ToolFailure::Failed(sentence),
                        false,
                    ));
                }
            }
        } else {
            None
        };
        let context = CallContext::new(self, work.as_ref());
        if let (ToolCall::WatchFrame(_), Some(device)) = (&parsed.call, device) {
            // Never begun, so dropping it publishes nothing: the frame is part of a run.
            drop(recorder);
            return self.watch_frame(parsed, device, &context).await;
        }
        recorder.begin(parsed.call.summary(), device.map(|d| d.id.clone()));

        let result = match &parsed.call {
            ToolCall::RequestUser { message, reason } => {
                self.request_user(message, *reason, device).await
            }
            ToolCall::Review(ReviewCall::Request { message, json }) => {
                self.request_review(message, *json, device).await
            }
            ToolCall::Review(call) => {
                super::review::run(
                    &self.host,
                    &self.client(),
                    &self.refs,
                    device,
                    call,
                    &context,
                )
                .await
            }
            ToolCall::Batch { steps, return_ui } => {
                self.batch(steps, device, *return_ui, work.as_ref()).await
            }
            ToolCall::RunSteps { lines } => self.run_steps(lines, device, &context).await,
            ToolCall::RunGoal {
                goal,
                app,
                max_steps,
                save,
            } => {
                self.run_goal(
                    goal,
                    app.as_deref(),
                    *max_steps,
                    save.as_deref(),
                    device,
                    &context,
                )
                .await
            }
            _ => {
                let recorder = Mutex::new(&mut recorder);
                let progress = |line: String| locked(&recorder).progress(line);
                let note = |line: String| locked(&recorder).note(line);
                self.run_one(parsed, device, &progress, &note, &context)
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
            Err(failure) => {
                let failure = match self.sent_file.get() {
                    Some(path) => failure_without_folder(failure, path),
                    None => failure,
                };
                Err(Self::finish_failure(
                    &mut recorder,
                    failure,
                    parsed.call.carries_typed_text(),
                ))
            }
        }
    }

    /// One `watch_frame` call, as part of this connection's run on `device` (see
    /// [`super::watch`]): the run is in the activity list before the frame is taken, and a frame
    /// that fails ends it with the failure. A cancelled frame (the viewer quit) is not one.
    async fn watch_frame(
        &self,
        parsed: &ParsedCall,
        device: &DeviceDescriptor,
        context: &CallContext<'_>,
    ) -> Result<ToolOutput, ToolFailure> {
        let frame = self.watching.frame(&self.client(), &device.id);
        let result = self
            .run_one(parsed, Some(device), &|_| {}, &|_| {}, context)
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

    async fn service_profile_matches(
        &self,
        device: &DeviceDescriptor,
        profile: &str,
        restart: bool,
    ) -> Result<bool, ToolFailure> {
        let Some((id, lease)) = &self.virtual_device else {
            return Err(ToolFailure::Denied(
                "A fleet device hold is required.".into(),
            ));
        };
        if *id != device.id
            || self.host.registry.exact_virtual_device(id).await.as_ref() != Some(device)
        {
            return Err(ToolFailure::Denied("The virtual device changed.".into()));
        }
        let matches =
            unless_cancelled(self.host.registry.services_match(id, profile, restart)).await??;
        unless_cancelled(lease.agent_call(id))
            .await?
            .map_err(ToolFailure::Denied)?;
        if current_cancellation().is_some_and(|token| token.is_cancelled()) {
            return Err(ToolFailure::Cancelled);
        }
        Ok(matches)
    }

    /// Approval, the device's turn when the tool needs it, then the tool. A call the device's
    /// holder refuses after its approval fails with the holder's sentence, as [`ToolSession::call`]
    /// does when it asks first. A call that took a while is withheld when the holder refuses it
    /// at the end (see [`ToolSession::unless_read_late`]).
    async fn run_one(
        &self,
        parsed: &ParsedCall,
        device: Option<&DeviceDescriptor>,
        progress: &(dyn Fn(String) + Send + Sync),
        note: &(dyn Fn(String) + Send + Sync),
        context: &CallContext<'_>,
    ) -> Result<ToolOutput, ToolFailure> {
        let result = match self
            .run_unless_taken(parsed, device, false, progress, note, context)
            .await
        {
            Ok(Err(sentence)) => return Err(ToolFailure::Failed(sentence)),
            Ok(Ok(output)) => Ok(output),
            Err(failure) => Err(failure),
        };
        self.unless_read_late(parsed, device, context, result).await
    }

    /// A single call's result, unless the device's holder refuses the agents once the call is
    /// over and it ran for [`exec::ASK_BEFORE_A_LATE_SCREEN`] or longer since the holder last
    /// said yes: a person may have taken the device meanwhile, and whatever the call read since,
    /// in a result or in a failure (the elements a target matched, how a wait ended, what a field
    /// holds after typing, an audit, an alert, a web page), is not the agents' to see. In its
    /// place goes what the call sent, if anything, and why nothing more follows, as a run's step
    /// gets (see `ToolSession::batch`). The tools that read the screen ask for themselves as well
    /// ([`exec::Executor`]'s `may_show_screen`); a call they withheld, one the holder refused
    /// partway, and one that was cancelled or declined go back as they are.
    async fn unless_read_late(
        &self,
        parsed: &ParsedCall,
        device: Option<&DeviceDescriptor>,
        context: &CallContext<'_>,
        result: Result<ToolOutput, ToolFailure>,
    ) -> Result<ToolOutput, ToolFailure> {
        let report = &context.report;
        let (Some(device), Some(dispatched)) = (device, report.dispatched.get()) else {
            return result;
        };
        if parsed.tool == Tool::ReleaseDevice
            || dispatched.elapsed() < exec::ASK_BEFORE_A_LATE_SCREEN
            || matches!(result, Err(ToolFailure::Cancelled | ToolFailure::Denied(_)))
            || report.withheld.get().is_some()
            || report.refused()
        {
            return result;
        }
        if let Err(sentence) = context.check(Some(device)).await? {
            let (kind, json) = withholds_call(parsed);
            return Ok(exec::withheld(
                json,
                report.action().as_deref(),
                kind,
                &sentence,
            ));
        }
        result
    }

    /// [`ToolSession::run_one`] for a run of commands, which tells a call the device's holder
    /// refused before its first input from one that failed: the inner `Err` is the holder's sentence,
    /// and nothing of the call reached the device.
    async fn run_unless_taken(
        &self,
        parsed: &ParsedCall,
        device: Option<&DeviceDescriptor>,
        holds_turn: bool,
        progress: &(dyn Fn(String) + Send + Sync),
        note: &(dyn Fn(String) + Send + Sync),
        context: &CallContext<'_>,
    ) -> Result<Result<ToolOutput, String>, ToolFailure> {
        let tool = parsed.tool;
        let call = &parsed.call;
        if let Some((profile, restart)) = &self.service_start {
            let Some(device) = device.filter(|device| {
                device.kind == DeviceKind::Simulator
                    && matches!(
                        device.platform,
                        DevicePlatform::Ios | DevicePlatform::IpadOs
                    )
                    && device.is_booted() == *restart
                    && starts_device(call, device)
            }) else {
                return Err(ToolFailure::Denied("The simulator state changed.".into()));
            };
            if *restart {
                let _turn = unless_cancelled(self.host.locks.lock(&device.id)).await?;
                if self.service_profile_matches(device, profile, true).await? {
                    return Ok(Ok(ToolOutput::text(
                        "The simulator already uses these services.",
                    )));
                }
            }
        }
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
        // The person may take a while to answer, and someone may take the device meanwhile: ask
        // its holder again before the call reaches it. Many of these tools never wait for the
        // device's turn, where `execute_on` asks again; a pinned session asks its lease there.
        if tool.needs_approval()
            && self.virtual_device.is_none()
            && let Err(sentence) = context.check(device).await?
        {
            return Ok(Err(sentence));
        }
        // A compiler failure has no device result to withhold. A successful build
        // marks its first contact with the device at installation.
        if tool != Tool::BuildAndRun {
            let _ = context.report.dispatched.set(tokio::time::Instant::now());
        }
        let result = self
            .dispatch(parsed, device, holds_turn, progress, context)
            .await;
        if self.service_start.is_none() && matches!(&result, Ok(output) if !output.is_error) {
            context.report.sent_on_success(tool);
        }
        if let Some(sentence) = context.report.before_input.get() {
            if self.virtual_device.is_some() && !holds_turn {
                return Err(ToolFailure::Denied(sentence.clone()));
            }
            return Ok(Err(sentence.clone()));
        }
        if let Some(sentence) = context.report.withheld.get()
            && result.is_err()
        {
            let (kind, json) = withholds_call(parsed);
            return Ok(Ok(exec::withheld(
                json,
                context.report.action().as_deref(),
                kind,
                sentence,
            )));
        }
        result.map(Ok)
    }

    /// The device's start turn when the call starts the device, then the tool: what
    /// [`ToolSession::run_one`] does once the call is approved.
    async fn dispatch(
        &self,
        parsed: &ParsedCall,
        device: Option<&DeviceDescriptor>,
        holds_turn: bool,
        progress: &(dyn Fn(String) + Send + Sync),
        context: &CallContext<'_>,
    ) -> Result<ToolOutput, ToolFailure> {
        let call = &parsed.call;
        // An agent's start of a device waits for the Mac's turn (one device starts at a time),
        // and the Mac may refuse it (the agents keep too many devices started). Taken before the
        // device's own turn, so that waiting never holds up the device's other calls.
        let start = match (&device, self.device_holds()) {
            (Some(device), Some(holds)) if starts_device(call, device) => {
                match unless_cancelled(StartTurn::begin(holds, &device.id)).await? {
                    Ok(start) => Some(start),
                    Err(sentence) => return Err(ToolFailure::Failed(sentence)),
                }
            }
            _ => None,
        };
        if let Some((profile, restart)) = &self.service_start {
            let (Some(device), Some(start)) = (device, start) else {
                return Err(ToolFailure::Denied(
                    "The simulator start was not granted.".into(),
                ));
            };
            let turn = unless_cancelled(self.host.locks.lock(&device.id)).await?;
            if self
                .service_profile_matches(device, profile, *restart)
                .await?
            {
                return Ok(ToolOutput::text(
                    "The simulator already uses these services.",
                ));
            }
            let result = super::lifecycle::start_with_services(
                self.host.clone(),
                device.id.clone(),
                profile.clone(),
                *restart,
                turn,
                start,
            )
            .await;
            if matches!(&result, Ok(output) if !output.is_error) {
                context.report.sent_on_success(parsed.tool);
            }
            return result;
        }
        // A restart and an erase keep the turn in a task of their own, which finishes what it
        // started even when this call is cancelled.
        if matches!(call, ToolCall::RestartDevice { .. } | ToolCall::EraseDevice)
            && let Some(device) = device
        {
            let turn = if holds_turn {
                None
            } else {
                let turn = unless_cancelled(self.host.locks.lock(&device.id)).await?;
                // As in `execute_on`: the device may have been taken while the call waited.
                if self.virtual_device.is_none()
                    && let Err(sentence) = context.check(Some(device)).await?
                {
                    return Err(ToolFailure::Failed(context.report.refuse(sentence)));
                }
                Some(turn)
            };
            let (host, id) = (self.host.clone(), device.id.clone());
            return if let ToolCall::RestartDevice { slim } = call {
                let remember = slim.is_some() && self.remembers_slim_choice.load(Ordering::Relaxed);
                super::lifecycle::restart(host, id, *slim, remember, turn, start).await
            } else {
                super::lifecycle::erase(host, id, turn, start).await
            };
        }
        let waited = start.as_ref().and_then(|start| start.note.clone());
        let output = self
            .execute_on(start, parsed, device, holds_turn, progress, context)
            .await;
        match (output, waited) {
            (Ok(mut output), Some(waited)) => {
                if let Some(Content::Text(text)) = output.content.first_mut() {
                    *text = super::lifecycle::noted(std::mem::take(text), Some(&waited));
                }
                Ok(output)
            }
            (output, _) => output,
        }
    }

    /// Runs `parsed` with the device's turn when it needs one.
    async fn execute_on(
        &self,
        start: Option<StartTurn>,
        parsed: &ParsedCall,
        device: Option<&DeviceDescriptor>,
        holds_turn: bool,
        progress: &(dyn Fn(String) + Send + Sync),
        context: &CallContext<'_>,
    ) -> Result<ToolOutput, ToolFailure> {
        let tool = parsed.tool;
        let call = &parsed.call;
        if context.work.is_none() && self.device_holds().is_some() && needs_work_permit(parsed) {
            return Err(ToolFailure::Denied(
                "This device call has no session for background work.".into(),
            ));
        }
        let executor = || Executor {
            began: tokio::time::Instant::now(),
            host: &self.host,
            virtual_lease: self
                .virtual_device
                .as_ref()
                .map(|(_, lease)| lease.as_ref()),
            owner: self.owner,
            refs: &self.refs,
            returns_app_files: self.returns_app_files.load(Ordering::Relaxed),
            session_since: self.session_since.get().copied(),
            remote_work: self.remote_work.as_deref(),
            holder: context,
            report: &context.report,
            work: context.work,
        };
        match device {
            Some(device)
                if !holds_turn
                    && (self.virtual_device.is_some()
                        || tool.is_serialized()
                        || matches!(
                            call,
                            ToolCall::DescribeUi { refs: true, .. }
                                | ToolCall::DescribeUi { reach: Some(_), .. }
                        )
                        // Changing the text size is input to the device; reading is not.
                        || matches!(call, ToolCall::Accessibility(audit) if audit.options.largest_text)) =>
            {
                let _turn = unless_cancelled(self.host.locks.lock(&device.id)).await?;
                // A person may have taken the device while this call waited for its turn (behind
                // another connection's run, say): ask its holder again, under the turn, before
                // the call reaches it. A pinned session asks its lease below.
                if self.virtual_device.is_none()
                    && let Err(sentence) = context.check(Some(device)).await?
                {
                    return Err(ToolFailure::Failed(context.report.refuse(sentence)));
                }
                if self.virtual_device.is_some() || tool == Tool::ClearAppData {
                    if self
                        .host
                        .registry
                        .exact_virtual_device(&device.id)
                        .await
                        .is_none_or(|current| {
                            current.kind != device.kind
                                || current.platform != device.platform
                                || (tool == Tool::ClearAppData && !current.is_booted())
                        })
                    {
                        return Err(ToolFailure::Denied("The virtual device changed.".into()));
                    }
                    if self.virtual_device.is_some()
                        && let Some(lease) = self.device_holds()
                    {
                        unless_cancelled(lease.agent_call(&device.id))
                            .await?
                            .map_err(ToolFailure::Denied)?;
                    }
                }
                // Once dispatched, native boot can outlive its caller. A lost hub must
                // not release either turn and trigger shutdown halfway through boot.
                if let (ToolCall::BootDevice { cold }, Some(start)) = (call, start) {
                    let host = self.host.clone();
                    let device = device.clone();
                    let cold = *cold;
                    return super::lifecycle::finish(async move {
                        let _device_turn = _turn;
                        let _start = start;
                        super::exec::boot(&host, &device, cold).await
                    })
                    .await;
                }
                executor()
                    .execute(parsed, Some(device), true, progress)
                    .await
            }
            _ => {
                executor()
                    .execute(parsed, device, holds_turn, progress)
                    .await
            }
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
                let detail = if self.virtual_device.is_some() {
                    format!("{client} wants to install {name} from the fleet build library.")
                } else if self.sent_file.get().is_some() {
                    format!("{client} wants to install {name}, a file it sent from the browser.")
                } else {
                    format!("{client} wants to install {path}.")
                };
                Approval {
                    title: format!("Install {name} on {device}?"),
                    detail,
                    what: format!("install {name}"),
                }
            }
            ToolCall::UninstallApp { bundle_id } => Approval {
                title: format!("Uninstall {bundle_id} from {device}?"),
                detail: format!("{client} wants to remove the app and its data."),
                what: format!("uninstall {bundle_id}"),
            },
            ToolCall::ClearAppData { bundle_id } => Approval {
                title: format!("Clear data for {bundle_id} on {device}?"),
                detail: format!(
                    "{client} wants to stop the app and permanently delete its local data. The app stays installed. This cannot be undone."
                ),
                what: format!("clear data for {bundle_id}"),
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
            ToolCall::EraseDevice => {
                let (title, detail, what) =
                    super::lifecycle::erase_approval(&client, device_descriptor)?;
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
            ToolCall::Clipboard(super::clipboard::Call::Get) => {
                // A device whose kind has no clipboard here gets that sentence, not a question.
                if let Some(reason) = super::clipboard::refusal(device_descriptor) {
                    return Err(ToolFailure::Failed(reason.into()));
                }
                let shared = if device_descriptor.platform == DevicePlatform::Android {
                    ""
                } else {
                    " A simulator’s clipboard can hold what was copied on this Mac."
                };
                Approval {
                    title: format!("Read the clipboard of {device}?"),
                    detail: format!("{client} wants the text on the device’s clipboard.{shared}"),
                    what: "read the device's clipboard".into(),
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
        let approval = match (call, device) {
            // A runtime is looked up first: one that is not installed is refused, and one whose
            // cache is already built needs no question, before anybody is asked.
            (
                ToolCall::Simulators(super::simulators::SimulatorsCall::BuildSharedCache {
                    ..
                }),
                _,
            ) => {
                let client = locked(&self.client).name.clone();
                super::simulators::build_question(&self.host, &client, call, device)
                    .await?
                    .map(|(title, detail, what)| Approval {
                        title,
                        detail,
                        what,
                    })
            }
            (_, Some(device)) => self.approval(call, device)?,
            (_, None) => self.approval_without_device(call).await?,
        };
        let Some(approval) = approval else {
            return Ok(());
        };
        // A device that cannot give its clipboard (an emulator Tether reaches without gRPC) says
        // so before anyone is asked to let an agent read it.
        if let (ToolCall::Clipboard(super::clipboard::Call::Get), Some(device)) = (call, device)
            && let Ok(session) = self.host.registry.session(&device.id).await
            && let Some(reason) = session.clipboard_unavailable()
        {
            return Err(ToolFailure::Failed(reason));
        }
        if tool != Tool::ClearAppData && locked(&self.confirmed).contains(&tool) {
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
        let notice = locked(&self.notice).clone();
        if let Some(notice) = notice {
            notice.asking().await;
        }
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

    // MARK: Run steps

    /// Runs text commands in order on one device, holding its turn throughout: see
    /// [`step_runner`].
    async fn run_steps(
        &self,
        lines: &[super::step_text::Line],
        device: Option<&DeviceDescriptor>,
        context: &CallContext<'_>,
    ) -> Result<ToolOutput, ToolFailure> {
        let device =
            device.ok_or_else(|| ToolFailure::Invalid("run_steps needs a device.".into()))?;
        let _turn = unless_cancelled(self.host.locks.lock(&device.id)).await?;
        let groups = step_runner::groups(lines);
        let mut run = step_runner::StepRun::begin(context, device, &groups).await?;
        for group in groups {
            let next = lines.get(run.lines_run() + group.len());
            if run.run(group, next).await? == step_runner::Flow::Stopped {
                break;
            }
        }
        let not_run = &lines[run.lines_run()..];
        run.finish(not_run).await
    }

    // MARK: Batch

    /// Runs the steps in order on one device, holding its turn throughout, and stops at the
    /// first step that fails. Each step asks for approval and shows in the feed on its own.
    async fn batch(
        &self,
        steps: &[BatchStep],
        device: Option<&DeviceDescriptor>,
        return_ui: bool,
        work: Option<&Arc<dyn WorkPermit>>,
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
            let mut context = CallContext::new(self, work);
            // A person may have taken the device since the batch began, or since the last step:
            // its holder is asked again before each step. Giving the device back asks nothing,
            // as in `call`.
            if step.parsed.tool != Tool::ReleaseDevice
                && let Err(sentence) = context.check(device).await?
            {
                return Ok(Self::no_longer_held_at(
                    content,
                    (number, total, name),
                    &sentence,
                ));
            }
            let began = tokio::time::Instant::now();
            let mut recorder =
                ActivityRecorder::new(self.host.observer.clone(), self.client(), name);
            recorder.begin(step.parsed.call.summary(), device.map(|d| d.id.clone()));
            let result = {
                let recorder = Mutex::new(&mut recorder);
                let progress = |line: String| locked(&recorder).progress(line);
                let note = |line: String| locked(&recorder).note(line);
                self.batch_step(step, device, &progress, &note, &mut context)
                    .await
            };
            // A step that took a while may have read the screen after a person took the device:
            // the holder is asked again before what it said goes into the result, as a call
            // made on its own asks (`exec::Executor::may_show_screen`). Giving the device back
            // asks nothing.
            // Conditions can read before dispatch. Plain steps start at device contact,
            // after approval and compilation, just like calls made on their own.
            let report = &context.report;
            let first_read = if step.when.is_some() || step.repeat_until.is_some() {
                Some(&began)
            } else {
                report.dispatched.get()
            };
            let late = step.parsed.tool != Tool::ReleaseDevice
                && first_read
                    .is_some_and(|start| start.elapsed() >= exec::ASK_BEFORE_A_LATE_SCREEN);
            // A repetition's report belongs to the last attempt. Its receipt says what
            // was sent without revealing the count, the match or the reason the loop ended.
            let action = report.action();
            let action = action.as_deref().map(without_receipt);
            if let Some(sentence) = report.withheld.get() {
                recorder.finish(
                    ActivityOutcome::Failed(format!("Stopped: {NO_LONGER_HELD}")),
                    None,
                );
                return Ok(Self::withheld(
                    content,
                    (number, total, name),
                    action,
                    withholds(step, return_ui, last),
                    sentence,
                ));
            }
            let outcome = match result {
                Ok(outcome) => outcome,
                Err(ToolFailure::Cancelled) => {
                    Self::finish_failure(&mut recorder, ToolFailure::Cancelled, false);
                    return Err(ToolFailure::Cancelled);
                }
                Err(failure) => {
                    let declined = matches!(failure, ToolFailure::Denied(_));
                    let message = failure.to_string();
                    Self::finish_failure(
                        &mut recorder,
                        failure,
                        step.parsed.call.carries_typed_text(),
                    );
                    // A failure can repeat what the step read, as a wait that ran out does. One
                    // that is the holder's own refusal read nothing after it.
                    if late
                        && !declined
                        && !report.refused()
                        && let Err(sentence) = context.check(device).await?
                    {
                        return Ok(Self::withheld(
                            content,
                            (number, total, name),
                            action,
                            withholds(step, return_ui, last),
                            &sentence,
                        ));
                    }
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
            // A step whose wait or repetition ran out stops the batch, with the screen it was
            // left at when the batch returns one.
            let outcome = match outcome {
                StepOutcome::Ran(output) if output.is_error => {
                    recorder.finish(
                        ActivityOutcome::Failed(
                            output.summary.clone().unwrap_or_else(|| "Failed".into()),
                        ),
                        output.summary.clone(),
                    );
                    // With `return_ui`, a wait that ran out carries the screen it was left at.
                    if (return_ui || late)
                        && let Err(sentence) = context.check(device).await?
                    {
                        return Ok(Self::withheld(
                            content,
                            (number, total, name),
                            action,
                            withholds(step, return_ui, last),
                            &sentence,
                        ));
                    }
                    return Ok(Self::stopped_at(
                        content,
                        (number, total, name),
                        output.joined_text(),
                        true,
                    ));
                }
                StepOutcome::Stopped { message, tree } => {
                    recorder.finish(ActivityOutcome::Failed(message.clone()), None);
                    // How the repetition or the `when` wait ended is a read of the device too.
                    if (return_ui || late)
                        && let Err(sentence) = context.check(device).await?
                    {
                        return Ok(Self::withheld(
                            content,
                            (number, total, name),
                            action,
                            withholds(step, return_ui, last),
                            &sentence,
                        ));
                    }
                    let screen = match device {
                        Some(device) if return_ui => Some(steps::final_screen(
                            &self.host,
                            &self.refs,
                            &device.id,
                            tree,
                            steps.iter().last().is_some_and(|s| s.ui_interactive_only),
                            &message,
                            false,
                        )),
                        _ => None,
                    };
                    return Ok(match screen {
                        Some(screen) => {
                            Self::stopped_at(content, (number, total, name), screen, true)
                        }
                        None => Self::stopped_at(content, (number, total, name), message, false),
                    });
                }
                StepOutcome::NoLongerHeld { sentence } => {
                    recorder.finish(
                        ActivityOutcome::Failed(format!("Stopped: {NO_LONGER_HELD}")),
                        None,
                    );
                    return Ok(Self::no_longer_held_at(
                        content,
                        (number, total, name),
                        &sentence,
                    ));
                }
                other => other,
            };
            let output = match outcome {
                StepOutcome::Stopped { .. } | StepOutcome::NoLongerHeld { .. } => {
                    unreachable!("handled above")
                }
                StepOutcome::Ran(output) => {
                    recorder.finish(ActivityOutcome::Succeeded, output.summary.clone());
                    // The last action already acquired the matching tree under the
                    // device lock. Forward its JSON unchanged, without a second read.
                    if return_ui && last {
                        if let Err(sentence) = context.check(device).await? {
                            return Ok(Self::withheld(
                                content,
                                (number, total, name),
                                action,
                                withholds(step, return_ui, last),
                                &sentence,
                            ));
                        }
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
                        // is the screen as it is now; the holder was asked after it.
                        let device = device.expect("a step with when has a device");
                        let action = format!("Step {number} ({name}) skipped: {reason}.");
                        let mut screen = vec![Content::Text(steps::final_screen(
                            &self.host,
                            &self.refs,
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
                        // How many runs it took is how the repetition ended.
                        if let Err(sentence) = context.check(device).await? {
                            return Ok(Self::withheld(
                                content,
                                (number, total, name),
                                action,
                                withholds(step, return_ui, last),
                                &sentence,
                            ));
                        }
                        let device = device.expect("a repeated step has a device");
                        let mut screen = vec![Content::Text(steps::final_screen(
                            &self.host,
                            &self.refs,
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
            if late && let Err(sentence) = context.check(device).await? {
                return Ok(Self::withheld(
                    content,
                    (number, total, name),
                    action,
                    withholds(step, return_ui, last),
                    &sentence,
                ));
            }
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

    /// The result of a batch that stopped at step `number` of `total`: `detail` is what the step
    /// said. A JSON object (the step's result, or the screen it was left at) gets the stop
    /// stated in a `stopped` key and comes first, as the final screen does; any other text
    /// follows the earlier steps.
    fn stopped_at(
        mut content: Vec<Content>,
        (number, total, name): (usize, usize, &str),
        detail: String,
        has_screen: bool,
    ) -> ToolOutput {
        let not_run = match total - number {
            0 => String::new(),
            1 => format!(" Step {total} did not run."),
            _ => format!(" Steps {}–{total} did not run.", number + 1),
        };
        let summary = Some(format!("Batch stopped at step {number} of {total}"));
        if has_screen && let Ok(Value::Object(mut result)) = serde_json::from_str::<Value>(&detail)
        {
            result.insert(
                "stopped".into(),
                Value::String(format!(
                    "Stopped at step {number} of {total} ({name}).{not_run}"
                )),
            );
            content.insert(0, Content::Text(Value::Object(result).to_string()));
        } else {
            content.push(Content::Text(format!(
                "Stopped at step {number} of {total} ({name}): {detail}{not_run}"
            )));
        }
        ToolOutput {
            content,
            summary,
            is_error: true,
        }
    }

    /// The holder refused before this step sent anything.
    fn no_longer_held_at(
        mut content: Vec<Content>,
        (number, total, name): (usize, usize, &str),
        sentence: &str,
    ) -> ToolOutput {
        let not_run = if number == total {
            format!("Step {total} did not run.")
        } else {
            format!("Steps {number}–{total} did not run.")
        };
        content.push(Content::Text(format!(
            "Stopped before step {number} of {total} ({name}): {} {not_run}",
            no_longer_held(sentence)
        )));
        ToolOutput {
            content,
            summary: Some(format!(
                "Batch stopped before step {number} of {total}: {NO_LONGER_HELD}"
            )),
            is_error: true,
        }
    }

    /// The result of a batch whose device's holder refused it once step `number` of `total` had
    /// run, before anything it read was handed back: the step's action when it has one (what it
    /// sent, without what it read after), and why nothing more of it follows. A step that ran
    /// out of time reads the same as one that did not, so how its wait ended stays unsaid. JSON,
    /// first, when the step's result would have been JSON.
    fn withheld(
        mut content: Vec<Content>,
        (number, total, name): (usize, usize, &str),
        action: Option<&str>,
        (kind, json): (exec::Withheld, bool),
        sentence: &str,
    ) -> ToolOutput {
        let not_run = match total - number {
            0 => String::new(),
            1 => format!(" Step {total} did not run."),
            _ => format!(" Steps {}–{total} did not run.", number + 1),
        };
        let why = kind.sentence(sentence);
        if json {
            let mut result = serde_json::Map::new();
            if let Some(action) = action {
                result.insert("action".into(), Value::String(action.to_owned()));
            }
            result.insert(
                "stopped".into(),
                Value::String(format!(
                    "Stopped at step {number} of {total} ({name}).{not_run}"
                )),
            );
            result.insert(kind.key().into(), Value::String(why));
            content.insert(0, Content::Text(Value::Object(result).to_string()));
        } else {
            content.push(Content::Text(match action {
                Some(action) => {
                    format!("Stopped at step {number} of {total} ({name}): {action}{not_run}")
                }
                None => format!("Stopped at step {number} of {total} ({name}).{not_run}"),
            }));
            content.push(Content::Text(why));
        }
        ToolOutput {
            content,
            summary: Some(format!(
                "Batch stopped at step {number} of {total}: {NO_LONGER_HELD}"
            )),
            is_error: true,
        }
    }

    /// One run of a batch step's tool. A
    /// call the device's holder refused after its approval did not run: it stops the batch.
    async fn run_step_once(
        &self,
        step: &BatchStep,
        device: Option<&DeviceDescriptor>,
        progress: &(dyn Fn(String) + Send + Sync),
        note: &(dyn Fn(String) + Send + Sync),
        context: &CallContext<'_>,
    ) -> Result<StepOutcome, ToolFailure> {
        Ok(
            match self
                .run_unless_taken(&step.parsed, device, true, progress, note, context)
                .await?
            {
                Ok(output) => StepOutcome::Ran(output),
                Err(sentence) => StepOutcome::NoLongerHeld { sentence },
            },
        )
    }

    /// One step of a batch: its `when` judged on a live read, then the step itself, once or
    /// under `repeat_until`.
    async fn batch_step(
        &self,
        step: &BatchStep,
        device: Option<&DeviceDescriptor>,
        progress: &(dyn Fn(String) + Send + Sync),
        note: &(dyn Fn(String) + Send + Sync),
        context: &mut CallContext<'_>,
    ) -> Result<StepOutcome, ToolFailure> {
        if step.when.is_none() && step.repeat_until.is_none() {
            return self
                .run_step_once(step, device, progress, note, context)
                .await;
        }
        let device = device.ok_or_else(|| {
            ToolFailure::Invalid("when and repeat_until need a device to read.".into())
        })?;
        let session = steps::live_session(&self.host, device).await?;
        let session = session.as_ref();
        let mut judged = None;
        if let Some(condition) = &step.when {
            let (held, tree) = steps::judge(session, condition).await?;
            // The wait may have lasted minutes, and a person may have taken the device meanwhile:
            // ask its holder again before the step runs, or the screen it read is handed back.
            if let Err(sentence) = context.check(Some(device)).await? {
                return Ok(StepOutcome::NoLongerHeld { sentence });
            }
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
                .run_step_once(step, Some(device), progress, note, context)
                .await;
        };
        let condition = &repeat.condition;
        let wanted = steps::describe(condition);
        let mut before = match judged {
            Some(tree) => tree,
            None => {
                let tree = steps::read(session).await?;
                if let Err(sentence) = context.check(Some(device)).await? {
                    return Ok(StepOutcome::NoLongerHeld { sentence });
                }
                tree
            }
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
            // The initial read above was checked. Check again between successive runs.
            if run > 1
                && let Err(sentence) = context.check(Some(device)).await?
            {
                let _ = context.report.withheld.set(sentence.clone());
                return Ok(StepOutcome::NoLongerHeld { sentence });
            }
            // Until the next attempt is admitted, keep the last receipt. Revealing
            // why we tried again or how often could reveal the last condition read.
            let previous = (run > 1).then(|| std::mem::take(&mut context.report));
            progress(format!(
                "{} (run {run} of at most {max})",
                step.parsed.call.summary()
            ));
            let output = match self
                .run_step_once(step, Some(device), progress, note, context)
                .await
            {
                Ok(StepOutcome::Ran(output)) => output,
                Ok(StepOutcome::NoLongerHeld { sentence }) => {
                    if let Some(previous) = previous {
                        context.report = previous;
                        let _ = context.report.withheld.set(sentence.clone());
                    }
                    return Ok(StepOutcome::NoLongerHeld { sentence });
                }
                Ok(other) => return Ok(other),
                Err(ToolFailure::Failed(message)) => {
                    return Err(ToolFailure::Failed(format!("Run {run}: {message}")));
                }
                Err(other) => return Err(other),
            };
            last = output.joined_text();
            if output.is_error {
                return Err(ToolFailure::Failed(format!("Run {run}: {last}")));
            }
            let after = match steps::after_run(session, &before, condition, run).await {
                Err(ToolFailure::Failed(message)) => {
                    // The screen never came to rest: it is as it is now.
                    return match steps::read(session).await {
                        Ok(tree) => Ok(StepOutcome::Stopped { message, tree }),
                        Err(ToolFailure::Cancelled) => Err(ToolFailure::Cancelled),
                        Err(_) => Err(ToolFailure::Failed(message)),
                    };
                }
                other => other?,
            };
            match after {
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
                    return Ok(StepOutcome::Stopped {
                        message: format!(
                            "Run {run} left the screen unchanged, so it was not sent again; {wanted} still does not hold. Last run: {last}"
                        ),
                        tree: before,
                    });
                }
                steps::AfterRun::Changed(tree) => before = tree,
            }
        }
        Ok(StepOutcome::Stopped {
            message: format!(
                "Ran {max} times (max_times) and {wanted} still does not hold. Last run: {last}"
            ),
            tree: before,
        })
    }
}

/// An agent's lease on a pinned device, which answers as [`ToolSession::claim`] does for the
/// Mac's device sessions: a refusal drops what the lease's session read from the device, and
/// only that. Every ask of the session, early, late or just before a touch, goes through it.
struct ForgetsOnRefusal {
    host: Arc<ToolHost>,
    lease: Arc<dyn DeviceHolds>,
    owner: RefOwner,
}

#[async_trait::async_trait]
impl DeviceHolds for ForgetsOnRefusal {
    async fn agent_call(&self, device_id: &str) -> Result<(), String> {
        let answer = self.lease.agent_call(device_id).await;
        if answer.is_err() {
            self.host.ax_refs.forget(device_id, &self.owner);
        }
        answer
    }

    async fn release(&self, device_id: &str) -> bool {
        self.lease.release(device_id).await
    }

    async fn begin_start(&self, device_id: &str) -> Result<Option<String>, String> {
        self.lease.begin_start(device_id).await
    }

    async fn end_start(&self, device_id: &str) {
        self.lease.end_start(device_id).await
    }
}

/// A touch's text without the first line a verified touch puts there for programs to read
/// (where it landed): the sentence after it says the same.
fn without_receipt(text: &str) -> &str {
    match text.split_once('\n') {
        Some((first, rest)) if super::reach::receipt(first).is_some() => rest,
        _ => text,
    }
}

/// What a batch step withholds once the device's holder refused it (see
/// [`ToolSession::withheld`]), and whether its result would have been JSON. Both follow from
/// what the step asked for, never from how it ended.
fn withholds(step: &BatchStep, return_ui: bool, last: bool) -> (exec::Withheld, bool) {
    // With `return_ui`, the batch hands back the screen its last step left, as JSON.
    if return_ui && last {
        return (exec::Withheld::Screen, true);
    }
    withholds_call(&step.parsed)
}

/// What a call withholds once the device's holder refused it after it read the device, and
/// whether its result would have been JSON, from what it asked for (see [`withholds`]).
pub(super) fn withholds_call(parsed: &ParsedCall) -> (exec::Withheld, bool) {
    let observation = parsed.observation.as_deref();
    let (screen, json) = match &parsed.call {
        ToolCall::Settle(options)
        | ToolCall::Tap {
            settle: Some(options),
            ..
        }
        | ToolCall::DoubleTap {
            settle: Some(options),
            ..
        }
        | ToolCall::LongPress {
            settle: Some(options),
            ..
        } => (true, options.json),
        ToolCall::WaitFor {
            screen: Some(screen),
            ..
        } => (true, screen.json),
        ToolCall::Navigation(super::navigation::NavigationCall::Rotate(_, Some(_))) => {
            (false, true)
        }
        ToolCall::DescribeUi { json, .. } => (true, *json),
        ToolCall::Screenshot { .. } => (true, false),
        ToolCall::Accessibility(audit) => (true, audit.json),
        _ => (
            observation.is_some_and(|o| o.snapshot || o.diff || o.settle),
            observation.map_or(parsed.requested_json, |o| o.json),
        ),
    };
    let kind = if screen {
        exec::Withheld::Screen
    } else {
        exec::Withheld::Outcome
    };
    (kind, json)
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
    /// It ran under `repeat_until` and the condition did not come true; `tree` is the latest
    /// read of the screen.
    Stopped {
        message: String,
        tree: UiElement,
    },
    /// The holder refused before this attempt reached the device.
    NoLongerHeld {
        sentence: String,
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

/// Whether an agent's `call` starts `device`: booting one that is not running, or restarting or
/// erasing one that is (both turn it on again).
fn starts_device(call: &ToolCall, device: &DeviceDescriptor) -> bool {
    use crate::model::DeviceState;
    match call {
        ToolCall::BootDevice { .. } => matches!(
            device.state,
            DeviceState::Shutdown | DeviceState::ShuttingDown
        ),
        ToolCall::RestartDevice { .. } | ToolCall::EraseDevice => {
            device.state == DeviceState::Booted
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ax_refs::{self, SnapshotFilter};
    use crate::device::DeviceRegistry;
    use crate::host::{FixedApprovals, NoObserver};
    use crate::model::Rect;
    use crate::testing::FakeBackend;
    use serde_json::json;

    /// Exercise the internal readers without widening the tools offered on pinned connections.
    #[tokio::test(start_paused = true)]
    async fn run_and_review_screens_belong_to_their_reader() {
        let backend = Arc::new(FakeBackend::new());
        let id = "FAKE-IPHONE";
        let phone = backend.fake_session(id).unwrap();
        let tree = UiElement::new("Application", Rect::new(0., 0., 402., 874.)).children(vec![
            UiElement::new("Button", Rect::new(20., 200., 120., 40.)).label("Private"),
        ]);
        phone.set_ui_tree(tree);
        let mut host = ToolHost::new(
            DeviceRegistry::new(vec![backend]),
            Arc::new(FixedApprovals(ApprovalDecision::Deny)),
            Arc::new(NoObserver),
        );
        let folder = std::env::temp_dir().join(format!("reviews-{}", uuid::Uuid::new_v4()));
        host.reviews = Arc::new(crate::review::ReviewStore::new(folder.clone()));
        let host = Arc::new(host);
        let mut session = ToolSession::new(host.clone(), AgentClient::new("Test Agent"));
        session.refs = RefOwner::Lease("lease".into());
        for (tool, args) in [
            ("wait_for", json!({"label":"Private","return_ui":true})),
            (
                "batch",
                json!({"return_ui":true,"steps":[
                    {"tool":"tap","arguments":{"label":"Absent"},"when":{"label":"Absent"}}
                ]}),
            ),
            ("run_steps", json!({"commands":"tap \"Absent\""})),
            (
                "save_review",
                json!({"format":"json", "notes":[{"text":"Change the button"}]}),
            ),
        ] {
            let mut args = args;
            args["device"] = json!(id);
            let local =
                UiElement::new("Application", Rect::new(0., 0., 402., 874.)).children(vec![
                    UiElement::new("Button", Rect::new(20., 200., 120., 40.)).label("Local"),
                ]);
            ax_refs::lock(&host.ax_refs, &RefOwner::Agents).snapshot(
                id,
                local,
                SnapshotFilter::default(),
            );
            host.ax_refs.forget(id, &session.refs);
            let output = session.call(tool, args.as_object().unwrap()).await.unwrap();
            assert_eq!(
                output.is_error,
                tool == "run_steps",
                "{}",
                output.joined_text()
            );
            assert!(
                output.joined_text().contains("Private"),
                "{tool}: {}",
                output.joined_text()
            );
            for (owner, label) in [(&session.refs, "Private"), (&RefOwner::Agents, "Local")] {
                let mut refs = ax_refs::lock(&host.ax_refs, owner);
                let (_, screen) = refs.get(id).unwrap().latest_screen().unwrap();
                assert!(screen.contains(label), "{tool}: {screen}");
            }
        }
        std::fs::remove_dir_all(folder).unwrap();
    }
}

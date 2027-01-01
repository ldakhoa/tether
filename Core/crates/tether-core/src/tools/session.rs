//! One agent's view of the tools: who it is, what it may do without asking again, and the
//! call pipeline (validate → resolve device → approve → take the device's turn → run → report).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime};

use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use super::call::{BatchStep, ParsedCall, ToolCall, last_component};
use super::catalog::Asking;
use super::exec::{self, Executor};
use super::lease_operation::{DeviceEnd, device_end};
use super::review::ReviewCall;
use super::tether_app::TetherCall;
use super::watch::WatchRuns;
use super::{Content, STOPPED_AT_LIMIT, Tool, ToolFailure, ToolHost, ToolOutput, steps};

mod device_runs;
mod goal_runner;
#[cfg(test)]
mod lease_tests;
mod step_runner;
mod unlock;
use crate::activity::ActivityRecorder;
use crate::ax_refs::RefOwner;
use crate::device::{Recipient, current_cancellation, with_cancellation};
use crate::device_holds::{DeviceHolds, StartTurn, WorkPermit};
use crate::host::{
    ActivityOutcome, AgentClient, ApprovalDecision, ApprovalRequest, HandoffOutcome, HandoffReason,
    HandoffRequest,
};
use crate::model::{DeviceDescriptor, DeviceKind, DevicePlatform};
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
    /// What this agent connection last saw of each device's screen.
    looks: super::person_input::Looks,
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
    /// A script connection captures its only possible recipient during the handshake.
    /// A failed lookup cannot become a successful one halfway through the script.
    script: OnceLock<Option<Recipient>>,
    /// Set by [`ToolSession::installs_sent_file`].
    sent_file: OnceLock<String>,
    /// Set by [`ToolSession::allow_lease_operation`]: the hold's file, and the one call that may
    /// still use it.
    lease_file: OnceLock<super::lease_operation::LeaseFile>,
    /// Whether a call of this session was approved and went to its device.
    reached_device: tokio::sync::watch::Sender<bool>,
    /// Whether the device was done with the last call that reached it.
    device_done: AtomicBool,
    /// Set by [`ToolSession::asks_within`].
    approval_limit: Option<Duration>,
    lease_call: Mutex<Option<ToolCall>>,
    /// Set by [`ToolSession::keep_to_device_holds`].
    keeps_holds: AtomicBool,
    /// Set by [`ToolSession::leave_out_of_activity`].
    unlisted: AtomicBool,
    /// Set by [`ToolSession::remember_slim_choice`].
    remembers_slim_choice: AtomicBool,
    release_on_close: AtomicBool,
    virtual_device: Option<(String, Arc<dyn DeviceHolds>)>,
    /// With a pinned device that is an enrolled lab phone: the lab's word on whether this
    /// session's lease holds it. Without it, a pinned device must be virtual.
    lab: Option<Arc<dyn crate::lab::HeldPhones>>,
    /// Set by [`ToolSession::with_guest_steps`].
    guest_steps: bool,
    service_start: Option<(String, bool)>,
    /// Set only on the session [`ToolSession::restart_with_build`] makes for its four steps.
    build_restart: Option<BuildRestart>,
    /// Set only on the session [`ToolSession::reinstall_build`] makes for its two steps: the
    /// staged file and the app the one question named.
    reinstall: Option<(String, String)>,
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

/// How long a command that ran out of time has to end by itself, a gesture to lift its fingers.
const COMMAND_END: Duration = Duration::from_secs(3);
/// How often, and how far apart, an emulator is read until its radios followed airplane mode.
const FLOW_NETWORK_READS: usize = 40;
const FLOW_NETWORK_PAUSE: Duration = Duration::from_millis(250);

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

/// What [`ToolSession::restart_with_build`] covers with its one question.
struct BuildRestart {
    path: String,
    app: String,
    /// The launch's variables, if it has any, were asked about before the restart.
    variables_allowed: bool,
    /// Set when the Mac refused the restart's start turn, before the device was touched.
    start_refused: Arc<AtomicBool>,
}

/// The step of a restart with a build that failed. `Approval` comes before anything changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildRestartStep {
    Approval,
    /// The Mac would not give the device a turn to restart, before or after the question.
    /// Nothing changed.
    Turn,
    Restart,
    Install,
    Clear,
    Launch,
}

impl BuildRestartStep {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approval => "approval",
            Self::Turn => "turn",
            Self::Restart => "restart",
            Self::Install => "install",
            Self::Clear => "clear",
            Self::Launch => "launch",
        }
    }
}

/// Why a restart with a build stopped, and at which step.
#[derive(Debug)]
pub struct BuildRestartFailure {
    pub step: BuildRestartStep,
    pub failure: ToolFailure,
    /// Whether the device may have changed: false when the action stopped before the restart
    /// touched it (a refusal, a declined question, a refused start turn), so the installation
    /// the hold made is still there.
    pub changed: bool,
    /// Whether the step may still go on at the device.
    pub end: DeviceEnd,
}

/// Why [`ToolSession::reinstall_build`] stopped.
#[derive(Debug)]
pub struct ReinstallFailure {
    pub failure: ToolFailure,
    /// Whether the app may be gone: false when nothing had reached the device yet.
    pub changed: bool,
    /// Whether the step that failed may still go on at the device.
    pub end: DeviceEnd,
}

/// The longest the install step of [`ToolSession::restart_with_build`] may take.
pub const BUILD_RESTART_INSTALL_LIMIT: Duration = Duration::from_secs(120);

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

    pub(crate) fn host(&self) -> &ToolHost {
        &self.host
    }

    pub(crate) async fn bind_script(&self, selector: Option<&str>) {
        let registry = &self.host.registry;
        let selected = match registry.resolve(selector).await {
            Ok(device) => registry
                .selection_registration(&device.id)
                .await
                .map(|token| Recipient::new(device.id, token)),
            Err(_) => None,
        };
        let _ = self.script.set(selected);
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
            looks: Default::default(),
            returns_app_files: AtomicBool::new(false),
            session_since: OnceLock::new(),
            remote_work: None,
            virtual_only: false,
            terminal: Mutex::new(None),
            notice: Mutex::new(None),
            watching,
            script: OnceLock::new(),
            sent_file: OnceLock::new(),
            lease_file: OnceLock::new(),
            reached_device: tokio::sync::watch::Sender::new(false),
            device_done: AtomicBool::new(false),
            approval_limit: None,
            lease_call: Mutex::new(None),
            keeps_holds: AtomicBool::new(false),
            unlisted: AtomicBool::new(false),
            remembers_slim_choice: AtomicBool::new(false),
            release_on_close: AtomicBool::new(false),
            virtual_device: None,
            lab: None,
            guest_steps: false,
            service_start: None,
            build_restart: None,
            reinstall: None,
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
    pub fn pin_virtual_device(self, id: String, lease: Arc<dyn DeviceHolds>) -> Self {
        self.pin_device(id, lease, None)
    }

    /// [`ToolSession::pin_virtual_device`] for a device that may also be a real phone: one this
    /// Mac's operator enrolled and `lab` says the lease holds now (docs/fleet-lab-phones.md).
    /// Every call checks [`ToolSession::pinned_device`], so a phone nobody enrolled, or one whose
    /// hold ended, is refused like a missing device.
    pub fn pin_device(
        mut self,
        id: String,
        lease: Arc<dyn DeviceHolds>,
        lab: Option<Arc<dyn crate::lab::HeldPhones>>,
    ) -> Self {
        self.lab = lab;
        self.refs = RefOwner::Lease(locked(&self.client).id.clone());
        let lease = Arc::new(ForgetsOnRefusal {
            host: self.host.clone(),
            lease,
            owner: self.refs.clone(),
        });
        self.virtual_device = Some((id, lease));
        self
    }

    /// Lets this pinned session also take the typed steps of a fleet hold inside its simulator or
    /// emulator ([`super::guest`]). Only the fleet circuit does this, which checks each step's
    /// arguments and puts back what a step changed. A lab phone takes none of them: an app is
    /// uninstalled from it only when `lab` allows it.
    pub fn with_guest_steps(mut self) -> Self {
        self.guest_steps = true;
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

    /// How much people had used the device when this connection last saw its screen, or when any
    /// agent did if this one never has. Only for the local agents, who can share a device with a
    /// person: a lease keeps others off its device, and a person sees the screen they tap.
    fn last_look(&self, device_id: &str) -> Option<u64> {
        if self.refs != RefOwner::Agents {
            return None;
        }
        self.looks
            .at(device_id)
            .or_else(|| self.host.person_input.looks.at(device_id))
    }

    /// The caller is shown the screen as it was once people had used the device `count` times.
    pub(super) fn note_look(&self, device_id: &str, count: u64) {
        if self.refs == RefOwner::Agents {
            self.looks.note(device_id, count);
            self.host.person_input.looks.note(device_id, count);
        }
    }

    /// The one check for a pinned session's device: a simulator or emulator, or a real phone
    /// enrolled on this Mac and held by this session's lease. Anything else is no device. The
    /// fleet circuit asks this too, rather than a check of its own.
    pub async fn pinned_device(&self, id: &str) -> Option<DeviceDescriptor> {
        let device = self.host.registry.exact_device(id).await?;
        match device.kind {
            DeviceKind::Simulator | DeviceKind::Emulator => Some(device),
            DeviceKind::Physical => match &self.lab {
                Some(lab) if lab.holds(id).await => Some(device),
                _ => None,
            },
        }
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
            let device = unless_cancelled(self.pinned_device(id))
                .await?
                .filter(|device| device.kind != DeviceKind::Physical);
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

    /// The airplane mode of the pinned emulator for a flow's network steps: only reads it for
    /// `None`, otherwise sets it and waits until the emulator says so itself. Answers whether the
    /// emulator is offline now, and whether it was before.
    ///
    /// Wi-Fi that a person keeps on in airplane mode is no proof of being offline, so such an
    /// emulator is refused.
    pub async fn flow_offline(&self, wanted: Option<bool>) -> Result<(bool, bool), ToolFailure> {
        let Some((id, lease)) = &self.virtual_device else {
            return Err(ToolFailure::Denied(
                "A fleet device hold is required.".into(),
            ));
        };
        let unavailable =
            || ToolFailure::Failed("Cannot confirm the network of this device.".into());
        if Tool::GetDeviceSettings.needs_approval() || Tool::SetDeviceSetting.needs_approval() {
            return Err(unavailable());
        }
        let _turn = unless_cancelled(self.host.locks.lock(id)).await?;
        unless_cancelled(lease.agent_call(id))
            .await?
            .map_err(ToolFailure::Denied)?;
        let device = unless_cancelled(self.pinned_device(id))
            .await?
            .filter(|device| {
                device.is_booted()
                    && device.kind == DeviceKind::Emulator
                    && device.platform == DevicePlatform::Android
            })
            .ok_or_else(|| ToolFailure::Denied("A running emulator is required.".into()))?;
        let session = unless_cancelled(self.host.registry.session(id)).await??;
        if session.device() != device
            || !unless_cancelled(session.settings_support())
                .await?
                .is_supported(SettingKey::AirplaneMode)
        {
            return Err(unavailable());
        }
        let read = async || {
            let settings = unless_cancelled(session.settings()).await??;
            let on = settings.airplane_mode.ok_or_else(unavailable)?;
            Ok::<_, ToolFailure>((on, on && !settings.wifi_on_in_airplane_mode))
        };
        let (on, before) = read().await?;
        let Some(wanted) = wanted else {
            return Ok((on, on));
        };
        if on != wanted {
            unless_cancelled(session.apply_setting(DeviceSetting::AirplaneMode(wanted))).await??;
        }
        // Android turns its radios off one after the other.
        for _ in 0..FLOW_NETWORK_READS {
            let (on, offline) = read().await?;
            if on == wanted && offline == wanted {
                return Ok((offline, before));
            }
            unless_cancelled(tokio::time::sleep(FLOW_NETWORK_PAUSE)).await?;
        }
        Err(unavailable())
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

    /// Restarts the pinned device with the build its hold installed: one question to the person
    /// at the Mac for the whole action, then restart the device, install `staged_path` again,
    /// clear the data of `app` and launch it. A refusal comes before the restart. A step that
    /// fails stops there, leaves the device running and names the step; nothing is repeated.
    ///
    /// `settings` holds the launch's `arguments` and `environment`, if any. Variables are asked
    /// about as for any launch on a held device, also before the restart.
    pub async fn restart_with_build(
        &self,
        staged_path: &str,
        app: &str,
        settings: &Map<String, Value>,
    ) -> Result<ToolOutput, BuildRestartFailure> {
        let before = |failure| BuildRestartFailure {
            step: BuildRestartStep::Approval,
            failure,
            changed: false,
            end: DeviceEnd::Known,
        };
        let Some((id, lease)) = &self.virtual_device else {
            return Err(before(ToolFailure::Denied(
                "A fleet device hold is required.".into(),
            )));
        };
        if !super::call::exact_app_id(app) {
            return Err(before(ToolFailure::Invalid(
                "Name the app with its exact app ID.".into(),
            )));
        }
        for tool in [
            Tool::RestartDevice,
            Tool::InstallApp,
            Tool::ClearAppData,
            Tool::LaunchApp,
        ] {
            if !self.offers(tool) {
                return Err(before(ToolFailure::Invalid(format!(
                    "{} is not available in this Tether.",
                    tool.name()
                ))));
            }
        }
        let device = self
            .host
            .registry
            .exact_virtual_device(id)
            .await
            .ok_or_else(|| {
                before(ToolFailure::Denied(
                    "The virtual device is no longer available.".into(),
                ))
            })?;
        super::lifecycle::check_restart(&device).map_err(before)?;
        let device_argument = || Map::from_iter([("device".into(), Value::String(id.clone()))]);
        let mut launch = device_argument();
        launch.insert("bundle_id".into(), Value::String(app.to_owned()));
        launch.insert("terminate_running".into(), Value::Bool(true));
        for key in ["arguments", "environment"] {
            if let Some(value) = settings.get(key) {
                launch.insert(key.into(), value.clone());
            }
        }
        // Settings a launch cannot take are refused here, not after the data is cleared.
        let parsed =
            ParsedCall::parse(Tool::LaunchApp, &launch, &self.host.paths.home).map_err(before)?;
        let name = last_component(staged_path);
        check_install_file(&name, &device).map_err(before)?;
        self.check_disk(Tool::InstallApp).await.map_err(before)?;
        lease
            .agent_call(id)
            .await
            .map_err(|sentence| before(ToolFailure::Denied(sentence)))?;
        // A start the Mac would refuse (an agents-only Mac, say) is refused before anyone is
        // asked. Only a check: no turn is held while a person thinks.
        if let Some(sentence) = lease.start_refusal(id, true).await {
            return Err(BuildRestartFailure {
                step: BuildRestartStep::Turn,
                failure: ToolFailure::Failed(sentence),
                changed: false,
                end: DeviceEnd::Known,
            });
        }
        let client = locked(&self.client).name.clone();
        let approval = Approval {
            title: format!("Restart {} with {name} and clear {app}?", device.name),
            detail: format!(
                "{client} wants to restart {}, install {name} from the fleet build library again, permanently clear the data of {app} and launch it.",
                device.name
            ),
            what: format!("restart {} with {name}", device.name),
        };
        let mut session = Self::new(self.host.clone(), self.client());
        session.virtual_device = Some((id.clone(), lease.clone()));
        let start_refused = Arc::new(AtomicBool::new(false));
        session.build_restart = Some(BuildRestart {
            path: staged_path.to_owned(),
            app: app.to_owned(),
            variables_allowed: false,
            start_refused: start_refused.clone(),
        });
        session.installs_sent_file(staged_path);
        if let Some(terminal) = locked(&self.terminal).clone() {
            session.attach_terminal(terminal);
        }
        session
            .ask(
                Tool::ClearAppData,
                false,
                Asking::EveryTime,
                true,
                approval,
                Some(&device),
                &|_| {},
            )
            .await
            .map_err(before)?;
        // Asks only when the launch has variables, and then by the rules of `launch_app`.
        session
            .require_approval(Tool::LaunchApp, &parsed.call, Some(&device), &|_| {})
            .await
            .map_err(before)?;
        if let Some(restart) = &mut session.build_restart {
            restart.variables_allowed = true;
        }
        let steps = [
            (
                BuildRestartStep::Restart,
                Tool::RestartDevice,
                device_argument(),
            ),
            (BuildRestartStep::Install, Tool::InstallApp, {
                let mut arguments = device_argument();
                arguments.insert("path".into(), Value::String(staged_path.to_owned()));
                arguments
            }),
            (BuildRestartStep::Clear, Tool::ClearAppData, {
                let mut arguments = device_argument();
                arguments.insert("bundle_id".into(), Value::String(app.to_owned()));
                arguments
            }),
            (BuildRestartStep::Launch, Tool::LaunchApp, launch),
        ];
        for (step, tool, arguments) in steps {
            // The hold may have ended while the person thought or the last step ran. Asked here,
            // so the answer names that and not a failed step.
            if let Err(sentence) = lease.agent_call(id).await {
                return Err(BuildRestartFailure {
                    step,
                    failure: ToolFailure::Denied(sentence),
                    changed: step != BuildRestartStep::Restart,
                    end: DeviceEnd::Known,
                });
            }
            let cancelled = || current_cancellation().is_some_and(|token| token.is_cancelled());
            // The steps before it ended, and this one never reaches the device.
            if cancelled() {
                return Err(BuildRestartFailure {
                    step,
                    failure: ToolFailure::Cancelled,
                    changed: step != BuildRestartStep::Restart,
                    end: DeviceEnd::Known,
                });
            }
            let call = session.call(tool.name(), &arguments);
            // The install is bounded as a fleet install is, so the steps after it still fit in
            // the Mac's limit for the whole action.
            let ended = if step == BuildRestartStep::Install {
                tokio::time::timeout(BUILD_RESTART_INSTALL_LIMIT, call)
                    .await
                    .ok()
            } else {
                Some(call.await)
            };
            let (result, end) = match ended {
                Some(result) => {
                    let end = device_end(&session, &result, cancelled());
                    (result, end)
                }
                None => (
                    Err(ToolFailure::Failed(format!(
                        "The install took longer than {} and was stopped.",
                        describe_duration(BUILD_RESTART_INSTALL_LIMIT)
                    ))),
                    DeviceEnd::Stopped,
                ),
            };
            let failure = match result {
                Ok(output) if !output.is_error => continue,
                Ok(output) => ToolFailure::Failed(output.joined_text()),
                Err(failure) => failure,
            };
            // Before the restart touched the device, a refused start turn or a refused hold
            // changed nothing.
            if step == BuildRestartStep::Restart && start_refused.load(Ordering::Relaxed) {
                return Err(BuildRestartFailure {
                    step: BuildRestartStep::Turn,
                    failure,
                    changed: false,
                    end: DeviceEnd::Known,
                });
            }
            let untouched =
                step == BuildRestartStep::Restart && matches!(failure, ToolFailure::Denied(_));
            return Err(BuildRestartFailure {
                step,
                failure,
                changed: !untouched,
                end,
            });
        }
        Ok(ToolOutput::text(format!(
            "Restarted {}, installed {name} again, cleared the data of {app} and launched it.",
            device.name
        ))
        .with_summary(format!("Restart {} with {name}", device.name)))
    }

    /// Clears the data of `app` on the held lab phone the way a platform without a clear of one
    /// app allows: one question to the person at the Mac, then uninstall the app and install
    /// `staged_path`, the build its hold installed, again. Every step that has not ended at
    /// `until` is stopped. Only for a real phone; a simulator has a clear of its own.
    pub async fn reinstall_build(
        &self,
        staged_path: &str,
        app: &str,
        until: tokio::time::Instant,
    ) -> Result<ToolOutput, ReinstallFailure> {
        let before = |failure| ReinstallFailure {
            failure,
            changed: false,
            end: DeviceEnd::Known,
        };
        let refused = || ToolFailure::Denied("A held lab phone is required.".into());
        let (Some((id, lease)), Some(lab)) = (&self.virtual_device, &self.lab) else {
            return Err(before(refused()));
        };
        for tool in [Tool::UninstallApp, Tool::InstallApp, Tool::ClearAppData] {
            if !self.offers(tool) {
                return Err(before(ToolFailure::Invalid(format!(
                    "{} is not available in this Tether.",
                    tool.name()
                ))));
            }
        }
        let device = self
            .pinned_device(id)
            .await
            .filter(|device| device.kind == DeviceKind::Physical && device.is_booted())
            .ok_or_else(|| before(refused()))?;
        let name = last_component(staged_path);
        check_install_file(&name, &device).map_err(before)?;
        lab.uninstalling(id, app)
            .await
            .map_err(|refusal| before(ToolFailure::Denied(refusal.to_string())))?;
        self.check_disk(Tool::InstallApp).await.map_err(before)?;
        lease
            .agent_call(id)
            .await
            .map_err(|sentence| before(ToolFailure::Denied(sentence)))?;
        let client = locked(&self.client).name.clone();
        let approval = Approval {
            title: format!("Clear data for {app} on {}?", device.name),
            detail: format!(
                "{client} wants to uninstall {app} with its data and install {name} from the fleet build library again. This cannot be undone."
            ),
            what: format!("clear data for {app}"),
        };
        let mut session = Self::new(self.host.clone(), self.client());
        session.virtual_device = Some((id.clone(), lease.clone()));
        session.lab = Some(lab.clone());
        session.approval_limit = self.approval_limit;
        session.reinstall = Some((staged_path.to_owned(), app.to_owned()));
        session.installs_sent_file(staged_path);
        if let Some(terminal) = locked(&self.terminal).clone() {
            session.attach_terminal(terminal);
        }
        session
            .ask(
                Tool::ClearAppData,
                false,
                Asking::EveryTime,
                true,
                approval,
                Some(&device),
                &|_| {},
            )
            .await
            .map_err(before)?;
        // The person took their time. From here on the disk no longer counts (`check_disk`).
        self.check_disk(Tool::InstallApp).await.map_err(before)?;
        let mut changed = false;
        for (tool, key, value) in [
            (Tool::UninstallApp, "bundle_id", app),
            (Tool::InstallApp, "path", staged_path),
        ] {
            let stopped = |failure| ReinstallFailure {
                failure,
                changed,
                end: DeviceEnd::Known,
            };
            // The hold may have ended while the person thought or the uninstall ran.
            if let Err(sentence) = lease.agent_call(id).await {
                return Err(stopped(ToolFailure::Denied(sentence)));
            }
            let cancelled = || current_cancellation().is_some_and(|token| token.is_cancelled());
            if cancelled() {
                return Err(stopped(ToolFailure::Cancelled));
            }
            let arguments = Map::from_iter([
                ("device".to_owned(), Value::String(id.clone())),
                (key.to_owned(), Value::String(value.to_owned())),
            ]);
            let call = session.call(tool.name(), &arguments);
            let (result, end) = match tokio::time::timeout_at(until, call).await {
                Ok(result) => {
                    let end = device_end(&session, &result, cancelled());
                    (result, end)
                }
                Err(_) => (
                    Err(ToolFailure::Failed(
                        "The app was not installed again in time.".into(),
                    )),
                    DeviceEnd::Stopped,
                ),
            };
            let failure = match result {
                Ok(output) if !output.is_error => {
                    changed = true;
                    continue;
                }
                Ok(output) => ToolFailure::Failed(output.joined_text()),
                Err(failure) => failure,
            };
            return Err(ReinstallFailure {
                failure,
                changed: changed || session.reached_device(),
                end,
            });
        }
        Ok(ToolOutput::text(format!(
            "Uninstalled {app} from {} and installed {name} again.",
            device.name
        ))
        .with_summary(format!("Clear data for {app}")))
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
        let timeout = self.approval_timeout();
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

    /// Lets this pinned session run the call `tool` with `arguments` once, exactly as given: one
    /// operation of a hold on its `file` ([`super::lease_operation`]). The call asks the person
    /// at the Mac as any agent's would, naming the file by its entry name. Only `write_app_file`,
    /// `read_app_file` and `add_media` qualify, and only on the pinned device; anything else, a
    /// second call or a session already made for another file is refused.
    pub fn allow_lease_operation(
        &self,
        tool: &str,
        arguments: &Map<String, Value>,
        file: super::lease_operation::LeaseFile,
    ) -> Result<(), ToolFailure> {
        let refused = || ToolFailure::Denied("Not available on this connection.".into());
        let Some((id, _)) = &self.virtual_device else {
            return Err(refused());
        };
        let tool = Tool::from_name(tool)
            .filter(|tool| {
                matches!(
                    tool,
                    Tool::WriteAppFile | Tool::ReadAppFile | Tool::AddMedia
                )
            })
            .ok_or_else(refused)?;
        let parsed = ParsedCall::parse(tool, arguments, &self.host.paths.home)?;
        if parsed.device.as_ref() != Some(id) {
            return Err(refused());
        }
        self.lease_file.set(file).map_err(|_| refused())?;
        *locked(&self.lease_call) = Some(parsed.call);
        Ok(())
    }

    /// Whether a call of this session was approved and went to its device. A call that ended
    /// before, say while the person at the Mac was still asked, changed nothing there.
    pub(super) fn reached_device(&self) -> bool {
        *self.reached_device.borrow()
    }

    /// Whether the device was done with the last call that reached it. The call itself can still
    /// end as cancelled after that, while it asks whether the device is the caller's.
    pub(super) fn device_done(&self) -> bool {
        self.device_done.load(Ordering::Relaxed)
    }

    /// Waits until [`Self::reached_device`].
    pub(super) async fn reaches_device(&self) {
        let mut reached = self.reached_device.subscribe();
        // The sender lives as long as the session.
        let _ = reached.wait_for(|reached| *reached).await;
    }

    /// Withdraws a question of this session after `limit` when the host would wait longer: for a
    /// caller that has to answer within a time of its own.
    pub(super) fn asks_within(mut self, limit: Duration) -> Self {
        self.approval_limit = Some(limit);
        self
    }

    fn approval_timeout(&self) -> Duration {
        let host = self.host.approval_timeout;
        self.approval_limit.map_or(host, |limit| limit.min(host))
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
        // Also drop cached screens when a temporary simulator was already gone.
        let temporary = self.host.temporary.ids_of(self.owner);
        let deleted = self
            .host
            .temporary
            .delete_owned_by(&self.host.registry, self.owner)
            .await;
        for id in temporary {
            self.host.ax_refs.retire(&id);
        }
        deleted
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
        self.call_with_target(name, arguments, false).await
    }

    /// A flow already resolved the user's selector. A vanished ID must never
    /// resolve a second time as some other device's display name.
    pub(crate) async fn call_with_target(
        &self,
        name: &str,
        arguments: &Map<String, Value>,
        exact: bool,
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
        let mut parsed = match ParsedCall::parse(tool, arguments, &self.host.paths.home) {
            Ok(parsed) => parsed,
            Err(error) => {
                recorder.begin(format!("{name} (invalid arguments)"), None);
                recorder.finish(ActivityOutcome::Failed(error.to_string()), None);
                return Err(error);
            }
        };
        let review_selection = matches!(parsed.call, ToolCall::Review(ReviewCall::Request { .. }))
            .then(|| self.host.reviews.begin_selection());
        let device = if let Some((id, _)) = &self.virtual_device {
            let staged_install = matches!(&parsed.call, ToolCall::InstallApp { path }
                if self.sent_file.get() == Some(path));
            // The lease's one operation, used up by this call whatever it does.
            let lease_operation = parsed.device.as_ref() == Some(id) && {
                let mut slot = locked(&self.lease_call);
                slot.take_if(|call| *call == parsed.call).is_some()
            };
            let posture = matches!(
                &parsed.call,
                ToolCall::Settings(super::settings::SettingsCall::Fold(
                    crate::model::FoldRequest::Posture(_)
                ))
            );
            let guest_step = self.guest_steps && super::guest::is_step(tool, &parsed.call);
            if !parsed.needs_device()
                || parsed.device.as_ref() != Some(id)
                || !(staged_install
                    || lease_operation
                    || posture
                    || guest_step
                    || (tool == Tool::RestartDevice
                        && (self.service_start.is_some() || self.build_restart.is_some()))
                    || (tool == Tool::UninstallApp && self.lab.is_some())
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
                            | Tool::OpenUrl
                            | Tool::TerminateApp
                    ))
            {
                return Err(ToolFailure::Denied(
                    "Not available on this connection.".into(),
                ));
            }
            if let ToolCall::OpenUrl { url } = &parsed.call
                && url
                    .split_once(':')
                    .is_some_and(|(scheme, _)| scheme.trim().eq_ignore_ascii_case("file"))
            {
                // On a simulator a file: address can name a file of this Mac.
                return Err(ToolFailure::Invalid(
                    "open_url: a held device does not open a file: address, because it can name a file on the Mac. Use another address.".into(),
                ));
            }
            let device = self
                .pinned_device(id)
                .await
                .ok_or_else(|| ToolFailure::Denied("The device is no longer available.".into()))?;
            if device.kind == DeviceKind::Physical {
                if guest_step && tool != Tool::UninstallApp {
                    return Err(ToolFailure::Denied(
                        "Not available on a lab phone: only a simulator or an emulator takes this step.".into(),
                    ));
                }
                if let Some(refusal) = lab_refusal(tool, device.platform, posture) {
                    return Err(ToolFailure::Denied(refusal.into()));
                }
            }
            if let ToolCall::UninstallApp { bundle_id } = &parsed.call {
                match &self.lab {
                    // Never an app the phone keeps between holds.
                    Some(lab) if device.kind == DeviceKind::Physical => lab
                        .uninstalling(id, bundle_id)
                        .await
                        .map_err(|refusal| ToolFailure::Denied(refusal.to_string()))?,
                    // A simulator or an emulator takes it as a step of its hold.
                    _ if device.kind != DeviceKind::Physical && guest_step => {}
                    _ => {
                        return Err(ToolFailure::Denied(
                            "Not available on this connection.".into(),
                        ));
                    }
                }
            }
            Some(device)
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
        } else if let ToolCall::Review(call @ ReviewCall::ResolveNote { .. }) = &mut parsed.call {
            match call
                .prepare_resolution(&self.host, parsed.device.as_deref(), self.ref_owner())
                .await
            {
                Ok(device) => device,
                Err(error) => {
                    recorder.begin(parsed.call.summary(), None);
                    return Err(Self::finish_failure(&mut recorder, error, false));
                }
            }
        } else if exact && parsed.needs_device() {
            let id = parsed
                .device
                .as_deref()
                .ok_or_else(|| ToolFailure::Invalid("Missing exact device ID.".into()))?;
            Some(
                self.host
                    .registry
                    .exact_device(id)
                    .await
                    .filter(|device| device.is_booted())
                    .ok_or_else(|| {
                        ToolFailure::Denied("The selected device is no longer available.".into())
                    })?,
            )
        } else if parsed.needs_device() {
            match self.host.registry.resolve(parsed.device.as_deref()).await {
                Ok(device) => Some(device),
                Err(error) => {
                    recorder.begin(parsed.call.summary(), None);
                    return Err(Self::finish_failure(&mut recorder, error.into(), false));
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
            let failure =
                ToolFailure::Invalid("Select the exact device ID for this action.".into());
            return Err(Self::finish_failure(&mut recorder, failure, false));
        }
        if matches!(parsed.call, ToolCall::Review(_)) {
            let resolved = device.as_ref().map(|d| d.id.as_str());
            // The browser was admitted for an exact id. A name or a blank target must
            // never turn a device-scoped read into a different or unrestricted one.
            let wrong_target = self.refs == RefOwner::Person
                && (resolved.is_none()
                    || resolved != arguments.get("device").and_then(Value::as_str));
            if wrong_target {
                recorder.begin(parsed.call.summary(), None);
                let failure = ToolFailure::Failed("Review unavailable for this device.".into());
                return Err(Self::finish_failure(&mut recorder, failure, false));
            }
        }
        if tool == Tool::ClearAppData && !device.as_ref().is_some_and(DeviceDescriptor::is_booted) {
            return Err(ToolFailure::Denied(
                "Start the device before clearing app data.".into(),
            ));
        }
        // A Fleet call nests the whole tool pipeline under the ref, cancellation,
        // gesture and start scopes. Keep its large future off the worker stack.
        let call = Box::pin(self.call_on(&parsed, device.as_ref(), recorder, review_selection));
        let Some(device) = &device else {
            return call.await;
        };
        let owner = if tool == Tool::SaveReview {
            super::review::recipient(&self.refs)
        } else {
            &self.refs
        };
        let call = self.host.ax_refs.during_call(&device.id, owner, call);
        let registry = &self.host.registry;
        if crate::device::recipient().is_some() {
            registry.check_recipient(device).await?;
        }
        if let Some(script) = self.script.get() {
            let Some(selected) = script else {
                return Err(ToolFailure::Failed(
                    "Could not verify the script's original device.".into(),
                ));
            };
            let (id, token) = selected.snapshot();
            if id != device.id || registry.call_registration(device).await? != Some(token) {
                return Err(ToolFailure::Failed(
                    "The script's device changed. Check it before starting again.".into(),
                ));
            }
            return selected.clone().during(call).await;
        }
        if crate::device::recipient().is_none()
            && self.virtual_device.is_none()
            && (exact
                || tool.needs_approval()
                || needs_turn(&parsed)
                || matches!(
                    tool,
                    Tool::Batch | Tool::RunSteps | Tool::RunGoal | Tool::RestartDevice
                ))
            && let Some(token) = registry.call_registration(device).await?
        {
            // Select before waiting for a hold, a device turn or an approval.
            return crate::device::with_registration(&device.id, &token, call).await;
        }
        call.await
    }

    async fn call_on(
        &self,
        parsed: &ParsedCall,
        device: Option<&DeviceDescriptor>,
        mut recorder: ActivityRecorder,
        review_selection: Option<crate::review::store::ReviewSelection<'_>>,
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
            ToolCall::Unlock(call) => {
                let recorder = Mutex::new(&mut recorder);
                let note = |line: String| locked(&recorder).note(line);
                self.unlock(*call, device, &note, &context).await
            }
            ToolCall::Review(ReviewCall::Request { message, json }) => {
                self.request_review(message, *json, device, review_selection)
                    .await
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
            ToolCall::RunOnDevices { runs } => self.run_on_devices(runs).await,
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
                let failure = match self.lease_file.get() {
                    Some(file) => failure_without_folder(failure, &file.path.to_string_lossy()),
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
            || self.pinned_device(id).await.as_ref() != Some(device)
            || device.kind == DeviceKind::Physical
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

    /// Refuses a tool that fills the disk while the Mac is short of space, before anything reached
    /// the device. [`Self::reinstall_build`] looks before it uninstalls the app; its install puts the
    /// app back and is never refused here.
    async fn check_disk(&self, tool: Tool) -> Result<(), ToolFailure> {
        if !tool.fills_disk() || self.reinstall.is_some() {
            return Ok(());
        }
        match self.host.registry.disk_shortage().await {
            Some(shortage) => Err(ToolFailure::Failed(shortage)),
            None => Ok(()),
        }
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
        // Before a person is asked, and again after they took their time to answer.
        self.check_disk(tool).await?;
        self.require_approval(tool, call, device, note).await?;
        if let Some(device) = device {
            self.host.registry.check_recipient(device).await?;
        }
        if current_cancellation().is_some_and(|t| t.is_cancelled()) {
            return Err(ToolFailure::Cancelled);
        }
        if tool.needs_approval() {
            self.check_disk(tool).await?;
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
            self.device_done.store(false, Ordering::Relaxed);
            self.reached_device.send_replace(true);
        }
        if self.refs == RefOwner::Person
            && let Some(device) = device
        {
            self.host.person_input.note_tool(tool, &device.id);
        }
        let result = self
            .within_time_limit(
                tool,
                device,
                // On the heap: a command is large, and the calls around it would each keep room
                // for it on the stack.
                Box::pin(self.dispatch(parsed, device, holds_turn, progress, context)),
            )
            .await;
        if result.is_ok() {
            self.device_done.store(true, Ordering::Relaxed);
            if let (Some(device), Some(count)) = (device, context.report.person_input.get())
                && context.report.withheld.get().is_none()
            {
                if super::person_input::shows_places(parsed) {
                    self.note_look(&device.id, *count);
                } else if matches!(parsed.call, ToolCall::WatchFrame(_)) {
                    // The person watching has seen the screen, and clicks on what they see. No
                    // agent has, so the frame stands in for no other connection's look.
                    self.looks.note(&device.id, *count);
                }
            }
        }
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
        // "Nothing was sent" is read off the session's own words, so a call that did send
        // something before the input went missing says so around them.
        if let Err(ToolFailure::Failed(message)) = &result
            && super::reach::missing_input(message).is_some()
            && let Some(sent) = context.report.action()
        {
            return Err(ToolFailure::Failed(format!("{sent} Then: {message}")));
        }
        result.map(Ok)
    }

    /// Runs one command on a device no longer than the Mac's owner allows. It is cancelled first, as
    /// its caller would cancel it, so that a gesture lifts its fingers.
    async fn within_time_limit(
        &self,
        tool: Tool,
        device: Option<&DeviceDescriptor>,
        command: impl Future<Output = Result<ToolOutput, ToolFailure>>,
    ) -> Result<ToolOutput, ToolFailure> {
        // An app that is being put back has the limit of `reinstall_build`.
        let counts = device.is_some() && tool.has_time_limit() && self.reinstall.is_none();
        let Some(limit) = self.host.command_timeout.filter(|_| counts) else {
            return command.await;
        };
        let token = match current_cancellation() {
            Some(call) => call.child_token(),
            None => CancellationToken::new(),
        };
        let mut command = Box::pin(with_cancellation(token.clone(), command));
        if let Ok(result) = tokio::time::timeout(limit, &mut command).await {
            return result;
        }
        token.cancel();
        match tokio::time::timeout(COMMAND_END, &mut command).await {
            // It ended by itself just then.
            Ok(result) if !matches!(result, Err(ToolFailure::Cancelled)) => result,
            _ if current_cancellation().is_some_and(|call| call.is_cancelled()) => {
                Err(ToolFailure::Cancelled)
            }
            _ => Err(ToolFailure::Failed(format!(
                "{} was stopped after {}, the longest this Mac allows one command. {STOPPED_AT_LIMIT}",
                tool.name(),
                describe_duration(limit)
            ))),
        }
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
                    Err(sentence) => {
                        if let Some(restart) = &self.build_restart {
                            restart.start_refused.store(true, Ordering::Relaxed);
                        }
                        // The Mac may have waited, and it lets go of a device the agents took only
                        // to start it. The refusal is still the whole answer: nothing was read.
                        return Err(ToolFailure::Failed(context.report.refuse(sentence)));
                    }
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
            last_look: device.and_then(|device| self.last_look(&device.id)),
            returns_app_files: self.returns_app_files.load(Ordering::Relaxed),
            lease_file: self.lease_file.get(),
            session_since: self.session_since.get().copied(),
            remote_work: self.remote_work.as_deref(),
            holder: context,
            report: &context.report,
            work: context.work,
        };
        match device {
            Some(device)
                if !holds_turn && (self.virtual_device.is_some() || needs_turn(parsed)) =>
            {
                let _turn = unless_cancelled(self.host.locks.lock(&device.id)).await?;
                self.host.registry.check_recipient(device).await?;
                // A person may have taken the device while this call waited for its turn (behind
                // another connection's run, say): ask its holder again, under the turn, before
                // the call reaches it. A pinned session asks its lease below.
                if self.virtual_device.is_none()
                    && let Err(sentence) = context.check(Some(device)).await?
                {
                    return Err(ToolFailure::Failed(context.report.refuse(sentence)));
                }
                if self.virtual_device.is_some() || tool == Tool::ClearAppData {
                    let current = if self.virtual_device.is_some() {
                        self.pinned_device(&device.id).await
                    } else {
                        self.host.registry.exact_virtual_device(&device.id).await
                    };
                    if current.is_none_or(|current| {
                        current.kind != device.kind
                            || current.platform != device.platform
                            || (tool == Tool::ClearAppData && !current.is_booted())
                    }) {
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
        let scoped_launch = self.virtual_device.is_some()
            && matches!(call,
            ToolCall::LaunchApp{environment,..} if !environment.is_empty());
        if !tool.needs_approval() && !scoped_launch {
            return Ok(());
        }
        // The install and the clear of a restart with a build were asked about together, once,
        // in [`ToolSession::restart_with_build`]; only the staged file and that one app.
        if let Some(restart) = &self.build_restart {
            let covered = match call {
                ToolCall::InstallApp { path } => *path == restart.path,
                ToolCall::ClearAppData { bundle_id } => *bundle_id == restart.app,
                ToolCall::LaunchApp {
                    bundle_id: Some(bundle_id),
                    ..
                } => restart.variables_allowed && *bundle_id == restart.app,
                _ => false,
            };
            if covered {
                note("allowed with the restart with the build".into());
                return Ok(());
            }
        }
        // So were the uninstall and the install of [`ToolSession::reinstall_build`].
        if let Some((staged, app)) = &self.reinstall {
            let covered = match call {
                ToolCall::InstallApp { path } => path == staged,
                ToolCall::UninstallApp { bundle_id } => bundle_id == app,
                _ => false,
            };
            if covered {
                note("allowed with the clear of the app's data".into());
                return Ok(());
            }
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
            (ToolCall::LaunchApp{bundle_id:Some(app),environment,terminate_running:true,..},Some(device))
                if scoped_launch && device.kind==DeviceKind::Simulator
                    && matches!(device.platform,DevicePlatform::Ios|DevicePlatform::IpadOs)
                    && super::call::exact_app_id(app) => {
                let client=locked(&self.client).name.clone();
                Some(Approval{
                    title:format!("Restart {app} on {}?",device.name),
                    detail:format!("{client} wants to set {} app test variables for this launch. The values are hidden.",environment.len()),
                    what:"restart the app with test variables".into(),
                })
            }
            _ if scoped_launch =>return Err(ToolFailure::Invalid("Fleet launch variables require an iOS simulator, an app ID and an explicit restart.".into())),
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
        let Some(mut approval) = approval else {
            return Ok(());
        };
        if let Some(file) = self.lease_file.get() {
            approval.title = super::lease_operation::naming(&approval.title, file);
            approval.detail = super::lease_operation::naming(&approval.detail, file);
            approval.what = super::lease_operation::naming(&approval.what, file);
        }
        // A device that cannot give its clipboard (an emulator Tether reaches without gRPC) says
        // so before anyone is asked to let an agent read it.
        if let (ToolCall::Clipboard(super::clipboard::Call::Get), Some(device)) = (call, device)
            && let Ok(session) = self.host.registry.session(&device.id).await
            && let Some(reason) = session.clipboard_unavailable()
        {
            return Err(ToolFailure::Failed(reason));
        }
        // A browser cannot reuse a CLI grant, even to remove control.
        let once_only =
            scoped_launch || (self.refs == RefOwner::Person && tool.is_device_control());
        if !once_only && tool != Tool::ClearAppData && locked(&self.confirmed).contains(&tool) {
            note("not asked here: confirmed in the paired browser".into());
            return Ok(());
        }
        // An answer for the session covers only a call that is remembered (`Tool::asking`):
        // allowing one deletion must not allow the next, which may name another simulator or
        // app, and allowing one script or Mac file copy must not allow the next.
        // A hold's operation copies the hold's own file, never a Mac path the agent chose: it is
        // asked, and allowed with `--allow write_app_file`, as a plain write.
        let copies_mac_file = self.lease_file.get().is_none()
            && matches!(call, ToolCall::AppFiles(files) if files.copies_mac_file());
        let asking = if once_only {
            Asking::EveryTime
        } else {
            tool.asking(copies_mac_file)
        };
        self.ask(
            tool,
            copies_mac_file,
            asking,
            once_only,
            approval,
            device,
            note,
        )
        .await
    }

    /// Puts `approval` to the person at the Mac (or in the caller's terminal when nobody is
    /// there), and answers whether the call may run. `once_only` takes only a yes for this one
    /// call: an answer for the session or for always does not count.
    #[allow(clippy::too_many_arguments)]
    async fn ask(
        &self,
        tool: Tool,
        copies_mac_file: bool,
        asking: Asking,
        once_only: bool,
        approval: Approval,
        device: Option<&DeviceDescriptor>,
        note: &(dyn Fn(String) + Send + Sync),
    ) -> Result<(), ToolFailure> {
        let remembered = asking == Asking::Remembered;
        if remembered && locked(&self.approved).contains(&tool) {
            return Ok(());
        }
        let request = ApprovalRequest {
            id: uuid::Uuid::new_v4().to_string(),
            client: self.client(),
            tool: tool.name().to_owned(),
            title: match device {
                Some(device)
                    if self.host.registry.devices(false).await.iter().any(|other| {
                        other.id != device.id
                            && other.name.to_lowercase() == device.name.to_lowercase()
                    }) =>
                {
                    format!("{} [{}]", approval.title, device.id)
                }
                _ => approval.title.clone(),
            },
            detail: Some(approval.detail.clone()),
            device_id: device.map(|d| d.id.clone()),
            erases_data: tool.erases_data(),
            asked_every_time: !remembered,
            action_key: tool.action_key(copies_mac_file).to_owned(),
            can_stop_asking: asking.can_stop_asking(),
        };
        let allow_hint = launch_allow_hint(&request, tool);
        let not_for_once = if tool == Tool::LaunchApp {
            "App test variables require approval for this launch.".to_owned()
        } else {
            format!("Allow this once to {}.", approval.what)
        };
        let lasting = self
            .put_question(
                request,
                approval.what,
                allow_hint.as_deref(),
                once_only.then_some(not_for_once),
                note,
            )
            .await?;
        if lasting && remembered {
            locked(&self.approved).insert(tool);
        }
        Ok(())
    }

    /// Asks the person whether a fleet hold may run commands inside `device`, a leased emulator,
    /// until the hold ends. It is an action of its own ([`super::guest::RUN_IN_GUEST`]): a yes
    /// covers this hold only, since every caller has the name "Fleet agent" here. Ahead of time
    /// it is allowed for a Mac's run by name, and never by `--allow all`. The question and the
    /// activity list name no command. The caller asks once for each hold, and only for an
    /// emulator that Tether deletes with it.
    pub async fn approve_guest_commands(
        &self,
        device: &DeviceDescriptor,
    ) -> Result<(), ToolFailure> {
        let action = super::guest::RUN_IN_GUEST;
        let mut recorder = ActivityRecorder::new(self.host.observer.clone(), self.client(), action);
        recorder.begin(
            "Run commands inside the emulator".into(),
            Some(device.id.clone()),
        );
        let client = self.client();
        let approval = Approval {
            title: format!("Let {} run commands inside {}?", client.name, device.name),
            detail: format!(
                "{} can then use {}'s own shell until its hold ends. The commands run in the emulator, not on this Mac, and reach the network as its apps do. Tether deletes the emulator, with everything they leave in it, when the hold ends.",
                client.name, device.name
            ),
            what: format!("run commands inside {}", device.name),
        };
        let request = ApprovalRequest {
            id: uuid::Uuid::new_v4().to_string(),
            client,
            tool: action.to_owned(),
            title: approval.title,
            detail: Some(approval.detail),
            device_id: Some(device.id.clone()),
            erases_data: false,
            asked_every_time: true,
            action_key: action.to_owned(),
            can_stop_asking: false,
        };
        let answer = {
            let recorder = Mutex::new(&mut recorder);
            let note = |line: String| locked(&recorder).note(line);
            let hint = format!("--allow {action}");
            self.put_question(request, approval.what, Some(&hint), None, &note)
                .await
        };
        match answer {
            Ok(_) => {
                recorder.finish(ActivityOutcome::Succeeded, None);
                Ok(())
            }
            Err(failure) => Err(Self::finish_failure(&mut recorder, failure, false)),
        }
    }

    /// Puts one question to the person and waits for the answer. True when it covers later
    /// calls too. With `not_for_once` only a yes for this one call counts, and any other yes is
    /// refused with that sentence.
    async fn put_question(
        &self,
        request: ApprovalRequest,
        what: String,
        allow_hint: Option<&str>,
        not_for_once: Option<String>,
        note: &(dyn Fn(String) + Send + Sync),
    ) -> Result<bool, ToolFailure> {
        let question = Question::Approve {
            client: request.client.name.clone(),
            tool: request.tool.clone(),
            title: request.title.clone(),
            detail: request.detail.clone(),
            erases_data: request.erases_data,
        };
        let notice = locked(&self.notice).clone();
        if let Some(notice) = notice {
            notice.asking().await;
        }
        let timeout = self.approval_timeout();
        // Dropping the provider's future withdraws the question, on timeout and on cancel alike.
        let answer = unless_cancelled(tokio::time::timeout(
            timeout,
            self.host.approvals.decide(request),
        ))
        .await?;
        match answer {
            Err(_) => Err(ToolFailure::Failed(format!(
                "{}{what} within {}, so it did not run.",
                super::lease_operation::NOBODY_ANSWERED_PREFIX,
                describe_duration(timeout)
            ))),
            Ok(ApprovalDecision::Deny) => {
                Err(ToolFailure::Denied(format!("The user declined to {what}.")))
            }
            Ok(decision)
                if not_for_once.is_some()
                    && !matches!(
                        decision,
                        ApprovalDecision::AllowOnce | ApprovalDecision::NobodyToAsk
                    ) =>
            {
                Err(ToolFailure::Denied(not_for_once.unwrap_or_default()))
            }
            Ok(ApprovalDecision::AllowForSession | ApprovalDecision::AllowAlways) => Ok(true),
            Ok(ApprovalDecision::AllowOnce) => Ok(false),
            Ok(ApprovalDecision::AllowedEarlier) => {
                note("allowed by an earlier choice".into());
                Ok(false)
            }
            Ok(ApprovalDecision::AllowedWithoutAsking) => {
                note("allowed because Ask Before Risky Actions is off".into());
                Ok(false)
            }
            // Asked once and answered once: a yes in the terminal is never remembered, so it
            // cannot stand for a later call from another client of the same host.
            Ok(ApprovalDecision::NobodyToAsk) => match self.ask_terminal(question).await? {
                Some(Reply::Yes) => {
                    note("allowed in the caller's terminal".into());
                    Ok(false)
                }
                Some(Reply::No) => {
                    Err(ToolFailure::Denied(format!("The user declined to {what}.")))
                }
                None => Err(ToolFailure::Failed(nobody_to_approve(&what, allow_hint))),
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
        let outcome = self.hand_over_at_host(message, reason, device).await?;
        self.hand_over_at_terminal(outcome, message, device).await
    }

    /// Asks the person the host has: the app's banner, or the terminal `tether serve` runs in.
    async fn hand_over_at_host(
        &self,
        message: &str,
        reason: HandoffReason,
        device: Option<&DeviceDescriptor>,
    ) -> Result<HandoffOutcome, ToolFailure> {
        let request = HandoffRequest {
            id: uuid::Uuid::new_v4().to_string(),
            client: Some(self.client()),
            device_id: device.map(|d| d.id.clone()),
            reason,
            message: message.to_owned(),
            created_at: SystemTime::now(),
        };
        // No timeout: a person may take a while. The agent cancels the call to withdraw it.
        match self.host.handoff.as_ref() {
            Some(handoff) => unless_cancelled(handoff.request_user(request)).await,
            None => Ok(HandoffOutcome::NobodyThere),
        }
    }

    /// Asks in the caller's terminal when `outcome` says the host had nobody, and turns the
    /// answer into the call's result.
    async fn hand_over_at_terminal(
        &self,
        mut outcome: HandoffOutcome,
        message: &str,
        device: Option<&DeviceDescriptor>,
    ) -> Result<ToolOutput, ToolFailure> {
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
        selection: Option<crate::review::store::ReviewSelection<'_>>,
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
        let mut pending_rx = selection
            .and_then(|s| s.register(&request))
            .ok_or_else(|| {
                ToolFailure::Failed(
                    "The review request was withdrawn before the user answered.".into(),
                )
            })?;
        struct PendingGuard<'a> {
            store: &'a crate::review::ReviewStore,
            id: String,
        }
        impl Drop for PendingGuard<'_> {
            fn drop(&mut self) {
                self.store.clear_pending(&self.id);
            }
        }
        let guard = PendingGuard {
            store: &self.host.reviews,
            id: request.id.clone(),
        };

        // A browser answer or device retirement also ends the terminal fallback.
        let present = async {
            if let Some(host) = &self.host.review_host {
                let answer = host.request_review(request).await;
                if answer != ReviewHostOutcome::NobodyThere {
                    return answer;
                }
            }
            let Some(terminal) = locked(&self.terminal).clone() else {
                return ReviewHostOutcome::NobodyThere;
            };
            let question = Question::HandOver {
                client: self.client().name,
                device: Some(device.name.clone()),
                message: format!("Review screen: {message}"),
            };
            match terminal.ask(question).await {
                Some(Reply::Yes) => ReviewHostOutcome::Approved,
                Some(Reply::No) => ReviewHostOutcome::Declined,
                None => ReviewHostOutcome::NobodyThere,
            }
        };
        let outcome = unless_cancelled(async {
            tokio::select! {
                biased;
                result = &mut pending_rx => result.unwrap_or(ReviewHostOutcome::Cancelled),
                answer = present => {
                    // The receiver may have become ready during the final poll of
                    // the host. Removal under the same lock decides which won.
                    if guard.store.clear_pending(&guard.id) {
                        answer
                    } else {
                        pending_rx.try_recv().unwrap_or(ReviewHostOutcome::Cancelled)
                    }
                }
            }
        })
        .await?;

        match outcome {
            ReviewHostOutcome::Approved => Ok(ToolOutput::text(
                "The user approved the screen with no notes.",
            )
            .with_summary("Approved screen")),
            ReviewHostOutcome::Submitted { review_id } => self
                .host
                .reviews
                .read_with(&review_id, Some(&device.id), |review| {
                    let folder = self.host.reviews.review_dir(&review.id);
                    build_review_tool_output(&review, &folder, as_json, true)
                })
                .ok_or_else(|| {
                    ToolFailure::Failed(format!(
                        "Review \"{review_id}\" was submitted but could not be read from disk."
                    ))
                }),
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
                StepOutcome::Stopped { message, screen } => {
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
                        Some(device) if return_ui => Some(self.final_screen(
                            device,
                            screen,
                            steps[total - 1].ui,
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
                    // device lock. Forward its result unchanged, without a second read.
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
                StepOutcome::Skipped { reason, screen } => {
                    let text = format!("Skipped: {reason}.");
                    recorder.finish(ActivityOutcome::Succeeded, Some(text.clone()));
                    skipped.push(number);
                    if return_ui && last {
                        // Nothing was sent after the read that decided the skip, so that read
                        // is the screen as it is now; the holder was asked after it.
                        let device = device.expect("a step with when has a device");
                        let action = format!("Step {number} ({name}) skipped: {reason}.");
                        let mut shown = vec![Content::Text(
                            self.final_screen(device, screen, step.ui, &action, true),
                        )];
                        shown.extend(content);
                        return Ok(ToolOutput {
                            content: shown,
                            summary: None,
                            is_error: false,
                        });
                    }
                    content.push(Content::Text(format!("Step {number} ({name}): {text}")));
                    continue;
                }
                StepOutcome::Repeated { output, screen } => {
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
                        let mut shown = vec![Content::Text(
                            self.final_screen(device, screen, step.ui, &text, false),
                        )];
                        shown.extend(content);
                        return Ok(ToolOutput {
                            content: shown,
                            summary: output.summary,
                            is_error: false,
                        });
                    }
                    output
                }
            };
            // A start that the end of the agents' session refused read nothing, so what it says stays.
            // The next step asks the holder itself.
            if late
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
    /// said. The step's result, or the screen it was left at, gets the stop stated in a
    /// `stopped` field and comes first, as the final screen does; any other text follows the
    /// earlier steps.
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
        let stopped = format!("Stopped at step {number} of {total} ({name}).{not_run}");
        if has_screen && let Ok(Value::Object(mut result)) = serde_json::from_str::<Value>(&detail)
        {
            result.insert("stopped".into(), Value::String(stopped));
            content.insert(0, Content::Text(Value::Object(result).to_string()));
        } else if has_screen && let Some(screen) = stopped_screen(&detail, stopped) {
            content.insert(0, Content::Text(screen));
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

    /// The screen a batch hands back when its last step did not read one itself: see
    /// [`steps::final_screen`]. The caller has seen the screen as `screen` was read.
    fn final_screen(
        &self,
        device: &DeviceDescriptor,
        screen: steps::Screen,
        request: super::call::ScreenRequest,
        action: &str,
        skipped: bool,
    ) -> String {
        self.note_look(&device.id, screen.person_input);
        steps::final_screen(
            &self.host,
            &self.refs,
            &device.id,
            screen.tree,
            request,
            action,
            skipped,
        )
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
            let (held, screen) = steps::judge(&self.host, session, condition).await?;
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
                return Ok(StepOutcome::Skipped { reason, screen });
            }
            judged = Some(screen);
        }
        let Some(repeat) = &step.repeat_until else {
            return self
                .run_step_once(step, Some(device), progress, note, context)
                .await;
        };
        let condition = &repeat.condition;
        let wanted = steps::describe(condition);
        let mut before = match judged {
            Some(screen) => screen,
            None => {
                let screen = steps::read_screen(&self.host, session).await?;
                if let Err(sentence) = context.check(Some(device)).await? {
                    return Ok(StepOutcome::NoLongerHeld { sentence });
                }
                screen
            }
        };
        if steps::holds(condition, &before.tree) {
            return Ok(StepOutcome::Repeated {
                output: ToolOutput::text(format!("Ran 0 times: {wanted} already.")),
                screen: before,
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
            let after =
                match steps::after_run(&self.host, session, &before.tree, condition, run).await {
                    Err(ToolFailure::Failed(message)) => {
                        // The screen never came to rest: it is as it is now.
                        return match steps::read_screen(&self.host, session).await {
                            Ok(screen) => Ok(StepOutcome::Stopped { message, screen }),
                            Err(ToolFailure::Cancelled) => Err(ToolFailure::Cancelled),
                            Err(_) => Err(ToolFailure::Failed(message)),
                        };
                    }
                    other => other?,
                };
            match after {
                steps::AfterRun::Met(screen) => {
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
                        screen,
                    });
                }
                steps::AfterRun::Unchanged(screen) => {
                    return Ok(StepOutcome::Stopped {
                        message: format!(
                            "Run {run} left the screen unchanged, so it was not sent again; {wanted} still does not hold. Last run: {last}"
                        ),
                        screen,
                    });
                }
                steps::AfterRun::Changed(screen) => before = screen,
            }
        }
        Ok(StepOutcome::Stopped {
            message: format!(
                "Ran {max} times (max_times) and {wanted} still does not hold. Last run: {last}"
            ),
            screen: before,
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

    async fn start_refusal(&self, device_id: &str, restart: bool) -> Option<String> {
        self.lease.start_refusal(device_id, restart).await
    }

    async fn end_start(&self, device_id: &str) {
        self.lease.end_start(device_id).await
    }
}

/// A screen in its text form with `stopped` stated above it, as one more field of the reply.
/// `None` when `detail` holds no screen. The last line that starts with "Screen " is the one
/// above the elements, which each start with their ref.
fn stopped_screen(detail: &str, stopped: String) -> Option<String> {
    let at = detail.rfind("\nScreen ")?;
    let (said, screen) = detail.split_at(at);
    Some(format!(
        "{said}\nstopped={}{screen}",
        Value::String(stopped)
    ))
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
    // With `return_ui`, the batch hands back the screen its last step left.
    if return_ui && last {
        return (exec::Withheld::Screen, step.ui.json);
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
    /// Its `when` did not hold on `screen`, the live read that judged it.
    Skipped {
        reason: String,
        screen: steps::Screen,
    },
    /// It ran under `repeat_until`, and `screen` is the live read on which the condition held.
    Repeated {
        output: ToolOutput,
        screen: steps::Screen,
    },
    /// It ran under `repeat_until` and the condition did not come true; `screen` is the latest
    /// read of the screen.
    Stopped {
        message: String,
        screen: steps::Screen,
    },
    /// The holder refused before this attempt reached the device.
    NoLongerHeld {
        sentence: String,
    },
}

/// The launch option that answers `request` ahead of time on a host that takes one (the standalone
/// daemon's and `tether headless`'s `--allow`), or `None` when only a person may allow it, each
/// time. Mirrors the daemon's policy: a remembered tool is allowed by its name (or `all`); of the
/// tools asked about every time, only those that may be allowed by name
/// ([`Asking::allowed_by_name_only`]), by their action key; never one that erases data.
fn launch_allow_hint(request: &ApprovalRequest, tool: Tool) -> Option<String> {
    if request.erases_data {
        return None;
    }
    if !request.asked_every_time {
        return Some(format!("--allow {} (or --allow all)", request.tool));
    }
    (request.can_stop_asking || tool.asking(false) == Asking::EveryTimeUnlessNamed)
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

/// Use the same rule when capturing the device and when waiting for its turn.
fn needs_turn(parsed: &ParsedCall) -> bool {
    parsed.tool.is_serialized()
        || matches!(
            &parsed.call,
            ToolCall::DescribeUi { refs: true, .. } | ToolCall::DescribeUi { reach: Some(_), .. }
        )
        || matches!(&parsed.call, ToolCall::Accessibility(audit) if audit.options.largest_text)
}

/// Why a holder may not run `tool` on a lab phone, or None when it may. A lab phone is somebody's
/// hardware on loan: it is never booted, shut down, folded or restarted, and only Android can
/// clear the data of one app. For an iPhone see [`ToolSession::reinstall_build`].
fn lab_refusal(tool: Tool, platform: DevicePlatform, posture: bool) -> Option<&'static str> {
    if posture {
        return Some("Posture changes are not available on a lab phone.");
    }
    match tool {
        Tool::BootDevice | Tool::ShutdownDevice | Tool::RestartDevice => {
            Some("A lab phone stays on. Tether does not boot, restart or shut it down.")
        }
        Tool::ClearAppData if platform != DevicePlatform::Android => {
            Some("Clearing app data on a lab phone is available on Android only.")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ax_refs::{self, SnapshotFilter};
    use crate::device::DeviceRegistry;
    use crate::host::{FixedApprovals, NoObserver};
    use crate::model::{Rect, UiElement};
    use crate::testing::FakeBackend;
    use serde_json::json;

    #[tokio::test]
    async fn a_missing_owner_before_the_prompt_cannot_fall_back_to_an_unbound_approval() {
        use crate::device::{DeviceBackend, DeviceSession};
        use crate::model::DeviceResult;

        struct Inventory {
            seen: AtomicBool,
            backend: FakeBackend,
        }

        #[async_trait::async_trait]
        impl DeviceBackend for Inventory {
            async fn devices(&self, refresh: bool) -> DeviceResult<Vec<DeviceDescriptor>> {
                if self.seen.swap(true, Ordering::SeqCst) {
                    return Ok(vec![]);
                }
                self.backend.devices(refresh).await
            }
            async fn open_session(&self, _: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
                panic!("a missing recipient must never be opened")
            }
        }

        struct NoQuestion;
        #[async_trait::async_trait]
        impl crate::host::ApprovalProvider for NoQuestion {
            async fn decide(&self, _: ApprovalRequest) -> ApprovalDecision {
                panic!("an unverified device must not be offered for approval")
            }
        }

        let owner = Arc::new(Inventory {
            seen: AtomicBool::new(false),
            backend: FakeBackend::new(),
        });
        let host = ToolHost::new(
            DeviceRegistry::new(vec![owner]),
            Arc::new(NoQuestion),
            Arc::new(NoObserver),
        );
        let session = ToolSession::new(Arc::new(host), AgentClient::new("Test Agent"));
        let args = json!({"device":"FAKE-IPHONE", "bundle_id":"com.example.Notes"});
        let result = session
            .call("uninstall_app", args.as_object().unwrap())
            .await;
        assert!(result.is_err());
    }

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

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};
use tether_core::device::{PinchPath, with_cancellation};
use tether_core::device_holds::DeviceHolds;
use tether_core::host::AgentClient;
use tether_core::lab::{AppRefusal, HeldPhones, LabPlatform};
use tether_core::model::{DeviceKind, DevicePlatform, DeviceState, Point, Size};
use tether_core::terminal::NOBODY_HERE_PREFIX;
use tether_core::tools::exec::{observe_gesture, page_dropped_receipt};
use tether_core::tools::lease_operation::DeviceEnd;
use tether_core::tools::reach;
use tether_core::tools::remote::{INSTALL_NOBODY_TO_ASK, RemoteTools};
use tether_core::tools::session::{BuildRestartFailure, BuildRestartStep};
use tether_core::tools::{Content, ToolFailure, ToolHost, ToolOutput, ToolSession};
use tether_hub_link::agent::build::{Staged, Target};
use tether_hub_link::agent::guest;
use tether_hub_link::agent::local;
use tether_hub_link::agent::restart;
use tether_hub_link::agent::{
    APP_CONTROL_HOLD_ENDED, APP_KEPT_ON_PHONE, ARGUMENTS_REFUSED, Admission, BUILD_FOR_DEVICES,
    BUILD_FOR_SIMULATORS, BUILD_UNREADABLE, CAPTURE_READY, COMMAND_STOPPED, ClaimError,
    DEVICE_STOPPED, DeviceAgent, FLOW_NETWORK, INSTALL_DECLINED, INSTALL_NEEDS_APPROVAL,
    INSTALL_NOT_ALLOWED, INSUFFICIENT_DISK, LAUNCH_NOT_INSTALLED, NETWORK_READY,
    NETWORK_UNAVAILABLE, OPERATION_CANCELLED, OPERATION_DENIED, PREPARE_CAPTURE, PREPARE_NETWORK,
    REINSTALL_FAILED, REINSTALL_NOT_POSSIBLE, REINSTALLED, RESTART_DECLINED,
    RESTART_NEEDS_APPROVAL, RESTART_NO_TURN, RESTART_UNANSWERED, Rebuilt, Reply, Request,
    SAVE_BASELINE, SAVE_BEGAN, SAVE_COMMANDS, SAVE_NETWORK, SAVE_NOT_OFFERED, UNINSTALL_APP,
    UNINSTALL_NOT_INSTALLED, UNINSTALL_UNFINISHED, UNSUPPORTED, VIDEO_BYTES, VIDEO_CHUNK,
    VIDEO_READ, VIDEO_START, VIDEO_STOP, disk_is_short,
};
use tether_hub_link::capacity::StartLimit;
use tether_hub_link::lease::commands::CommandDevice;
use tether_hub_link::watch::{FRAME_LIMIT, FrameSize};
use tokio::sync::{Semaphore, SemaphorePermit};
use tokio_util::sync::CancellationToken;

use crate::adb::AdbHost;
use crate::commands::Commands;
use crate::guest::Guest;
use crate::host::{AgentHost, HoldAnswer, HoldRequest, StartAnswer, VideoAnswer, VideoRequest};
use crate::lease_files::{LeaseFiles, link_end};
use crate::ports::DevicePorts;
use crate::restore;
use crate::screen::{DeviceScreens, HeldScreen};

tokio::task_local! {
    static FLOW_START: FlowStart;
}

struct FlowStart {
    restart: bool,
    /// Whether the client knows the reasons that came with a Mac's limits.
    limits: bool,
    wait: Cell<Option<Admission>>,
}

struct Lease {
    host: Arc<dyn AgentHost>,
    device: String,
    owner: String,
    /// Set when `device` is an enrolled lab phone. The machine's device sessions hold it as
    /// they hold a simulator; the lab checks the phone and marks it before that hold, and cleans
    /// it after the device sessions let it go.
    lab: Option<LabLease>,
    /// Whether the device sessions said that the device stopped by itself. Never taken back: a
    /// device that runs again is not the one this hold worked on.
    stopped: AtomicBool,
}

const LAB_HOLD_ENDED: &str = "The lab hold ended.";
const LAB_NOT_AVAILABLE: &str = "The lab phone is not available. Try again shortly.";
const LAB_STAYS_ON: &str = "A lab phone stays on. Tether does not boot, restart or shut it down.";
const LAB_VIRTUAL_ONLY: &str =
    "Local access to a device and service tiers are for virtual devices only.";
const LAB_UNRECORDED: &str =
    "The Mac could not record this change to the lab phone's apps. Nothing was changed.";

/// The builds that all holds on lab iPhones together keep on this machine to clear an app's data
/// with. A hold that finds no room installs all the same and keeps none.
static KEPT_BUILDS: Semaphore = Semaphore::const_new(8);

struct LabLease {
    host: Arc<tether_core::lab::LabHost>,
    alias: String,
}

impl Lease {
    async fn access(&self, request: HoldRequest) -> Result<(), ClaimError> {
        if let Some(lab) = &self.lab {
            match request {
                HoldRequest::Claim => {
                    // The lab check and its hold marker come first, so a phone that is not
                    // ready is never held, and a host stopped from here on cleans it.
                    lab.host
                        .begin_hold(&lab.alias, &self.owner)
                        .await
                        .map_err(|sentence| ClaimError::Refused(sentence.into()))?;
                    let granted = self.sessions(request).await;
                    if granted.is_err() {
                        lab.host.abort_hold(&lab.alias, &self.owner);
                    }
                    // The device sessions' own sentence may name the phone as its owner did.
                    return granted.map_err(|error| match error {
                        ClaimError::Refused(_) => ClaimError::Refused(LAB_NOT_AVAILABLE.into()),
                        waiting => waiting,
                    });
                }
                HoldRequest::Renew | HoldRequest::VerifyBooted => {
                    // The lab lets go of a phone that is gone for a minute. The device sessions
                    // keep the hold of one that stopped until its holder has heard of it.
                    if !lab.host.holds(&self.device, &self.owner)
                        && !self.stopped.load(Ordering::SeqCst)
                    {
                        return Err(ClaimError::Refused(LAB_HOLD_ENDED.into()));
                    }
                    return self.sessions(HoldRequest::Renew).await;
                }
                _ => return Err(ClaimError::Refused(LAB_STAYS_ON.into())),
            }
        }
        self.sessions(request).await
    }

    /// The machine's device sessions: the one hold of a device, real or virtual.
    async fn sessions(&self, request: HoldRequest) -> Result<(), ClaimError> {
        match self
            .host
            .access(self.device.clone(), self.owner.clone(), request)
            .await
        {
            HoldAnswer::Granted => Ok(()),
            HoldAnswer::Refused { message } => {
                if message == DEVICE_STOPPED {
                    self.stopped.store(true, Ordering::SeqCst);
                }
                Err(ClaimError::Refused(message))
            }
            HoldAnswer::Load => Err(ClaimError::Waiting(Admission::Load)),
            HoldAnswer::AnotherStarting => Err(ClaimError::Waiting(Admission::AnotherStarting)),
            HoldAnswer::LowMemory => Err(ClaimError::Waiting(Admission::LowMemory)),
            HoldAnswer::Capacity => Err(ClaimError::Waiting(Admission::Capacity)),
            HoldAnswer::Limit { reason } => {
                let typed = FLOW_START
                    .try_with(|start| start.limits)
                    .unwrap_or_default();
                Err(ClaimError::Waiting(
                    StartLimit::from_reason(&reason)
                        .map_or(Admission::Capacity, |limit| limit.admission(typed)),
                ))
            }
        }
    }
}

#[async_trait]
impl DeviceHolds for Lease {
    async fn agent_call(&self, device_id: &str) -> Result<(), String> {
        if device_id != self.device {
            return Err("Another device was requested.".into());
        }
        self.access(HoldRequest::Renew)
            .await
            .map_err(|error| error.to_string())
    }

    async fn release(&self, _: &str) -> bool {
        false
    }

    async fn begin_start(&self, device_id: &str) -> Result<Option<String>, String> {
        self.agent_call(device_id).await?;
        if self.lab.is_some() {
            return Err(LAB_STAYS_ON.into());
        }
        let Ok(restart) = FLOW_START.try_with(|start| start.restart) else {
            return match self
                .host
                .begin_start(self.device.clone(), self.owner.clone())
                .await
            {
                StartAnswer::Go { note } => Ok(note),
                StartAnswer::Refused { sentence } => Err(sentence),
            };
        };
        let request = if restart {
            HoldRequest::BeginFlowRestart
        } else {
            HoldRequest::BeginFlowStart
        };
        match self.access(request).await {
            Ok(()) => Ok(None),
            Err(ClaimError::Refused(message)) => Err(message),
            Err(ClaimError::Waiting(reason)) => {
                FLOW_START.with(|start| start.wait.set(Some(reason)));
                Err(reason.to_string())
            }
        }
    }

    async fn start_refusal(&self, device_id: &str, restart: bool) -> Option<String> {
        if device_id != self.device {
            return Some("Another device was requested.".into());
        }
        self.host
            .start_refusal(self.device.clone(), self.owner.clone(), restart)
            .await
    }

    async fn end_start(&self, device_id: &str) {
        self.host
            .end_start(device_id.into(), self.owner.clone())
            .await;
    }
}

/// What the agent knows of the enrolled lab phone it is for.
struct LabPhone {
    /// The lab's word on what this lease may do with the phone's apps.
    gate: Arc<dyn HeldPhones>,
    platform: LabPlatform,
    hardware: String,
    kept: Mutex<Option<KeptBuild>>,
}

/// The build this hold installed last on a lab iPhone, for as long as the hold and the app last:
/// iOS cannot clear the data of one app, but the app can be uninstalled and installed again.
struct KeptBuild {
    staged: Staged,
    app: String,
    _room: SemaphorePermit<'static>,
}

impl LabPhone {
    fn kept(&self) -> std::sync::MutexGuard<'_, Option<KeptBuild>> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps the build of `app` that was just installed, when the platform needs it and there is
    /// room for one more copy.
    fn keep(&self, staged: &Staged, app: String, room: &'static Semaphore) {
        // The copy kept before makes room first.
        *self.kept() = None;
        if self.platform != LabPlatform::Ios {
            return;
        }
        let Ok(room) = room.try_acquire() else {
            return;
        };
        staged.kept();
        *self.kept() = Some(KeptBuild {
            staged: staged.clone(),
            app,
            _room: room,
        });
    }

    /// Forgets the kept build of `app`.
    fn forget(&self, app: &str) {
        self.take(app);
    }

    fn take(&self, app: &str) -> Option<KeptBuild> {
        self.kept().take_if(|kept| kept.app == app)
    }
}

/// The fixed sentence for an app the holder may not install or remove.
fn app_refusal(refusal: AppRefusal, invalid: &'static str) -> &'static str {
    match refusal {
        AppRefusal::Kept => APP_KEPT_ON_PHONE,
        AppRefusal::InvalidId => invalid,
        AppRefusal::Ended => APP_CONTROL_HOLD_ENDED,
        AppRefusal::Unrecorded => LAB_UNRECORDED,
    }
}

struct RemoteAgent {
    lease: Arc<Lease>,
    /// Set when the device is an enrolled lab phone, together with [`Lease::lab`].
    phone: Option<LabPhone>,
    tools: Arc<ToolHost>,
    session: ToolSession,
    screen: Mutex<Option<Screen>>,
    watch_size: FrameSize,
    recording: AtomicBool,
    /// Whether this Mac lets anyone watch its devices live.
    watching: bool,
    /// Whether nobody sits at this machine ([`Opening::unattended`]).
    unattended: bool,
    /// None unless the Mac's owner lets agents use the ports of their devices.
    ports: Option<Arc<dyn DevicePorts>>,
    /// None unless the machine's owner lets agents use adb on their emulators.
    adb: Option<Arc<dyn AdbHost>>,
    start_seconds: u64,
    /// The typed steps inside the device ([`crate::guest`]); none for a lab phone.
    guest: Option<Arc<Guest>>,
    /// Where the machine keeps track of its holds.
    folder: PathBuf,
    /// How commands reach a held emulator.
    shell: Option<Arc<dyn DevicePorts>>,
    /// None unless the Mac's owner lets agents use the screen socket.
    screens: Option<Arc<dyn DeviceScreens>>,
}

struct Screen {
    token: String,
    sent: bool,
    size: FrameSize,
    width: f64,
    height: f64,
}

impl Screen {
    // Video setup and rotation also capture screen geometry. They must
    // not suppress a static image that the hub has never received.
    fn watch_token(&self) -> Option<String> {
        self.sent.then(|| self.token.clone())
    }

    fn pinch_radii(&self, center: Point, scale: f64) -> [f64; 2] {
        let path = PinchPath::new(center, scale, Some(Size::new(self.width, self.height)));
        [path.start_radius / self.width, path.end_radius / self.width]
    }

    fn normalize(&self, point: Point) -> [f64; 2] {
        [
            (point.x / self.width).clamp(0.0, 1.0),
            (point.y / self.height).clamp(0.0, 1.0),
        ]
    }
}

/// What [`open`] needs for one hold's agent.
pub struct Opening {
    pub host: Arc<dyn AgentHost>,
    pub tools: Arc<ToolHost>,
    /// The device as the hub names it: its ID, or a lab phone's alias.
    pub device: String,
    pub watch_size: FrameSize,
    /// The enrolled lab phones, on a Mac that offers them.
    pub lab: Option<Arc<tether_core::lab::LabHost>>,
    /// Whether anyone may watch this machine's devices live.
    pub watching: bool,
    /// Whether nobody sits at this machine, so that its operator says in advance, in the workers
    /// file, what agents may do. A refusal then names that file.
    pub unattended: bool,
    /// None unless the machine's owner lets agents use the ports of their devices.
    pub ports: Option<Arc<dyn DevicePorts>>,
    /// None unless the machine's owner lets agents use adb on their emulators.
    pub adb: Option<Arc<dyn AdbHost>>,
    /// The longest one start may take on this machine.
    pub start_seconds: u64,
    /// Where the machine keeps track of its holds. What a hold has to put back on a device is
    /// written down beside it.
    pub folder: PathBuf,
    /// How commands a person allowed reach a held emulator. None on a machine that offers none.
    pub shell: Option<Arc<dyn DevicePorts>>,
    /// The machine's live pictures. None unless its owner lets agents watch and touch their
    /// devices through a socket of their own.
    pub screens: Option<Arc<dyn DeviceScreens>>,
}

/// The agent for one hold of `device`, which the hub claims before it uses it. None when this
/// machine does not manage holds, or has no such lab phone.
pub fn open(opening: Opening) -> Option<Arc<dyn DeviceAgent>> {
    let Opening {
        host,
        tools,
        device,
        watch_size,
        lab,
        watching,
        unattended,
        ports,
        adb,
        start_seconds,
        folder,
        shell,
        screens,
    } = opening;
    // Fleet requires a Mac configured to manage device holds.
    tools.holds.as_ref()?;
    let client = AgentClient::new("Fleet agent");
    // The hub names a lab phone by its alias only. The enrollment file maps it to the ID the
    // tools use; a real device ID from the hub is never looked up.
    let (device, lab, phone) = match lab {
        Some(lab) if tether_hub_link::lab::valid_alias(&device) => {
            let phone = lab.resolve(&device)?;
            let gate = Arc::new(tether_core::lab::hold::LeaseHold {
                host: lab.clone(),
                lease: client.id.clone(),
            });
            (
                phone.id,
                Some(LabLease {
                    host: lab,
                    alias: device,
                }),
                Some(LabPhone {
                    gate,
                    platform: phone.platform,
                    hardware: phone.hardware,
                    kept: Mutex::default(),
                }),
            )
        }
        _ => (device, None, None),
    };
    let held = phone.as_ref().map(|phone| phone.gate.clone());
    let lease = Arc::new(Lease {
        host,
        device: device.clone(),
        owner: client.id.clone(),
        lab,
        stopped: AtomicBool::new(false),
    });
    let guest = lease.lab.is_none().then(|| {
        Guest::new(
            lease.host.clone(),
            tools.clone(),
            client.clone(),
            device.clone(),
            lease.clone(),
            folder.clone(),
        )
    });
    let session = ToolSession::new(tools.clone(), client)
        .pin_device(device, lease.clone(), held)
        .with_guest_steps();
    Some(Arc::new(RemoteAgent {
        lease,
        phone,
        tools,
        session,
        screen: Mutex::default(),
        watch_size,
        recording: AtomicBool::new(false),
        watching,
        unattended,
        ports,
        adb,
        start_seconds,
        guest,
        folder,
        shell,
        screens,
    }))
}

/// The fleet client's answer to an install: only fixed sentences leave the Mac.
fn install_reply(result: Result<ToolOutput, ToolFailure>, unattended: bool) -> Reply {
    match result {
        Ok(output) if !output.is_error => Reply::Done {
            text: "Build installed.".into(),
        },
        Err(ToolFailure::Denied(_)) => failed(INSTALL_DECLINED),
        Err(ToolFailure::Cancelled) => failed("Install cancelled. Check the device state."),
        Err(ToolFailure::Failed(message)) if message == INSTALL_NOBODY_TO_ASK => {
            failed(if unattended {
                INSTALL_NOT_ALLOWED
            } else {
                INSTALL_NEEDS_APPROVAL
            })
        }
        Err(ToolFailure::Failed(message)) if disk_is_short(&message) => failed(INSUFFICIENT_DISK),
        Err(failure) if failure.stopped_at_limit() => failed(COMMAND_STOPPED),
        _ => failed("Install failed. Check the build, device and approval on the Mac."),
    }
}

/// Whether a device's list of apps does not have `app`.
fn missing_from(apps: &[tether_core::model::AppInfo], app: &str) -> bool {
    // A device always has apps of its system: an empty list is one that could not be read.
    !apps.is_empty() && apps.iter().all(|item| item.bundle_id != app)
}

/// How long a launch that failed may take to find out whether the app is there.
const APP_LIST_LIMIT: Duration = Duration::from_secs(5);

/// Whether `app` is on the device and did not come with its system.
pub(crate) fn by_a_person(apps: &[tether_core::model::AppInfo], app: &str) -> bool {
    apps.iter()
        .any(|item| item.bundle_id == app && !item.is_system_app)
}

/// What `open_url` says when nobody answered the request to ask a person, however it is worded.
const NOBODY_ANSWERED: &str =
    "Nobody answered the request to open the address in time, so it did not run.";

/// The fixed sentence for a step with an app that did not run for a reason the person can act
/// on: they declined it, nobody could be asked (`nobody` says how to change that), or the hold
/// ended.
fn app_control_failure(
    result: &Result<ToolOutput, ToolFailure>,
    nobody: &'static str,
) -> Option<Reply> {
    use tether_hub_link::agent::APP_CONTROL_DECLINED;
    match result {
        Err(ToolFailure::Denied(message)) if message.starts_with("The user declined") => {
            Some(failed(APP_CONTROL_DECLINED))
        }
        Err(ToolFailure::Denied(_)) => Some(failed(APP_CONTROL_HOLD_ENDED)),
        Err(ToolFailure::Failed(message))
            if message.starts_with(tether_core::terminal::NOBODY_HERE_PREFIX)
                || message.starts_with("Nobody answered the request") =>
        {
            Some(failed(nobody))
        }
        _ => None,
    }
}

/// How the Mac's sessions begin the refusal to restart an emulator
/// (`DeviceSessions.emulatorRestartRefusal`); other refusals can name a device, whatever it is called.
const EMULATOR_RESTART_REFUSAL: &str = "Only a simulator can be restarted this way;";

/// The answer to a restart with a build: only fixed sentences, each naming the step that
/// stopped it and what state that leaves. `changed` says whether a step touched the device, so
/// the circuit forgets the installation only then.
fn restart_reply(result: Result<ToolOutput, BuildRestartFailure>) -> Rebuilt {
    let failure = match result {
        Ok(output) if !output.is_error => {
            return Rebuilt {
                reply: Reply::Done {
                    text: restart::DONE.into(),
                },
                changed: true,
            };
        }
        Ok(_) => {
            return Rebuilt {
                reply: failed(restart::FAILED),
                changed: true,
            };
        }
        Err(failure) => failure,
    };
    let BuildRestartFailure {
        step,
        failure,
        changed,
        end: _,
    } = failure;
    Rebuilt {
        reply: failed(restart_sentence(step, &failure)),
        changed,
    }
}

fn restart_sentence(step: BuildRestartStep, failure: &ToolFailure) -> &'static str {
    match step {
        BuildRestartStep::Approval => {
            return match failure {
                ToolFailure::Denied(_) => RESTART_DECLINED,
                ToolFailure::Failed(message) if message.starts_with(NOBODY_HERE_PREFIX) => {
                    RESTART_NEEDS_APPROVAL
                }
                ToolFailure::Failed(message) if message.starts_with("Nobody answered") => {
                    RESTART_UNANSWERED
                }
                ToolFailure::Failed(message) if disk_is_short(message) => INSUFFICIENT_DISK,
                ToolFailure::Cancelled => restart::CANCELLED,
                _ => restart::NOT_READY,
            };
        }
        BuildRestartStep::Turn => {
            return match failure {
                ToolFailure::Failed(message) | ToolFailure::Denied(message)
                    if message.starts_with(EMULATOR_RESTART_REFUSAL) =>
                {
                    restart::SIMULATORS_ONLY
                }
                _ => RESTART_NO_TURN,
            };
        }
        _ => {}
    }
    if matches!(failure, ToolFailure::Denied(_)) {
        return match step {
            BuildRestartStep::Restart => restart::ENDED_BEFORE_RESTART,
            BuildRestartStep::Install => restart::ENDED_AFTER_RESTART,
            BuildRestartStep::Clear => restart::ENDED_AFTER_INSTALL,
            _ => restart::ENDED_AFTER_CLEAR,
        };
    }
    match step {
        BuildRestartStep::Restart => restart::RESTART_STEP_FAILED,
        BuildRestartStep::Install => restart::INSTALL_STEP_FAILED,
        BuildRestartStep::Clear => restart::CLEAR_STEP_FAILED,
        _ => restart::LAUNCH_STEP_FAILED,
    }
}

fn failed(reason: &str) -> Reply {
    Reply::Failed {
        message: reason.into(),
    }
}

fn video_request(request: &Request) -> Option<VideoRequest> {
    match request.tool.as_str() {
        VIDEO_START if request.arguments.is_empty() => Some(VideoRequest::Start),
        VIDEO_STOP if request.arguments.is_empty() => Some(VideoRequest::Stop),
        VIDEO_READ if request.arguments.len() == 1 => {
            let index = request.arguments.get("seq")?.as_u64()?;
            let offset = index.checked_mul(VIDEO_CHUNK)?;
            (offset < VIDEO_BYTES).then_some(VideoRequest::Read {
                offset,
                limit: VIDEO_CHUNK,
            })
        }
        _ => None,
    }
}

impl RemoteAgent {
    /// Whether the held device runs and the hold still stands.
    async fn running(&self, cancel: &CancellationToken) -> bool {
        self.device().await.is_some_and(|device| device.is_booted())
            && self.renew().await
            && !cancel.is_cancelled()
    }

    /// The app in `build`, once this machine has read it from the file, checked that the phone
    /// takes it and recorded that this hold installs it. Otherwise why not.
    async fn phone_takes(&self, phone: &LabPhone, build: &Staged) -> Result<String, &'static str> {
        if build.target() != Target::Device {
            return Err(BUILD_FOR_SIMULATORS);
        }
        // The clone keeps the file while it is read, also when nobody waits for the answer.
        let (staged, platform, hardware) = (build.clone(), phone.platform, phone.hardware.clone());
        let read = tokio::task::spawn_blocking(move || {
            crate::package::app_for(staged.path(), platform, &hardware, SystemTime::now())
        });
        let app = read.await.unwrap_or(Err(BUILD_UNREADABLE))?;
        phone
            .gate
            .installing(&self.lease.device, &app)
            .await
            .map_err(|refusal| app_refusal(refusal, BUILD_UNREADABLE))?;
        Ok(app)
    }

    /// Why `app` is not uninstalled from the held phone, or None when a person may be asked.
    async fn uninstall_refusal(
        &self,
        phone: &LabPhone,
        app: &str,
        cancel: CancellationToken,
    ) -> Option<&'static str> {
        let allowed = phone.gate.uninstalling(&self.lease.device, app).await;
        if let Err(refusal) = allowed {
            return Some(app_refusal(refusal, UNINSTALL_NOT_INSTALLED));
        }
        (!self.installed(app, cancel).await).then_some(UNINSTALL_NOT_INSTALLED)
    }

    /// Clears the data of `app` on a lab iPhone or iPad: uninstalls it and installs the build of
    /// this hold again.
    async fn reinstall(&self, phone: &LabPhone, app: &str, cancel: CancellationToken) -> Reply {
        let Some(kept) = phone.take(app) else {
            return failed(REINSTALL_NOT_POSSIBLE);
        };
        let Some(path) = kept.staged.path().to_str() else {
            return failed(REINSTALL_NOT_POSSIBLE);
        };
        let result = RemoteTools::new(self.tools.clone())
            .reinstall_fleet_build(
                self.session.client(),
                &self.lease.device,
                self.lease.clone(),
                phone.gate.clone(),
                path,
                app,
                cancel,
            )
            .await;
        // An install that was cut off may still end on the phone.
        let end = result
            .as_ref()
            .map_or_else(|failure| failure.end, |_| DeviceEnd::Known);
        kept.staged.ended(link_end(end));
        let failure = match result {
            Err(failure) if failure.changed => return failed(REINSTALL_FAILED),
            Err(failure) => Some(failure.failure),
            Ok(_) => None,
        };
        // The app is on the phone, so the next clear may need the build again.
        *phone.kept() = Some(kept);
        match failure {
            None => Reply::Done {
                text: REINSTALLED.into(),
            },
            Some(ToolFailure::Cancelled) => failed("Cancelled."),
            Some(ToolFailure::Failed(message)) if disk_is_short(&message) => {
                failed(INSUFFICIENT_DISK)
            }
            Some(failure) => {
                app_control_failure(&Err(failure), tether_hub_link::agent::APP_REMOVAL_NOBODY)
                    .unwrap_or_else(|| {
                        failed("The app's data could not be cleared. Nothing was changed.")
                    })
            }
        }
    }

    /// The one check for the leased device, shared with every tool call of the session: a
    /// simulator or emulator, or the enrolled lab phone this lease holds now.
    async fn device(&self) -> Option<tether_core::model::DeviceDescriptor> {
        self.session.pinned_device(&self.lease.device).await
    }

    /// Whether the list of apps of a running simulator or emulator does not have `app`. False
    /// when the list cannot be read: then nothing is claimed about the app. The list of a real
    /// phone leaves out apps of its system, so a phone is not asked.
    async fn lacks(&self, app: &str, cancel: CancellationToken) -> bool {
        let device = self.device().await;
        if !device.is_some_and(|device| {
            device.is_booted()
                && matches!(device.kind, DeviceKind::Simulator | DeviceKind::Emulator)
        }) {
            return false;
        }
        let read = async {
            let session = (self.tools.registry)
                .session(&self.lease.device)
                .await
                .ok()?;
            session.installed_apps().await.ok()
        };
        let apps = tokio::select! {
            biased;
            _ = cancel.cancelled() => None,
            _ = tokio::time::sleep(APP_LIST_LIMIT) => None,
            apps = with_cancellation(cancel.clone(), read) => apps,
        };
        apps.is_some_and(|apps| missing_from(&apps, app))
    }

    /// What the hub hears when the device is missing.
    fn missing(&self) -> &'static str {
        if self.lease.lab.is_some() {
            "The phone is not available to Tether's tools."
        } else {
            "No such virtual device."
        }
    }

    /// Hands the held device to the save the hub asked for. The hold ends after a yes.
    async fn save(&self, request: &Request) -> Reply {
        let Some((_, arguments)) = request.operation() else {
            return failed(UNSUPPORTED);
        };
        let text = |name: &str| arguments.get(name).and_then(Value::as_str);
        // Without the hub's own id nobody could be told how the save ended.
        let (Some(name), Some(save)) = (text("name"), text("save")) else {
            return failed(UNSUPPORTED);
        };
        let host = &self.lease.host;
        let Some(guest) = self.guest.as_ref().filter(|_| host.single_use()) else {
            return failed(SAVE_NOT_OFFERED);
        };
        // Neither starts during this call: the hold runs one operation on the device at a time, and
        // opens no adb service while it saves.
        if guest.commands_allowed.load(Ordering::SeqCst) || guest.adb_used.load(Ordering::SeqCst) {
            return failed(SAVE_COMMANDS);
        }
        // Said first: see `Egress::set`. The device's next holders would have no network.
        guest.saving.store(true, Ordering::SeqCst);
        let refused = if guest.led_away.load(Ordering::SeqCst)
            || guest.may_be_offline.load(Ordering::SeqCst)
        {
            Some(SAVE_NETWORK.into())
        } else {
            let (device, owner) = (self.lease.device.clone(), self.lease.owner.clone());
            host.save_baseline(device, owner, name.into(), save.into())
                .await
        };
        let Some(refused) = refused else {
            return Reply::Done {
                text: SAVE_BEGAN.into(),
            };
        };
        guest.saving.store(false, Ordering::SeqCst);
        failed(&refused)
    }

    async fn prepare_flow(&self, cancel: CancellationToken, capture: bool) -> Result<(), Reply> {
        let prepare = with_cancellation(cancel.clone(), async {
            if capture {
                self.session.prepare_flow_capture().await
            } else {
                self.session.prepare_flow_network().await
            }
        });
        let result = tokio::time::timeout(Duration::from_secs(8), prepare).await;
        if matches!(result, Ok(Ok(()))) && !cancel.is_cancelled() {
            Ok(())
        } else if capture {
            Err(failed(
                "Cannot prepare capture. Check the keyboard, airplane mode and the hold.",
            ))
        } else {
            Err(failed(
                "Cannot confirm the device network. Check airplane mode and the hold.",
            ))
        }
    }

    async fn video(&self, request: VideoRequest, cancel: CancellationToken) -> Reply {
        let unavailable = || failed("No flow video available.");
        if self.device().await.is_none() || !self.renew().await || cancel.is_cancelled() {
            return unavailable();
        }
        if matches!(request, VideoRequest::Start) {
            *self.screen.lock().unwrap() = None;
            if self.frame().await.is_none() {
                return Reply::Done {
                    text: "video-no-keyframe".into(),
                };
            }
            if cancel.is_cancelled() {
                return unavailable();
            }
        } else if matches!(request, VideoRequest::Stop) {
            self.recording.store(false, Ordering::Relaxed);
        }
        match self
            .lease
            .host
            .flow_video(self.lease.device.clone(), self.lease.owner.clone(), request)
            .await
        {
            VideoAnswer::Started => {
                self.recording.store(true, Ordering::Relaxed);
                Reply::Done {
                    text: "video-started".into(),
                }
            }
            VideoAnswer::Finished { bytes, limited } if (1..=VIDEO_BYTES).contains(&bytes) => {
                Reply::FlowVideo { bytes, limited }
            }
            VideoAnswer::Chunk { data } if (1..=VIDEO_CHUNK).contains(&(data.len() as u64)) => {
                Reply::VideoChunk {
                    data: STANDARD.encode(data),
                }
            }
            _ => unavailable(),
        }
    }
}

#[async_trait]
impl DeviceAgent for RemoteAgent {
    fn allows_watching(&self) -> bool {
        self.watching
    }

    fn start_seconds(&self) -> u64 {
        self.start_seconds
    }

    async fn claim(&self) -> Result<(), ClaimError> {
        if self.lease.lab.is_some() {
            // The lab checks the phone and writes its hold marker before anything touches it.
            self.lease.access(HoldRequest::Claim).await?;
            if self.device().await.is_none() {
                self.release().await;
                return Err(self.missing().into());
            }
            return Ok(());
        }
        if self.device().await.is_none() {
            return Err(self.missing().into());
        }
        if restore::is_pending(&self.folder, &self.lease.device) {
            return Err(restore::STILL_RESTORING.into());
        }
        self.lease.access(HoldRequest::Claim).await?;
        // The logs and crash reports of earlier owners stay unseen.
        self.session.show_session_since(SystemTime::now());
        Ok(())
    }

    async fn renew(&self) -> bool {
        match self.lease.access(HoldRequest::Renew).await {
            Ok(()) => true,
            // The hold stays until its holder has heard why it ends.
            Err(ClaimError::Refused(message)) => message == DEVICE_STOPPED,
            Err(ClaimError::Waiting(_)) => false,
        }
    }

    fn stopped(&self) -> bool {
        self.lease.stopped.load(Ordering::SeqCst)
    }

    async fn frame(&self) -> Option<Vec<u8>> {
        let device = &self.lease.device;
        let descriptor = self.device().await?;
        if !descriptor.is_booted() {
            return None;
        }
        let (mut size, have) = match self.screen.lock().ok()?.as_ref() {
            Some(screen) => (screen.size, screen.watch_token()),
            None => (
                self.watch_size.for_platform(descriptor.platform.as_str()),
                None,
            ),
        };
        let (info, data) = loop {
            let mut args = size.request(have.as_deref());
            args.insert("device".into(), json!(device));
            let output = self.session.call("watch_frame", &args).await.ok()?;
            let info: Value = serde_json::from_str(&output.joined_text()).ok()?;
            let data = output.content.into_iter().find_map(|part| match part {
                Content::Image {
                    data,
                    mime_type: "image/png",
                } => Some(data),
                _ => None,
            })?;
            if data.len() > FRAME_LIMIT {
                size = size.smaller()?;
                continue;
            }
            if !size.accepts(&data) {
                return None;
            }
            break (info, data);
        };
        let screen = Screen {
            sent: false,
            token: info["frame"].as_str()?.to_owned(),
            size,
            width: info["point_width"].as_f64()?,
            height: info["point_height"].as_f64()?,
        };
        if screen.width <= 0.0 || screen.height <= 0.0 {
            return None;
        }
        *self.screen.lock().ok()? = Some(screen);
        Some(data)
    }

    fn frame_sent(&self) {
        if let Ok(mut screen) = self.screen.lock()
            && let Some(screen) = screen.as_mut()
        {
            screen.sent = true;
        }
    }

    async fn release(&self) {
        // Quick, whatever ended the lease: the device sessions let the device go (and discard
        // the lease's videos), the session stops what it ran, and a lab phone's marker turns to
        // cleaning. The cleanup runs on its own once the device sessions finished theirs and no
        // install of the hold may still end on the phone.
        self.lease
            .host
            .release(self.lease.device.clone(), self.lease.owner.clone())
            .await;
        self.session.close().await;
        if let Some(phone) = &self.phone {
            *phone.kept() = None;
        }
        if let Some(lab) = &self.lease.lab
            && lab.host.end_hold(&lab.alias, &self.lease.owner)
        {
            let host = lab.host.clone();
            let alias = lab.alias.clone();
            tokio::spawn(async move { host.clean_after_release(&alias).await });
        }
    }

    fn lease_device(&self) -> Option<Arc<dyn tether_hub_link::lease::server::LeaseDevice>> {
        // A lab phone takes no files: nothing of a hold may stay on it.
        if self.lease.lab.is_some() {
            return None;
        }
        let commands = self
            .guest
            .clone()
            .zip(self.shell.clone())
            .map(|(hold, shell)| -> Arc<dyn CommandDevice> { Commands::new(hold, shell) });
        let screen = self.screens.clone().map(|screens| {
            HeldScreen::open(
                screens,
                self.lease.host.clone(),
                self.tools.clone(),
                self.lease.clone(),
                self.lease.device.clone(),
                self.lease.owner.clone(),
                self.watching,
            )
        });
        Some(Arc::new(LeaseFiles {
            tools: self.tools.clone(),
            client: self.session.client(),
            device: self.lease.device.clone(),
            lease: self.lease.clone(),
            ports: self.ports.clone(),
            adb: self.adb.clone(),
            guest: self.guest.clone(),
            commands,
            screen,
        }))
    }

    async fn installed(&self, app: &str, cancel: CancellationToken) -> bool {
        let device = &self.lease.device;
        if !tether_core::tools::call::exact_app_id(app)
            || cancel.is_cancelled()
            || self.lease.access(HoldRequest::VerifyBooted).await.is_err()
            || !self.device().await.is_some_and(|d| d.is_booted())
        {
            return false;
        }
        let read = async {
            let session = self.tools.registry.session(device).await.ok()?;
            let apps = session.installed_apps().await.ok()?;
            Some(by_a_person(&apps, app))
        };
        tokio::select! {
            biased;
            _=cancel.cancelled()=>false,
            result=with_cancellation(cancel.clone(),read)=>result==Some(true)
        }
    }

    async fn install(&self, build: &Staged, cancel: CancellationToken) -> Reply {
        let app = match &self.phone {
            Some(phone) => match self.phone_takes(phone, build).await {
                Ok(app) => Some(app),
                Err(sentence) => return failed(sentence),
            },
            None if build.target() == Target::Device => return failed(BUILD_FOR_DEVICES),
            None => None,
        };
        let Some(path) = build.path().to_str() else {
            return failed("The Mac could not stage this build.");
        };
        let (result, end) = RemoteTools::new(self.tools.clone())
            .install_fleet_build(
                self.session.client(),
                &self.lease.device,
                self.lease.clone(),
                self.phone.as_ref().map(|phone| phone.gate.clone()),
                path,
                cancel,
            )
            .await;
        build.ended(link_end(end));
        let reply = install_reply(result, self.unattended);
        if let (Some(phone), Some(app)) = (&self.phone, app) {
            if matches!(reply, Reply::Done { .. }) {
                phone.keep(build, app, &KEPT_BUILDS);
            } else {
                // Which build of the app is on the phone now is not known.
                phone.forget(&app);
            }
        }
        reply
    }

    fn kept_build(&self, request: &Request) -> Option<Staged> {
        let phone = self.phone.as_ref()?;
        let (tool, arguments) = request.operation()?;
        let app = arguments.get("bundle_id")?.as_str()?;
        let kept = phone.kept();
        let kept = kept.as_ref().filter(|kept| kept.app == app)?;
        (tool == "clear_app_data").then(|| kept.staged.clone())
    }

    async fn restart_with_build(
        &self,
        build: &Staged,
        app: &str,
        settings: &Map<String, Value>,
        cancel: CancellationToken,
    ) -> Rebuilt {
        if self.lease.lab.is_some() {
            return Rebuilt {
                reply: failed(LAB_STAYS_ON),
                changed: false,
            };
        }
        let Some(path) = build.path().to_str() else {
            return Rebuilt {
                reply: failed(restart::NOT_STAGED),
                changed: false,
            };
        };
        let result = RemoteTools::new(self.tools.clone())
            .restart_fleet_build(
                self.session.client(),
                &self.lease.device,
                self.lease.clone(),
                path,
                app,
                settings,
                cancel,
            )
            .await;
        if let Err(failure) = &result {
            build.ended(link_end(failure.end));
        }
        restart_reply(result)
    }

    async fn call(&self, request: Request, cancel: CancellationToken) -> Reply {
        if let Some(video) = video_request(&request) {
            return self.video(video, cancel).await;
        }
        if self.phone.is_some()
            && (matches!(request.tool.as_str(), local::CHECK | local::CHECK_SHUTDOWN)
                || request.service_tier().is_some())
        {
            return failed(LAB_VIRTUAL_ONLY);
        }
        if matches!(request.tool.as_str(), PREPARE_NETWORK | PREPARE_CAPTURE)
            && request.arguments.is_empty()
        {
            let capture = request.tool == PREPARE_CAPTURE;
            if self.phone.is_some() {
                // A simulator gets its keyboard and network set for a flow. A phone's settings
                // are its owner's, so the flow takes it as it is.
                return if self.running(&cancel).await {
                    Reply::Done {
                        text: if capture {
                            CAPTURE_READY
                        } else {
                            NETWORK_READY
                        }
                        .into(),
                    }
                } else {
                    failed(self.missing())
                };
            }
            return match self.prepare_flow(cancel, capture).await {
                Ok(()) => Reply::Done {
                    text: if capture {
                        CAPTURE_READY
                    } else {
                        NETWORK_READY
                    }
                    .into(),
                },
                Err(reply) => reply,
            };
        }
        if request.tool == FLOW_NETWORK {
            let Some(wanted) = request.flow_network() else {
                return failed(UNSUPPORTED);
            };
            return match &self.guest {
                Some(guest) if self.phone.is_none() => guest.network(wanted).await,
                // A real phone's radio is its owner's, and nothing on a Mac can cut it.
                _ => failed(NETWORK_UNAVAILABLE),
            };
        }
        if matches!(request.tool.as_str(), local::CHECK | local::CHECK_SHUTDOWN) {
            // The Mac verifies the exact virtual registration, expected state
            // and named lease together. Never authorize using the hub inventory.
            let verify = if request.tool == local::CHECK_SHUTDOWN {
                HoldRequest::VerifyShutdown
            } else {
                HoldRequest::VerifyBooted
            };
            if request.arguments.len() == 1
                && let Some(nonce) = request.arguments.get("nonce").and_then(Value::as_str)
                && let Some(text) = local::proof(&self.lease.device, nonce)
                && !cancel.is_cancelled()
                && self.lease.access(verify).await.is_ok()
                && !cancel.is_cancelled()
            {
                return Reply::Done { text };
            }
            return failed("Local device unavailable.");
        }
        if request.tool == SAVE_BASELINE {
            return self.save(&request).await;
        }
        if request.tool == "check_flow" && request.arguments.is_empty() {
            if self.running(&cancel).await {
                return Reply::Done {
                    text: "flow-ready".into(),
                };
            }
            return failed("Flow replay requires control of a running device.");
        }
        if request.tool == "open_url"
            && request
                .arguments
                .get("url")
                .and_then(Value::as_str)
                .is_some_and(tether_hub_link::agent::is_file_url)
        {
            return failed(tether_hub_link::agent::APP_CONTROL_FILE_URL);
        }
        let Some((tool, mut arguments)) = request.operation() else {
            return failed(guest::not_offered(&request.tool).unwrap_or(UNSUPPORTED));
        };
        // On a lab phone it is an app of this hold; elsewhere it is a step inside the device.
        let from_phone = tool == UNINSTALL_APP && self.phone.is_some();
        if guest::kind(tool).is_some() && !from_phone {
            return match &self.guest {
                Some(steps) => steps.step(&self.session, tool, arguments, cancel).await,
                None => failed(guest::NOT_ON_A_LAB_PHONE),
            };
        }
        let app = arguments
            .get("bundle_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if tool == UNINSTALL_APP
            && let Some(phone) = &self.phone
        {
            if let Some(refusal) = self.uninstall_refusal(phone, app, cancel.clone()).await {
                return failed(refusal);
            }
            phone.forget(app);
        }
        if tool == "clear_app_data"
            && let Some(phone) = &self.phone
            && phone.platform == LabPlatform::Ios
        {
            return self.reinstall(phone, app, cancel).await;
        }
        if tool == "terminate_app" {
            // Only an app the person installed. The Mac reads the device's own list, not the hub's.
            if self.lease.access(HoldRequest::VerifyBooted).await.is_err() {
                return failed(tether_hub_link::agent::APP_CONTROL_HOLD_ENDED);
            }
            if !self.installed(app, cancel.clone()).await {
                return failed(tether_hub_link::agent::APP_CONTROL_NOT_INSTALLED);
            }
        }
        arguments.insert("device".into(), Value::String(self.lease.device.clone()));
        let tier = request.service_tier();
        let restart = if let Some(tier) = &tier {
            let Some(device) = self.device().await else {
                return failed(self.missing());
            };
            let kind = match device.kind {
                DeviceKind::Simulator => "simulator",
                DeviceKind::Emulator => "emulator",
                DeviceKind::Physical => "",
            };
            if !matches!(device.state, DeviceState::Booted | DeviceState::Shutdown)
                || !tier.fits(kind, device.platform.as_str(), &device.os_version)
            {
                return failed(
                    "Service tiers need an available iOS or iPadOS 18.5+ simulator, or an Android emulator and features it has.",
                );
            }
            device.is_booted()
        } else {
            false
        };
        let boot_network = if tool == "boot_device" {
            self.device()
                .await
                .filter(|device| {
                    device.kind == DeviceKind::Emulator
                        && device.platform == DevicePlatform::Android
                        && (device.state == DeviceState::Shutdown || restart)
                })
                .map(|_| cancel.clone())
        } else {
            None
        };
        let ended = cancel.clone();
        let call = observe_gesture(with_cancellation(cancel, async {
            if let Some(tier) = tier {
                self.session
                    .start_with_services(json!(tier).to_string(), restart)
                    .await
            } else if matches!(tool, "open_url" | UNINSTALL_APP) {
                // A person may be asked first. Answer before the circuit's own limit does.
                tokio::time::timeout(
                    tether_hub_link::agent::APP_CONTROL_APPROVAL_LIMIT,
                    self.session.call(tool, &arguments),
                )
                .await
                .unwrap_or_else(|_| {
                    let late = if tool == UNINSTALL_APP {
                        UNINSTALL_UNFINISHED
                    } else {
                        NOBODY_ANSWERED
                    };
                    Err(ToolFailure::Failed(late.into()))
                })
            } else {
                self.session.call(tool, &arguments).await
            }
        }));
        let (result, gesture) = if request.immediate_start() {
            let (outcome, wait) = FLOW_START
                .scope(
                    FlowStart {
                        restart,
                        limits: request.knows_limits(),
                        wait: Cell::new(None),
                    },
                    async { (call.await, FLOW_START.with(|start| start.wait.get())) },
                )
                .await;
            if let (Err(ToolFailure::Failed(_)), Some(reason)) = (&outcome.0, wait) {
                return Reply::Waiting { reason };
            }
            outcome
        } else {
            call.await
        };
        if matches!(&result, Err(failure) if failure.stopped_at_limit()) {
            return failed(COMMAND_STOPPED);
        }
        if matches!(tool, "open_url" | "terminate_app" | UNINSTALL_APP) {
            let nobody = if self.unattended {
                tether_hub_link::agent::APP_CONTROL_NOT_ALLOWED
            } else if tool == UNINSTALL_APP {
                tether_hub_link::agent::APP_REMOVAL_NOBODY
            } else {
                tether_hub_link::agent::APP_CONTROL_NOBODY
            };
            if let Some(reply) = app_control_failure(&result, nobody) {
                return reply;
            }
            if matches!(&result, Err(ToolFailure::Failed(late)) if late == UNINSTALL_UNFINISHED) {
                return failed(UNINSTALL_UNFINISHED);
            }
        }
        let targeted = matches!(tool, "tap" | "long_press" | "double_tap" | "pinch")
            && ["ref", "identifier", "label"]
                .iter()
                .any(|key| arguments.contains_key(*key));
        let output = match result {
            Ok(output) if !output.is_error => output,
            Err(ToolFailure::Denied(_)) => {
                return failed(OPERATION_DENIED);
            }
            Err(ToolFailure::Invalid(_)) => return failed(ARGUMENTS_REFUSED),
            Err(ToolFailure::Cancelled) => return failed(OPERATION_CANCELLED),
            other => {
                if tool == "boot_device"
                    && let Err(ToolFailure::Failed(message)) = &other
                    && message == tether_hub_link::agent::START_STORAGE_FAILURE
                {
                    return failed(tether_hub_link::agent::START_STORAGE_FAILURE);
                }
                if matches!(tool, "boot_device" | "restart_device")
                    && let Err(ToolFailure::Failed(message)) = &other
                {
                    if refuses_tier(message) {
                        return failed(tether_hub_link::agent::SERVICE_TIER_UNAVAILABLE);
                    }
                    if let Some(limit) = StartLimit::from_refusal(message) {
                        return failed(limit.refusal());
                    }
                }
                if matches!(&other, Err(ToolFailure::Failed(message)) if disk_is_short(message)) {
                    return failed(INSUFFICIENT_DISK);
                }
                if let Err(ToolFailure::Failed(message)) = &other
                    && let Some(reason) = tether_core::flow::paste_warning(tool, message)
                {
                    return failed(reason);
                }
                if let Err(ToolFailure::Failed(message)) = &other {
                    if targeted
                        && let Some(reason) = reach::target_refusal(
                            message,
                            arguments.get("ref").and_then(Value::as_str),
                        )
                    {
                        return failed(reason);
                    }
                    if let Some(reason) = reach::remote_reason(message, &arguments) {
                        return failed(&reason);
                    }
                }
                if tool == "launch_app"
                    && let Some(app) = arguments.get("bundle_id").and_then(Value::as_str)
                    && self.lacks(app, ended).await
                {
                    return failed(LAUNCH_NOT_INSTALLED);
                }
                return failed(
                    "The device operation failed. Check the device state and refresh the UI tree.",
                );
            }
        };
        if let Some(cancel) = boot_network
            && let Err(reply) = self.prepare_flow(cancel, false).await
        {
            return reply;
        }
        let verified = targeted.then(|| reach::receipt(&output.joined_text()).is_some());
        let recording = self.recording.load(Ordering::Relaxed);
        if recording && matches!(request.tool.as_str(), "rotate" | "fold") {
            *self.screen.lock().unwrap() = None;
            let _ = self.frame().await;
        }
        if let Some(gesture) = gesture
            && let Ok(screen) = self.screen.lock()
            && let Some(screen) = screen.as_ref()
        {
            return Reply::Gesture {
                point: screen.normalize(gesture.start),
                end: gesture.end.map(|point| screen.normalize(point)),
                pinch_radii: if recording && tool == "pinch" {
                    arguments
                        .get("scale")
                        .and_then(Value::as_f64)
                        .map(|scale| screen.pinch_radii(gesture.start, scale))
                } else {
                    None
                },
                verified,
            };
        }
        match tool {
            "rotate" if arguments.contains_key("timeout_ms") => Reply::Done {
                text: output.joined_text(),
            },
            "screenshot" => {
                for part in output.content {
                    if let Content::Image { data, mime_type } = part
                        && matches!(mime_type, "image/png" | "image/jpeg")
                        && data.len() <= 8 * 1024 * 1024
                    {
                        return Reply::Image {
                            mime: mime_type.to_owned(),
                            data: STANDARD.encode(data),
                        };
                    }
                }
                failed("No supported screenshot within 8 MiB.")
            }
            "describe_ui" => {
                let text = output.joined_text();
                if text.len() > 2 * 1024 * 1024 {
                    return failed("This UI tree exceeds 2 MiB.");
                }
                Reply::Done { text }
            }
            _ => delivered(tool, &output.joined_text(), verified),
        }
    }
}

/// The reply to an action that was sent.
fn delivered(tool: &str, output: &str, verified: Option<bool>) -> Reply {
    match page_dropped_receipt(output) {
        Some(receipt) if tool == "type_text" => Reply::Done {
            text: receipt.into(),
        },
        _ => Reply::delivered(verified),
    }
}

/// Whether a failed start says that this Mac does not accept the service tier. The registry in
/// Swift words it, and the tools may put words of their own before it.
fn refuses_tier(message: &str) -> bool {
    message.contains(tether_hub_link::agent::SERVICE_TIER_REFUSAL)
}

#[cfg(test)]
mod phone_tests;

#[cfg(test)]
mod video_tests {
    use super::*;

    fn parse(tool: &str, arguments: Value) -> Option<VideoRequest> {
        video_request(&Request {
            tool: tool.into(),
            arguments: arguments.as_object().unwrap().clone(),
        })
    }

    #[test]
    fn accepts_only_path_free_recording_commands_and_checked_chunk_offsets() {
        assert!(matches!(
            parse(VIDEO_START, json!({})),
            Some(VideoRequest::Start)
        ));
        assert!(matches!(
            parse(VIDEO_STOP, json!({})),
            Some(VideoRequest::Stop)
        ));
        for tool in [VIDEO_START, VIDEO_STOP, VIDEO_READ] {
            assert!(parse(tool, json!({"path":"movie.mp4"})).is_none());
            assert!(parse(tool, json!({"seq":0,"device":"other"})).is_none());
        }
        for invalid in [
            json!({}),
            json!({"seq":-1}),
            json!({"seq":"0"}),
            json!({"seq":0.5}),
            json!({"seq":u64::MAX}),
            json!({"seq":VIDEO_BYTES / VIDEO_CHUNK}),
        ] {
            assert!(parse(VIDEO_READ, invalid).is_none());
        }
        assert!(
            matches!(parse(VIDEO_READ, json!({"seq":VIDEO_BYTES / VIDEO_CHUNK - 1})),
            Some(VideoRequest::Read {offset,limit}) if offset == VIDEO_BYTES - VIDEO_CHUNK && limit == VIDEO_CHUNK)
        );
    }

    #[test]
    fn a_restart_with_a_build_names_its_step_in_a_fixed_sentence() {
        use tether_core::tools::session::{BuildRestartFailure, BuildRestartStep};
        let private = "Could not install /Users/someone/private.app on Test iPhone";
        let reply = |step, failure| {
            let rebuilt = restart_reply(Err(BuildRestartFailure {
                step,
                failure,
                changed: false,
                end: DeviceEnd::Known,
            }));
            assert!(!rebuilt.changed, "a failure keeps what the step reported");
            match rebuilt.reply {
                Reply::Failed { message } => message,
                _ => panic!("expected a failure"),
            }
        };
        let changed = restart_reply(Err(BuildRestartFailure {
            step: BuildRestartStep::Install,
            failure: ToolFailure::Failed(private.into()),
            changed: true,
            end: DeviceEnd::Known,
        }));
        assert!(changed.changed);
        assert_eq!(
            reply(
                BuildRestartStep::Approval,
                ToolFailure::Failed(format!("{NOBODY_HERE_PREFIX}restart Test iPhone"))
            ),
            RESTART_NEEDS_APPROVAL
        );
        assert_eq!(
            reply(
                BuildRestartStep::Approval,
                ToolFailure::Denied(private.into())
            ),
            RESTART_DECLINED
        );
        assert_eq!(
            reply(
                BuildRestartStep::Approval,
                ToolFailure::Failed(
                    "Nobody answered the request to restart Test iPhone within 2 minutes, so it did not run."
                        .into()
                )
            ),
            RESTART_UNANSWERED
        );
        assert_eq!(
            reply(
                BuildRestartStep::Turn,
                ToolFailure::Failed(
                    "Only a simulator can be restarted this way; shut the Android emulator down and start it again. Nothing was restarted.".into()
                )
            ),
            restart::SIMULATORS_ONLY
        );
        assert_eq!(
            reply(
                BuildRestartStep::Turn,
                ToolFailure::Failed("Android emulator is being cleaned up.".into())
            ),
            RESTART_NO_TURN
        );
        let mut seen = std::collections::HashSet::new();
        for step in [
            BuildRestartStep::Approval,
            BuildRestartStep::Turn,
            BuildRestartStep::Restart,
            BuildRestartStep::Install,
            BuildRestartStep::Clear,
            BuildRestartStep::Launch,
        ] {
            for failure in [
                ToolFailure::Failed(private.into()),
                ToolFailure::Invalid(private.into()),
                ToolFailure::Denied(private.into()),
            ] {
                let message = reply(step, failure);
                // A hub with launch defaults passes on only what it knows.
                assert!(restart::known(&message), "{message}");
                assert!(!message.contains("someone") && !message.contains("Test iPhone"));
                seen.insert(message);
            }
        }
        // A refused turn has one sentence; each step after it has its own sentences for a
        // failure and a lost hold.
        assert_eq!(seen.len(), 2 + 1 + 4 * 2);
        for message in &seen {
            let before_restart = message.ends_with("Nothing was restarted.");
            assert!(before_restart || !message.contains("Nothing was restarted"));
        }
        assert!(matches!(
            restart_reply(Ok(ToolOutput::text("Restarted Test iPhone"))).reply,
            Reply::Done { text } if !text.contains("Test iPhone")
        ));
    }

    /// The answer to an install that met its limit must not lose against the circuit's own.
    #[test]
    fn a_fleet_install_answers_before_the_circuit_gives_up() {
        let request = Request {
            tool: "install_app".into(),
            arguments: Default::default(),
        };
        // The hub waits this much longer than the Mac's circuit does.
        let after_circuit = Duration::from_secs(15);
        let limit = tether_core::tools::remote::FLEET_INSTALL_LIMIT;
        assert!(limit + after_circuit < request.host_reply_limit(360));
    }

    #[test]
    fn an_install_nobody_could_approve_says_so_and_nothing_else_leaves_the_mac() {
        let reply = install_reply(
            Err(ToolFailure::Failed(INSTALL_NOBODY_TO_ASK.into())),
            false,
        );
        assert!(
            matches!(reply, Reply::Failed { ref message } if message == INSTALL_NEEDS_APPROVAL)
        );
        let reply = install_reply(Err(ToolFailure::Denied("declined".into())), false);
        assert!(matches!(reply, Reply::Failed { ref message } if message == INSTALL_DECLINED));
        // How much space the Mac has is the Mac's business; that it is too little is not.
        let short =
            "insufficient_disk: This Mac has 3.1 GB of disk space free and keeps 4 GB free.";
        let reply = install_reply(Err(ToolFailure::Failed(short.into())), false);
        assert!(matches!(reply, Reply::Failed { ref message } if message == INSUFFICIENT_DISK));
        assert_eq!(
            restart_sentence(
                BuildRestartStep::Approval,
                &ToolFailure::Failed(short.into())
            ),
            INSUFFICIENT_DISK
        );
        let stopped = ToolFailure::Failed(
            "install_app was stopped after 1 minute, the longest this Mac allows one command. It may have taken effect: look at the device before you repeat it."
                .into(),
        );
        assert!(stopped.stopped_at_limit());
        let reply = install_reply(Err(stopped), false);
        assert!(matches!(reply, Reply::Failed { ref message } if message == COMMAND_STOPPED));
        let reply = install_reply(
            Err(ToolFailure::Failed(
                "Could not install /Users/someone/private.app".into(),
            )),
            false,
        );
        assert!(
            matches!(reply, Reply::Failed { ref message } if !message.contains("someone") && message.starts_with("Install failed."))
        );
    }

    #[test]
    fn geometry_alone_does_not_suppress_the_first_watch_frame() {
        let mut screen = Screen {
            token: "static".into(),
            sent: false,
            size: FrameSize::negotiated(None),
            width: 400.0,
            height: 800.0,
        };
        assert!(screen.watch_token().is_none());
        screen.sent = true;
        assert_eq!(screen.watch_token().as_deref(), Some("static"));
    }

    #[test]
    fn pinch_paths_follow_the_host_screen_and_edge_constraints() {
        let screen = Screen {
            sent: false,
            token: String::new(),
            size: FrameSize::negotiated(None),
            width: 400.0,
            height: 800.0,
        };
        assert_eq!(
            screen.pinch_radii(Point::new(200.0, 400.0), 4.0),
            [0.1, 0.4]
        );
        assert_eq!(
            screen.pinch_radii(Point::new(24.0, 400.0), 0.25),
            [0.05, 0.05]
        );
    }
}

#[cfg(test)]
mod app_control_tests {
    use super::*;
    use tether_hub_link::agent::{
        APP_CONTROL_DECLINED, APP_CONTROL_HOLD_ENDED, APP_CONTROL_NOBODY,
    };

    fn message(result: Result<ToolOutput, ToolFailure>) -> Option<String> {
        match app_control_failure(&result, APP_CONTROL_NOBODY)? {
            Reply::Failed { message } => Some(message),
            _ => None,
        }
    }

    #[test]
    fn a_refused_service_tier_is_known_by_the_words_swift_uses() {
        let swift =
            include_str!("../../../../Packages/TetherCore/Sources/TetherCore/DeviceOffer.swift");
        let refusal = swift
            .split_once("refusal = \"")
            .and_then(|(_, rest)| rest.split_once('"'))
            .unwrap()
            .0;
        assert!(refuses_tier(refusal));
        assert!(refuses_tier(&format!(
            "Could not boot Test iPhone: {refusal}"
        )));
        assert!(!refuses_tier(
            "The device did not confirm the requested service tier."
        ));
    }

    #[test]
    fn only_an_app_a_person_installed_can_be_ended_and_a_missing_app_is_told_from_a_system_one() {
        let app = |id: &str, system| tether_core::model::AppInfo {
            bundle_id: id.into(),
            name: "Test".into(),
            version: None,
            is_system_app: system,
            is_developer_app: false,
            is_removable: !system,
            process_id: None,
        };
        let apps = [
            app("com.example.Notes", false),
            app("com.apple.Preferences", true),
        ];
        assert!(by_a_person(&apps, "com.example.Notes"));
        assert!(!by_a_person(&apps, "com.apple.Preferences"));
        assert!(!by_a_person(&apps, "com.example.Missing"));
        assert!(missing_from(&apps, "com.example.Missing"));
        assert!(!missing_from(&apps, "com.example.Notes"));
        assert!(!missing_from(&apps, "com.apple.Preferences"));
        assert!(!missing_from(&[], "com.example.Missing"));
    }

    #[test]
    fn a_step_that_did_not_run_says_whether_it_was_declined_unasked_or_ended_with_the_hold() {
        assert_eq!(
            message(Err(ToolFailure::Denied(
                "The user declined to open example://x on Test iPhone.".into()
            ))),
            Some(APP_CONTROL_DECLINED.into())
        );
        assert_eq!(
            message(Err(ToolFailure::Denied(
                "The virtual device is no longer available.".into()
            ))),
            Some(APP_CONTROL_HOLD_ENDED.into())
        );
        for nobody in [
            format!(
                "{}approve the request",
                tether_core::terminal::NOBODY_HERE_PREFIX
            ),
            "Nobody answered the request to open example://x within 2 minutes, so it did not run."
                .into(),
            NOBODY_ANSWERED.into(),
        ] {
            assert_eq!(
                message(Err(ToolFailure::Failed(nobody.clone()))),
                Some(APP_CONTROL_NOBODY.into()),
                "{nobody}"
            );
        }
        assert!(message(Err(ToolFailure::Failed("Something else.".into()))).is_none());
        assert!(APP_CONTROL_NOBODY.contains("--allow open_url"));
    }

    /// A worker has nobody to ask and no `tether serve`, so it names its operator's file.
    #[test]
    fn a_machine_nobody_sits_at_names_the_workers_file_instead_of_a_person() {
        use tether_hub_link::agent::{APP_CONTROL_NOT_ALLOWED, INSTALL_NOT_ALLOWED};
        use tether_hub_link::refusal::Code;
        let nobody = format!("{NOBODY_HERE_PREFIX}approve the request");
        let step = app_control_failure(&Err(ToolFailure::Failed(nobody)), APP_CONTROL_NOT_ALLOWED);
        let install = install_reply(Err(ToolFailure::Failed(INSTALL_NOBODY_TO_ASK.into())), true);
        for (reply, sentence) in [
            (step.unwrap(), APP_CONTROL_NOT_ALLOWED),
            (install, INSTALL_NOT_ALLOWED),
        ] {
            assert!(matches!(reply, Reply::Failed { message } if message == sentence));
            assert!(sentence.contains("`limits.approve` of the workers file"));
            assert!(!sentence.contains("Mac") && !sentence.contains("tether serve"));
            assert_eq!(Code::of_sentence(sentence), Some(Code::NobodyHere));
        }
    }

    /// The hub knows a missing input path by its sentence alone, so both sides hold the same ones.
    #[test]
    fn the_hub_knows_every_sentence_about_a_missing_input_path() {
        for (path, _) in tether_hub_link::refusal::INPUT_PATHS {
            let message = format!("This device does not support {path} input.");
            let missing = tether_core::tools::reach::missing_input(&message).unwrap();
            assert_eq!(missing.path, *path);
            assert_eq!(
                tether_hub_link::refusal::input_path(missing.sentence),
                Some(*path)
            );
        }
    }
}

#[cfg(test)]
mod delivered_tests {
    use super::*;

    #[test]
    fn typing_a_page_dropped_is_said_without_the_text() {
        let answer = "Sent the keystrokes for \"made-up-secret\", but no field's value changed in a page where no field reports keyboard focus, so the text may not have been typed.";
        let Reply::Done { text } = delivered("type_text", answer, None) else {
            panic!("expected a receipt");
        };
        assert!(!text.contains("made-up-secret"), "{text}");
        // The runner of a flow looks for the same words in the receipt as in the answer.
        assert!(page_dropped_receipt(&text).is_some(), "{text}");
        for (tool, answer) in [("type_text", "Typed \"a\"."), ("press_key", answer)] {
            let Reply::Done { text } = delivered(tool, answer, None) else {
                panic!("expected a receipt");
            };
            assert_eq!(text, "Done.");
        }
    }
}

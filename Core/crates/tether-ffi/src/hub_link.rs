//! The link from this Mac to a fleet hub, for Swift: `tether_hub_link::Connector` behind an
//! exported object, with the foreign trait the program that serves the browser page implements
//! (`HubLink` in `Packages/TetherAgent/Sources/TetherHubLink`, over a `RemoteControlServer`).
//!
//! The connector dials the hub, reports the devices, answers pairing requests through
//! [`FfiHubLinkHost`] and connects the circuits the hub asks for to the page server on this Mac's
//! loopback interface. It runs on the core runtime ([`crate::runtime`]) until
//! [`FfiHubLink::stop`] or until the object is dropped.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tether_device_agent::{AdbHost, DevicePorts, DirectAdb};
use tether_hub_link::baseline::Baseline;
use tether_hub_link::baseline::report::{self, Report, Reporter};
use tether_hub_link::connector::FleetAdmission;
use tether_hub_link::device_traits::{
    DeviceTraits, GPU_HARDWARE, ModelSource, RETENTION_DISCARDED, RETENTION_KEPT, gpu_of_renderer,
    model_key,
};
use tether_hub_link::lease::Feature;
use tether_hub_link::lease::port_list::PortList;
use tether_hub_link::lease::scope::LeaseConfig;
use tether_hub_link::load::{LOAD_FRESH_FOR, LoadWatch};
use tether_hub_link::protocol::{
    HOLDER_AGENT, HOLDER_LOCAL, HOLDER_MEMBER, LOAD_INTERVAL, RuntimeInventory, SESSION_HELD,
    SESSION_WAITING, StartSummary,
};
use tether_hub_link::{
    Connector, ConnectorConfig, DeviceSummary, HostActions, LinkStatus, MemberRef, SessionSummary,
    SystemLoad,
};

use crate::{on_runtime, runtime};

mod lab;
#[cfg(test)]
mod lab_path_tests;
mod maker;
mod reports;
mod saving;
mod swift;

pub use maker::{FfiDeviceMaker, FfiInstalled, FfiMade, FfiOffer};
pub use saving::{FfiDeviceSave, FfiDeviceSaver, FfiSaveAnswer, FfiSaveFailure, FfiSavingRules};
pub use swift::{
    FfiDevicePorts, FfiDeviceScreens, FfiHoldRestore, FfiLoopbackSocket, FfiScreenEnd,
    FfiScreenFeed, FfiScreenFormat, FfiScreenSink,
};

/// The `abi_…` capability of an emulator, read from the same measured trait as `abi`, so that the
/// two agree. A device on a cable says nothing, and neither does an emulator whose guest or
/// image was not read or that runs both kinds of code.
fn with_abi(
    mut capabilities: tether_hub_link::device_filter::DeviceCapabilities,
    kind: &str,
    traits: &DeviceTraits,
) -> tether_hub_link::device_filter::DeviceCapabilities {
    if kind == "emulator"
        && let Some(name) = traits.abi_capability()
    {
        capabilities.insert(name);
    }
    capabilities
}

/// The traits of one device from what the Swift host read of it. `single_use` says that this Mac
/// deletes the device after one lease.
fn traits_of(device: &FfiHubDevice, single_use: bool) -> DeviceTraits {
    let named = device.model.as_deref();
    measured(
        &device.kind,
        &device.platform,
        named,
        &device.facts,
        single_use,
    )
}

/// The traits of a device, or of one that could be made, whose model is called `named`.
fn measured(
    kind: &str,
    platform: &str,
    named: Option<&str>,
    facts: &FfiDeviceFacts,
    single_use: bool,
) -> DeviceTraits {
    let model_key = match kind {
        "simulator" => facts
            .device_type
            .as_deref()
            .and_then(|id| model_key(ModelSource::SimulatorType(id)))
            .or_else(|| model_key(ModelSource::AppleName(named?))),
        "emulator" => facts.device_type.as_deref().and_then(|profile| {
            model_key(ModelSource::Android {
                maker: facts.maker.as_deref(),
                model: profile,
                form: facts.form.as_deref(),
            })
        }),
        "physical" if platform.eq_ignore_ascii_case("android") => {
            named.and_then(|label| model_key(ModelSource::AndroidLabel(label)))
        }
        _ => named.and_then(|name| model_key(ModelSource::AppleName(name))),
    };
    let gpu = if facts.metal && kind == "simulator" {
        Some(GPU_HARDWARE)
    } else {
        facts.renderer.as_deref().and_then(gpu_of_renderer)
    };
    DeviceTraits {
        abi: facts.architectures.clone(),
        gpu: gpu.map(str::to_owned),
        form: facts.form.clone(),
        model_key,
        retention: Some(
            if single_use {
                RETENTION_DISCARDED
            } else {
                RETENTION_KEPT
            }
            .to_owned(),
        ),
    }
}

/// How to reach the hub and the page server the hub's circuits go to. It is not `Debug`: the
/// token must never reach a log.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiHubLinkConfig {
    /// The hub's origin, `https://fleet.example.com`, or `http://` with a loopback address.
    pub hub: String,
    /// This Mac's host token, as `tether-hub host add` printed it.
    pub token: String,
    /// The port of the browser page server on this Mac's loopback interface (`127.0.0.1`).
    pub page_port: u16,
    /// Whether this Mac keeps one person per device. A hub that shows sessions is then told who
    /// holds each device ([`FfiHubDevice::session`]) and names the member of each pairing.
    pub sessions: bool,
    /// The folder where Tether keeps track of the devices fleet agents hold here, and their files
    /// (Tether's own, never one a person uses). A link with agents does not start without one.
    #[uniffi(default = None)]
    pub lease_folder: Option<String>,
    /// Whether an agent may keep files for the device it holds (`--fleet-agent-files`).
    #[uniffi(default = false)]
    pub lease_files: bool,
    /// Whether an agent may use adb on the emulator it holds (`--fleet-agent-adb`). Offered by a
    /// worker that deletes its device after one hold, and by no other Mac.
    #[uniffi(default = false)]
    pub lease_adb: bool,
    /// The only ports of a held device an agent's port rules may use, as numbers and ranges
    /// (`--fleet-agent-port-list`); none allows any.
    #[uniffi(default = None)]
    pub lease_port_list: Option<String>,
    /// With simulators in a sandbox (`--fleet-simulator-sandbox`), the loopback ports of this Mac
    /// that their apps reach, as numbers and ranges; an empty text is none. None has no sandbox.
    #[uniffi(default = None)]
    pub sandbox_port_list: Option<String>,
    /// The free disk space, in bytes, that those files, copies to a device and component installs
    /// leave (`--free-disk`); none keeps the standard amount.
    #[uniffi(default = None)]
    pub keep_free_disk: Option<u64>,
    /// `tether serve --lab-devices`: the state folder whose enrolled lab phones this Mac offers
    /// to fleet agents (docs/fleet-lab-phones.md). Taken only with agent access; none offers no
    /// real device.
    #[uniffi(default = None)]
    pub lab_state_dir: Option<String>,
    /// `--auto-enroll`: enroll ready phones plugged in by cable.
    #[uniffi(default = false)]
    pub lab_auto_enroll: bool,
    /// The service tiers this Mac starts a simulator with; an empty list is all of them.
    #[uniffi(default = [])]
    pub service_tiers: Vec<String>,
    /// Whether anyone may open a live view of this Mac's devices.
    #[uniffi(default = true)]
    pub watching: bool,
    /// The longest one start may take on this Mac, in seconds.
    #[uniffi(default = 360)]
    pub start_seconds: u64,
    /// `tether serve --component-installs`: `administrators` or `bookings` lets the hub have this
    /// Mac install iOS runtimes and Android images. None is `off`, which the hub shows.
    #[uniffi(default = None)]
    pub component_installs: Option<String>,
    /// `--accept-android-licenses`: accept the licenses an Android image asks for.
    #[uniffi(default = false)]
    pub accept_android_licenses: bool,
    /// The daemon's state folder, whose own simulators and emulators count as Tether's when an
    /// installed runtime or image is checked for use.
    #[uniffi(default = None)]
    pub component_state_dir: Option<String>,
    /// Whether this Mac's Tether is updated by `tether update`: it was started by `tether serve`,
    /// not by the app or as a disposable worker. The hub then hears about updates. From a worker
    /// it hears about those of its machine, once its supervisor is new enough to name one.
    #[uniffi(default = false)]
    pub reports_updates: bool,
    /// `tether serve --hub-updates`: the hub may ask for one.
    #[uniffi(default = false)]
    pub hub_updates: bool,
    /// The private worker pool of a disposable worker started from a baseline, whose baselines
    /// it reports to the hub.
    #[uniffi(default = None)]
    pub baseline_pool: Option<String>,
    /// The baseline the worker's device was made from, `name@version#digest`.
    #[uniffi(default = None)]
    pub baseline_pin: Option<String>,
    /// What the holder of the worker's device may save it as. Taken with a [`FfiDeviceSaver`],
    /// and only from a worker that was started from a baseline.
    #[uniffi(default = None)]
    pub saving: Option<FfiSavingRules>,
    /// What the hub may have this worker make (`--fleet-create`, JSON). Taken with a
    /// [`FfiDeviceMaker`] only.
    #[uniffi(default = None)]
    pub creation: Option<String>,
    /// A private folder of this Mac's own state, whose parent is there: what the Mac could not
    /// tell before it quit waits here, and what it remembers to tell the hub what its owner
    /// changed since. None remembers nothing.
    #[uniffi(default = None)]
    pub memory_folder: Option<String>,
    /// The settings the Mac's owner runs it with. Only the names of those that changed since the
    /// last connection reach the hub, never a value.
    #[uniffi(default = [])]
    pub settings: Vec<FfiHubSetting>,
    /// `--android-service-tier`, unless it is `off`: a start may name a tier for an emulator too.
    #[uniffi(default = false)]
    pub android_tiers: bool,
}

/// A setting by the name of its option, such as `session-grace`.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiHubSetting {
    pub name: String,
    pub value: String,
}

/// Something that happened on this Mac, for [`FfiHubLink::report_event`].
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiHostEvent {
    /// The snake-case name of a `HostEventKind`, such as `warmed` or `cleanup_unconfirmed`.
    pub event: String,
    /// The device it is about.
    pub device: Option<String>,
    /// A short code that says more.
    pub reason: Option<String>,
    /// A number that says more.
    pub count: Option<u32>,
    /// When it happened, in seconds since 1970; now when it is left out.
    pub at: Option<i64>,
    /// The `name@version` of a baseline.
    pub baseline: Option<String>,
    /// Numbers by a short name, such as `off` and `seconds`.
    pub counts: std::collections::HashMap<String, u32>,
    /// What set it off, as a short code, where `reason` says something else.
    pub trigger: Option<String>,
}

/// What the hub may have this Mac install. A Mac that allows nothing still says so to the hub,
/// and then nothing is created, looked for or run.
fn components(
    installs: Option<&str>,
    accept_android_licences: bool,
    state: Option<&str>,
    keep_free: Option<u64>,
) -> Result<Option<tether_hub_link::ComponentOptions>, String> {
    use tether_components::{Policy, Tools, note_place, state_folder};
    let policy = installs
        .map_or(Some(Policy::Off), Policy::parse)
        .ok_or("The choice for component installs is off, administrators or bookings.")?;
    let Some(folder) = state_folder() else {
        return if policy == Policy::Off {
            Ok(None)
        } else {
            Err("Installing components needs a home folder for Tether's own record.".into())
        };
    };
    if policy != Policy::Off
        && let Some(state) = state
    {
        note_place(&folder, std::path::Path::new(state), keep_free)
            .map_err(|refusal| refusal.reason.sentence().to_owned())?;
    }
    Ok(Some(tether_hub_link::ComponentOptions {
        policy,
        accept_android_licences: accept_android_licences && policy != Policy::Off,
        tools: if policy == Policy::Off {
            Tools::none()
        } else {
            Tools::locate()
        },
        folder,
    }))
}

/// What the hub hears about updates of Tether on this Mac, and whether it may ask for one. A
/// disposable worker belongs to a supervisor, which its environment names and which decides.
fn updates(reports: bool, allowed: bool) -> Result<Option<tether_hub_link::UpdateOptions>, String> {
    use tether_hub_link::UpdateOptions;
    let options = if reports {
        UpdateOptions::of_this_program(allowed)
    } else {
        UpdateOptions::of_this_worker()
    };
    if allowed && options.is_none() {
        return Err("Updates from the hub need tether serve and a home folder.".into());
    }
    Ok(options)
}

/// Checks a hub address as the link will read it and returns the hub's origin, such as
/// `https://fleet.example.com`, or a sentence saying what is wrong with it.
#[uniffi::export]
pub fn hub_origin(address: String) -> Result<String, FfiHubLinkError> {
    tether_hub_link::HubAddress::parse(&address)
        .map(|address| address.origin())
        .map_err(|error| FfiHubLinkError::Refused {
            message: error.to_string(),
        })
}

/// Reads the rules of a worker that makes devices as the link will, and returns the platform they
/// are for, `ios`, `android` or `any`, or a sentence saying what is wrong with them.
#[uniffi::export]
pub fn creation_platform(rules: String) -> Result<String, FfiHubLinkError> {
    tether_hub_link::creation::Rules::parse(&rules)
        .map(|rules| rules.platform)
        .map_err(|message| FfiHubLinkError::Refused {
            message: message.to_owned(),
        })
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRuntimeInventory {
    pub available: Vec<String>,
    pub missing: Vec<String>,
}

/// One device as the hub lists it; see `tether_hub_link::DeviceSummary` for the values.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiHubDevice {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub platform: String,
    pub os_version: Option<String>,
    pub service_tier: Option<String>,
    pub worker_image: Option<String>,
    /// Inventory-time subset of the Swift DeviceCapabilities mask.
    pub capabilities: u32,
    pub state: String,
    /// Who holds the device, on a Mac that keeps sessions; none when it is free.
    pub session: Option<FfiHubSession>,
    /// While the device waits for its turn to start: why, and until when at the latest.
    pub start: Option<FfiHubStartWait>,
    /// The model, "iPhone 17 Pro", for people to find the device by.
    pub model: Option<String>,
    /// Why the device cannot be used now, while it is unavailable, in the Mac's words.
    pub unavailable_reason: Option<String>,
    /// The tags this Mac gives the device in its settings.
    #[uniffi(default = [])]
    pub tags: Vec<String>,
    /// What the host read of the device itself.
    pub facts: FfiDeviceFacts,
}

/// What the Swift host read of a device, before Rust gives it the fleet's words
/// (`tether_hub_link::device_traits`). Everything it did not read is left empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiDeviceFacts {
    /// A simulator's device type identifier, or an emulator's hardware profile (`pixel_9`).
    #[uniffi(default = None)]
    pub device_type: Option<String>,
    /// An emulator's maker, when its configuration names one.
    #[uniffi(default = None)]
    pub maker: Option<String>,
    /// `phone`, `tablet`, `foldable`, `watch`, `tv` or `headset`.
    #[uniffi(default = None)]
    pub form: Option<String>,
    /// The architectures the device runs code for, its own first.
    #[uniffi(default = [])]
    pub architectures: Vec<String>,
    /// What a running Android guest says draws its screen. It stays on this Mac.
    #[uniffi(default = None)]
    pub renderer: Option<String>,
    /// A simulator on a Mac with a Metal device, which draws on it.
    #[uniffi(default = false)]
    pub metal: bool,
}

/// A device waiting for its turn to start on this Mac.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiHubStartWait {
    /// `another_starting` (another device is starting on this Mac), `low_memory` (the Mac is
    /// critically short of memory) or the Mac's limit that is reached
    /// (`tether_hub_link::capacity::StartLimit`).
    pub reason: String,
    /// When it starts anyway, in seconds since 1970.
    pub until: i64,
}

/// One reading of this Mac's load, as the link reports it to the hub.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct FfiLoadReading {
    /// Processor use of the whole machine, all cores together being 100.
    pub cpu_percent: f64,
    /// Memory in use, as a percentage of `memory_total_bytes`.
    pub memory_percent: f64,
    pub memory_total_bytes: u64,
    /// How old the reading is, in milliseconds.
    pub age_ms: u64,
}

/// This Mac's processor and memory use, read every five seconds by a task of its own and shared
/// by the hub link, which reports the readings, and the device sessions, which decide with them
/// whether to hand out a free device: both then go by the same numbers. Reading stops when the
/// object is dropped.
#[derive(uniffi::Object)]
pub struct FfiLoadWatch {
    watch: Arc<LoadWatch>,
}

/// What a fleet agent reads when the device it holds stopped by itself. The hub and the client
/// know the answer by these words.
#[uniffi::export]
pub fn device_stopped_sentence() -> String {
    tether_hub_link::agent::DEVICE_STOPPED.into()
}

/// What is wrong with `text` as a list of the ports agents may use, or none when it is right. One
/// reading for the option and for the link.
#[uniffi::export]
pub fn port_list_problem(text: String) -> Option<String> {
    PortList::parse(&text).err().map(str::to_owned)
}

#[uniffi::export]
impl FfiLoadWatch {
    /// Starts reading this machine's load.
    #[uniffi::constructor]
    pub fn start() -> Arc<Self> {
        let _entered = runtime().enter();
        Arc::new(Self {
            watch: LoadWatch::start(SystemLoad::shared(), LOAD_INTERVAL),
        })
    }

    /// The latest reading, when there is a recent one (from the last 15 seconds). None before the
    /// first reading, and on a machine whose load cannot be read.
    pub fn latest(&self) -> Option<FfiLoadReading> {
        self.watch
            .latest(LOAD_FRESH_FOR)
            .map(|reading| FfiLoadReading {
                cpu_percent: reading.report.cpu_percent,
                memory_percent: reading.report.memory_percent,
                memory_total_bytes: reading.report.memory_total_bytes,
                age_ms: u64::try_from(reading.at.elapsed().as_millis()).unwrap_or(u64::MAX),
            })
    }
}

/// A member of the fleet, as the hub names them. The Mac trusts the hub about who its members
/// are.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFleetMember {
    /// The hub's stable identifier for the member.
    pub id: String,
    pub name: String,
}

/// Who holds a device.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiHubHolder {
    /// A member of the fleet.
    Member { member: FfiFleetMember },
    /// Someone who paired at the Mac itself: never named to the hub.
    Local,
    /// An agent, through the Mac's MCP server or the `tether` command.
    Agent,
}

#[derive(Clone, uniffi::Record)]
pub struct FfiConfirmedSession {
    pub device: String,
    pub member: String,
    pub session: String,
}

/// A device's session as the hub is told it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiHubSession {
    pub id: String,
    pub installation: Option<String>,
    pub installation_event: Option<u64>,
    pub holder: FfiHubHolder,
    /// When it started, in seconds since 1970.
    pub since: i64,
    /// While the holder is away: when the session ends unless they come back, in seconds since
    /// 1970. None while they are connected.
    pub waiting_until: Option<i64>,
}

impl From<FfiHubSession> for SessionSummary {
    fn from(session: FfiHubSession) -> Self {
        let (holder, member) = match session.holder {
            FfiHubHolder::Member { member } => (
                HOLDER_MEMBER,
                Some(MemberRef {
                    id: member.id,
                    name: member.name,
                }),
            ),
            FfiHubHolder::Local => (HOLDER_LOCAL, None),
            FfiHubHolder::Agent => (HOLDER_AGENT, None),
        };
        SessionSummary {
            id: Some(session.id),
            installation_event: session
                .installation_event
                .filter(|_| member.is_some() && session.installation.is_some()),
            installation: session.installation.filter(|_| member.is_some()),
            state: if session.waiting_until.is_some() {
                SESSION_WAITING
            } else {
                SESSION_HELD
            }
            .into(),
            holder: holder.into(),
            member,
            since: session.since,
            until: session.waiting_until,
        }
    }
}

/// The state of the link.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiHubLinkStatus {
    /// Opening the link, the first time or again.
    Connecting,
    /// The hub took this Mac, under this id and name.
    Connected { host_id: String, host_name: String },
    /// The hub refused this Mac (an unknown or removed token, a version it does not speak, or
    /// another Mac with the same token). The sentence says what to do; the link tries again only
    /// after `retry_in`, which is minutes.
    Refused { reason: String, retry_in: Duration },
    /// The link failed or dropped; it tries again after `retry_in`.
    Disconnected { reason: String, retry_in: Duration },
    /// [`FfiHubLink::stop`] was called.
    Stopped,
}

impl From<LinkStatus> for FfiHubLinkStatus {
    fn from(status: LinkStatus) -> Self {
        match status {
            LinkStatus::Connecting => Self::Connecting,
            LinkStatus::Connected { host_id, host_name } => Self::Connected { host_id, host_name },
            LinkStatus::Rejected { reason, retry_in } => Self::Refused { reason, retry_in },
            LinkStatus::Disconnected { reason, retry_in } => {
                Self::Disconnected { reason, retry_in }
            }
            LinkStatus::Stopped => Self::Stopped,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiHubLinkError {
    /// The link could not start, or this Mac would not open a pairing; the message says why.
    #[error("{message}")]
    Refused { message: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiHubLinkError {
    fn from(error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Refused {
            message: format!("The Mac failed unexpectedly: {}", error.reason),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiAgentRequest {
    Claim,
    Renew,
    BeginFlowStart,
    BeginFlowRestart,
    VerifyBooted,
    VerifyShutdown,
}

#[derive(uniffi::Enum)]
pub enum FfiFlowVideoRequest {
    Start,
    Stop,
    Read { offset: u64, limit: u64 },
}

/// What a flow asks of the network of a held simulator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiFlowNetworkRequest {
    /// Whether it can be cut with proof, and is online now.
    Check,
    Offline,
    Online,
}

/// A simulator's network, as this Mac's filter read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiFlowNetworkState {
    /// Whether it was offline when the request came.
    pub was_offline: bool,
    pub offline: bool,
}

#[derive(uniffi::Enum)]
pub enum FfiFlowVideoResult {
    Unavailable,
    Started,
    Finished { bytes: u64, limited: bool },
    Chunk { data: Vec<u8> },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiAgentAccess {
    Granted,
    Refused {
        message: String,
    },
    Load,
    AnotherStarting,
    LowMemory,
    Capacity,
    /// One of the Mac's limits on what runs, by its reason, such as `ios_limit`.
    Limit {
        reason: String,
    },
}

/// What this Mac does for the hub, implemented in Swift. The async methods may be called several
/// at once, from any thread.
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiHubLinkHost: Send + Sync {
    async fn rescan(&self);
    async fn runtimes(&self) -> Option<FfiRuntimeInventory>;
    /// Opens a pairing for one browser and returns its code. `requester` names the member and
    /// their browser as the hub reports them, such as "Test team (Chrome on Mac)". `member` is
    /// who the member is, to keep with the pairing; a hub from before sessions gives none, and
    /// the Mac then refuses the pairing.
    async fn start_pairing(
        &self,
        requester: String,
        member: Option<FfiFleetMember>,
    ) -> Result<String, FfiHubLinkError>;

    /// The devices now.
    async fn devices(&self) -> Vec<FfiHubDevice>;

    /// How much runs now and what stops the next start; none on a Mac without sessions.
    async fn capacity(&self) -> Option<crate::capacity::FfiMacCapacity>;

    async fn agent_access(
        &self,
        device: String,
        owner: String,
        request: FfiAgentRequest,
    ) -> FfiAgentAccess;

    /// A queued MCP start must retain the same owner as its preceding renewal.
    async fn begin_agent_start(
        &self,
        device: String,
        owner: String,
    ) -> crate::device_holds::FfiStartAnswer;

    /// The sentence a start (or, with `restart`, a restart) of `device` by `owner` would be
    /// refused with now, or none. Takes no turn: it is checked before a person is asked.
    async fn agent_start_refusal(
        &self,
        device: String,
        owner: String,
        restart: bool,
    ) -> Option<String>;

    async fn end_agent_start(&self, device: String, owner: String);

    async fn release_agent(&self, device: String, owner: String);

    /// Keep `restore` until `owner`'s hold on `device` ends, however it ends, and offer the
    /// device to nobody before it ran and said true. False when `owner` does not hold the device
    /// now; nothing was changed then.
    async fn restore_after_hold(
        &self,
        device: String,
        owner: String,
        restore: Arc<FfiHoldRestore>,
    ) -> bool;

    /// The same for a hold that an earlier run of this Mac left behind: offer `device` to nobody
    /// before `restore` ran and said true.
    async fn restore_leftover(&self, device: String, restore: Arc<FfiHoldRestore>);

    /// Whether the device sessions are done with `device`: nobody holds it and the cleanup of
    /// its last hold finished. A lab phone is cleaned only after that.
    async fn device_settled(&self, device: String) -> bool;

    async fn flow_video(
        &self,
        device: String,
        owner: String,
        request: FfiFlowVideoRequest,
    ) -> FfiFlowVideoResult;

    /// Cut or restore the network of the simulator `owner` holds, and read it back. None when
    /// this Mac cannot do it or prove it. Bring it back by itself when the hold ends.
    async fn flow_network(
        &self,
        device: String,
        owner: String,
        request: FfiFlowNetworkRequest,
    ) -> Option<FfiFlowNetworkState>;

    /// The hub keeps this grace period, in seconds, for device sessions on every Mac of the
    /// fleet. Called after each welcome from a hub that shows sessions, when
    /// [`FfiHubLinkConfig::sessions`] is on.
    async fn session_grace(&self, seconds: u64);
    async fn disconnect_grace(&self, seconds: u64);

    /// The ids of every member of the fleet now: end the sessions of members not among them.
    /// Called in order, one at a time, when [`FfiHubLinkConfig::sessions`] is on.
    async fn members(&self, ids: Vec<String>, administrators: Vec<String>, confirm: bool);
    async fn confirmed_sessions(&self, sessions: Vec<FfiConfirmedSession>);
    /// Whether this Mac asks the hub before it deletes an idle device.
    fn asks_about_unwanted_devices(&self) -> bool;
    /// The devices reported as unavailable that nobody holds or waits for at the hub. A full
    /// replacement.
    async fn unwanted_devices(&self, devices: Vec<String>);

    fn manages_devices(&self) -> bool;
    fn agents_only(&self) -> bool;
    fn single_use(&self) -> bool;

    /// The fleet's load limit in percent (none: no limit) and the agents' cap per Mac (none: the
    /// Mac works it out). Called after each welcome from a hub that sets them, when
    /// [`FfiHubLinkConfig::sessions`] is on.
    async fn admission(&self, load_limit_percent: Option<u32>, agent_devices: Option<u32>);

    /// A member asked, through the hub, to end their session on a device. End it only when that
    /// member holds it; return the sentence the member is refused with otherwise.
    async fn end_session(
        &self,
        member_id: String,
        device_id: String,
        session_id: Option<String>,
        administrator: bool,
    ) -> Option<String>;

    async fn transfer_session(
        &self,
        member_id: String,
        name: String,
        device_id: String,
        session_id: String,
        replacement: String,
    ) -> Option<String>;

    /// Whether this Mac takes stills for the hub (`tether serve --screen-previews`).
    fn screen_previews(&self) -> bool;

    /// One still of `device` as a JPEG within the limits of `tether_hub_link::preview`, or none
    /// when it may not be pictured now: off, starting, held by a person, being cleaned up, or a
    /// real device. Checked before the still is taken and again afterwards.
    async fn screen_preview(&self, device: String) -> Option<Vec<u8>>;

    /// The link's state changed. Called on a Rust thread, in order; must return quickly.
    fn status_changed(&self, status: FfiHubLinkStatus);
}

const NO_LEASE_FOLDER: &str =
    "Tether needs a folder to keep track of the devices that fleet agents hold on this Mac.";

/// Whether agents may run commands in this Mac's emulator, or lead its traffic through their
/// computer. Nothing can list what a command changes, and nobody else's traffic may be in the
/// emulator, so the device has to go away with its one hold.
fn takes_commands(host: &dyn FfiHubLinkHost) -> bool {
    host.agents_only() && host.single_use()
}

/// Where this Mac keeps track of its holds, and what its owner turned on beside them.
fn lease(
    config: &FfiHubLinkConfig,
    ports: bool,
    shell: bool,
    screen: bool,
    disposable: bool,
) -> Option<LeaseConfig> {
    let files = config.lease_files.then_some(Feature::Files);
    // An owner who names the ports of a hold does not mean all the web traffic of a device.
    let egress =
        (ports && disposable && config.lease_port_list.is_none()).then_some(Feature::Egress);
    let ports = ports.then_some(Feature::Ports);
    let commands = shell.then_some(Feature::Commands);
    let screen = screen.then_some(Feature::Screen);
    // adb takes the way of the commands. Its shell asks nobody, so the owner turns it on.
    let adb = (config.lease_adb && shell).then_some(Feature::Adb);
    Some(LeaseConfig {
        folder: config.lease_folder.as_ref()?.into(),
        features: [files, ports, commands, screen, egress, adb]
            .into_iter()
            .flatten()
            .collect(),
        ports: None,
        keep_free: config
            .keep_free_disk
            .unwrap_or(tether_hub_link::lease::MIN_FREE_BYTES),
    })
}

/// The ports of [`FfiHubLinkConfig::sandbox_port_list`].
fn sandbox_ports(text: Option<&str>) -> Result<Option<PortList>, String> {
    match text {
        None => Ok(None),
        Some("") => Ok(Some(PortList::default())),
        Some(text) => Ok(Some(PortList::parse(text)?)),
    }
}

/// Whether a simulator could reach the host's private reverse listener. The connector
/// checks the host's lease port list separately.
fn allows_metro(reserved: bool, sandbox: Option<&PortList>) -> bool {
    !reserved && sandbox.is_none_or(|list| list.contains(tether_hub_link::protocol::METRO_PORT))
}

struct Actions(
    Arc<dyn FfiHubLinkHost>,
    Option<Arc<tether_core::tools::ToolHost>>,
    Option<LeaseConfig>,
    /// The enrolled lab phones, with `--lab-devices`.
    Option<Arc<lab::Lab>>,
    /// Whether anyone may watch this Mac's devices live.
    bool,
    /// What the ports of a held device need this Mac for.
    Option<Arc<dyn DevicePorts>>,
    /// The longest one start may take, in seconds.
    u64,
    /// A disposable worker's pool, and who reports its baselines.
    Option<(std::path::PathBuf, Arc<Mutex<Reporter>>)>,
    /// How commands, about which a person at the Mac still decides, and adb reach a disposable
    /// worker's emulator.
    Option<Arc<dyn FfiDevicePorts>>,
    Arc<reports::Reports>,
    /// Who makes a device for a booking, on a worker that has none yet.
    Option<Arc<dyn FfiDeviceMaker>>,
    /// The live pictures and touches of held devices, with `--fleet-agent-screen`.
    Option<Arc<dyn FfiDeviceScreens>>,
    /// How the holder of the worker's device saves it.
    Option<Arc<saving::Saving>>,
);

#[async_trait]
impl HostActions for Actions {
    fn link_status_changed(&self, status: LinkStatus) {
        if matches!(status, LinkStatus::Connected { .. }) {
            self.9.connected();
        }
        self.0.status_changed(status.into());
    }

    fn supports_rescan(&self) -> bool {
        true
    }

    async fn rescan(&self) {
        self.0.rescan().await;
    }

    fn reports_baselines(&self) -> bool {
        self.7.is_some()
    }

    fn baseline_pool(&self) -> Option<std::path::PathBuf> {
        self.7.as_ref().map(|(pool, _)| pool.clone())
    }

    async fn baselines(&self) -> Option<(Report, Vec<tether_hub_link::protocol::HostEvent>)> {
        let (_, reporter) = self.7.clone()?;
        // Asking the simulator service what is installed takes a while.
        tokio::task::spawn_blocking(move || {
            reporter
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .read()
        })
        .await
        .ok()
    }

    async fn installed(&self) -> Option<tether_hub_link::creation::Installed> {
        maker::installed(self.10.as_ref()?).await
    }

    fn no_room(&self, kind: &str) -> Option<tether_hub_link::creation::Failure> {
        maker::no_room(self.10.as_ref()?, kind)
    }

    fn is_full(&self, kind: &str) -> bool {
        (self.10.as_ref())
            .is_some_and(|maker| maker.is_full(kind == tether_hub_link::creation::EMULATOR))
    }

    async fn create_device(
        &self,
        template: String,
        runtime: String,
    ) -> Result<String, tether_hub_link::creation::Failure> {
        match &self.10 {
            Some(one) => maker::create(one, template, runtime).await,
            None => Err(tether_hub_link::creation::Failure::NotOffered),
        }
    }

    async fn boot_created(
        &self,
        tier: Option<tether_hub_link::agent::services::ServiceTier>,
    ) -> Result<(), tether_hub_link::creation::Failure> {
        match &self.10 {
            Some(one) => maker::boot(one, tier).await,
            None => Err(tether_hub_link::creation::Failure::NotOffered),
        }
    }

    fn discard_created(&self) {
        if let Some(maker) = &self.10 {
            maker.discard_created();
        }
    }

    fn reports_runtimes(&self) -> bool {
        true
    }

    fn reports_traits(&self) -> bool {
        true
    }

    fn agents_only(&self) -> bool {
        self.0.agents_only()
    }

    fn single_use(&self) -> bool {
        self.0.single_use()
    }

    fn saves_baselines(&self) -> bool {
        self.12.is_some()
    }

    fn allows_agents(&self) -> bool {
        self.1.as_ref().is_some_and(|tools| tools.holds.is_some())
    }

    fn lease(&self) -> Option<LeaseConfig> {
        self.2.clone()
    }

    fn offers_metro(&self) -> bool {
        self.5.as_ref().is_some_and(|ports| {
            allows_metro(
                ports.reserves_port(tether_hub_link::protocol::METRO_PORT),
                ports.sandbox_ports().as_ref(),
            )
        })
    }

    fn restarts_with_build(&self) -> bool {
        self.allows_agents()
    }

    fn lab_devices(&self) -> bool {
        self.3.is_some()
    }

    fn agent(
        &self,
        device: String,
        size: tether_hub_link::watch::FrameSize,
    ) -> Option<Arc<dyn tether_hub_link::agent::DeviceAgent>> {
        let lease = self.2.as_ref();
        let offers_adb = lease.is_some_and(|lease| lease.features.contains(&Feature::Adb));
        tether_device_agent::open(tether_device_agent::Opening {
            host: Arc::new(swift::Sessions(self.0.clone(), self.12.clone())),
            tools: self.1.clone()?,
            device,
            watch_size: size,
            lab: self.3.as_ref().map(|lab| lab.host.clone()),
            watching: self.4,
            unattended: false,
            ports: self.5.clone(),
            adb: (self.8.clone())
                .filter(|_| offers_adb)
                .map(|ports| Arc::new(DirectAdb(swift::ports(ports, None))) as Arc<dyn AdbHost>),
            start_seconds: self.6,
            folder: self.2.as_ref()?.folder.clone(),
            shell: self.8.clone().map(|shell| swift::ports(shell, None)),
            screens: self.11.clone().map(swift::screens),
        })
    }

    async fn start_pairing(
        &self,
        requester: &str,
        member: Option<MemberRef>,
    ) -> Result<String, String> {
        let member = member.map(|member| FfiFleetMember {
            id: member.id,
            name: member.name,
        });
        self.0
            .start_pairing(requester.to_owned(), member)
            .await
            .map_err(|FfiHubLinkError::Refused { message }| message)
    }

    async fn runtimes(&self) -> Option<RuntimeInventory> {
        self.0.runtimes().await.map(|inventory| RuntimeInventory {
            available: inventory.available,
            missing: inventory.missing,
        })
    }

    async fn capacity(&self) -> Option<tether_hub_link::capacity::MacCapacity> {
        self.0.capacity().await.map(Into::into)
    }

    async fn devices(&self) -> Vec<DeviceSummary> {
        let single_use = self.0.single_use();
        let rows = self
            .0
            .devices()
            .await
            .into_iter()
            // Keep opaque IDs intact until the connector can check all rows.
            .map(|device| (traits_of(&device, single_use), device))
            .map(|(traits, device)| DeviceSummary {
                id: device.id,
                name: device.name,
                capabilities: with_abi(
                    tether_device_agent::device_capabilities(tether_core::model::Capabilities(
                        device.capabilities,
                    )),
                    &device.kind,
                    &traits,
                ),
                kind: device.kind,
                platform: device.platform,
                os_version: device.os_version,
                service_tier: device.service_tier,
                worker_image: device.worker_image,
                state: device.state,
                session: device.session.map(SessionSummary::from),
                start: device.start.map(|start| StartSummary {
                    reason: start.reason,
                    until: start.until,
                }),
                model: device.model,
                unavailable_reason: device.unavailable_reason,
                lab: None,
                tags: device.tags,
                traits,
            })
            .collect();
        match &self.3 {
            None => rows,
            Some(lab) => {
                let mut lab_rows = lab.rows(&rows);
                let mut rows = lab::without_real_devices(rows);
                rows.append(&mut lab_rows);
                rows
            }
        }
    }

    async fn session_grace(&self, grace: Duration) {
        self.0.session_grace(grace.as_secs()).await;
    }

    fn supports_disconnect_grace(&self) -> bool {
        true
    }

    async fn disconnect_grace(&self, grace: Duration) {
        self.0.disconnect_grace(grace.as_secs()).await;
    }

    fn supports_confirmation(&self) -> bool {
        true
    }

    async fn roster(&self, members: Vec<String>, administrators: Vec<String>, confirm: bool) {
        self.0.members(members, administrators, confirm).await;
    }

    async fn confirmed_sessions(&self, sessions: Vec<tether_hub_link::protocol::ConfirmedSession>) {
        self.0
            .confirmed_sessions(
                sessions
                    .into_iter()
                    .map(|row| FfiConfirmedSession {
                        device: row.device,
                        member: row.member,
                        session: row.session,
                    })
                    .collect(),
            )
            .await;
    }

    fn asks_about_unwanted_devices(&self) -> bool {
        self.0.asks_about_unwanted_devices()
    }

    async fn unwanted_devices(&self, devices: Vec<String>) {
        self.0.unwanted_devices(devices).await;
    }

    fn manages_devices(&self) -> bool {
        self.0.manages_devices()
    }

    async fn admission(&self, settings: FleetAdmission) {
        self.0
            .admission(settings.load_limit_percent, settings.agent_devices)
            .await;
    }

    async fn end_session(&self, member: &str, device: &str) -> Result<(), String> {
        self.0
            .end_session(member.to_owned(), device.to_owned(), None, false)
            .await
            .map_or(Ok(()), Err)
    }

    fn supports_screen_previews(&self) -> bool {
        self.0.screen_previews()
    }

    async fn screen_preview(&self, device: &str) -> Option<Vec<u8>> {
        self.0.screen_preview(device.to_owned()).await
    }

    fn supports_transfer(&self) -> bool {
        true
    }

    async fn transfer_session(
        &self,
        administrator: MemberRef,
        device: String,
        session: String,
        replacement: String,
    ) -> Result<(), String> {
        match self
            .0
            .transfer_session(
                administrator.id,
                administrator.name,
                device,
                session,
                replacement,
            )
            .await
        {
            Some(reason) => Err(reason),
            None => Ok(()),
        }
    }

    async fn end_reported_session(
        &self,
        member: &str,
        device: &str,
        target: tether_hub_link::protocol::SessionTarget,
    ) -> Result<(), String> {
        match self
            .0
            .end_session(
                member.to_owned(),
                device.to_owned(),
                Some(target.id),
                target.administrator,
            )
            .await
        {
            Some(sentence) => Err(sentence),
            None => Ok(()),
        }
    }
}

/// A running link to a hub. Dropping it stops the link, as [`FfiHubLink::stop`] does without
/// waiting.
#[derive(uniffi::Object)]
pub struct FfiHubLink {
    connector: Mutex<Option<Connector>>,
    /// What this Mac tells of its devices, on its way to the connector.
    reports: Arc<reports::Reports>,
    /// The lab, whose phones the hub knows by their alias only.
    phones: Option<Arc<tether_core::lab::LabHost>>,
    /// Looks for the devices an earlier run gave up on.
    following: tokio::task::AbortHandle,
}

impl Drop for FfiHubLink {
    fn drop(&mut self) {
        self.following.abort();
    }
}

#[uniffi::export]
impl FfiHubLink {
    /// Checks the configuration and starts the link. `host` hears every status change, starting
    /// with `Connecting`, until `Stopped`. With `load`, the link reports that watch's readings,
    /// the ones the Mac's device sessions decide with; without one it reads the load itself. With
    /// `ports`, an agent may open port rules on the device it holds (`--fleet-agent-ports`).
    /// `shell` is how an approved command reaches the shell of a held emulator; without it none
    /// does, and only a Mac that serves one agent and then deletes its device uses it. It is the
    /// way of adb too ([`FfiHubLinkConfig::lease_adb`]). `maker` makes the device of a worker that
    /// starts without one. With `screens`, a program may watch and touch the device it holds
    /// (`--fleet-agent-screen`). `saver` keeps a held device so that it can be saved as a new
    /// version ([`FfiHubLinkConfig::saving`]).
    #[uniffi::constructor]
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        config: FfiHubLinkConfig,
        host: Arc<dyn FfiHubLinkHost>,
        load: Option<Arc<FfiLoadWatch>>,
        agents: Option<Arc<crate::server::FfiAgentServer>>,
        ports: Option<Arc<dyn FfiDevicePorts>>,
        shell: Option<Arc<dyn FfiDevicePorts>>,
        maker: Option<Arc<dyn FfiDeviceMaker>>,
        screens: Option<Arc<dyn FfiDeviceScreens>>,
        saver: Option<Arc<dyn FfiDeviceSaver>>,
    ) -> Result<Arc<Self>, FfiHubLinkError> {
        let disposable = takes_commands(host.as_ref());
        let shell = shell.filter(|_| disposable);
        let port_list = (config.lease_port_list.as_deref().map(PortList::parse))
            .transpose()
            .map_err(|message| FfiHubLinkError::Refused {
                message: message.into(),
            })?;
        let sandbox = sandbox_ports(config.sandbox_port_list.as_deref())
            .map_err(|message| FfiHubLinkError::Refused { message })?;
        let ports = ports.map(|ports| swift::ports(ports, sandbox));
        let lease = lease(
            &config,
            ports.is_some(),
            shell.is_some(),
            screens.is_some(),
            disposable,
        )
        .map(|lease| LeaseConfig {
            ports: port_list,
            ..lease
        });
        let page = SocketAddr::from((Ipv4Addr::LOCALHOST, config.page_port));
        let reports = Arc::new(
            (config.memory_folder.as_deref())
                .and_then(|folder| {
                    tether_hub_link::memory::Memory::open(std::path::Path::new(folder), &config.hub)
                })
                .map(|memory| {
                    let settings = (config.settings.iter())
                        .map(|setting| (setting.name.clone(), setting.value.clone()))
                        .collect();
                    reports::Reports::remembering(memory, settings)
                })
                .unwrap_or_default(),
        );
        let mut connector_config = ConnectorConfig::new(config.hub, config.token, page);
        // The core and the programs around it share one version.
        connector_config.tether_version = env!("CARGO_PKG_VERSION").into();
        // Swift reports device changes as they happen (`devices_changed`).
        connector_config.device_poll_interval = None;
        connector_config.sessions = config.sessions;
        connector_config.watching = config.watching;
        if !config.service_tiers.is_empty() {
            connector_config.tiers = tether_hub_link::mac::Tiers::parse(
                &config.service_tiers.join(","),
                "service_tiers",
            )
            .map_err(|message| FfiHubLinkError::Refused { message })?;
        }
        connector_config.android_tiers = config.android_tiers;
        // The daemon reports what happens to its devices (`report_event`).
        connector_config.reports_events = true;
        connector_config.load_watch = load.map(|load| load.watch.clone());
        // Headers for an access proxy in front of the hub; `tether serve --hub-headers` names
        // the file in the daemon's environment. It must be usable now, and is read again for
        // each connection, keeping the last good headers when it no longer is.
        connector_config.service_headers =
            tether_hub_link::service_headers::HeaderFile::from_variable(
                tether_hub_link::service_headers::HUB_VARIABLE,
            )
            .map_err(|message| FfiHubLinkError::Refused { message })?;
        connector_config.components = components(
            config.component_installs.as_deref(),
            config.accept_android_licenses,
            config.component_state_dir.as_deref(),
            config.keep_free_disk,
        )
        .map_err(|message| FfiHubLinkError::Refused { message })?;
        connector_config.creation = match (&config.creation, &maker) {
            (Some(rules), Some(_)) => Some(
                tether_hub_link::creation::Rules::parse(rules).map_err(|message| {
                    FfiHubLinkError::Refused {
                        message: message.into(),
                    }
                })?,
            ),
            _ => None,
        };
        connector_config.updates = updates(config.reports_updates, config.hub_updates)
            .map_err(|message| FfiHubLinkError::Refused { message })?;
        let _entered = runtime().enter();
        let tools = agents.map(|server| server.tool_host());
        // Lab phones only for a Mac that serves agents: the hub then decides who may hold them.
        let lab = match config
            .lab_state_dir
            .as_deref()
            .filter(|_| tools.as_ref().is_some_and(|tools| tools.holds.is_some()))
        {
            Some(dir) => Some(
                lab::Lab::start(
                    dir,
                    config.lab_auto_enroll,
                    host.clone(),
                    lease.as_ref().map(|lease| lease.folder.clone()),
                    reports.clone(),
                )
                .map_err(|message| FfiHubLinkError::Refused { message })?,
            ),
            None => None,
        };
        if lab.is_some() {
            // Phones come and go without the Swift host noticing: read the inventory each check.
            connector_config.device_poll_interval = Some(lab::CHECK_INTERVAL);
        }
        // Without the folder nothing would remember a build that was cut off, and the device
        // would go to the next holder while the Mac's tools still finish it.
        if lease.is_none() && tools.as_ref().is_some_and(|tools| tools.holds.is_some()) {
            return Err(FfiHubLinkError::Refused {
                message: NO_LEASE_FOLDER.into(),
            });
        }
        // Only a device that goes away with its one hold can become a new version.
        let saver =
            saver.filter(|_| config.baseline_pin.is_some() && takes_commands(host.as_ref()));
        let saving = saving::Saving::new(config.saving, config.baseline_pool.as_deref(), saver);
        let reporter = match (config.baseline_pool, config.baseline_pin) {
            (Some(pool), Some(pin)) => {
                let pool = std::path::PathBuf::from(pool);
                let baseline =
                    Baseline::load(&pool, &pin).map_err(|message| FfiHubLinkError::Refused {
                        message: message.to_owned(),
                    })?;
                let sdk = report::android_sdk();
                let reporter = Reporter::new(pool.clone(), Some(baseline), sdk);
                Some((pool, Arc::new(Mutex::new(reporter))))
            }
            _ => None,
        };
        // Before the hub hears of any device, so that none is offered with an earlier hold's
        // changes.
        if let (Some(lease), Some(tools)) = (&lease, &tools) {
            swift::hand_over_leftovers(&lease.folder, tools, &host);
        }
        let phones = lab.as_ref().map(|lab| lab.host.clone());
        let actions = Actions(
            host,
            tools,
            lease,
            lab,
            config.watching,
            ports,
            config.start_seconds,
            reporter,
            shell,
            reports.clone(),
            maker,
            screens,
            saving,
        );
        let actions = Arc::new(actions);
        let connector = Connector::start(connector_config, actions.clone()).map_err(|error| {
            FfiHubLinkError::Refused {
                message: error.to_string(),
            }
        })?;
        reports.connect(connector.event_outbox());
        let followed = reports.clone();
        let following = tokio::spawn(async move {
            (followed.follow_remembered(&*actions, reports::Reports::LOOK_AGAIN)).await;
        });
        Ok(Arc::new(Self {
            connector: Mutex::new(Some(connector)),
            reports,
            phones,
            following: following.abort_handle(),
        }))
    }

    /// The link's state now.
    pub fn status(&self) -> FfiHubLinkStatus {
        self.lock()
            .as_ref()
            .map_or(FfiHubLinkStatus::Stopped, |connector| {
                connector.status().into()
            })
    }

    /// Asks the link to read the host's devices now and send them to the hub if they changed.
    pub fn devices_changed(&self) {
        if let Some(connector) = self.lock().as_ref() {
            connector.devices_changed();
        }
    }

    /// Reports `event` to the hub. It waits, within a bound, while the link is down; a name this
    /// version does not know is ignored. Every attempt of a cleanup may be reported: the hub hears
    /// of the few that matter. A `removed` event is not sent by itself: its `reason`, why Tether
    /// deleted the device, goes with the removal that the Mac's list shows.
    /// After [`Self::stop`] it waits for [`Self::keep_events`]. Never blocks.
    pub fn report_event(&self, event: FfiHostEvent) {
        use tether_hub_link::protocol::{HostEvent, HostEventKind, More};
        let Ok(kind) =
            serde_json::from_value::<HostEventKind>(serde_json::Value::String(event.event))
        else {
            return;
        };
        if kind == HostEventKind::Unknown {
            return;
        }
        let device = event.device.map(|id| match &self.phones {
            Some(phones) => reports::hub_name(phones, id),
            None => id,
        });
        if kind == HostEventKind::Removed {
            if let (Some(device), Some(reason)) = (device, event.reason)
                && let Some(connector) = self.lock().as_ref()
            {
                connector.device_deleted(device, reason);
            }
            return;
        }
        let more = More {
            baseline: event.baseline,
            counts: event.counts.into_iter().collect(),
            trigger: event.trigger,
            ..More::default()
        };
        self.reports.push(HostEvent {
            event: kind,
            at: (event.at).unwrap_or_else(tether_hub_link::device_events::seconds_since_1970),
            device,
            reason: event.reason,
            count: event.count,
            more: (more != More::default()).then(|| Box::new(more)),
        });
    }

    /// Takes along the events that the supervisor of the worker pool at `pool` leaves there, now
    /// and as long as the link lasts. One worker of the pool does it at a time. Never blocks.
    pub fn carry_pool_events(&self, pool: String) {
        if let Some(connector) = self.lock().as_ref() {
            let spool = tether_hub_link::spool::Spool::of_pool(std::path::Path::new(&pool));
            connector.event_outbox().carry(spool);
        }
    }

    /// Waits at most `timeout_ms` until the events reported so far were written to the hub, so
    /// that a Mac about to stop still tells it how it ended. Returns whether they all went;
    /// returns at once when the hub takes no events or the link is down.
    pub async fn flush_events(&self, timeout_ms: u32) -> bool {
        let outbox = self.lock().as_ref().map(Connector::event_outbox);
        match outbox {
            Some(outbox) => {
                on_runtime(async move {
                    outbox
                        .drained(std::time::Duration::from_millis(u64::from(timeout_ms)))
                        .await
                })
                .await
            }
            None => true,
        }
    }

    /// Keeps what the hub did not get in the Mac's private file, for the first connection after the
    /// next start: call it after [`Self::stop`] and after the last event, when the Mac quits. It
    /// takes at most `timeout_ms`; the file is written whole or not at all, whatever happens
    /// after. Returns whether it is written.
    pub async fn keep_events(&self, timeout_ms: u32) -> bool {
        let reports = self.reports.clone();
        let (done, written) = tokio::sync::oneshot::channel();
        // Not a task of the runtime, which would wait for the disk before the program ends.
        let thread = std::thread::Builder::new()
            .name("tether-hub-keep".into())
            .spawn(move || {
                let _ = done.send(reports.keep());
            });
        if thread.is_err() {
            return false;
        }
        let limit = std::time::Duration::from_millis(u64::from(timeout_ms));
        on_runtime(
            async move { matches!(tokio::time::timeout(limit, written).await, Ok(Ok(true))) },
        )
        .await
    }

    /// Closes the link and every circuit, and returns once they are closed. The hub shows this Mac
    /// as not connected at once. Calling it again does nothing.
    pub async fn stop(&self) {
        self.following.abort();
        let connector = self.lock().take();
        if let Some(connector) = connector {
            on_runtime(connector.stop()).await;
        }
    }
}

impl FfiHubLink {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Connector>> {
        self.connector
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc;

    use super::*;

    struct Recorder {
        statuses: mpsc::UnboundedSender<FfiHubLinkStatus>,
        refuses: bool,
        agents_only: bool,
        single_use: bool,
        members: std::sync::Mutex<Vec<Option<FfiFleetMember>>>,
        admissions: std::sync::Mutex<Vec<(Option<u32>, Option<u32>)>>,
    }

    impl Recorder {
        fn new(statuses: mpsc::UnboundedSender<FfiHubLinkStatus>, refuses: bool) -> Self {
            Self {
                statuses,
                refuses,
                agents_only: false,
                single_use: false,
                members: std::sync::Mutex::new(Vec::new()),
                admissions: std::sync::Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl FfiHubLinkHost for Recorder {
        async fn rescan(&self) {}

        async fn runtimes(&self) -> Option<FfiRuntimeInventory> {
            None
        }

        async fn agent_access(&self, _: String, _: String, _: FfiAgentRequest) -> FfiAgentAccess {
            FfiAgentAccess::Refused {
                message: "Not enabled.".into(),
            }
        }

        async fn begin_agent_start(
            &self,
            _: String,
            _: String,
        ) -> crate::device_holds::FfiStartAnswer {
            crate::device_holds::FfiStartAnswer::Refused {
                sentence: "Not enabled.".into(),
            }
        }

        async fn agent_start_refusal(&self, _: String, _: String, _: bool) -> Option<String> {
            None
        }

        async fn end_agent_start(&self, _: String, _: String) {}

        async fn release_agent(&self, _: String, _: String) {}

        async fn restore_after_hold(&self, _: String, _: String, _: Arc<FfiHoldRestore>) -> bool {
            false
        }

        async fn restore_leftover(&self, _: String, _: Arc<FfiHoldRestore>) {}

        async fn device_settled(&self, _: String) -> bool {
            true
        }

        async fn flow_video(
            &self,
            _: String,
            _: String,
            _: FfiFlowVideoRequest,
        ) -> FfiFlowVideoResult {
            FfiFlowVideoResult::Unavailable
        }

        async fn flow_network(
            &self,
            _: String,
            _: String,
            _: FfiFlowNetworkRequest,
        ) -> Option<FfiFlowNetworkState> {
            None
        }

        async fn start_pairing(
            &self,
            requester: String,
            member: Option<FfiFleetMember>,
        ) -> Result<String, FfiHubLinkError> {
            self.members.lock().unwrap().push(member);
            if self.refuses {
                Err(FfiHubLinkError::Refused {
                    message: format!("Not now, {requester}."),
                })
            } else {
                Ok("123456".into())
            }
        }

        async fn capacity(&self) -> Option<crate::capacity::FfiMacCapacity> {
            None
        }

        async fn devices(&self) -> Vec<FfiHubDevice> {
            vec![FfiHubDevice {
                id: "00000000-0000-0000-0000-00000000A001".into(),
                name: "Test iPhone ".to_owned() + &"x".repeat(300),
                kind: "simulator".into(),
                platform: "iOS".into(),
                os_version: Some("26.3".into()),
                worker_image: None,
                service_tier: None,
                capabilities: (1 << 4) | (1 << 11),
                state: "booted".into(),
                session: Some(FfiHubSession {
                    id: "hold-1".into(),
                    installation: None,
                    installation_event: None,
                    holder: FfiHubHolder::Member {
                        member: FfiFleetMember {
                            id: "m_1".into(),
                            name: "Test team".into(),
                        },
                    },
                    since: 1_800_000_000,
                    waiting_until: Some(1_800_000_300),
                }),
                start: Some(FfiHubStartWait {
                    reason: "another_starting".into(),
                    until: 1_800_000_060,
                }),
                model: Some("iPhone 17 Pro".into()),
                unavailable_reason: None,
                tags: vec!["ci".into()],
                facts: FfiDeviceFacts {
                    device_type: Some("com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro".into()),
                    form: Some("phone".into()),
                    architectures: vec!["arm64".into()],
                    metal: true,
                    ..Default::default()
                },
            }]
        }

        async fn session_grace(&self, _: u64) {}
        async fn disconnect_grace(&self, _: u64) {}

        async fn members(&self, _: Vec<String>, _: Vec<String>, _: bool) {}
        async fn confirmed_sessions(&self, _: Vec<FfiConfirmedSession>) {}
        fn asks_about_unwanted_devices(&self) -> bool {
            false
        }
        async fn unwanted_devices(&self, _: Vec<String>) {}

        fn agents_only(&self) -> bool {
            self.agents_only
        }

        fn single_use(&self) -> bool {
            self.single_use
        }

        fn manages_devices(&self) -> bool {
            false
        }

        async fn admission(&self, load_limit: Option<u32>, agent_devices: Option<u32>) {
            self.admissions
                .lock()
                .unwrap()
                .push((load_limit, agent_devices));
        }

        async fn end_session(
            &self,
            member_id: String,
            _: String,
            _: Option<String>,
            _: bool,
        ) -> Option<String> {
            (member_id != "m_1").then(|| "That session is not yours to end.".to_owned())
        }

        async fn transfer_session(
            &self,
            _: String,
            _: String,
            _: String,
            _: String,
            _: String,
        ) -> Option<String> {
            None
        }

        fn screen_previews(&self) -> bool {
            false
        }

        async fn screen_preview(&self, _: String) -> Option<Vec<u8>> {
            None
        }

        fn status_changed(&self, status: FfiHubLinkStatus) {
            let _ = self.statuses.send(status);
        }
    }

    async fn next_status(
        heard: &mut mpsc::UnboundedReceiver<FfiHubLinkStatus>,
    ) -> FfiHubLinkStatus {
        tokio::time::timeout(Duration::from_secs(10), heard.recv())
            .await
            .expect("a status in time")
            .expect("the link reports")
    }

    fn config(hub: &str) -> FfiHubLinkConfig {
        FfiHubLinkConfig {
            hub: hub.into(),
            token: "thub_host_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into(),
            page_port: 48632,
            sessions: true,
            lease_folder: None,
            lease_files: false,
            lease_adb: false,
            lease_port_list: None,
            sandbox_port_list: None,
            keep_free_disk: None,
            lab_state_dir: None,
            lab_auto_enroll: false,
            service_tiers: Vec::new(),
            watching: true,
            start_seconds: 360,
            component_installs: None,
            accept_android_licenses: false,
            component_state_dir: None,
            reports_updates: false,
            hub_updates: false,
            baseline_pool: None,
            baseline_pin: None,
            saving: None,
            creation: None,
            memory_folder: None,
            settings: Vec::new(),
            android_tiers: false,
        }
    }

    #[test]
    fn only_a_disposable_worker_offers_commands_and_egress() {
        let mut config = config("https://fleet.example.com");
        config.lease_folder = Some("/Users/someone/leases".into());
        config.lease_files = true;
        for (agents_only, single_use) in
            [(true, true), (true, false), (false, true), (false, false)]
        {
            let (statuses, _) = mpsc::unbounded_channel();
            let mut mac = Recorder::new(statuses, false);
            (mac.agents_only, mac.single_use) = (agents_only, single_use);
            let disposable = takes_commands(&mac);
            let offered = |config, ports| {
                lease(config, ports, disposable, false, disposable)
                    .unwrap()
                    .features
            };
            assert!(offered(&config, false).contains(&Feature::Files));
            assert_eq!(
                offered(&config, false).contains(&Feature::Commands),
                agents_only && single_use
            );
            // Egress is a port rule too, so the owner's yes to ports is needed for it.
            assert!(!offered(&config, false).contains(&Feature::Egress));
            assert_eq!(
                offered(&config, true).contains(&Feature::Egress),
                agents_only && single_use
            );
            // And one who names single ports does not mean all web traffic.
            let named = FfiHubLinkConfig {
                lease_port_list: Some("8081".into()),
                ..config.clone()
            };
            assert!(offered(&named, true).contains(&Feature::Ports));
            assert!(!offered(&named, true).contains(&Feature::Egress));
        }
    }

    #[test]
    fn adb_is_offered_by_a_worker_that_deletes_its_device_alone() {
        let mut asked = config("https://fleet.example.com");
        asked.lease_folder = Some("/Users/someone/state/Lease Files".into());
        // `disposable` is also what gives the link its way to the shell.
        let offers = |config: &FfiHubLinkConfig, disposable| {
            let lease = lease(config, true, disposable, false, disposable).unwrap();
            lease.features.contains(&Feature::Adb)
        };
        assert!(!offers(&asked, true));
        asked.lease_adb = true;
        assert!(offers(&asked, true));
        assert!(!offers(&asked, false));
    }

    #[test]
    fn a_sandbox_without_ports_lets_none_through() {
        assert_eq!(sandbox_ports(None), Ok(None));
        let none = sandbox_ports(Some("")).unwrap().unwrap();
        assert_eq!(none.to_string(), "none");
        let named = sandbox_ports(Some("8081,3000-3010")).unwrap().unwrap();
        assert!(named.contains(3005) && !named.contains(3011));
        assert!(allows_metro(false, None));
        assert!(!allows_metro(false, Some(&none)));
        assert!(allows_metro(false, Some(&named)));
        assert!(!allows_metro(true, Some(&named)));
        assert!(!allows_metro(
            false,
            Some(&PortList::parse("3000-3010").unwrap())
        ));
        assert!(sandbox_ports(Some("80")).is_err());
    }

    #[test]
    fn component_installs_are_off_unless_named() {
        // Only the choices that create nothing: another one writes Tether's record.
        for off in [None, Some("off")] {
            if let Some(options) =
                components(off, true, Some("/Users/someone/state"), None).unwrap()
            {
                assert_eq!(options.policy, tether_components::Policy::Off);
                assert!(!options.accept_android_licences);
                assert!(options.tools.ps.is_none() && options.tools.sdk_root.is_none());
            }
        }
        assert!(components(Some("everyone"), false, None, None).is_err());
    }

    #[test]
    fn a_hub_may_ask_for_an_update_only_where_the_owner_allows_it() {
        assert!(updates(false, false).unwrap().is_none());
        assert!(updates(false, true).is_err());
        if let Some(options) = updates(true, false).unwrap() {
            assert!(!options.allowed);
        }
    }

    #[test]
    fn refuses_an_address_the_link_cannot_use() {
        let (statuses, _) = mpsc::unbounded_channel();
        let host = Arc::new(Recorder::new(statuses, false));
        let error = FfiHubLink::start(
            config("http://fleet.example.com"),
            host.clone(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .err()
        .expect("plain HTTP off this Mac is refused");
        assert!(error.to_string().contains("https"), "{error}");
        let mut empty = config("https://fleet.example.com");
        empty.token = " ".into();
        assert!(FfiHubLink::start(empty, host, None, None, None, None, None, None, None).is_err());
    }

    #[test]
    fn stopping_before_welcome_still_reports_the_initial_and_terminal_status_once() {
        // Keep the listener open without ever replying to the handshake.
        // Closing immediately can happen before any worker polls the dial.
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (statuses, mut heard) = mpsc::unbounded_channel();
        let link = FfiHubLink::start(
            config(&format!("http://{}", socket.local_addr().unwrap())),
            Arc::new(Recorder::new(statuses, false)),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        runtime().block_on(async {
            link.stop().await;
            link.stop().await;
        });
        assert_eq!(heard.try_recv().unwrap(), FfiHubLinkStatus::Connecting);
        assert_eq!(heard.try_recv().unwrap(), FfiHubLinkStatus::Stopped);
        assert!(matches!(
            heard.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        ));
    }

    #[test]
    fn reports_each_status_until_it_is_stopped() {
        // A port nothing listens on: the link fails, says why and waits to try again.
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        let (statuses, mut heard) = mpsc::unbounded_channel();
        let link = FfiHubLink::start(
            config(&format!("http://127.0.0.1:{port}")),
            Arc::new(Recorder::new(statuses, false)),
            Some(FfiLoadWatch::start()),
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        runtime().block_on(async {
            assert_eq!(next_status(&mut heard).await, FfiHubLinkStatus::Connecting);
            match next_status(&mut heard).await {
                FfiHubLinkStatus::Disconnected { reason, retry_in } => {
                    assert!(!reason.is_empty());
                    assert!(retry_in > Duration::ZERO);
                }
                other => panic!("expected a dropped link, not {other:?}"),
            }
            link.stop().await;
            link.stop().await;
            assert_eq!(link.status(), FfiHubLinkStatus::Stopped);
            let mut last = None;
            while let Ok(Some(status)) =
                tokio::time::timeout(Duration::from_secs(2), heard.recv()).await
            {
                last = Some(status);
            }
            assert_eq!(last, Some(FfiHubLinkStatus::Stopped));
        });
    }

    #[test]
    fn traits_are_what_the_host_read_and_nothing_else() {
        let device = |kind: &str, platform: &str, model: Option<&str>, facts| FfiHubDevice {
            id: "a".into(),
            name: "Test device".into(),
            kind: kind.into(),
            platform: platform.into(),
            os_version: None,
            service_tier: None,
            worker_image: None,
            capabilities: 0,
            state: "booted".into(),
            session: None,
            start: None,
            model: model.map(str::to_owned),
            unavailable_reason: None,
            tags: Vec::new(),
            facts,
        };
        let facts = |device_type: &str| FfiDeviceFacts {
            device_type: Some(device_type.into()),
            ..Default::default()
        };
        let simulator = super::traits_of(
            &device(
                "simulator",
                "iOS",
                Some("iPhone 17 Pro"),
                FfiDeviceFacts {
                    metal: true,
                    architectures: vec!["arm64".into()],
                    form: Some("phone".into()),
                    ..facts("com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro")
                },
            ),
            false,
        );
        assert_eq!(
            serde_json::to_value(simulator).unwrap(),
            serde_json::json!({"abi":["arm64"],"gpu":"hardware","form":"phone",
                "model_key":"apple/iphone-17-pro","retention":"kept"})
        );
        // An emulator that is off: no renderer, so no word about its graphics.
        let mut off = device("emulator", "android", Some("Pixel 9"), facts("pixel_9"));
        let traits = super::traits_of(&off, true);
        assert_eq!(traits.model_key.as_deref(), Some("google/pixel-9"));
        assert_eq!(traits.retention.as_deref(), Some("discarded"));
        assert!(traits.gpu.is_none() && traits.form.is_none() && traits.abi.is_empty());
        off.facts.renderer = Some("Mesa, llvmpipe (LLVM 17), OpenGL ES 3.2".into());
        assert_eq!(
            super::traits_of(&off, true).gpu.as_deref(),
            Some("software")
        );
        // A real phone gets the key of the same model as a simulator, and its graphics,
        // architecture and form were not read.
        let phone = device("physical", "iOS", Some("iPhone 17 Pro"), Default::default());
        assert_eq!(
            super::traits_of(&phone, false),
            super::DeviceTraits {
                model_key: Some("apple/iphone-17-pro".into()),
                retention: Some("kept".into()),
                ..Default::default()
            }
        );
        let unnamed = device("physical", "iOS", Some("iPhone18,1"), Default::default());
        assert_eq!(super::traits_of(&unnamed, false).model_key, None);
    }

    #[test]
    fn one_architecture_is_named_as_a_capability() {
        use tether_hub_link::device_filter::{ARM64_ONLY, DeviceCapabilities};
        // The capability follows the measured architectures and nothing else.
        for (kind, abi, only) in [
            ("emulator", &["arm64-v8a"][..], true),
            ("emulator", &["arm64-v8a", "armeabi-v7a", "armeabi"], true),
            ("emulator", &["arm64-v8a", "x86_64"], false),
            ("emulator", &["x86_64"], false),
            ("emulator", &[], false),
            ("simulator", &["arm64"], false),
        ] {
            let traits = super::DeviceTraits {
                abi: abi.iter().map(|&name| name.to_owned()).collect(),
                ..Default::default()
            };
            let known = super::with_abi(DeviceCapabilities::default(), kind, &traits);
            assert_eq!(known.contains(ARM64_ONLY), only, "{kind} {abi:?}");
        }
    }

    #[test]
    fn passes_pairing_and_devices_through() {
        let (statuses, _) = mpsc::unbounded_channel();
        let recorder = Arc::new(Recorder::new(statuses.clone(), false));
        let actions = Actions(
            recorder.clone(),
            None,
            None,
            None,
            true,
            None,
            360,
            None,
            None,
            Arc::default(),
            None,
            None,
            None,
        );
        let refusing = Actions(
            Arc::new(Recorder::new(statuses, true)),
            None,
            None,
            None,
            true,
            None,
            360,
            None,
            None,
            Arc::default(),
            None,
            None,
            None,
        );
        runtime().block_on(async {
            assert_eq!(
                actions
                    .start_pairing(
                        "Test team (Chrome on Mac)",
                        Some(MemberRef {
                            id: "m_1".into(),
                            name: "Test team".into()
                        })
                    )
                    .await,
                Ok("123456".to_owned())
            );
            assert_eq!(
                *recorder.members.lock().unwrap(),
                [Some(FfiFleetMember {
                    id: "m_1".into(),
                    name: "Test team".into()
                })]
            );
            assert_eq!(
                refusing.start_pairing("Test team", None).await,
                Err("Not now, Test team.".to_owned())
            );
            let devices = tether_hub_link::protocol::bounded_inventory(
                actions.devices().await,
                actions.single_use(),
            );
            assert_eq!(devices.len(), 1);
            assert_eq!(devices[0].os_version.as_deref(), Some("26.3"));
            assert!(devices[0].capabilities.contains("ui_tree"));
            assert!(devices[0].capabilities.contains("logs"));
            assert!(!devices[0].capabilities.contains("rotation"));
            assert_eq!(devices[0].tags, ["ci"]);
            // A session goes to the hub with its state named.
            let session = devices[0].session.as_ref().unwrap();
            assert_eq!(
                (session.state.as_str(), session.holder.as_str()),
                (SESSION_WAITING, HOLDER_MEMBER)
            );
            assert_eq!(session.until, Some(1_800_000_300));
            // Long names are cut to what the hub keeps.
            assert_eq!(
                devices[0].name.chars().count(),
                tether_hub_link::protocol::MAX_FIELD_CHARS
            );
            // A device waiting to start says why and until when.
            assert_eq!(
                devices[0].start,
                Some(StartSummary {
                    reason: "another_starting".into(),
                    until: 1_800_000_060
                })
            );
            // The fleet's limits and a member's end pass through.
            actions
                .admission(FleetAdmission {
                    load_limit_percent: None,
                    agent_devices: Some(2),
                })
                .await;
            assert_eq!(*recorder.admissions.lock().unwrap(), [(None, Some(2))]);
            assert_eq!(
                actions
                    .end_session("m_1", "00000000-0000-0000-0000-00000000A001")
                    .await,
                Ok(())
            );
            assert_eq!(
                actions
                    .end_session("m_2", "00000000-0000-0000-0000-00000000A001")
                    .await,
                Err("That session is not yours to end.".to_owned())
            );
        });
    }
}

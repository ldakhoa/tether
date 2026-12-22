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
use tether_hub_link::baseline::Baseline;
use tether_hub_link::baseline::report::{self, Report, Reporter};
use tether_hub_link::connector::FleetAdmission;
use tether_hub_link::lease::Feature;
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

mod agent;
mod lab;
#[cfg(test)]
mod lab_path_tests;
mod lease_files;
mod ports;

pub use ports::{FfiDevicePorts, FfiLoopbackSocket};

/// Adds what the Mac itself knows of an emulator's processor. A device on a cable says nothing,
/// and neither does an emulator on an Intel Mac, whose image may translate ARM code.
fn with_abi(
    mut capabilities: tether_hub_link::device_filter::DeviceCapabilities,
    kind: &str,
) -> tether_hub_link::device_filter::DeviceCapabilities {
    if cfg!(target_arch = "aarch64") && kind == "emulator" {
        capabilities.insert(tether_hub_link::device_filter::ARM64_ONLY);
    }
    capabilities
}

// Keep transport names independent of the native option-set bit order. A
// provider feature absent from this table is never inferred from the OS.
fn device_capabilities(mask: u32) -> tether_hub_link::device_filter::DeviceCapabilities {
    use tether_core::model::Capabilities as C;
    let supported = C(mask);
    [
        (C::DISPLAY, "display"),
        (C::TOUCH, "touch"),
        (C::KEYBOARD, "keyboard"),
        (C::HARDWARE_BUTTONS, "hardware_buttons"),
        (C::UI_TREE, "ui_tree"),
        (C::APPS, "apps"),
        (C::OPEN_URL, "open_url"),
        (C::MULTI_TOUCH, "multi_touch"),
        (C::SYSTEM_ACTIONS, "system_actions"),
        (C::APP_DATA, "app_data"),
        (C::DIAGNOSTIC_REPORTS, "diagnostic_reports"),
        (C::LOGS, "logs"),
        (C::ROTATION, "rotation"),
        (C::SETTINGS, "settings"),
        (C::LOCATION, "location"),
        (C::FOLDABLE, "foldable"),
        (C::DIGITAL_CROWN, "digital_crown"),
        (C::ACTION_BUTTON, "action_button"),
        (C::EMULATOR_EVENTS, "emulator_events"),
    ]
    .into_iter()
    .filter(|(bit, _)| supported.contains(*bit))
    .map(|(_, name)| name.to_string())
    .collect::<Vec<_>>()
    .into()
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
    /// The private worker pool of a disposable worker started from a baseline, whose baselines
    /// it reports to the hub.
    #[uniffi(default = None)]
    pub baseline_pool: Option<String>,
    /// The baseline the worker's device was made from, `name@version#digest`.
    #[uniffi(default = None)]
    pub baseline_pin: Option<String>,
}

/// What the hub may have this Mac install. A Mac that allows nothing still says so to the hub,
/// and then nothing is created, looked for or run.
fn components(
    installs: Option<&str>,
    accept_android_licences: bool,
    state: Option<&str>,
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
        note_place(&folder, std::path::Path::new(state), None)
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

    /// Whether the device sessions are done with `device`: nobody holds it and the cleanup of
    /// its last hold finished. A lab phone is cleaned only after that.
    async fn device_settled(&self, device: String) -> bool;

    async fn flow_video(
        &self,
        device: String,
        owner: String,
        request: FfiFlowVideoRequest,
    ) -> FfiFlowVideoResult;

    /// The hub keeps this grace period, in seconds, for device sessions on every Mac of the
    /// fleet. Called after each welcome from a hub that shows sessions, when
    /// [`FfiHubLinkConfig::sessions`] is on.
    async fn session_grace(&self, seconds: u64);
    async fn disconnect_grace(&self, seconds: u64);

    /// The ids of every member of the fleet now: end the sessions of members not among them.
    /// Called in order, one at a time, when [`FfiHubLinkConfig::sessions`] is on.
    async fn members(&self, ids: Vec<String>, administrators: Vec<String>, confirm: bool);
    async fn confirmed_sessions(&self, sessions: Vec<FfiConfirmedSession>);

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

/// Where this Mac keeps track of its holds, and what its owner turned on beside them.
fn lease(config: &FfiHubLinkConfig, ports: bool) -> Option<LeaseConfig> {
    let files = config.lease_files.then_some(Feature::Files);
    let ports = ports.then_some(Feature::Ports);
    Some(LeaseConfig {
        folder: config.lease_folder.as_ref()?.into(),
        features: files.into_iter().chain(ports).collect(),
    })
}

struct Actions(
    Arc<dyn FfiHubLinkHost>,
    Option<Arc<tether_core::tools::ToolHost>>,
    Option<LeaseConfig>,
    /// The enrolled lab phones, with `--lab-devices`.
    Option<Arc<lab::Lab>>,
    /// Whether anyone may watch this Mac's devices live.
    bool,
    /// How agents reach the ports of their devices, with `--fleet-agent-ports`.
    Option<Arc<dyn FfiDevicePorts>>,
    /// The longest one start may take, in seconds.
    u64,
    /// The baselines of a disposable worker's pool.
    Option<Arc<Mutex<Reporter>>>,
);

#[async_trait]
impl HostActions for Actions {
    fn link_status_changed(&self, status: LinkStatus) {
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

    async fn baselines(&self) -> Option<(Report, Vec<tether_hub_link::protocol::HostEvent>)> {
        let reporter = self.7.clone()?;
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

    fn reports_runtimes(&self) -> bool {
        true
    }

    fn agents_only(&self) -> bool {
        self.0.agents_only()
    }

    fn single_use(&self) -> bool {
        self.0.single_use()
    }

    fn allows_agents(&self) -> bool {
        self.1.as_ref().is_some_and(|tools| tools.holds.is_some())
    }

    fn lease(&self) -> Option<LeaseConfig> {
        self.2.clone()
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
        agent::open(
            self.0.clone(),
            self.1.clone()?,
            device,
            size,
            self.3.as_ref().map(|lab| lab.host.clone()),
            self.4,
            self.5.clone(),
            self.6,
        )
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
        let rows = self
            .0
            .devices()
            .await
            .into_iter()
            // Keep opaque IDs intact until the connector can check all rows.
            .map(|device| DeviceSummary {
                id: device.id,
                name: device.name,
                capabilities: with_abi(device_capabilities(device.capabilities), &device.kind),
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
}

#[uniffi::export]
impl FfiHubLink {
    /// Checks the configuration and starts the link. `host` hears every status change, starting
    /// with `Connecting`, until `Stopped`. With `load`, the link reports that watch's readings,
    /// the ones the Mac's device sessions decide with; without one it reads the load itself. With
    /// `ports`, an agent may open port rules on the device it holds (`--fleet-agent-ports`).
    #[uniffi::constructor]
    pub fn start(
        config: FfiHubLinkConfig,
        host: Arc<dyn FfiHubLinkHost>,
        load: Option<Arc<FfiLoadWatch>>,
        agents: Option<Arc<crate::server::FfiAgentServer>>,
        ports: Option<Arc<dyn FfiDevicePorts>>,
    ) -> Result<Arc<Self>, FfiHubLinkError> {
        let lease = lease(&config, ports.is_some());
        let page = SocketAddr::from((Ipv4Addr::LOCALHOST, config.page_port));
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
        )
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
                lab::Lab::start(dir, config.lab_auto_enroll, host.clone())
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
        let reporter = match (config.baseline_pool, config.baseline_pin) {
            (Some(pool), Some(pin)) => {
                let pool = std::path::PathBuf::from(pool);
                let baseline =
                    Baseline::load(&pool, &pin).map_err(|message| FfiHubLinkError::Refused {
                        message: message.to_owned(),
                    })?;
                let sdk = report::android_sdk();
                Some(Arc::new(Mutex::new(Reporter::new(
                    pool,
                    Some(baseline),
                    sdk,
                ))))
            }
            _ => None,
        };
        let actions = Actions(
            host,
            tools,
            lease,
            lab,
            config.watching,
            ports,
            config.start_seconds,
            reporter,
        );
        let connector = Connector::start(connector_config, Arc::new(actions)).map_err(|error| {
            FfiHubLinkError::Refused {
                message: error.to_string(),
            }
        })?;
        Ok(Arc::new(Self {
            connector: Mutex::new(Some(connector)),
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

    /// Reports an event to the hub, such as `warmed` or `cleanup_unconfirmed` (the snake-case
    /// names of `HostEventKind`), about device `device`, with a short code `reason` and a number
    /// `count`, at `at` in seconds since 1970 or now. It waits, within a bound, while the link is
    /// down; a name this version does not know is ignored. Never blocks.
    pub fn report_event(
        &self,
        event: String,
        device: Option<String>,
        reason: Option<String>,
        count: Option<u32>,
        at: Option<i64>,
    ) {
        let Ok(kind) = serde_json::from_value::<tether_hub_link::protocol::HostEventKind>(
            serde_json::Value::String(event),
        ) else {
            return;
        };
        if kind == tether_hub_link::protocol::HostEventKind::Unknown {
            return;
        }
        let at = at.unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| {
                    i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
                })
        });
        if let Some(connector) = self.lock().as_ref() {
            connector.report_event(tether_hub_link::protocol::HostEvent {
                event: kind,
                at,
                device,
                reason,
                count,
            });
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

    /// Closes the link and every circuit, and returns once they are closed. The hub shows this Mac
    /// as not connected at once. Calling it again does nothing.
    pub async fn stop(&self) {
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
        members: std::sync::Mutex<Vec<Option<FfiFleetMember>>>,
        admissions: std::sync::Mutex<Vec<(Option<u32>, Option<u32>)>>,
    }

    impl Recorder {
        fn new(statuses: mpsc::UnboundedSender<FfiHubLinkStatus>, refuses: bool) -> Self {
            Self {
                statuses,
                refuses,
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
            }]
        }

        async fn session_grace(&self, _: u64) {}
        async fn disconnect_grace(&self, _: u64) {}

        async fn members(&self, _: Vec<String>, _: Vec<String>, _: bool) {}
        async fn confirmed_sessions(&self, _: Vec<FfiConfirmedSession>) {}

        fn agents_only(&self) -> bool {
            false
        }

        fn single_use(&self) -> bool {
            false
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
            lab_state_dir: None,
            lab_auto_enroll: false,
            service_tiers: Vec::new(),
            watching: true,
            start_seconds: 360,
            component_installs: None,
            accept_android_licenses: false,
            component_state_dir: None,
            baseline_pool: None,
            baseline_pin: None,
        }
    }

    #[test]
    fn component_installs_are_off_unless_named() {
        // Only the choices that create nothing: another one writes Tether's record.
        for off in [None, Some("off")] {
            if let Some(options) = components(off, true, Some("/Users/someone/state")).unwrap() {
                assert_eq!(options.policy, tether_components::Policy::Off);
                assert!(!options.accept_android_licences);
                assert!(options.tools.ps.is_none() && options.tools.sdk_root.is_none());
            }
        }
        assert!(components(Some("everyone"), false, None).is_err());
    }

    #[test]
    fn reads_a_hub_address_as_the_link_does() {
        assert_eq!(
            hub_origin("https://fleet.example.com/".into()),
            Ok("https://fleet.example.com".into())
        );
        assert_eq!(
            hub_origin("http://127.0.0.1:8080".into()),
            Ok("http://127.0.0.1:8080".into())
        );
        assert!(hub_origin("http://fleet.example.com".into()).is_err());
        assert!(hub_origin("fleet.example.com".into()).is_err());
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
        )
        .err()
        .expect("plain HTTP off this Mac is refused");
        assert!(error.to_string().contains("https"), "{error}");
        let mut empty = config("https://fleet.example.com");
        empty.token = " ".into();
        assert!(FfiHubLink::start(empty, host, None, None, None).is_err());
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
    fn native_inventory_features_match_the_public_vocabulary() {
        use tether_hub_link::device_filter::{ARM64_ONLY, DEVICE_CAPABILITIES, DeviceCapabilities};
        assert_eq!(
            super::with_abi(DeviceCapabilities::default(), "emulator").contains(ARM64_ONLY),
            cfg!(target_arch = "aarch64")
        );
        assert!(!super::with_abi(DeviceCapabilities::default(), "simulator").contains(ARM64_ONLY));
        assert!(device_capabilities(0).is_empty());
        assert!(device_capabilities(1 << 31).is_empty());
        let flags = DEVICE_CAPABILITIES
            .iter()
            .filter(|&&name| name != ARM64_ONLY);
        for (bit, &name) in flags.enumerate() {
            assert_eq!(
                device_capabilities(1 << bit),
                DeviceCapabilities::from(vec![name.to_owned()])
            );
        }
    }

    #[test]
    fn passes_pairing_and_devices_through() {
        let (statuses, _) = mpsc::unbounded_channel();
        let recorder = Arc::new(Recorder::new(statuses.clone(), false));
        let actions = Actions(recorder.clone(), None, None, None, true, None, 360, None);
        let refusing = Actions(
            Arc::new(Recorder::new(statuses, true)),
            None,
            None,
            None,
            true,
            None,
            360,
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

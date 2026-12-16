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
use tether_hub_link::connector::FleetAdmission;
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
}

/// A device waiting for its turn to start on this Mac.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiHubStartWait {
    /// `another_starting` (another device is starting on this Mac) or `low_memory` (the Mac is
    /// critically short of memory).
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
    Refused { message: String },
    Load,
    AnotherStarting,
    LowMemory,
    Capacity,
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
    /// the pairing is then a person of its own.
    async fn start_pairing(
        &self,
        requester: String,
        member: Option<FfiFleetMember>,
    ) -> Result<String, FfiHubLinkError>;

    /// The devices now.
    async fn devices(&self) -> Vec<FfiHubDevice>;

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

    async fn end_agent_start(&self, device: String, owner: String);

    async fn release_agent(&self, device: String, owner: String);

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

    /// The link's state changed. Called on a Rust thread, in order; must return quickly.
    fn status_changed(&self, status: FfiHubLinkStatus);
}

struct Actions(
    Arc<dyn FfiHubLinkHost>,
    Option<Arc<tether_core::tools::ToolHost>>,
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

    fn agent(
        &self,
        device: String,
        size: tether_hub_link::watch::FrameSize,
    ) -> Option<Arc<dyn tether_hub_link::agent::DeviceAgent>> {
        agent::open(self.0.clone(), self.1.clone()?, device, size)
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

    async fn devices(&self) -> Vec<DeviceSummary> {
        self.0
            .devices()
            .await
            .into_iter()
            // Keep opaque IDs intact until the connector can check all rows.
            .map(|device| DeviceSummary {
                id: device.id,
                name: device.name,
                kind: device.kind,
                platform: device.platform,
                os_version: device.os_version,
                service_tier: device.service_tier,
                capabilities: device_capabilities(device.capabilities),
                state: device.state,
                session: device.session.map(SessionSummary::from),
                start: device.start.map(|start| StartSummary {
                    reason: start.reason,
                    until: start.until,
                }),
                model: device.model,
                unavailable_reason: device.unavailable_reason,
            })
            .collect()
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
    /// the ones the Mac's device sessions decide with; without one it reads the load itself.
    #[uniffi::constructor]
    pub fn start(
        config: FfiHubLinkConfig,
        host: Arc<dyn FfiHubLinkHost>,
        load: Option<Arc<FfiLoadWatch>>,
        agents: Option<Arc<crate::server::FfiAgentServer>>,
    ) -> Result<Arc<Self>, FfiHubLinkError> {
        let page = SocketAddr::from((Ipv4Addr::LOCALHOST, config.page_port));
        let mut connector_config = ConnectorConfig::new(config.hub, config.token, page);
        // The core and the programs around it share one version.
        connector_config.tether_version = env!("CARGO_PKG_VERSION").into();
        // Swift reports device changes as they happen (`devices_changed`).
        connector_config.device_poll_interval = None;
        connector_config.sessions = config.sessions;
        connector_config.load_watch = load.map(|load| load.watch.clone());
        let _entered = runtime().enter();
        let actions = Actions(host, agents.map(|server| server.tool_host()));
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

        async fn end_agent_start(&self, _: String, _: String) {}

        async fn release_agent(&self, _: String, _: String) {}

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

        async fn devices(&self) -> Vec<FfiHubDevice> {
            vec![FfiHubDevice {
                id: "00000000-0000-0000-0000-00000000A001".into(),
                name: "Test iPhone ".to_owned() + &"x".repeat(300),
                kind: "simulator".into(),
                platform: "iOS".into(),
                os_version: Some("26.3".into()),
                service_tier: None,
                capabilities: (1 << 4) | (1 << 11),
                state: "booted".into(),
                session: Some(FfiHubSession {
                    id: "hold-1".into(),
                    installation: None,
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
        }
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
        let error = FfiHubLink::start(config("http://fleet.example.com"), host.clone(), None, None)
            .err()
            .expect("plain HTTP off this Mac is refused");
        assert!(error.to_string().contains("https"), "{error}");
        let mut empty = config("https://fleet.example.com");
        empty.token = " ".into();
        assert!(FfiHubLink::start(empty, host, None, None).is_err());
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
        use tether_hub_link::device_filter::{DEVICE_CAPABILITIES, DeviceCapabilities};
        assert!(device_capabilities(0).is_empty());
        assert!(device_capabilities(1 << 31).is_empty());
        for (bit, &name) in DEVICE_CAPABILITIES.iter().enumerate() {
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
        let actions = Actions(recorder.clone(), None);
        let refusing = Actions(Arc::new(Recorder::new(statuses, true)), None);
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

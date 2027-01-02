//! What a running hub knows: the fleet from the state folder, the Macs connected now, the
//! circuits waiting to be claimed, and members' sessions.
//!
//! Wrong tokens and invite secrets are not counted against the address they come from: the hub
//! sits behind a reverse proxy, so every member and Mac shares that proxy's address, and a limit
//! there would let anyone lock the whole fleet out. The secrets are 256 random bits, which is
//! what keeps guessing out.
//!
//! Locks here are plain mutexes held for a few lines and never across an `await`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use hyper::upgrade::Upgraded;
use hyper_util::rt::TokioIo;
use tether_components::Platform;
use tether_hub_link::admission;
use tether_hub_link::capacity::{MacCapacity, StartLimit};
use tether_hub_link::device_filter::DeviceFilter;
use tether_hub_link::protocol::{
    CIRCUIT_CLAIM_TIMEOUT, DeviceSummary, HOLDER_AGENT, HOLDER_MEMBER, HubMessage, LOAD_INTERVAL,
    LoadReport, MemberRef, WorkerBackend, WorkerPreparation,
};
use tether_hub_link::refusal::Code;
use tether_service::environment::REQUIRE_DEVICE_POOLS;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::WebSocketStream;
use tokio_util::sync::CancellationToken;

use crate::ConnectionPermit;
use crate::history::{History, Reading};
use crate::journal::Event;
use crate::operations::host_events::DeletionScope;
use crate::origin::OriginPolicy;
use crate::secrets;
use crate::store::{Fingerprint, Fleet, HostRecord, SessionRecord, StateDir};
use crate::webpage::WebPage;

use viewer::Viewer;

/// The hub's side of a circuit's WebSocket.
pub type CircuitSocket = WebSocketStream<TokioIo<Upgraded>>;

/// A claimed circuit, with the permit of the Mac's connection it came in on, which the circuit
/// holds for as long as it is used.
pub struct Circuit {
    pub socket: CircuitSocket,
    pub permit: Option<ConnectionPermit>,
}

/// How long after a hold ends its holder may still file a recording under it, in seconds.
const HOLD_REMEMBERED: i64 = 60 * 60;

/// Who holds each of `devices`, where a member does and the Mac names the session.
fn member_holds(devices: &[DeviceSummary]) -> impl Iterator<Item = (&str, &str)> {
    use tether_hub_link::protocol::HOLDER_MEMBER;
    devices.iter().filter_map(|device| {
        let session = device.session.as_ref()?;
        if session.holder != HOLDER_MEMBER {
            return None;
        }
        Some((session.member.as_ref()?.id.as_str(), session.id.as_deref()?))
    })
}

/// How long a member's session lasts.
pub const SESSION_LIFETIME: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// Browser sessions one account keeps, the oldest ending first. A person signs in on a few
/// browsers; every session is kept in memory and in a file written again for each new one.
pub const ACCOUNT_SESSIONS: usize = 20;
/// Browser sessions one shared invitation may have open at once: one link may serve a whole
/// team, each person on a browser or two. Joining once more is refused rather than ending the
/// oldest, since anyone holding the link could otherwise sign everyone else out.
pub const INVITE_SESSIONS: usize = 100;
/// Circuits one Mac may have waiting to be claimed at once.
const MAX_PENDING_CIRCUITS: usize = 32;
/// How long a Mac has to answer a pairing request.
const PAIRING_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a Mac has to end a session a member asked to end. The Mac gives itself 15 seconds.
const END_TIMEOUT: Duration = Duration::from_secs(20);
/// How old a Mac's latest load report may be and still be shown as its load: four reports'
/// time, so one late report does not blank the card.
pub const LOAD_STALE_AFTER: Duration = LOAD_INTERVAL.saturating_mul(4);
/// Above this share of processor or memory use a Mac is busy, and above [`OVERLOADED_ABOVE`]
/// overloaded.
pub const BUSY_FROM: f64 = 70.0;
pub const OVERLOADED_ABOVE: f64 = 80.0;

/// A Mac's latest load report.
#[derive(Debug, Clone, Copy)]
pub struct LiveLoad {
    pub report: LoadReport,
    /// When it came, for its age, and in seconds since 1970, for the page.
    pub received: Instant,
    pub at: i64,
}

impl LiveLoad {
    // Use the same age for scheduling and admission. The dashboard keeps
    // showing a reading for one more reporting interval.
    fn admission_report(self, at: Instant) -> Option<LoadReport> {
        (at.duration_since(self.received) <= tether_hub_link::load::LOAD_FRESH_FOR)
            .then_some(self.report)
    }
}

/// What a Mac said in its hello it does beyond the base link.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HostFeatures {
    pub disconnect_grace: bool,
    pub runtimes: bool,
    pub rescan: bool,
    /// It names the baseline of its disposable device, and may list its pool's.
    pub baselines: bool,
    pub device_agent: bool,
    /// It opens links, ends apps and touches a place inside an element for a held device.
    pub app_control: bool,
    /// It turns more features off beside a service tier.
    pub service_except: bool,
    /// It starts Android emulators with a service tier too.
    pub android_tiers: bool,
    /// It takes the steps inside a held device: apps, settings, events, logs and crash reports.
    pub guest_tools: bool,
    /// It takes a held device offline for a flow, where it can prove it.
    pub flow_network: bool,
    pub agents_only: bool,
    pub single_use: bool,
    /// It takes the hub's idle limit for an agent's hold.
    pub lease_idle: bool,
    /// It records and shares nothing of a hold whose booking asked for retention `none`.
    pub keeps_nothing: bool,
    /// It has no device and makes one for a booking when the hub asks.
    pub creates: bool,
    /// It keeps one person per device and says who holds each one.
    pub sessions: bool,
    pub confirm_sessions: bool,
    pub unwanted_devices: bool,
    /// It takes the fleet's load limit and agents' cap, refuses a free device while over the
    /// limit, and says when a device waits to start.
    pub admission: bool,
    /// It ends a member's session when the hub asks on the member's behalf.
    pub end_session: bool,
    pub transfer_session: bool,
    pub manage_devices: bool,
    /// What a hold's lease channel can do on this Mac ([`tether_hub_link::lease`]).
    pub lease_files: bool,
    pub lease_ports: bool,
    /// Its port rules keep to the ports a channel names for the pool.
    pub lease_port_list: bool,
    /// Its private reverse rules may name Metro's port.
    pub lease_metro: bool,
    pub lease_adb: bool,
    pub lease_commands: bool,
    /// It serves the live picture and touches of a held device on a circuit of their own.
    pub lease_screen: bool,
    pub lease_egress: bool,
    /// Its device agents restart a held device with the build its hold installed.
    pub restart_with_build: bool,
    /// And takes launch arguments and variables with it.
    pub restart_settings: bool,
    /// A single-use worker whose pool saves the device it holds when its holder asks.
    pub saves_baselines: bool,
    /// It offers enrolled lab phones to agents (`--lab-devices`).
    pub lab_devices: bool,
    /// Its lab phones take builds from the library.
    pub lab_builds: bool,
    /// It installs iOS runtimes and Android images when its own settings allow that.
    pub components: bool,
    /// It says which update of its Tether runs and how the last one ended.
    pub updates: bool,
    /// An update holds its devices back as it connects, before its first report.
    pub updating: bool,
    /// The service tiers it starts a simulator with. A Mac that says nothing takes all.
    pub tiers: tether_hub_link::mac::Tiers,
    /// Nobody may open a live view of its devices.
    pub watching_off: bool,
    /// What it runs. A machine that says nothing is a Mac.
    pub system: tether_hub_link::system::HostSystem,
    /// It takes stills of devices no person holds (`--screen-previews`).
    pub screen_previews: bool,
    /// It reports events about itself and its devices.
    pub events: bool,
    /// It measures its devices' traits.
    pub traits: bool,
}

/// Whether a Mac that said `features` in its hello offers lab phones the hub accepts: only a
/// Mac that serves agents and nobody else, and never a single-use guest.
pub fn lab_devices(features: &HostFeatures) -> bool {
    features.system.is_mac()
        && features.lab_devices
        && features.sessions
        && features.admission
        && features.device_agent
        && features.agents_only
        && !features.manage_devices
        && !features.single_use
}

/// What the hub tells every Mac of the fleet that keeps sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FleetRules {
    /// How long a session waits for a holder who went away.
    pub session_grace: Duration,
    /// The load limit in percent; `None` is none.
    pub load_limit: Option<u32>,
    /// The agents' cap per Mac; `None` is worked out by each Mac.
    pub agent_devices: Option<u32>,
}

impl Default for FleetRules {
    fn default() -> Self {
        Self {
            session_grace: tether_hub_link::sessions::DEFAULT_GRACE,
            load_limit: Some(tether_hub_link::protocol::DEFAULT_LOAD_LIMIT_PERCENT),
            agent_devices: None,
        }
    }
}

pub enum Rescan {
    Requested,
    Unavailable,
    Limited,
    Busy,
}

/// A connected Mac.
pub struct LiveHost {
    /// The administrator's pause.
    drain_agents: bool,
    /// The pause of an update of the Mac's Tether. Neither pause ends the other.
    updating: bool,
    browser_disabled: bool,
    // Legacy Macs can end their own member's hold without an ID. Never downgrade
    // once this connection advertises exact holds or reports an ID.
    requires_session_id: bool,
    disconnect_grace: bool,
    pub device_agent: bool,
    pub app_control: bool,
    pub guest_tools: bool,
    pub flow_network: bool,
    pub agents_only: bool,
    pub single_use: bool,
    /// Whether the Mac takes the hub's idle limit for an agent's hold.
    pub lease_idle: bool,
    /// A single-use worker that keeps nothing of a hold when asked, and reports the deletion of
    /// its device.
    pub keeps_nothing: bool,
    /// The Mac takes a service tier with `except`.
    pub service_except: bool,
    /// The Mac takes a service tier for an Android emulator.
    pub android_tiers: bool,
    /// The Mac takes `restart_with_build` on its device agents.
    pub restart_with_build: bool,
    /// And takes launch arguments and variables with it.
    pub restart_settings: bool,
    /// The Mac's pool of disposable workers saves a held device when its holder asks, and
    /// reports how that ended.
    pub saves_baselines: bool,
    /// The Mac offers enrolled lab phones, and only to agents: real devices get claim revisions
    /// only from such a Mac.
    pub lab_devices: bool,
    /// Those phones take builds from the library, and an uninstall.
    pub lab_builds: bool,
    tiers: tether_hub_link::mac::Tiers,
    watching_off: bool,
    system: tether_hub_link::system::HostSystem,
    /// Whether this connection's first devices were compared with the last tags known of them.
    tags_compared: bool,
    /// Tells this connection from a later one of the same Mac.
    pub connection: u64,
    /// The Mac's name when it connected, for the event history: a removed Mac is no longer in
    /// the registry, and the hosts' lock must not wait for the registry's.
    label: String,
    /// Rotates even if a restarted hub or Mac reports the same session identifier.
    browser_epoch: String,
    qa: qa::Slots,
    pub token_hash: String,
    pub sender: mpsc::Sender<HubMessage>,
    pub devices: Vec<DeviceSummary>,
    /// How much runs there and what stops its next start; none from a Mac before the limits.
    capacity: Option<MacCapacity>,
    runtimes: Option<tether_hub_link::protocol::RuntimeInventory>,
    reports_runtimes: bool,
    supports_components: bool,
    /// What the Mac allows and runs of iOS runtimes and Android images, once it said so.
    components: Option<tether_components::Report>,
    supports_updates: bool,
    /// What the Mac last said about updates of its Tether.
    updates: Option<tether_update::Report>,
    /// The mark of the computer it runs on, from its hello. See [`computers`].
    machine: Option<String>,
    /// What a disposable worker's device was made from, and its pool's baselines.
    baselines: Option<tether_hub_link::baseline::report::Report>,
    reports_baselines: bool,
    /// Whether the Mac makes a device for a booking, and what it could make.
    creates: bool,
    /// The device being made here for a booking, or made for one.
    making: Option<creation::Making>,
    catalog: Option<creation::Offered>,
    supports_rescan: bool,
    /// It asks before it deletes an idle device.
    asks_unwanted: bool,
    last_rescan: Option<Instant>,
    pub tether_version: String,
    /// Whether the Mac keeps one person per device and says who holds each one.
    pub sessions: bool,
    /// Whether the Mac applies the fleet's load limit (see [`HostFeatures::admission`]).
    pub admission: bool,
    /// Whether the Mac ends a member's session when the hub asks.
    pub end_session: bool,
    pub transfer_session: bool,
    pub manage_devices: bool,
    /// The latest load report, if the Mac sends them (a Mac from before load reports does not).
    pub load: Option<LiveLoad>,
    /// Cancelled when the Mac goes: ends its control channel and everything proxied to it.
    pub cancel: CancellationToken,
    /// The close code and sentence the control channel ends with when cancelled.
    pub close: Arc<Mutex<Option<(u16, String)>>>,
    pairing: Arc<tokio::sync::Mutex<()>>,
    pairings: ControlReplies<String>,
    ends: ControlReplies<()>,
    /// The person who held each listed device last, by the id Macs know them by.
    last_members: HashMap<String, String>,
    /// Since when each listed device is out of use.
    unavailable: HashMap<String, i64>,
    reports_events: bool,
    /// It measures its devices' traits.
    reports_traits: bool,
    /// The device a disposable worker said it keeps started.
    warmed: Option<String>,
    /// Private evidence from one disposable worker on this connection.
    worker: Option<WorkerPreparation>,
    worker_changed: bool,
    /// Whether the Mac takes stills for the fleet page.
    screen_previews: bool,
    previews: ControlReplies<Option<Vec<u8>>>,
    /// The requests to remove a version from the Mac's pool that wait for its answer.
    removals: ControlReplies<tether_hub_link::baseline::removal::Answer>,
    pending_circuits: usize,
    agent_leases: HashMap<String, AgentSlot>,
    /// No longer connected, but still listed by this Mac under the original session ID.
    cleaning: HashMap<String, Cleaning>,
    queue: queue::Queue,
    agent_revisions: HashMap<String, String>,
    /// What a hold's lease channel can do on this Mac: only on a Mac that serves agents.
    pub lease_features: Vec<tether_hub_link::lease::Feature>,
    /// Whether it checks the ports a pool names ([`HostFeatures::lease_port_list`]).
    pub lease_port_list: bool,
    lease_metro: bool,
}

enum AgentPhase {
    Reserved,
    Dispatched,
    Observed(Option<String>),
}

impl AgentPhase {
    /// Follow the first agent session after dispatch. Once it changes, a later
    /// appearance of the same identifier cannot establish continuity.
    fn follows(&mut self, row: &DeviceSummary) -> bool {
        match (&*self, &row.session) {
            (Self::Reserved, _) | (Self::Dispatched, None) => true,
            (Self::Dispatched, Some(session)) if session.holder == HOLDER_AGENT => {
                *self = Self::Observed(session.id.clone());
                true
            }
            (Self::Observed(id), Some(session)) => {
                session.holder == HOLDER_AGENT && *id == session.id
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AgentPurpose {
    Automation,
    Inspection,
}

/// Keep the platform at grant. A worker can withdraw its inventory during cleanup.
#[derive(Clone)]
struct SlotOwner {
    principal: String,
    platform: Option<Platform>,
}

/// Only the account charge survives the relay. This grants no access to the device.
struct Cleaning {
    owner: SlotOwner,
    revision: String,
    session: String,
}

impl Cleaning {
    fn listed(
        &self,
        device: &str,
        revisions: &HashMap<String, String>,
        devices: &[DeviceSummary],
    ) -> bool {
        revisions.get(device) == Some(&self.revision)
            && devices
                .iter()
                .find(|row| row.id == device)
                .and_then(|row| row.session.as_ref())
                .is_some_and(|hold| {
                    hold.holder == HOLDER_AGENT && hold.id.as_ref() == Some(&self.session)
                })
    }
}

#[derive(Default)]
struct DeviceCounts {
    total: usize,
    ios: usize,
    android: usize,
}

/// One view of both limits and holds for a decision under the hosts lock.
struct AccountUsage {
    limits: crate::settings::Limits,
    held: HashMap<String, DeviceCounts>,
}

impl AccountUsage {
    fn full(&self, principal: &str, platform: Option<Platform>) -> bool {
        let Some(counts) = self.held.get(principal) else {
            return false;
        };
        self.limits
            .devices_per_account
            .is_some_and(|n| counts.total >= n)
            || match platform {
                Some(Platform::Ios) => self
                    .limits
                    .ios_devices_per_account
                    .is_some_and(|n| counts.ios >= n),
                Some(Platform::Android) => self
                    .limits
                    .android_devices_per_account
                    .is_some_and(|n| counts.android >= n),
                None => false,
            }
    }
}

enum AgentSlot {
    Active {
        revision: String,
        purpose: AgentPurpose,
        phase: AgentPhase,
        cancelled: CancellationToken,
        /// Whose booking or queue ticket holds the device.
        owner: Option<SlotOwner>,
        /// The device pools it was granted under, which say what it may do until it ends.
        rules: Arc<pools::Pools>,
    },
    /// Being let go: the Mac has not yet released the device, so it still counts for its account.
    Releasing {
        owner: Option<SlotOwner>,
        /// Keep the first observation for the release receipt, even if that session ends.
        phase: AgentPhase,
        /// Losing the session ends attribution, never the terminal exchange.
        continuous: bool,
    },
    /// A device that is being made for a booking and has no id yet (see [`creation`]).
    Making { owner: Option<SlotOwner> },
}

impl AgentSlot {
    fn owner(&self) -> Option<&String> {
        self.claim().map(|owner| &owner.principal)
    }

    fn claim(&self) -> Option<&SlotOwner> {
        match self {
            Self::Active { owner, .. } | Self::Releasing { owner, .. } | Self::Making { owner } => {
                owner.as_ref()
            }
        }
    }
}

/// The accounts that held devices on a Mac whose connection is `gone` have room again: their
/// requests waiting for any other Mac try again.
fn wake_owners(hosts: &HashMap<String, LiveHost>, gone: &LiveHost) {
    let owners: HashSet<_> = gone.claims().map(|owner| &owner.principal).collect();
    for owner in owners {
        for host in hosts.values() {
            host.queue.wake_owner(owner);
        }
    }
}

/// What a direct claim needs at dispatch. A device revision alone does not pin its labels.
#[derive(Default)]
pub(crate) struct DirectGrant<'a> {
    pub limit: Option<Duration>,
    pub filter: Option<(&'a str, &'a DeviceFilter)>,
}

/// Exclusive for the lifetime of one authenticated request, including the wait
/// for its circuit. The Mac still has to grant and maintain the actual hold.
/// A replacement connection has its own set, even if device IDs are reused.
pub(crate) struct AgentLease<'a> {
    shared: &'a Shared,
    host: &'a str,
    device: &'a str,
    revision: String,
    connection: u64,
    pub disconnected: CancellationToken,
    pub(crate) expires_at: Option<tokio::time::Instant>,
    /// Bookings may use a shorter renewable deadline within the hard limit.
    pub(crate) booking_deadline: Option<tokio::sync::watch::Receiver<tokio::time::Instant>>,
    /// The account the device was taken for, if any.
    pub(crate) owner: Option<String>,
    /// Handed to a [`KeptLease`], which lets the device go instead.
    kept: AtomicBool,
    /// The agent circuit the hold was dispatched on, which its lease channel joins.
    agent_circuit: Mutex<Option<String>>,
    /// Where a booking or a direct connection keeps what the Mac said about the hold's end.
    pub(crate) release: Option<Arc<Release>>,
    /// The booking asked for retention `none`: the Mac is told with the circuit.
    pub(crate) keep_nothing: bool,
}

/// An [`AgentLease`] kept past the request that took it, while a task of its own ends the Mac's
/// session. Dropping it lets the device go.
pub(crate) struct KeptLease {
    pub(crate) shared: Arc<Shared>,
    host: String,
    device: String,
    connection: u64,
    pub disconnected: CancellationToken,
}

impl Drop for KeptLease {
    fn drop(&mut self) {
        self.shared
            .end_agent_lease(&self.host, self.connection, &self.device, None);
    }
}

impl<'a> AgentLease<'a> {
    /// Inspect the current Mac report, never the pre-boot discovery row.
    /// A profile authorizes the target only. The Mac still verifies the
    /// installation on this grant and asks before clearing app data.
    pub(crate) fn disposable_qa(&self) -> bool {
        let registry = lock(&self.shared.registry);
        let fleet = &registry.fleet;
        let hosts = lock(&self.shared.hosts);
        let Some(host) = hosts.get(self.host) else {
            return false;
        };
        if host.connection != self.connection
            || !host_current(fleet, self.host, &host.token_hash)
            || !host.matches_agent(self.device, &self.revision)
            || self.expired()
            || self.disconnected.is_cancelled()
        {
            return false;
        }
        let Some(AgentSlot::Active {
            purpose: AgentPurpose::Automation,
            phase: AgentPhase::Observed(grant),
            revision,
            ..
        }) = host.agent_leases.get(self.device)
        else {
            return false;
        };
        let Some(row) = host.devices.iter().find(|row| row.id == self.device) else {
            return false;
        };
        if revision != &self.revision
            || row.state != "booted"
            || row.start.is_some()
            || row.unavailable_reason.is_some()
            || !row.session.as_ref().is_some_and(|session| {
                session.holder == HOLDER_AGENT
                    && session.state == tether_hub_link::protocol::SESSION_HELD
                    && session.id == *grant
            })
        {
            return false;
        }
        let mac = fleet
            .pool_macs()
            .find(|(hash, _)| *hash == host.token_hash)
            .map(|(_, key)| key);
        host.single_use
            || self
                .shared
                .rules_of(host, self.device)
                .disposable_qa(mac, self.host, row)
    }

    /// The ABIs whose native code the held device runs; none when its host does not say.
    pub(crate) fn abis(&self) -> Vec<String> {
        self.shared.abis(self.host, self.device)
    }

    /// Whether this Mac, on the connection that holds the lease, does the app control that the
    /// request names. An older Mac cannot, and the person is told to update it.
    pub(crate) fn app_control(&self) -> bool {
        lock(&self.shared.hosts)
            .get(self.host)
            .is_some_and(|host| host.connection == self.connection && host.app_control)
    }

    /// Whether this Mac, on the connection that holds the lease, installs builds of the library
    /// on its lab phones.
    pub(crate) fn lab_builds(&self) -> bool {
        lock(&self.shared.hosts)
            .get(self.host)
            .is_some_and(|host| host.connection == self.connection && host.lab_builds)
    }

    /// Whether this Mac, on the connection that holds the lease, takes the steps inside a held
    /// device ([`tether_hub_link::agent::guest`]).
    pub(crate) fn guest_tools(&self) -> bool {
        lock(&self.shared.hosts)
            .get(self.host)
            .is_some_and(|host| host.connection == self.connection && host.guest_tools)
    }

    /// Whether this Mac, on the connection that holds the lease, takes a flow's network steps.
    pub(crate) fn flow_network(&self) -> bool {
        lock(&self.shared.hosts)
            .get(self.host)
            .is_some_and(|host| host.connection == self.connection && host.flow_network)
    }

    /// Whether the held device may be saved as a version, or the sentence that refuses it: its
    /// Mac's pool offers that, and the hub's pool allows it by name.
    pub(crate) fn saves_baselines(&self) -> Result<(), &'static str> {
        use tether_hub_link::agent::{SAVE_NOT_OFFERED, SAVE_POOL};
        let fleet = self.shared.fleet();
        let hosts = lock(&self.shared.hosts);
        let host = (hosts.get(self.host))
            .filter(|host| host.connection == self.connection && host.saves_baselines)
            .ok_or(SAVE_NOT_OFFERED)?;
        let mac = (fleet.pool_macs())
            .find(|(hash, _)| *hash == host.token_hash)
            .map(|(_, id)| id);
        self.shared
            .rules_of(host, self.device)
            .saves_baselines(mac)
            .then_some(())
            .ok_or(SAVE_POOL)
    }

    /// The longest a start may take on this lease's Mac, in seconds; none when the Mac reports
    /// no capacity, so that it knows nothing of the limits either.
    pub(crate) fn longest_start(&self) -> Option<u64> {
        lock(&self.shared.hosts)
            .get(self.host)
            .filter(|host| host.connection == self.connection)?
            .capacity
            .as_ref()
            .map(MacCapacity::longest_start)
    }

    fn expiry(&self) -> Option<tokio::time::Instant> {
        let booking = self.booking_deadline.as_ref().map(|until| *until.borrow());
        self.expires_at.into_iter().chain(booking).min()
    }

    pub(crate) fn expired(&self) -> bool {
        self.expiry()
            .is_some_and(|until| tokio::time::Instant::now() >= until)
    }

    /// A single-use Mac may withdraw its inventory before acknowledging
    /// disconnect. Keep the slot exclusive until this terminal exchange
    /// finishes. Host cancellation still closes the original connection.
    pub(crate) fn begin_release(&self) -> bool {
        let mut hosts = lock(&self.shared.hosts);
        let Some(host) = hosts.get_mut(self.host) else {
            return false;
        };
        if host.connection != self.connection || self.disconnected.is_cancelled() {
            return false;
        }
        let Some(slot) = host.agent_leases.get_mut(self.device) else {
            return false;
        };
        let AgentSlot::Active {
            revision,
            owner,
            phase,
            ..
        } = slot
        else {
            return false;
        };
        if revision != &self.revision {
            return false;
        }
        self.note_hold(phase);
        *slot = AgentSlot::Releasing {
            owner: owner.take(),
            phase: std::mem::replace(phase, AgentPhase::Reserved),
            continuous: true,
        };
        true
    }

    /// Whether the Mac's connection this lease was taken on has gone, rather than the lease
    /// being ended by a change in the Mac's inventory.
    pub(crate) fn host_gone(&self) -> bool {
        lock(&self.shared.hosts)
            .get(self.host)
            .is_none_or(|host| host.connection != self.connection || host.cancel.is_cancelled())
    }

    /// Keeps the device for a task that outlives this request: the lease no longer lets it go
    /// when dropped, and the returned one does.
    pub(crate) fn keep(&self, shared: Arc<Shared>) -> KeptLease {
        self.kept.store(true, Ordering::Relaxed);
        KeptLease {
            shared,
            host: self.host.to_owned(),
            device: self.device.to_owned(),
            connection: self.connection,
            disconnected: self.disconnected.clone(),
        }
    }

    fn dispatch(
        &self,
        deadline: Option<tokio::time::Instant>,
    ) -> Result<CircuitWait<'a>, CircuitError> {
        self.shared
            .dispatch_circuit(self.host, Some(self), deadline)
    }

    pub async fn open(&self) -> Result<Circuit, CircuitError> {
        self.finish_open(self.dispatch(None)?).await
    }

    async fn finish_open(&self, wait: CircuitWait<'_>) -> Result<Circuit, CircuitError> {
        let circuit = wait.receive().await?;
        // The Mac may have refreshed its inventory while opening the circuit.
        if !lock(&self.shared.hosts)
            .get(self.host)
            .is_some_and(|host| host.matches_agent(self.device, &self.revision))
        {
            return Err(CircuitError::NotConnected);
        }
        Ok(circuit)
    }
}

/// The capabilities of one listed device or grant. Only handshake flags and the
/// pool's current channel permissions can add capabilities beyond the device report.
pub(crate) fn device_capabilities<'a>(
    host: &'a serde_json::Value,
    entry: &'a serde_json::Value,
    real: bool,
) -> Vec<&'a str> {
    use serde_json::Value;
    use tether_hub_link::device_filter::{HOST_CAPABILITIES, SCREEN_H264};
    use tether_hub_link::lease::Feature;

    let mut capabilities: Vec<_> = HOST_CAPABILITIES
        .iter()
        .filter_map(|&(flag, name)| (host[flag] == true).then_some(name))
        .collect();
    if let Some(confirmed) = entry["capabilities"].as_array() {
        // Lease features come from the hub's own view below, never from the Mac's row.
        capabilities.extend(
            confirmed
                .iter()
                .filter_map(Value::as_str)
                .filter(|name| !tether_hub_link::device_filter::LEASE_CAPABILITIES.contains(name)),
        );
    }
    // What a lease channel can do here: the Mac's offer narrowed by the token's pool.
    // Adb, commands and egress are Android's alone, and a lab phone's hold has no channel.
    capabilities.extend(
        host["lease_allow"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|_| !real)
            .filter(|&name| {
                !Feature::parse(name).is_some_and(Feature::is_android_only)
                    || entry["platform"]
                        .as_str()
                        .is_some_and(|p| p.eq_ignore_ascii_case("android"))
            }),
    );
    // Every device of a Mac gives H.264; another machine says it of its own.
    let shown = capabilities.contains(&Feature::Screen.name());
    let encodes = capabilities.contains(&SCREEN_H264);
    if !shown {
        capabilities.retain(|name| *name != SCREEN_H264);
    } else if !encodes && host.get("system").is_none() {
        capabilities.push(SCREEN_H264);
    }
    capabilities
}

/// The traits of a listing's device under the names the API uses.
pub(crate) fn measured_traits(traits: &serde_json::Value) -> Option<serde_json::Value> {
    let mut shown = serde_json::Map::new();
    for (stored, name) in [
        ("abi", "abi"),
        ("gpu", "gpu"),
        ("form", "form"),
        ("model_key", "modelKey"),
        ("retention", "retention"),
    ] {
        if let Some(value) = traits.get(stored) {
            shown.insert(name.to_owned(), value.clone());
        }
    }
    (!shown.is_empty()).then_some(serde_json::Value::Object(shown))
}

/// Location belongs to the pool. It supplements any device profile, even when the
/// operator declared no other traits for this device.
pub(crate) fn declare_location(
    row: &mut serde_json::Value,
    location: Option<impl serde::Serialize>,
) {
    if let Some(location) = location {
        row["declared"]["device_location"] = serde_json::json!(location);
    }
}

/// Keep the rules for this statement fixed until the booking commits or the direct open is sent.
struct GrantSnapshot<'a> {
    statement: serde_json::Value,
    limit: Option<Duration>,
    pools: MutexGuard<'a, pools::live::Live>,
    _settings: Option<MutexGuard<'a, crate::settings::Live>>,
}

impl AgentLease<'_> {
    /// Bind the deletion notice to this reservation before the Mac can receive the open.
    pub(crate) fn deletion_scope(&self) -> DeletionScope {
        let hosts = lock(&self.shared.hosts);
        let Some(host) = hosts.get(self.host) else {
            return DeletionScope::Uncertain;
        };
        if host.connection != self.connection
            || !host.matches_agent(self.device, &self.revision)
            || host.worker_changed
        {
            return DeletionScope::Uncertain;
        }
        let Some(worker) = &host.worker else {
            return DeletionScope::Legacy;
        };
        match crate::operations::host_events::worker_generation(&worker.generation) {
            Some(id) if worker.device == self.device => DeletionScope::Worker(self.connection, id),
            _ => DeletionScope::Uncertain,
        }
    }

    /// Check this one reservation against the same rules and statements as discovery. The
    /// caller holds the registry and hosts locks until the grant, in that order.
    fn grant_snapshot(
        &self,
        fleet: &Fleet,
        host: &LiveHost,
        hash: &str,
    ) -> Option<GrantSnapshot<'_>> {
        let AgentSlot::Active {
            revision,
            owner,
            cancelled,
            purpose: AgentPurpose::Automation,
            phase: AgentPhase::Reserved,
            ..
        } = host.agent_leases.get(self.device)?
        else {
            return None;
        };
        let owner = owner.as_ref()?;
        // Only this lease can relinquish its slot, unless it handed it to a KeptLease.
        if self.kept.load(Ordering::Relaxed)
            || self.disconnected.is_cancelled()
            || cancelled.is_cancelled()
            || self.connection != host.connection
            || revision != &self.revision
            || !host.matches_agent(self.device, revision)
            || self.owner.as_ref() != Some(&owner.principal)
            || owner.principal != secrets::member_id(fleet.team.device_key(hash)?)
            || owner.platform != host.device_platform(self.device)
            || host.takes_no_grants()
            || !fleet.team.host_allowed(&host.token_hash)
            || (host.creates && !host.made_for(self.device, hash))
        {
            return None;
        }
        host.agent_cold(self.device)?;
        let record = fleet
            .hosts
            .iter()
            .find(|record| record.id == self.host && record.token_hash == host.token_hash)?;
        let mut row = host
            .devices
            .iter()
            .find(|row| row.id == self.device)?
            .clone();
        if let Some(joined) = record
            .device_tags
            .get(self.device)
            .and_then(|given| given.joined(&row))
        {
            row.tags = joined.tags;
        }
        let mac = Shared::mac_id(fleet, host);
        let token = fleet.team.device_token_id(hash)?;
        let mode = host.pool_mode();
        let settings = (mode == pools::Mode::Shared).then(|| lock(&self.shared.settings));
        let pools = lock(&self.shared.pools);
        let rules = pools.rules();
        if settings
            .as_ref()
            .is_some_and(|settings| settings.limits().agents_only_macs)
            || !rules.allows(mac, token, mode)
            || !rules.allows_tags(mac, &row)
            || (row.lab.is_some() && !rules.allows_lab(mac, token, &row))
        {
            return None;
        }
        // Project only the selected device and its authenticated host while the same
        // locks still protect the inventory and the pool's port and feature rules.
        let mut offered = serde_json::json!({
            "agents_only": host.agents_only,
            "single_use": host.single_use && host.devices.len() == 1,
            "manages_devices": host.manage_devices,
            "ends_sessions": host.end_session,
            "transfers_sessions": host.transfer_session,
            "disconnect_grace": host.disconnect_grace,
            "lease_allow": Shared::lease_allow(rules, mac, host),
        });
        if let Some(system) = host.system.word() {
            offered["system"] = system.into();
        }
        let entry = serde_json::json!({"capabilities": row.capabilities, "platform":row.platform});
        let capabilities = device_capabilities(&offered, &entry, row.lab.is_some());
        let names = rules.names_of(mac);
        let mut statement = serde_json::json!({
            "revision": revision, "capabilities": capabilities,
            "state": row.state, "serviceTier": row.service_tier, "model": row.model,
            "keepsNothing": host.single_use && host.devices.len() == 1 && host.keeps_nothing,
            "baseline": host.baselines.as_ref().filter(|_| host.single_use && host.devices.len() == 1)
                .and_then(|report| report.device.as_ref()),
            "tags": row.tags, "lab": row.lab,
            "traits": measured_traits(&serde_json::json!(row.traits)),
            "pools": (!names.is_empty()).then_some(names),
            "declared": rules.profile(mac, self.host, &row),
            "workerImage": row.worker_image.as_ref().filter(|_| host.single_use),
        });
        declare_location(&mut statement, rules.device_location(mac));
        let limit = rules
            .max_lease_seconds(mac)
            .map(|s| Duration::from_secs(s.get().into()));
        Some(GrantSnapshot {
            statement,
            limit,
            pools,
            _settings: settings,
        })
    }

    /// Commit an accepted booking under the registry, hosts, settings and pool locks. The
    /// callback may mark its Holding granted (a leaf lock), but must not reenter Shared or do I/O.
    /// A refusal keeps the provisional rules and releases no other reservation.
    pub(crate) fn commit_grant<T>(
        &self,
        hash: &str,
        commit: impl FnOnce(&serde_json::Value, Option<Duration>) -> Result<T, Code>,
    ) -> Result<T, Code> {
        let registry = lock(&self.shared.registry);
        let mut hosts = lock(&self.shared.hosts);
        let host = hosts.get_mut(self.host).ok_or(Code::PoolRefused)?;
        let snapshot = self
            .grant_snapshot(&registry.fleet, host, hash)
            .ok_or(Code::PoolRefused)?;
        // The host may have reported pressure while the booking checked its build.
        if host.pressure_blocks_grant(self.shared.load_limit) {
            return Err(Code::HostPressure);
        }
        let Some(AgentSlot::Active { rules, .. }) = host.agent_leases.get_mut(self.device) else {
            return Err(Code::PoolRefused);
        };
        let result = commit(&snapshot.statement, snapshot.limit)?;
        *rules = snapshot.pools.rules().clone();
        Ok(result)
    }

    /// Remember the original hold for the release receipt even if it ends before the reply.
    fn note_hold(&self, phase: &AgentPhase) {
        if let Some(release) = &self.release
            && let AgentPhase::Observed(grant) = phase
        {
            let _ = release.hold.set(grant.clone());
        }
    }

    /// A lost reply or interrupted relay may leave the Mac cleaning up. A pending
    /// receipt alone cannot identify a session, especially on an older Mac.
    fn cleanup(&self, host: &LiveHost, slot: &AgentSlot) -> Option<Cleaning> {
        let release = self.release.as_ref()?;
        match slot {
            AgentSlot::Active { phase, .. } => self.note_hold(phase),
            AgentSlot::Releasing {
                phase, continuous, ..
            } if host.matches_agent(self.device, &self.revision) => {
                self.note_hold(phase);
                if !*continuous {
                    return None;
                }
            }
            _ => return None,
        }
        if self.disconnected.is_cancelled()
            || release.confirmed.load(Ordering::Acquire)
            || release.connection.get() != Some(&self.connection)
        {
            return None;
        }
        let cleaning = Cleaning {
            session: release.hold.get()?.clone()?,
            owner: slot.claim()?.clone(),
            revision: self.revision.clone(),
        };
        cleaning
            .listed(self.device, &host.agent_revisions, &host.devices)
            .then_some(cleaning)
    }

    /// Notes that the circuit to the Mac was opened: from here on, only the Mac knows whether
    /// the device was let go.
    pub(crate) fn opening(&self) {
        if let Some(release) = &self.release {
            let _ = release.connection.set(self.connection);
        }
    }

    /// Notes that the Mac answered that it cleaned up and let the device go.
    pub(crate) fn confirm_release(&self) {
        if let Some(release) = &self.release {
            release.confirmed.store(true, Ordering::Release);
        }
    }
}

/// What the hub knows of the end of one agent's hold.
#[derive(Default)]
pub(crate) struct Release {
    /// The Mac's connection the hold's circuit was opened on; unset when none was.
    pub(crate) connection: std::sync::OnceLock<u64>,
    /// The hold as the Mac reported it; unset when it never did.
    pub(crate) hold: std::sync::OnceLock<Option<String>>,
    pub(crate) confirmed: AtomicBool,
    /// A snapshot taken under the dispatch lock, before another inventory can arrive.
    pub(crate) worker: std::sync::OnceLock<WorkerPreparation>,
}

impl Drop for AgentLease<'_> {
    fn drop(&mut self) {
        if !*self.kept.get_mut() {
            self.shared
                .end_agent_lease(self.host, self.connection, self.device, Some(self));
        }
    }
}

impl LiveHost {
    fn claims(&self) -> impl Iterator<Item = &SlotOwner> {
        self.agent_leases
            .values()
            .filter_map(AgentSlot::claim)
            .chain(self.cleaning.values().map(|pending| &pending.owner))
    }

    /// An agent cannot take even a booted device under memory pressure.
    /// Match Mac admission, including its CPU exception during boot. A stale
    /// sample must not strand a ticket if the next report never arrives.
    fn overloaded_until(&self, limit: Option<u32>) -> Option<Instant> {
        if !self.admission {
            return None;
        }
        let load = self.load?;
        let report = load.admission_report(Instant::now())?;
        admission::overload(&report, limit?).any().then_some(
            load.received + tether_hub_link::load::LOAD_FRESH_FOR + Duration::from_nanos(1),
        )
    }

    /// A device made for this booking runs already, and starting it is what the load is.
    fn pressure_blocks_grant(&self, limit: Option<u32>) -> bool {
        !self.creates && self.overloaded_until(limit).is_some()
    }

    fn device_platform(&self, device: &str) -> Option<Platform> {
        let row = self.devices.iter().find(|row| row.id == device)?;
        match row.platform.as_str() {
            "iOS" | "iPadOS" => Some(Platform::Ios),
            "android" | "Android" => Some(Platform::Android),
            _ => None,
        }
    }

    fn note_worker(&mut self, devices: &[DeviceSummary], report: Option<WorkerPreparation>) {
        // The last empty inventory normally precedes the retirement report.
        if devices.is_empty() || self.worker_changed {
            return;
        }
        let checked = report.filter(|worker| {
            let [row] = devices else { return false };
            self.single_use
                && self.reports_events
                && self.device_agent
                && row.id == worker.device
                && tether_hub_link::protocol::agent_device_id(&row.id)
                && crate::operations::host_events::worker_generation(&worker.generation).is_some()
                && match worker.backend {
                    WorkerBackend::Avd | WorkerBackend::AndroidContainer => {
                        row.kind == "emulator" && row.platform.eq_ignore_ascii_case("android")
                    }
                    WorkerBackend::X86sim => {
                        worker.prestarted && row.kind == "simulator" && row.platform == "iOS"
                    }
                }
        });
        // A disposable worker can only have one lifetime on a connection.
        // Conflicting reports make the evidence unusable, never the device.
        if self.worker.is_some() && self.worker != checked {
            self.worker_changed = true;
            self.worker = None;
        } else {
            self.worker = checked;
        }
    }

    fn worker_at_dispatch(&self, device: &str, cold: bool) -> Option<&WorkerPreparation> {
        self.worker
            .as_ref()
            .filter(|worker| worker.device == device && worker.prestarted != cold)
    }

    /// A queue may span another owner's boot or shutdown. Read the
    /// dispatch state in the same critical section that sends the open.
    fn agent_cold(&self, device: &str) -> Option<bool> {
        let row = self.devices.iter().find(|row| row.id == device)?;
        if row.session.is_some() || row.start.is_some() || row.unavailable_reason.is_some() {
            return None;
        }
        // A lab phone in any other state is held, being cleaned, out of sight or blocked. A
        // request may wait for it, and none reaches it before the Mac says it is ready.
        if (row.lab.as_ref()).is_some_and(|lab| lab.state != tether_hub_link::lab::LAB_READY) {
            return None;
        }
        match row.state.as_str() {
            "shutdown" => Some(true),
            "booted" => Some(false),
            _ => None,
        }
    }

    /// Why a lab phone that is not ready cannot be had, as its Mac says it. None for a phone
    /// someone holds, one that is ready, a state this hub does not know, and any other device.
    fn lab_reason(&self, device: &str) -> Option<Code> {
        let row = self.devices.iter().find(|row| row.id == device)?;
        let lab = row.lab.as_ref()?;
        match lab.state.as_str() {
            "cleaning" => Some(Code::DeviceCleaning),
            "absent" if lab.reason.as_deref() == Some("locked") => Some(Code::DeviceLocked),
            "absent" => Some(Code::DeviceAbsent),
            "blocked" => Some(Code::DeviceBlocked),
            _ => None,
        }
    }

    /// Whether agents get no new device here: an administrator or an update holds them back.
    fn takes_no_grants(&self) -> bool {
        self.drain_agents || self.updating
    }

    fn check_reservation(
        &self,
        device: &str,
        revision: &str,
        purpose: AgentPurpose,
        limit: Option<u32>,
    ) -> Result<(), CircuitError> {
        if !self.matches_agent(device, revision) {
            return Err(CircuitError::NotConnected);
        }
        // A device made for a booking is that booking's alone ([`creation::Creation::adopt`]).
        if self.takes_no_grants() || self.creates {
            return Err(CircuitError::Busy);
        }
        if self.overloaded_until(limit).is_some() {
            return Err(CircuitError::Overloaded);
        }
        let cold = self.agent_cold(device).ok_or(CircuitError::Busy)?;
        if self.pending_circuits >= MAX_PENDING_CIRCUITS
            || (cold && purpose == AgentPurpose::Inspection)
            || self.queue.pending(device)
            || self.agent_leases.contains_key(device)
        {
            return Err(CircuitError::Busy);
        }
        match self.start_limit(device) {
            Some(limit) => Err(CircuitError::Limit(limit)),
            None => Ok(()),
        }
    }

    /// Which limit of the Mac stops a start of `device`; none for a device that runs, a lab phone
    /// and a Mac that reports no capacity. A device given to a client that has not started it yet
    /// takes a place too, so that two clients are not sent to the last one. The Mac decides again
    /// at the start itself.
    fn start_limit(&self, device: &str) -> Option<StartLimit> {
        let capacity = self.capacity.as_ref()?;
        let row = self.devices.iter().find(|row| row.id == device)?;
        if row.state != "shutdown" || !matches!(row.kind.as_str(), "simulator" | "emulator") {
            return None;
        }
        let mut promised = (0, 0);
        for other in &self.devices {
            let given = matches!(
                self.agent_leases.get(&other.id),
                Some(AgentSlot::Active {
                    purpose: AgentPurpose::Automation,
                    ..
                })
            );
            if given && other.id != device && other.state == "shutdown" {
                match other.kind.as_str() {
                    "simulator" => promised.0 += 1,
                    "emulator" => promised.1 += 1,
                    _ => {}
                }
            }
        }
        capacity.next_start(row.kind == "emulator", promised)
    }

    fn matches_agent(&self, device: &str, revision: &str) -> bool {
        !self.cancel.is_cancelled()
            && self
                .agent_revisions
                .get(device)
                .is_some_and(|current| current == revision)
    }

    /// An opaque precondition for discovery followed by a later claim. Renew
    /// on reconnect, removal, changed device capabilities or identity changes,
    /// including a reused AVD name.
    /// Ordinary load, session and boot reports must not invalidate a waiting client.
    fn refresh_agent_revisions(&mut self, devices: &[DeviceSummary]) {
        if !self.device_agent {
            return;
        }
        // More than one row contradicts a disposable worker's contract.
        // Revoke earlier revisions even if that same row returns alone later.
        if self.single_use && devices.len() != 1 {
            self.agent_revisions.clear();
            return;
        }
        let old: HashMap<_, _> = self.devices.iter().map(|row| (&row.id, row)).collect();
        let mut revisions = HashMap::new();
        let mut seen = HashSet::new();
        for row in devices {
            if !seen.insert(&row.id) {
                revisions.remove(&row.id);
                continue;
            }
            // Keep unknown inventory visible to humans, but never mint a
            // claim revision for a platform the agent cannot identify.
            let virtual_row = row.lab.is_none()
                && matches!(
                    (row.kind.as_str(), row.platform.as_str()),
                    (
                        "simulator",
                        "iOS" | "iPadOS" | "tvOS" | "watchOS" | "visionOS"
                    ) | ("emulator", "android" | "Android")
                );
            // A real device is claimable only as an enrolled lab phone of a lab Mac.
            let lab_row = self.lab_devices
                && row
                    .lab
                    .as_ref()
                    .is_some_and(|lab| tether_hub_link::lab::valid_row(row, lab));
            if !tether_hub_link::protocol::agent_device_id(&row.id) || !(virtual_row || lab_row) {
                continue;
            }
            let prior = (old.get(&row.id)).filter(|previous| previous.same_device(row));
            let revision = prior
                .and_then(|_| self.agent_revisions.remove(&row.id))
                .unwrap_or_else(secrets::random_secret);
            revisions.insert(row.id.clone(), revision);
        }
        self.agent_revisions = revisions;
    }
}

// The browser can leave while a command waits for a pairing turn, a socket
// write, or the Mac's reply. All three share the same deadline and identity.
#[derive(Clone)]
struct ControlBudget {
    deadline: tokio::time::Instant,
    member: CancellationToken,
}

impl ControlBudget {
    fn new(member: &Member, duration: Duration) -> Self {
        Self {
            deadline: tokio::time::Instant::now() + duration,
            member: member.cancel.clone(),
        }
    }

    fn check(&self, host: &CancellationToken) -> Result<(), &'static str> {
        if host.is_cancelled() {
            Err("This Mac disconnected or reconnected during the request.")
        } else if self.member.is_cancelled() {
            Err("Your sign-in ended during the request.")
        } else if tokio::time::Instant::now() >= self.deadline {
            Err("The Mac did not answer in time.")
        } else {
            Ok(())
        }
    }

    async fn wait<F: Future>(
        &self,
        host: &CancellationToken,
        operation: F,
    ) -> Result<F::Output, String> {
        let result = tokio::select! {
            () = host.cancelled() => None,
            () = self.member.cancelled() => None,
            () = tokio::time::sleep_until(self.deadline) => None,
            value = operation => Some(value),
        };
        // Cancellation or expiry can race a ready gate or buffered reply.
        self.check(host)?;
        result.ok_or_else(|| "The request was cancelled.".into())
    }
}

struct ControlReply<T> {
    budget: ControlBudget,
    sender: oneshot::Sender<Result<T, String>>,
}

type ControlReplies<T> = HashMap<u64, ControlReply<T>>;

struct ControlWait<'a, T> {
    shared: &'a Shared,
    host: &'a str,
    connection: u64,
    cancel: CancellationToken,
    request: u64,
    budget: ControlBudget,
    replies: fn(&mut LiveHost) -> &mut ControlReplies<T>,
    answer: oneshot::Receiver<Result<T, String>>,
}

impl<T> ControlWait<'_, T> {
    async fn receive(mut self) -> Result<T, String> {
        self.budget
            .wait(&self.cancel, &mut self.answer)
            .await?
            .map_err(|_| "The Mac disconnected before it answered.")?
    }
}

impl<T> Drop for ControlWait<'_, T> {
    fn drop(&mut self) {
        if let Some(host) = lock(&self.shared.hosts).get_mut(self.host)
            && host.connection == self.connection
        {
            (self.replies)(host).remove(&self.request);
        }
    }
}

struct PendingCircuit {
    host: String,
    connection: u64,
    cancelled: CancellationToken,
    claim_by: tokio::time::Instant,
    deliver: oneshot::Sender<Circuit>,
}

impl PendingCircuit {
    // A takeover or identity change cancels the lease under the host lock.
    // The request task might not have resumed to drop its CircuitWait yet.
    fn current(&self, connection: u64) -> bool {
        self.connection == connection
            && !self.cancelled.is_cancelled()
            && tokio::time::Instant::now() < self.claim_by
    }
}

struct CircuitWait<'a> {
    shared: &'a Shared,
    host: &'a str,
    connection: u64,
    circuit: String,
    claim_by: tokio::time::Instant,
    delivered: oneshot::Receiver<Circuit>,
    cold: bool,
}

impl CircuitWait<'_> {
    async fn receive(mut self) -> Result<Circuit, CircuitError> {
        let result = tokio::time::timeout_at(self.claim_by, &mut self.delivered).await;
        // A ready channel can win timeout_at when both are ready on the same poll.
        if tokio::time::Instant::now() >= self.claim_by {
            return Err(CircuitError::TimedOut);
        }
        match result {
            Ok(Ok(circuit)) => Ok(circuit),
            Ok(Err(_)) => Err(CircuitError::NotConnected),
            Err(_) => Err(CircuitError::TimedOut),
        }
    }
}

/// What a Mac is told when the hub ends its connection for good: it was removed, its token
/// expired, or the hub no longer knows its token. Each fits a WebSocket close frame (123 bytes).
pub(crate) const MAC_REMOVED: &str = "This Mac was removed from the fleet. You can stop its link to the hub; to rejoin, it needs a new token from the hub.";
pub(crate) const MAC_TOKEN_EXPIRED: &str = "This Mac's token expired. You can stop its link to the hub; to rejoin, it needs a new token from the hub.";
pub(crate) const MAC_TOKEN_REFUSED: &str = "The hub no longer accepts this token. You can stop this Mac's link to the hub; to rejoin, it needs a new token.";

/// How long the hub waits before it tries again to save sessions it could not save.
const SESSIONS_RETRY_SECONDS: i64 = 15;

pub(crate) mod away;
pub(crate) mod browser;
mod changes;
mod computers;
mod creation;
mod downloads;
pub(crate) use creation::{Catalog, Creation};
mod lease_channel;
pub(crate) use lease_channel::ChannelTarget;
#[cfg(test)]
mod circuit_tests;
#[cfg(test)]
mod close_reason_tests;
#[cfg(test)]
mod control_wait_tests;
pub(crate) mod holders;
#[cfg(test)]
mod inspection_tests;
#[cfg(test)]
pub(crate) mod lab_tests;
#[cfg(test)]
mod limit_tests;
#[cfg(test)]
mod mac_limit_tests;
mod numbers;
pub(crate) use numbers::Inventory;
#[cfg(test)]
pub(crate) use numbers::OutOfUse;
pub(crate) mod kinds;
#[cfg(test)]
mod numbers_tests;
pub(crate) mod pools;
mod previews;
#[cfg(test)]
mod priority_tests;
pub(crate) mod removals;
pub(crate) use previews::NoPreview;
#[cfg(test)]
mod preview_tests;
pub(crate) mod qa;
mod queue;
pub(crate) mod retiring;
pub(crate) use queue::{Rank, WaitGroup};
#[cfg(test)]
mod session_save_tests;
mod sign_in_sessions;
#[cfg(test)]
mod statement_tests;
mod tags;
#[cfg(test)]
mod tags_tests;
pub(crate) mod viewer;
pub(crate) use tags::{Known, unseen};
#[cfg(test)]
mod update_tests;

impl Drop for CircuitWait<'_> {
    fn drop(&mut self) {
        lock(&self.shared.circuits).remove(&self.circuit);
        if let Some(host) = lock(&self.shared.hosts).get_mut(self.host)
            && host.connection == self.connection
        {
            let full = host.pending_circuits == MAX_PENDING_CIRCUITS;
            host.pending_circuits = host.pending_circuits.saturating_sub(1);
            if full {
                host.queue.refresh();
            }
        }
    }
}

struct Session {
    /// The invite's secret hash; the invite's id can be reused after a removal, its hash not.
    invite: String,
    expires_at: i64,
    /// When the session was opened, in the order of all sessions this hub opened; zero for
    /// sessions read from the state folder at start.
    opened: u64,
    /// For a session a sign-in proxy's token opened, when and for whom.
    proxy: Option<sign_in_sessions::ProxySession>,
    cancel: CancellationToken,
}

/// Why a join link opened no session.
#[derive(Debug, PartialEq, Eq)]
pub enum JoinRefused {
    /// The secret is no invite's, or accounts have replaced shared invitations.
    Invalid,
    /// The invite has [`INVITE_SESSIONS`] sessions open already.
    Full,
}

/// A member, as a request's session cookie shows them.
#[derive(Clone)]
pub struct Member {
    pub key: String,
    /// The id Macs know the member by ([`secrets::member_id`]).
    pub id: String,
    pub name: String,
    /// Cancelled when the session ends (its invite removed, or the member left).
    pub cancel: CancellationToken,
}

struct Registry {
    fleet: Fleet,
    fingerprint: Option<Fingerprint>,
    /// Whether the last try to read a changed `hub.json` failed.
    refused: bool,
}

/// Why a circuit could not be opened or claimed.
#[derive(Debug, PartialEq, Eq)]
pub enum CircuitError {
    AutomationOnly,
    Overloaded,
    /// One of the Mac's own limits leaves no room for another device.
    Limit(StartLimit),
    NotConnected,
    Busy,
    /// The account already holds as many devices as `devices-per-account` allows.
    AccountFull,
    /// The Mac's queue holds as many requests as `queue-per-mac` allows.
    QueueFull,
    /// The account waits for as many devices of this Mac as `queue-per-account` allows.
    AccountQueueFull,
    Unavailable,
    QueueExpired,
    TimedOut,
    Unknown,
    WrongHost,
}

/// Reads of stored builds the hub does at once ([`Shared::build_reads`]).
pub const BUILD_READS: usize = 8;
/// Reads of stored builds one person's tokens and sessions do at once: enough for one CI token to
/// install a build on four devices together.
pub const BUILD_READS_EACH: usize = 4;
/// Inspections of devices the hub passes on at once, counted from when the device's Mac has
/// joined the circuit and said the device is ready; an inspection waits for one of these turns
/// within its own time limit ([`Shared::inspections`]).
pub const INSPECTIONS: usize = 8;
/// Inspections one Mac's devices may have under way at once, counting devices the hub still keeps
/// while the Mac lets them go. A Mac that stops answering keeps each of its inspections waiting
/// for up to 15 seconds, so once it has stalled the Mac has a single turn, and one more for each
/// inspection let in after the stall that succeeds (see [`crate::inspections`]).
pub const INSPECTIONS_EACH_MAC: usize = 4;
/// How long a read of a stored build waits for its turn.
pub const BUILD_READ_WAIT: Duration = Duration::from_secs(5);

pub struct Shared {
    pub disconnect_grace: tokio::sync::watch::Sender<Option<u64>>,
    pub(crate) watches: crate::http::Watches,
    pub(crate) bookings: crate::http::Bookings,
    /// The direct device connections of each token, for its slots.
    pub(crate) direct_holds: crate::http::DirectHolds,
    /// The oldest client the hub answers, if it refuses any.
    pub(crate) minimum_client: Option<&'static str>,
    /// The devices held now without a booking.
    pub(crate) device_sessions: crate::sessions::Sessions,
    /// The last still of each device someone looked at, in memory only.
    previews: previews::Previews,
    /// The kinds of device asked for in vain, for the pools that learn from them.
    kinds: kinds::Kinds,
    /// What Macs that went away listed, and the devices that left a Mac lately.
    remembered: numbers::Remembered,
    changes: changes::Changes,
    /// The holds administrators ended lately, and how that went.
    pub(crate) releases: crate::administration::holds::Releases,
    /// When each token was used last.
    pub(crate) token_uses: crate::accounts::TokenUses,
    /// What the hub says about itself in its status. Set once it listens.
    pub(crate) hub_info: std::sync::OnceLock<crate::status::HubInfo>,
    /// When the settings file was read again last, and whether it could be used.
    settings_reload: Mutex<Option<(i64, &'static str)>>,
    /// What the hub learnt from its events, for the alerts and the attention list.
    watch: Mutex<crate::alerts::Watch>,
    /// The lease channel keys the hub gave out.
    pub(crate) lease_keys: crate::http::LeaseKeys,
    pub uploads: crate::uploads::Uploads,
    /// Installations and removals of iOS runtimes and Android images asked of the Macs.
    pub(crate) components: crate::components::Jobs,
    /// Updates of the Macs' own Tether, asked for here or reported by a Mac.
    pub(crate) updates: crate::updates::Updates,
    /// Work that reads a stored build: sending one to a device for `install_app`, or hashing one
    /// for its first download. Kept apart from upload turns, which slow uploads hold for minutes.
    pub build_reads: crate::shares::Shares,
    /// Turns at inspecting a device, shared out by Mac rather than by person.
    pub inspections: crate::inspections::Inspections,
    pub sign_ins: crate::accounts::SignIns,
    /// Sign-in through the company's sign-in proxy, when `sign-in-proxy.json` configures it.
    pub(crate) sign_in_proxy: crate::sign_in_proxy::SignInProxy,
    pub(crate) mailer: Option<crate::mail::Mailer>,
    /// Log lines about requests anyone can send, at most one of each kind a minute.
    pub(crate) notices: crate::notices::Notices,
    /// Where the SSH tunnel's probe arrived, noted by every listener (`--tunnel`).
    pub(crate) tunnel_sightings: std::sync::OnceLock<Arc<crate::access::tunnel::Sightings>>,
    /// The operational history's settings and live state (see [`crate::operations`]).
    pub(crate) operations: crate::operations::Operations,
    /// The tags each Mac last gave its devices, by Mac and device, to say when a Mac comes back
    /// with others. In memory: a hub that starts again learns them anew.
    last_tags: Mutex<HashMap<String, HashMap<String, Vec<String>>>>,
    /// Counts the changes of the tags administrators give devices.
    tags_changed: tokio::sync::watch::Sender<u64>,
    /// Whether the last save of the members' sessions failed.
    sessions_unsaved: std::sync::atomic::AtomicBool,
    /// When to try saving the sessions again after a failure, in seconds since 1970.
    sessions_retry_at: std::sync::atomic::AtomicI64,
    pub state: StateDir,
    /// The database: load history and when each Mac was last seen.
    pub history: History,
    pub policy: OriginPolicy,
    pub trusted_proxies: HashSet<IpAddr>,
    pub shutdown: CancellationToken,
    /// The browser page served under `/h/<id>/`, if the hub was given one.
    pub page: Option<WebPage>,
    /// How long a device session waits for a holder who went away, on every Mac of the fleet
    /// that keeps sessions.
    pub session_grace: Duration,
    /// The share of processor or memory use above which a Mac of the fleet hands out no free
    /// device; `None` is no limit. Sent to each Mac that keeps sessions.
    pub load_limit: Option<u32>,
    /// How many devices agents may keep started on one Mac; `None` lets each Mac work it out
    /// from its memory.
    pub agent_devices: Option<u32>,
    /// The limits in force and the settings file they follow.
    settings: Mutex<crate::settings::Live>,
    /// What a launch of an app gets without asking, following `launch-defaults.json`.
    launch_defaults: Mutex<crate::launch_defaults::Live>,
    /// Which tokens reach which Macs, following `device-pools.json`. See [`Shared::pools`].
    pools: Mutex<pools::live::Live>,
    /// When the hub looked for Macs that stay away.
    looks: Mutex<retiring::Looks>,
    /// Macs and devices that left lately. Locked after `hosts`.
    away: Mutex<away::Away>,
    /// What each device token holds and waits for.
    pub(crate) holders: holders::Holders,
    /// How often an administrator did what the fleet page may do only so often.
    pub(crate) pace: crate::administration::Pace,
    /// Where alerts go, as the running hub has it.
    pub(crate) alerts: crate::alerts::Desk,
    /// The turns of the operator's admission program.
    pub(crate) admission_runs: crate::admission_command::Runs,
    registry: Mutex<Registry>,
    hosts: Mutex<HashMap<String, LiveHost>>,
    /// The device sessions members held lately, by member and session id, with when the hub last
    /// saw each. Only in memory, and nothing older than [`HOLD_REMEMBERED`].
    recent_holds: Mutex<HashMap<(String, String), i64>>,
    circuits: Mutex<HashMap<String, PendingCircuit>>,
    sessions: Mutex<HashMap<String, Session>>,
    counter: AtomicU64,
}

/// How many of a Mac's devices are free. On a Mac that keeps one person per device
/// (`sessions`), a device is free when nobody holds it and it is not unavailable, running or not.
/// On any other Mac: simulators and emulators that are not running, and real devices that are
/// connected. A running simulator counts as in use there; a real device is always running, so it
/// counts as free while connected. A device that is unavailable is never free.
pub fn free_devices(devices: &[DeviceSummary], sessions: bool) -> u32 {
    let free = devices
        .iter()
        .filter(|device| {
            if sessions {
                return device.session.is_none() && device.state != "unavailable";
            }
            match device.kind.as_str() {
                "physical" => device.state == "booted",
                _ => device.state == "shutdown",
            }
        })
        .count();
    u32::try_from(free).unwrap_or(u32::MAX)
}

/// How loaded a Mac is: `calm` when both processor and memory use are under [`BUSY_FROM`],
/// `overloaded` when either is above [`OVERLOADED_ABOVE`], `busy` in between, and `unknown`
/// without a recent report.
pub fn level(report: Option<LoadReport>) -> &'static str {
    let Some(report) = report else {
        return "unknown";
    };
    let highest = report.cpu_percent.max(report.memory_percent);
    if highest > OVERLOADED_ABOVE {
        "overloaded"
    } else if highest >= BUSY_FROM {
        "busy"
    } else {
        "calm"
    }
}

/// A load report as the fleet page reads it.
pub fn load_json(load: &LiveLoad, stale: bool) -> serde_json::Value {
    serde_json::json!({
        "cpu": round1(load.report.cpu_percent),
        "memory": round1(load.report.memory_percent),
        "memory_total_bytes": load.report.memory_total_bytes,
        "starting_device": load.report.starting_device,
        "reported_at": load.at,
        "stale": stale,
    })
}

/// `value` to one decimal place.
pub fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// Whether Mac `id`, connected with the token whose hash is `hash`, may stay connected: its record
/// is still in the fleet with that token, and the token is still allowed.
fn host_current(fleet: &Fleet, id: &str, hash: &str) -> bool {
    fleet.team.host_allowed(hash)
        && fleet
            .hosts
            .iter()
            .any(|record| record.id == id && record.token_hash == hash)
}

/// A variable of the hub's own environment, for `environment_from` in the launch defaults.
pub(crate) fn environment_value(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

pub(crate) fn pools_required() -> bool {
    std::env::var_os(REQUIRE_DEVICE_POOLS).is_some()
}

/// Use the same parser as the running hub before setup or a database upgrade.
pub(crate) fn check_pools(folder: &std::path::Path, required: bool) -> Result<(), String> {
    use std::io::ErrorKind;

    pools::Pools::load(folder, required)
        .map(|_| ())
        .map_err(|error| match error.kind() {
            ErrorKind::NotFound if required => format!(
                "{REQUIRE_DEVICE_POOLS} is set. Restore {} in the hub's state folder.",
                pools::FILE
            ),
            ErrorKind::InvalidData => error.to_string(),
            _ => crate::store::failed("read", &folder.join(pools::FILE), error).to_string(),
        })
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

impl Shared {
    pub fn new(
        state: StateDir,
        history: History,
        policy: OriginPolicy,
        trusted_proxies: HashSet<IpAddr>,
        page: Option<WebPage>,
        rules: FleetRules,
    ) -> std::io::Result<Self> {
        let (fleet, fingerprint) = state.load_with_fingerprint()?;
        let invites: Vec<&str> = fleet.identities().map(|(key, _)| key).collect();
        let sessions = state
            .load_sessions()?
            .into_iter()
            .filter(|session| {
                session.expires_at > now()
                    && invites.contains(&session.invite.as_str())
                    && session.proxy_since.is_some() == session.proxy_identity.is_some()
            })
            .map(|session| {
                (
                    session.hash,
                    Session {
                        invite: session.invite,
                        expires_at: session.expires_at,
                        opened: 0,
                        proxy: session.proxy_since.zip(session.proxy_identity).map(
                            |(since, identity)| sign_in_sessions::ProxySession { since, identity },
                        ),
                        cancel: CancellationToken::new(),
                    },
                )
            })
            .collect();
        let token_uses =
            crate::accounts::TokenUses::load(&history.database()).map_err(std::io::Error::other)?;
        Ok(Self {
            releases: Default::default(),
            token_uses,
            hub_info: Default::default(),
            settings_reload: Mutex::default(),
            disconnect_grace: tokio::sync::watch::Sender::new(fleet.team.disconnect_grace()),
            watches: Default::default(),
            bookings: crate::http::Bookings::load(&history)?,
            device_sessions: Default::default(),
            previews: Default::default(),
            kinds: Default::default(),
            remembered: Default::default(),
            changes: Default::default(),
            watch: Mutex::new(crate::alerts::Watch::begin(now(), &history)),
            lease_keys: Default::default(),
            sign_ins: crate::accounts::SignIns::default(),
            sign_in_proxy: crate::sign_in_proxy::SignInProxy::load(state.path())?,
            mailer: None,
            notices: crate::notices::Notices::default(),
            tunnel_sightings: std::sync::OnceLock::new(),
            direct_holds: Default::default(),
            minimum_client: tether_hub_link::client::MINIMUM_CLIENT,
            operations: Default::default(),
            sessions_unsaved: Default::default(),
            last_tags: Mutex::default(),
            tags_changed: tokio::sync::watch::Sender::new(0),
            sessions_retry_at: Default::default(),
            uploads: crate::uploads::Uploads::default(),
            components: Default::default(),
            updates: Default::default(),
            build_reads: crate::shares::Shares::new(BUILD_READS_EACH, BUILD_READS),
            inspections: crate::inspections::Inspections::new(INSPECTIONS_EACH_MAC, INSPECTIONS),
            pools: Mutex::new(pools::live::Live::start(state.path(), pools_required())?),
            looks: Mutex::new(retiring::Looks::starting(
                history.last_seen().into_values(),
                now(),
            )),
            state,
            history,
            policy,
            trusted_proxies,
            shutdown: CancellationToken::new(),
            page,
            session_grace: rules.session_grace,
            load_limit: rules.load_limit,
            agent_devices: rules.agent_devices,
            settings: Mutex::default(),
            launch_defaults: Mutex::default(),
            away: Mutex::default(),
            holders: Default::default(),
            pace: Default::default(),
            alerts: Default::default(),
            admission_runs: Default::default(),
            registry: Mutex::new(Registry {
                fleet,
                fingerprint,
                refused: false,
            }),
            hosts: Mutex::new(HashMap::new()),
            recent_holds: Mutex::default(),
            circuits: Mutex::new(HashMap::new()),
            sessions: Mutex::new(sessions),
            counter: AtomicU64::new(1),
        })
    }

    // MARK: Settings

    /// The limits in force now.
    pub fn limits(&self) -> crate::settings::Limits {
        lock(&self.settings).limits()
    }

    /// Every setting as it is in force, with its source. Nothing in it is secret.
    pub(crate) fn settings_view(&self) -> serde_json::Value {
        lock(&self.settings).view(|name| std::env::var_os(name), self.state.path())
    }

    /// Why `setting` cannot be changed on the fleet page now. None when it can.
    pub(crate) fn setting_closed(
        &self,
        setting: &crate::settings::Setting,
    ) -> Option<crate::settings::Closed> {
        lock(&self.settings).closed(setting)
    }

    /// When the settings file was read again last since the hub started, and with what result.
    pub(crate) fn settings_reload(&self) -> Option<(i64, &'static str)> {
        *lock(&self.settings_reload)
    }

    /// The operator's program that decides on new claims, if the hub has one. A run that goes on
    /// keeps the one it started with.
    pub(crate) fn admission_program(&self) -> Option<Arc<crate::admission_command::Program>> {
        lock(&self.settings).admission_program()
    }

    /// How many devices `token` may hold and wait for at once (`max_held` of its pools).
    pub(crate) fn max_held(&self, token: &str) -> Option<usize> {
        self.pools().max_held(token)
    }

    /// Whether claims of agents may go to this Mac: always, unless `agents-only-macs` is on and
    /// the Mac also serves people.
    fn routes_agents(&self, host: &LiveHost) -> bool {
        self.routes_agents_to(host.pool_mode())
    }

    fn routes_agents_to(&self, mode: pools::Mode) -> bool {
        mode != pools::Mode::Shared || !self.limits().agents_only_macs
    }

    /// How many requests wait for any of these devices, each a Mac's id and a device's id.
    pub(crate) fn waiting_for<'a>(
        &self,
        devices: impl Iterator<Item = (&'a str, &'a str)>,
    ) -> usize {
        let hosts = lock(&self.hosts);
        devices
            .filter_map(|(host, device)| hosts.get(host)?.queue.waiting(device))
            .map(|(count, _)| count)
            .sum()
    }

    /// The settings that differ from their default, for `status`.
    pub fn settings_shown(&self) -> std::collections::BTreeMap<String, String> {
        lock(&self.settings).shown()
    }

    /// Starts following `settings.json` with what the hub started with.
    pub fn apply_settings(&self, applied: crate::settings::Applied) {
        let mut live = crate::settings::Live::new(applied);
        live.mark(self.state.path());
        *lock(&self.settings) = live;
    }

    /// Replaces the limits in force. For tests and for a file that changed.
    #[cfg(test)]
    pub(crate) fn set_limits(&self, limits: crate::settings::Limits) {
        lock(&self.settings).set_limits(limits);
    }

    /// Reads `settings.json` again if it changed and applies the limits it holds. A file that is
    /// refused leaves the limits as they were and is journaled once.
    pub fn follow_settings(&self) {
        use crate::settings::Followed;
        let (failed, followed) = {
            let mut settings = lock(&self.settings);
            (settings.failing(), settings.follow(self.state.path()))
        };
        let result = match &followed {
            Followed::Same | Followed::StillRefused => None,
            Followed::Applied { .. } => Some("applied"),
            Followed::Refused(_) => Some("refused"),
        };
        if let Some(result) = result {
            *lock(&self.settings_reload) = Some((now(), result));
        }
        match followed {
            Followed::Same | Followed::StillRefused => {}
            Followed::Applied { limits, restart } => {
                if limits.is_empty() && restart.is_empty() && !failed {
                    return;
                }
                if !limits.is_empty() {
                    // A raised limit may let waiting requests in.
                    for host in lock(&self.hosts).values() {
                        host.queue.refresh();
                    }
                }
                let mut detail = crate::journal::Detail::default().reason("settings-json");
                detail.more = crate::journal::More::keys(limits.iter().chain(&restart));
                self.notices
                    .events
                    .record_detail(Event::Reloaded, None, detail);
                let mut said = Vec::new();
                if !limits.is_empty() {
                    said.push(format!("applied {}", limits.join(", ")));
                }
                if !restart.is_empty() {
                    said.push(format!("{} wait for a restart", restart.join(", ")));
                }
                if said.is_empty() {
                    // Whoever repaired the file is told that it worked.
                    said.push("it can be used again and changes nothing".to_owned());
                }
                crate::log_open(
                    crate::LogLevel::Info,
                    &format!("settings.json changed: {}", said.join("; ")),
                );
            }
            Followed::Refused(message) => {
                self.notices.events.record_detail(
                    Event::ReloadFailed,
                    None,
                    crate::journal::Detail::default().reason("settings-json"),
                );
                crate::log_warn(&format!("could not apply the settings file: {message}"));
            }
        }
    }

    /// The launch defaults in force.
    pub(crate) fn launch_defaults(&self) -> Arc<crate::launch_defaults::Defaults> {
        lock(&self.launch_defaults).current()
    }

    /// Reads `launch-defaults.json` again if it changed. A file that is refused leaves the
    /// defaults as they were and is journaled once.
    pub(crate) fn follow_launch_defaults(&self) {
        use crate::launch_defaults::Followed;
        let followed = lock(&self.launch_defaults).follow(self.state.path(), environment_value);
        let event = match followed {
            Followed::Same => return,
            Followed::Applied => {
                crate::log_open(
                    crate::LogLevel::Info,
                    "launch-defaults.json changed: applied",
                );
                Event::Reloaded
            }
            Followed::Refused(message) => {
                crate::log_warn(&format!("could not apply the launch defaults: {message}"));
                Event::ReloadFailed
            }
        };
        self.notices.events.record_detail(
            event,
            None,
            crate::journal::Detail::default().reason("launch-defaults-json"),
        );
    }

    /// Never held while taking another lock, except the events' own.
    pub(crate) fn watch(&self) -> MutexGuard<'_, crate::alerts::Watch> {
        lock(&self.watch)
    }

    pub fn next_number(&self) -> u64 {
        self.counter.fetch_add(1, Ordering::Relaxed)
    }

    // MARK: The fleet file

    /// The last step before serving. Publish the origin and, if requested, the first
    /// administrator together under the lock held since startup checked the roster.
    pub(crate) fn publish_startup(
        &mut self,
        guard: crate::store::Lock,
        fleet: Fleet,
        defaults: crate::launch_defaults::Live,
    ) -> std::io::Result<()> {
        self.state.save_locked(&guard, &fleet)?;
        let fingerprint = self.state.fingerprint();
        drop(guard);
        self.launch_defaults = Mutex::new(defaults);

        // No connections yet. Keep only sessions the final roster permits: assigning the
        // first administrator disables the old invite links.
        let invites: Vec<&str> = fleet.identities().map(|(key, _)| key).collect();
        lock(&self.sessions).retain(|_, session| invites.contains(&session.invite.as_str()));
        self.disconnect_grace
            .send_replace(fleet.team.disconnect_grace());
        *lock(&self.registry) = Registry {
            fleet,
            fingerprint,
            refused: false,
        };
        Ok(())
    }

    /// Reads `hub.json` again if it changed, then ends what it no longer allows: Macs removed or
    /// given a new token, and sessions whose invite was removed.
    pub fn refresh(&self) {
        let changed = {
            let mut restored = false;
            let mut keys = Vec::new();
            let mut registry = lock(&self.registry);
            let fingerprint = self.state.fingerprint();
            let changed = if fingerprint == registry.fingerprint {
                // The file in force is back in place of one that could not be read.
                restored = std::mem::take(&mut registry.refused);
                false
            } else {
                match self.state.load_with_fingerprint() {
                    Ok((fleet, fingerprint)) => {
                        let grace = fleet.team.disconnect_grace();
                        self.disconnect_grace.send_if_modified(|current| {
                            if *current == grace {
                                return false;
                            }
                            *current = grace;
                            true
                        });
                        // Apply the pause under the same lock as grants. Keep the
                        // registry locked so an older refresh cannot undo a resume.
                        for (id, host) in lock(&self.hosts).iter_mut() {
                            if let Some(record) = fleet.hosts.iter().find(|record| {
                                record.id == *id && record.token_hash == host.token_hash
                            }) && host.drain_agents != record.drain_agents
                            {
                                host.drain_agents = record.drain_agents;
                                host.queue.refresh();
                                self.notices.events.record_detail(
                                    if host.drain_agents {
                                        Event::Draining
                                    } else {
                                        Event::Resumed
                                    },
                                    Some(host.connection),
                                    crate::journal::Detail::mac(id, Some(&record.name)),
                                );
                            }
                        }
                        let retagged = tags::differ(&registry.fleet, &fleet);
                        keys = registry.fleet.changed_keys(&fleet);
                        registry.fleet = fleet;
                        // Revisions stay as they are, so nothing that runs is touched.
                        if retagged {
                            self.tags_changed.send_modify(|count| *count += 1);
                        }
                        registry.fingerprint = fingerprint;
                        registry.refused = false;
                        true
                    }
                    Err(error) => {
                        registry.refused = true;
                        self.notices.log(crate::notices::Kind::Config, || {
                            format!("could not read the fleet: {error}")
                        });
                        false
                    }
                }
            };
            // Under the lock, so that it stands before what the change lets in.
            if changed || restored {
                let mut detail = crate::journal::Detail::default().reason("hub-json");
                detail.more = crate::journal::More::keys(keys);
                self.notices
                    .events
                    .record_detail(Event::Reloaded, None, detail);
            }
            changed
        };
        if changed {
            crate::log_open(crate::LogLevel::Info, "the fleet changed; applying it");
            self.enforce();
        }
    }

    fn enforce(&self) {
        let fleet = self.fleet();
        self.watches.enforce(&fleet.team);
        for (id, host) in lock(&self.hosts).iter() {
            if !host_current(&fleet, id, &host.token_hash) {
                crate::log_open(
                    crate::LogLevel::Info,
                    &format!("Mac {id} was removed; disconnecting it"),
                );
                self.notices.events.record_detail(
                    Event::Removed,
                    Some(host.connection),
                    crate::journal::Detail::mac(id, Some(&host.label)),
                );
                self.operations.closing(host.connection, "removed");
                *lock(&host.close) = Some((
                    tether_hub_link::protocol::CLOSE_TOKEN_REVOKED,
                    MAC_REMOVED.into(),
                ));
                host.cancel.cancel();
            }
        }
        let invites: Vec<&str> = fleet.identities().map(|(key, _)| key).collect();
        let ended = {
            let mut sessions = lock(&self.sessions);
            let before = sessions.len();
            sessions.retain(|_, session| {
                let keep = invites.contains(&session.invite.as_str());
                if !keep {
                    session.cancel.cancel();
                }
                keep
            });
            before != sessions.len()
        };
        if ended {
            crate::log_open(
                crate::LogLevel::Info,
                "ended the sessions of removed or reset members",
            );
            self.save_sessions();
        }
        // Macs that keep sessions end those of members whose invite went.
        let members = self.members_message();
        for host in lock(&self.hosts).values().filter(|host| host.sessions) {
            if host.sender.try_send(members.clone()).is_err() {
                host.cancel.cancel();
            }
        }
    }

    /// Concurrent refreshes can enqueue snapshots in reverse order. A queued
    /// roster signals a change. Always resolve it against the current registry
    /// before sending, including after the initial welcome.
    pub fn outgoing_control(&self, queued: HubMessage) -> HubMessage {
        match queued {
            HubMessage::Members { .. } => self.members_message(),
            other => other,
        }
    }

    /// The ids of every member of the fleet now, one per invite.
    pub fn members_message(&self) -> HubMessage {
        let registry = lock(&self.registry);
        HubMessage::Members {
            members: registry
                .fleet
                .identities()
                .map(|(key, _)| secrets::member_id(key))
                .collect(),
            administrators: registry
                .fleet
                .team
                .administrator_keys()
                .map(secrets::member_id)
                .collect(),
        }
    }

    /// The ids of the Macs connected now.
    pub(crate) fn connected_hosts(&self) -> Vec<String> {
        lock(&self.hosts).keys().cloned().collect()
    }

    /// The Macs of the fleet whose tokens may connect, by id, with their names.
    pub(crate) fn enrolled_hosts(&self) -> Vec<(String, String)> {
        let registry = lock(&self.registry);
        registry
            .fleet
            .hosts
            .iter()
            .filter(|record| registry.fleet.team.host_allowed(&record.token_hash))
            .map(|record| (record.id.clone(), record.name.clone()))
            .collect()
    }

    pub fn fleet(&self) -> Fleet {
        lock(&self.registry).fleet.clone()
    }

    /// Whether a library token, by its SHA-256, still works: its owner is in the fleet and the
    /// token is neither deleted nor expired.
    pub(crate) fn allows_api_key(&self, hash: &str) -> bool {
        lock(&self.registry)
            .fleet
            .team
            .api_key_hash(hash, false)
            .is_some()
    }

    pub fn allows_device_agent(&self, hash: &str) -> bool {
        lock(&self.registry).fleet.team.device_key(hash).is_some()
    }

    /// The id of the person who made device token `hash`, which the hub shares turns by.
    pub(crate) fn device_owner(&self, hash: &str) -> Option<String> {
        let registry = lock(&self.registry);
        let team = &registry.fleet.team;
        team.actor(team.device_key(hash)?).map(|actor| actor.id)
    }

    /// The id of device token `hash`, for the event history and usage.
    pub(crate) fn device_token(&self, hash: &str) -> Option<String> {
        lock(&self.registry)
            .fleet
            .team
            .device_token_id(hash)
            .map(str::to_owned)
    }

    /// The name Mac `id` has in the fleet, for the event history.
    pub(crate) fn host_label(&self, id: &str) -> Option<String> {
        lock(&self.registry)
            .fleet
            .hosts
            .iter()
            .find(|record| record.id == id)
            .map(|record| record.name.clone())
    }

    pub(crate) fn device_principal(&self, hash: &str) -> Option<String> {
        lock(&self.registry)
            .fleet
            .team
            .device_key(hash)
            .map(secrets::member_id)
    }

    /// What `GET /api/v1/token` says about token `hash`: its own label, scope and expiry, the
    /// Macs its pools name (None without a pools file) and nothing of anyone else.
    pub(crate) fn token_status(&self, hash: &str) -> Option<serde_json::Value> {
        let registry = lock(&self.registry);
        let team = &registry.fleet.team;
        let token = team.token_status(hash)?;
        let rules = self.pools();
        let pools = rules.configured().then(|| {
            let macs: HashMap<_, _> = registry.fleet.pool_macs().collect();
            let mut pools = Vec::new();
            for record in &registry.fleet.hosts {
                let mac = macs.get(record.token_hash.as_str()).copied();
                if token.devices
                    && let Some(mode) = rules.mode_for(mac, token.id)
                {
                    pools.push(serde_json::json!({
                        "host": record.name, "mode": mode,
                        "maxLeaseSeconds": rules.max_lease_seconds(mac),
                    }));
                }
            }
            pools
        });
        Some(serde_json::json!({
            "kind": if token.devices { "device" } else { "library" },
            "scope": match (token.devices, token.write) {
                (true, true) => "devices and library changes",
                (true, false) => "devices",
                (false, true) => "library changes",
                (false, false) => "library",
            },
            "id": token.id,
            "label": token.label,
            "expiresAt": token.expires,
            "pools": pools,
        }))
    }

    // MARK: Macs

    /// The Mac a host token belongs to.
    pub fn authenticate_host(&self, token: &str) -> Option<HostRecord> {
        if !secrets::well_formed(token) {
            return None;
        }
        self.refresh();
        let registry = lock(&self.registry);
        // Every record is compared, so the time taken does not depend on which one matches.
        let mut found = None;
        for record in &registry.fleet.hosts {
            if secrets::matches(&record.token_hash, token)
                && registry.fleet.team.host_allowed(&record.token_hash)
            {
                found = Some(record.clone());
            }
        }
        found
    }

    /// The Mac whose token `token` is, when the token is known but no longer allowed (it
    /// expired): its refusal names the Mac, so that someone is told.
    pub(crate) fn expired_host(&self, token: &str) -> Option<HostRecord> {
        if !secrets::well_formed(token) {
            return None;
        }
        let registry = lock(&self.registry);
        let mut found = None;
        for record in &registry.fleet.hosts {
            if secrets::matches(&record.token_hash, token)
                && !registry.fleet.team.host_allowed(&record.token_hash)
            {
                found = Some(record.clone());
            }
        }
        found
    }

    /// Records a newly connected Mac, replacing (and disconnecting) an earlier connection of the
    /// same Mac, and returns the new connection's number. A Mac's token is checked when its socket
    /// opens and the Mac says hello up to ten seconds later: if the Mac was removed or given a new
    /// token in between, it is refused here and the connection it would replace stays.
    pub fn connect_host(
        &self,
        record: &HostRecord,
        sender: mpsc::Sender<HubMessage>,
        tether_version: String,
        features: HostFeatures,
        cancel: CancellationToken,
        close: Arc<Mutex<Option<(u16, String)>>>,
    ) -> Option<u64> {
        self.refresh();
        // Held while the Mac is added, so that a change to the fleet either comes first and is
        // seen here, or comes after and finds the Mac connected when it is enforced.
        let registry = lock(&self.registry);
        if !host_current(&registry.fleet, &record.id, &record.token_hash) {
            return None;
        }
        // A pause can land between token authentication and the hello.
        let record =
            registry.fleet.hosts.iter().find(|current| {
                current.id == record.id && current.token_hash == record.token_hash
            })?;
        let connection = self.attach_host(record, sender, tether_version, features, cancel, close);
        drop(registry);
        Some(connection)
    }

    fn attach_host(
        &self,
        record: &HostRecord,
        sender: mpsc::Sender<HubMessage>,
        tether_version: String,
        features: HostFeatures,
        cancel: CancellationToken,
        close: Arc<Mutex<Option<(u16, String)>>>,
    ) -> u64 {
        let connection = self.next_number();
        // Never downgrade a conflicting dedicated advertisement into a shared host.
        // A browser takes a device through the page of a Mac's host, which another machine
        // does not have.
        let browser_disabled =
            features.agents_only || features.single_use || !features.system.is_mac();
        let device_agent = features.sessions
            && features.admission
            && features.device_agent
            && (!browser_disabled || (features.agents_only && !features.manage_devices));
        let agents_only = device_agent && features.agents_only && !features.manage_devices;
        let live = LiveHost {
            label: record.name.clone(),
            browser_epoch: secrets::random_secret(),
            qa: qa::Slots::default(),
            drain_agents: record.drain_agents,
            updating: features.updating,
            browser_disabled,
            connection,
            token_hash: record.token_hash.clone(),
            sender,
            devices: Vec::new(),
            capacity: None,
            runtimes: None,
            reports_runtimes: features.runtimes,
            supports_components: features.components,
            components: None,
            supports_updates: features.updates,
            machine: None,
            updates: None,
            baselines: None,
            reports_baselines: features.baselines,
            creates: device_agent && agents_only && features.single_use && features.creates,
            catalog: None,
            making: None,
            supports_rescan: features.rescan,
            asks_unwanted: features.sessions && features.unwanted_devices && !features.single_use,
            last_rescan: None,
            disconnect_grace: features.sessions && features.disconnect_grace,
            tether_version,
            sessions: features.sessions,
            admission: features.sessions && features.admission,
            end_session: !browser_disabled && features.sessions && features.end_session,
            requires_session_id: features.transfer_session
                || features.confirm_sessions
                || features.disconnect_grace,
            transfer_session: !browser_disabled && features.sessions && features.transfer_session,
            manage_devices: !browser_disabled && features.sessions && features.manage_devices,
            restart_with_build: device_agent && features.restart_with_build,
            restart_settings: device_agent && features.restart_settings,
            saves_baselines: agents_only
                && features.single_use
                && features.saves_baselines
                && features.events,
            service_except: device_agent && features.service_except,
            android_tiers: device_agent && features.android_tiers,
            device_agent,
            app_control: device_agent && features.app_control,
            guest_tools: device_agent && features.guest_tools,
            flow_network: device_agent && features.flow_network,
            agents_only,
            single_use: agents_only && features.single_use,
            lease_idle: features.lease_idle,
            keeps_nothing: agents_only
                && features.single_use
                && features.keeps_nothing
                && features.events,
            lab_devices: lab_devices(&features),
            lab_builds: lab_devices(&features) && features.lab_builds,
            tiers: features.tiers,
            watching_off: features.watching_off,
            system: features.system,
            tags_compared: false,
            load: None,
            cancel,
            close,
            pairing: Arc::new(tokio::sync::Mutex::new(())),
            pairings: HashMap::new(),
            ends: HashMap::new(),
            last_members: HashMap::new(),
            unavailable: HashMap::new(),
            reports_events: features.events,
            reports_traits: features.traits,
            warmed: None,
            worker: None,
            worker_changed: false,
            screen_previews: !browser_disabled && features.sessions && features.screen_previews,
            previews: HashMap::new(),
            removals: HashMap::new(),
            pending_circuits: 0,
            agent_leases: HashMap::new(),
            cleaning: HashMap::new(),
            queue: queue::Queue::default(),
            agent_revisions: HashMap::new(),
            lease_features: if device_agent {
                lease_channel::features(&features)
            } else {
                Vec::new()
            },
            lease_port_list: features.lease_port_list,
            lease_metro: features.lease_metro,
        };
        let single_use = live.single_use;
        let mut hosts = lock(&self.hosts);
        lock(&self.away).connected(&record.id, &live);
        if let Some(previous) = hosts.insert(record.id.clone(), live) {
            // Until the new connection lists its devices, the old one's are away.
            lock(&self.away).left(&record.id, &previous);
            lock(&self.away).connected(&record.id, &hosts[&record.id]);
            self.notices.events.record_detail(
                Event::Disconnected,
                Some(previous.connection),
                crate::journal::Detail::mac(&record.id, Some(&record.name)).reason("replaced"),
            );
            *lock(&previous.close) = Some((
                tether_hub_link::protocol::CLOSE_REPLACED,
                "Another connection with this Mac's token took its place.".into(),
            ));
            previous.cancel.cancel();
            wake_owners(&hosts, &previous);
        }
        let mut connected = crate::journal::Detail::mac(&record.id, Some(&record.name));
        // A disposable worker leaves after each lease; alerts do not miss it when it does.
        if single_use {
            connected = connected.reason("single-use");
        }
        self.notices
            .events
            .record_detail(Event::Connected, Some(connection), connected);
        drop(hosts);
        self.history.seen(&record.id, now());
        connection
    }

    fn note_holds<'a>(&self, holds: impl Iterator<Item = (&'a str, &'a str)>) {
        let at = now();
        let mut recent = lock(&self.recent_holds);
        recent.retain(|_, seen| at - *seen <= HOLD_REMEMBERED);
        for (member, session) in holds {
            recent.insert((member.to_owned(), session.to_owned()), at);
        }
    }

    /// Whether `member` holds the device session `session` now, or did within the last hour.
    pub(crate) fn member_held(&self, member: &str, session: &str) -> bool {
        let wanted = (member.to_owned(), session.to_owned());
        if lock(&self.recent_holds)
            .get(&wanted)
            .is_some_and(|seen| now() - seen <= HOLD_REMEMBERED)
        {
            return true;
        }
        lock(&self.hosts)
            .values()
            .any(|host| member_holds(&host.devices).any(|held| held == (member, session)))
    }

    /// Forgets a Mac's connection, if it is still the current one.
    pub fn disconnect_host(&self, id: &str, connection: u64) {
        let reason = self.operations.close_reason(connection);
        let mut hosts = lock(&self.hosts);
        if hosts
            .get(id)
            .is_some_and(|host| host.connection == connection)
            && let Some(host) = hosts.remove(id)
        {
            host.cancel.cancel();
            lock(&self.away).left(id, &host);
            self.note_holds(member_holds(&host.devices));
            self.device_sessions.away(id, now());
            self.remembered.away(id, &host);
            self.settle_previews(id, None);
            wake_owners(&hosts, &host);
            let mut detail = crate::journal::Detail::mac(id, Some(&host.label));
            detail.reason = reason.map(str::to_owned);
            self.notices
                .events
                .record_detail(Event::Disconnected, Some(connection), detail);
            self.history.seen(id, now());
            self.history.holds(id, host.leaves_a_hold(reason));
        }
    }

    pub fn set_runtimes(
        &self,
        id: &str,
        connection: u64,
        inventory: Option<tether_hub_link::protocol::RuntimeInventory>,
    ) {
        let inventory = inventory.map(|report| report.bounded());
        if let Some(host) = lock(&self.hosts).get_mut(id)
            && host.connection == connection
            && host.reports_runtimes
        {
            host.runtimes = inventory;
            self.note_platforms(id, connection, host);
        }
    }

    /// Keeps what a Mac says about its iOS runtimes and Android images, and passes on how the
    /// requests ended.
    pub(crate) fn set_components(
        &self,
        id: &str,
        connection: u64,
        report: tether_components::Report,
    ) {
        let mut report = report.checked();
        report.machine = (report.machine).filter(|mark| tether_hub_link::machine::valid(mark));
        let mut hosts = lock(&self.hosts);
        if let Some(host) = hosts.get_mut(id)
            && host.connection == connection
            && host.supports_components
        {
            self.components.report(id, connection, &report);
            host.components = Some(report);
        }
    }

    /// The connected Macs, and whether each takes requests about components.
    pub(crate) fn component_hosts(&self) -> HashMap<String, bool> {
        lock(&self.hosts)
            .iter()
            .map(|(id, host)| (id.clone(), host.supports_components))
            .collect()
    }

    /// The connected Macs with what each last said about components.
    pub(crate) fn component_reports(&self) -> HashMap<String, Option<tether_components::Report>> {
        lock(&self.hosts)
            .iter()
            .map(|(id, host)| (id.clone(), host.components.clone()))
            .collect()
    }

    /// Sends a request to Mac `id`, once, and notes on which connection.
    pub(crate) fn send_component(&self, id: &str, request: &tether_components::Request) {
        let hosts = lock(&self.hosts);
        let sent = hosts
            .get(id)
            .filter(|host| host.supports_components && !host.cancel.is_cancelled())
            .filter(|host| {
                let message = HubMessage::Component(request.clone());
                host.sender.try_send(message).is_ok()
            })
            .map(|host| host.connection);
        self.components.sent(&request.id, id, sent);
    }

    /// Keeps what a Mac says about updates of its Tether, and answers it: how many holds agents
    /// have while the update keeps its devices back, or that the hub noted how it ended. That
    /// pause begins and ends here, under the same lock as grants, and leaves the administrator's
    /// alone.
    pub(crate) fn set_updates(&self, id: &str, connection: u64, report: tether_update::Report) {
        let report = report.checked();
        let mut hosts = lock(&self.hosts);
        let Some(host) = hosts
            .get_mut(id)
            .filter(|host| host.connection == connection && host.supports_updates)
        else {
            return;
        };
        let updating = (report.update.as_ref()).is_some_and(tether_update::Progress::pauses);
        if host.updating != updating {
            host.updating = updating;
            host.queue.refresh();
        }
        if let Some(news) = self.updates.report(id, &host.label, &report) {
            let from = crate::operations::host_events::Sender {
                mac: id,
                label: &host.label,
                connection,
                previous_end: None,
                worker: None,
            };
            let (reports, now) = (&self.operations.reports, tokio::time::Instant::now());
            if !reports.update(&self.notices.events, &from, news, now) {
                self.updates.owe(id);
            }
        }
        if let Some(update) = &report.update {
            let holds = updating.then_some(host.agent_leases.len() as u64);
            // A Mac that was not told goes on saying how its update ended.
            let owes = self.updates.owes_end(id, &update.id);
            if updating || (update.outcome.is_some() && !update.noted && !owes) {
                let noted = tether_update::Noted {
                    id: update.id.clone(),
                    holds,
                };
                let _ = host.sender.try_send(HubMessage::UpdateNoted(noted));
            }
        }
        host.updates = Some(report);
    }

    /// What the hub knows of Mac `id` for an update; None when it is not connected.
    pub(crate) fn update_host(&self, id: &str) -> Option<crate::updates::Target> {
        lock(&self.hosts)
            .get(id)
            .filter(|host| !host.cancel.is_cancelled())
            .map(|host| crate::updates::Target {
                version: host.tether_version.clone(),
                supported: host.supports_updates,
                allowed: host.updates.as_ref().map(|report| report.allowed),
                machine: (host.updates.as_ref()).and_then(|report| report.machine.clone()),
                running: (host.updates.as_ref()).is_some_and(|report| report.running().is_some()),
            })
    }

    /// Sends an update request to Mac `id`, once. False when it did not go out.
    pub(crate) fn send_update(&self, id: &str, request: tether_update::Request) -> bool {
        lock(&self.hosts)
            .get(id)
            .filter(|host| host.supports_updates && !host.cancel.is_cancelled())
            .is_some_and(|host| host.sender.try_send(HubMessage::Update(request)).is_ok())
    }

    pub fn set_baselines(
        &self,
        id: &str,
        connection: u64,
        report: tether_hub_link::baseline::report::Report,
    ) {
        let report = report.bounded();
        let learns = report.learns.clone();
        if let Some(host) = lock(&self.hosts).get_mut(id)
            && host.connection == connection
            && host.reports_baselines
        {
            let before = host.baselines.replace(report);
            if before.and_then(|before| before.learns) == learns {
                return;
            }
        } else {
            return;
        }
        if let Some(pool) = learns {
            self.tell_kinds(id, connection, &pool);
        }
    }

    pub fn rescan(&self, id: &str) -> Rescan {
        let mut hosts = lock(&self.hosts);
        let Some(host) = hosts.get_mut(id).filter(|host| host.supports_rescan) else {
            return Rescan::Unavailable;
        };
        if host
            .last_rescan
            .is_some_and(|last| last.elapsed() < tether_hub_link::protocol::RESCAN_INTERVAL)
        {
            return Rescan::Limited;
        }
        if host.sender.try_send(HubMessage::Rescan).is_err() {
            return Rescan::Busy;
        }
        host.last_rescan = Some(Instant::now());
        Rescan::Requested
    }

    pub fn attach_runtimes(&self, listing: &mut [serde_json::Value]) {
        let hosts = lock(&self.hosts);
        for row in listing {
            if row["connected"] == true
                && let Some(host) = row["id"].as_str().and_then(|id| hosts.get(id))
            {
                if let Some(inventory) = &host.runtimes {
                    row["runtimes"] = serde_json::json!(inventory);
                }
                if host.supports_rescan {
                    let wait = host.last_rescan.map_or(0, |last| {
                        tether_hub_link::protocol::RESCAN_INTERVAL
                            .as_secs()
                            .saturating_sub(last.elapsed().as_secs())
                    });
                    row["rescan_after"] = serde_json::json!(wait);
                }
            }
        }
    }

    /// What the Mac says of how much runs there, which comes with its devices: call it before
    /// [`Self::set_devices`], which wakes the queue.
    pub fn set_capacity(&self, id: &str, connection: u64, capacity: Option<MacCapacity>) {
        if let Some(host) = lock(&self.hosts).get_mut(id)
            && host.connection == connection
        {
            host.capacity = capacity
                .filter(|_| host.admission)
                .and_then(MacCapacity::bounded);
        }
    }

    /// Keeps a Mac's devices. Who holds them is kept only from a Mac that said it keeps
    /// sessions.
    #[cfg(test)]
    pub fn set_devices(&self, id: &str, connection: u64, devices: Vec<DeviceSummary>) {
        self.set_worker_devices(id, connection, devices, None);
    }

    pub(crate) fn worker_of(&self, id: &str, connection: u64) -> Option<WorkerPreparation> {
        lock(&self.hosts)
            .get(id)
            .filter(|host| host.connection == connection && !host.cancel.is_cancelled())
            .and_then(|host| host.worker.clone())
    }

    pub(crate) fn set_worker_devices(
        &self,
        id: &str,
        connection: u64,
        devices: Vec<DeviceSummary>,
        worker: Option<WorkerPreparation>,
    ) {
        // Check the full report outside the reservation lock, then install
        // it only if the reporting connection is still current.
        let Some((single_use, tags_compared)) = lock(&self.hosts)
            .get(id)
            .filter(|host| host.connection == connection)
            .map(|host| (host.single_use, host.tags_compared))
        else {
            return;
        };
        // Read before the hosts are locked: the registry's lock comes first.
        let known: HashSet<String> = if tags_compared {
            HashSet::new()
        } else {
            self.fleet()
                .hosts
                .iter()
                .map(|host| host.id.clone())
                .collect()
        };
        let exact = devices.iter().any(|device| {
            device
                .session
                .as_ref()
                .is_some_and(|hold| hold.id.is_some())
        });
        let mut devices = tether_hub_link::protocol::bounded_inventory(devices, single_use);
        let mut ended = Vec::new();
        let mut hosts = lock(&self.hosts);
        if let Some(host) = hosts.get_mut(id)
            && host.connection == connection
        {
            host.requires_session_id |= host.sessions && exact;
            let lab_host = host.lab_devices;
            devices.retain(|device| {
                device
                    .lab
                    .as_ref()
                    .is_none_or(|lab| lab_host && tether_hub_link::lab::valid_row(device, lab))
            });
            host.note_worker(&devices, worker);
            for device in &mut devices {
                // A browser-only host or a shared USB device cannot advertise
                // virtual automation features.
                if !host.device_agent || !matches!(device.kind.as_str(), "simulator" | "emulator") {
                    device.capabilities = Default::default();
                }
                if !host.reports_traits {
                    device.traits = Default::default();
                }
                if !host.sessions {
                    device.session = None;
                }
                if !host.admission {
                    device.start = None;
                }
            }
            lock(&self.away).listed(id, host, &devices);
            host.refresh_agent_revisions(&devices);
            let mut freed = HashSet::new();
            host.cleaning.retain(|device, pending| {
                let listed = pending.listed(device, &host.agent_revisions, &devices);
                if !listed {
                    freed.insert(pending.owner.principal.clone());
                }
                listed
            });
            // Stop live agent and inspection traffic on identity loss, even
            // when the Mac stays online. Keep the slot until the request
            // drops its lease so teardown cannot release a successor.
            for (device, slot) in &host.agent_leases {
                if let AgentSlot::Active {
                    revision,
                    cancelled,
                    ..
                } = slot
                    && !host.matches_agent(device, revision)
                {
                    cancelled.cancel();
                }
            }
            // A human takeover can precede the first agent report. Once
            // observed, the original Mac hold must also keep its session ID.
            // A pre-dispatch conflict still goes through candidate selection.
            for row in &devices {
                let (phase, cancelled, purpose) = match host.agent_leases.get_mut(&row.id) {
                    Some(AgentSlot::Active {
                        phase,
                        cancelled,
                        purpose,
                        ..
                    }) => (phase, cancelled, purpose),
                    Some(AgentSlot::Releasing {
                        phase, continuous, ..
                    }) => {
                        // The first inventory may arrive after the request to disconnect.
                        if *continuous {
                            *continuous = phase.follows(row);
                        }
                        continue;
                    }
                    _ => continue,
                };
                // Inspection cannot boot a guest. Cancel an outstanding open
                // even when the device revision survives a state transition.
                if *purpose == AgentPurpose::Inspection
                    && !matches!(phase, AgentPhase::Reserved)
                    && (row.state != "booted"
                        || row.start.is_some()
                        || row.unavailable_reason.is_some())
                {
                    cancelled.cancel();
                    continue;
                }
                if !phase.follows(row) {
                    cancelled.cancel();
                }
            }
            host.qa.observe(&host.devices, &devices);
            // A device someone held that the Mac no longer lists was lost during the hold. On a
            // disposable worker an empty list after its one hold is the ordinary end: the worker
            // reports a device it really lost itself (`cleanup_unconfirmed`). A Mac that has
            // reported the loss already, with its reason, is not repeated.
            for lost in host.devices.iter().filter(|old| {
                !host.single_use
                    && old.session.is_some()
                    && !devices.iter().any(|new| new.id == old.id)
                    && self
                        .operations
                        .reports
                        .sees_lost(id, &old.id, tokio::time::Instant::now())
            }) {
                self.notices.events.record_detail(
                    Event::DeviceAbsent,
                    Some(connection),
                    crate::journal::Detail::mac(id, Some(&host.label)).device(&lost.id),
                );
            }
            // The first devices of a connection. A Mac reads its settings when it starts, so its
            // tags change only with a new connection. An empty list says nothing yet.
            if !host.tags_compared && !devices.is_empty() {
                host.tags_compared = true;
                let tags: HashMap<_, _> = devices
                    .iter()
                    .filter(|device| device.lab.is_none())
                    .map(|device| (device.id.clone(), device.tags.clone()))
                    .collect();
                let mut last = lock(&self.last_tags);
                last.retain(|mac, _| known.contains(mac));
                let mut changed = 0;
                let (mut added, mut removed) = (BTreeSet::new(), BTreeSet::new());
                if let Some(before) = last.get(id) {
                    for (device, tags) in &tags {
                        let Some(old) = before.get(device).filter(|old| *old != tags) else {
                            continue;
                        };
                        changed += 1;
                        added.extend(tags.iter().filter(|tag| !old.contains(tag)).cloned());
                        removed.extend(old.iter().filter(|tag| !tags.contains(tag)).cloned());
                    }
                }
                last.insert(id.to_owned(), tags);
                if changed > 0 {
                    let mut detail =
                        crate::journal::Detail::mac(id, Some(&host.label)).number(changed);
                    detail.more = crate::journal::More::tags(added, removed);
                    self.notices
                        .events
                        .record_detail(Event::TagsChanged, Some(connection), detail);
                }
            }
            // Those of the report before too: a hold that ended is last seen now.
            self.note_holds(member_holds(&host.devices).chain(member_holds(&devices)));
            ended = self
                .device_sessions
                .observe(id, &host.label, &devices, now());
            let kept = self.limits().removed_devices;
            self.remembered.changed(id, host, &devices, now(), kept);
            if let Some((event, number)) = self.remembered.capacity(id, host, &devices) {
                self.notices.events.record_detail(
                    event,
                    Some(connection),
                    crate::journal::Detail::mac(id, Some(&host.label)).number(number),
                );
            }
            host.follow(&devices, now());
            host.devices = devices;
            self.note_platforms(id, connection, host);
            host.queue.inventory_changed(&host.agent_revisions);
            self.settle_previews(id, Some(host));
            for owner in freed {
                for other in hosts.values() {
                    other.queue.wake_owner(&owner);
                }
            }
        }
        drop(hosts);
        self.record_sessions(ended);
    }

    /// Keeps the sessions of people that ended, under the id the fleet knows each person by. Takes
    /// the registry, so never call it while holding the hosts.
    fn record_sessions(&self, ended: Vec<crate::sessions::Ended>) {
        if ended.is_empty() {
            return;
        }
        let people = lock(&self.registry).fleet.team.member_ids();
        for mut over in ended {
            if let Some(id) = over.facts.member.as_ref().and_then(|id| people.get(id)) {
                over.facts.member = Some(id.clone());
            }
            self.operations
                .session(over.facts, over.started, over.ended, over.reason);
        }
    }

    /// Read the inventory installed by this control loop under the agent
    /// reservation lock. Only that loop writes devices for this generation.
    /// A reported person blocks dispatch even for an earlier reservation.
    pub(crate) fn confirmed_sessions(&self, id: &str, connection: u64) -> Option<HubMessage> {
        use tether_hub_link::protocol::{ConfirmedSession, SESSION_HELD};
        let registry = lock(&self.registry);
        let members: HashSet<_> = registry
            .fleet
            .identities()
            .map(|(key, _)| secrets::member_id(key))
            .collect();
        let hosts = lock(&self.hosts);
        let host = hosts.get(id)?;
        if host.connection != connection
            || host.cancel.is_cancelled()
            || !host.sessions
            || host.browser_disabled
            || !host_current(&registry.fleet, id, &host.token_hash)
        {
            return None;
        }
        let mut seen = HashSet::new();
        let mut duplicates = HashSet::new();
        for row in &host.devices {
            if !seen.insert(&row.id) {
                duplicates.insert(&row.id);
            }
        }
        let sessions = host
            .devices
            .iter()
            .filter_map(|row| {
                let hold = row.session.as_ref()?;
                let member = &hold.member.as_ref()?.id;
                let session = hold.id.as_ref()?;
                if hold.holder != HOLDER_MEMBER
                    || hold.state != SESSION_HELD
                    || !members.contains(member)
                    || session.is_empty()
                    || row.id.is_empty()
                    || duplicates.contains(&row.id)
                    || row.unavailable_reason.is_some()
                    || row.state == "unavailable"
                {
                    return None;
                }
                Some(ConfirmedSession {
                    device: row.id.clone(),
                    member: member.clone(),
                    session: session.clone(),
                })
            })
            .collect();
        Some(HubMessage::ConfirmedSessions { sessions })
    }

    /// The virtual devices this Mac reports as unavailable that nobody holds or waits for here. None
    /// when it did not ask, or reports no such device.
    pub(crate) fn unwanted_devices(&self, id: &str, connection: u64) -> Option<HubMessage> {
        let hosts = lock(&self.hosts);
        let host = hosts.get(id).filter(|host| {
            host.connection == connection && !host.cancel.is_cancelled() && host.asks_unwanted
        })?;
        let closed = |row: &&DeviceSummary| {
            matches!(row.kind.as_str(), "simulator" | "emulator") && row.state == "unavailable"
        };
        host.devices.iter().find(closed)?;
        let devices = host
            .devices
            .iter()
            .filter(closed)
            .filter(|row| {
                row.session.is_none()
                    && row.start.is_none()
                    && !host.agent_leases.contains_key(&row.id)
                    && host.queue.waiting(&row.id).is_none()
            })
            .map(|row| row.id.clone())
            .collect();
        Some(HubMessage::UnwantedDevices { devices })
    }

    /// Keeps a Mac's load report as its latest and adds it to the history.
    pub fn set_load(&self, id: &str, connection: u64, report: LoadReport) {
        let report = report.sanitized();
        let reading = {
            let mut hosts = lock(&self.hosts);
            let Some(host) = hosts
                .get_mut(id)
                .filter(|host| host.connection == connection)
            else {
                return;
            };
            let blocked = host.overloaded_until(self.load_limit).is_some();
            host.load = Some(LiveLoad {
                report,
                received: Instant::now(),
                at: now(),
            });
            if blocked && host.overloaded_until(self.load_limit).is_none() {
                host.queue.refresh();
            }
            Reading {
                load: report,
                devices: u32::try_from(host.devices.len()).unwrap_or(u32::MAX),
                free: free_devices(&host.devices, host.sessions),
            }
        };
        self.history.record(id, reading, now());
    }

    pub fn browser_disabled(&self, id: &str) -> bool {
        lock(&self.hosts)
            .get(id)
            .is_some_and(|host| host.browser_disabled)
    }

    /// Why nobody takes a device of machine `id` in a browser.
    pub fn reserved(&self, id: &str) -> crate::page::Missing {
        match lock(&self.hosts).get(id) {
            Some(host) if !host.system.is_mac() => crate::page::Missing::NoBrowser,
            _ => crate::page::Missing::Reserved,
        }
    }

    /// Whether `id` names a Mac of the fleet, connected or not.
    pub fn knows_host(&self, id: &str) -> bool {
        self.refresh();
        lock(&self.registry)
            .fleet
            .hosts
            .iter()
            .any(|record| record.id == id)
    }

    /// The Mac's cancellation token if it is connected.
    pub fn host_cancel(&self, id: &str) -> Option<CancellationToken> {
        lock(&self.hosts).get(id).map(|host| host.cancel.clone())
    }

    /// Each Mac of the fleet with its connection state, load and devices, in the fleet's order.
    pub fn listing(&self) -> Vec<serde_json::Value> {
        self.device_listing(false)
    }

    pub fn device_listing(&self, include_builds: bool) -> Vec<serde_json::Value> {
        self.build_listing(include_builds, None, false)
    }

    /// The Macs `device-pools.json` names `name`.
    pub(crate) fn macs_of_pool(&self, name: &str) -> Vec<String> {
        self.pools().macs_named(name)
    }

    /// Every pool name in `device-pools.json`.
    pub(crate) fn pool_names(&self) -> Vec<String> {
        self.pools().names()
    }

    /// Whether the operator wrote a device pool file: without one, no token gets a real device.
    pub(crate) fn has_device_pools(&self) -> bool {
        self.pools().configured()
    }

    /// Internal agent selection snapshot. Never expose connection generations
    /// or provisional agent reservations as Mac-reported browser sessions.
    pub(crate) fn agent_listing<'a>(
        &self,
        viewer: impl Into<Viewer<'a>>,
    ) -> Vec<serde_json::Value> {
        self.build_listing(false, Some(viewer.into()), false)
    }

    /// Only the hub's local status socket can see host-wide reservation counts.
    pub(crate) fn operator_listing(&self) -> Vec<serde_json::Value> {
        self.build_listing(false, None, true)
    }

    fn build_listing(
        &self,
        include_builds: bool,
        viewer: Option<Viewer<'_>>,
        operator: bool,
    ) -> Vec<serde_json::Value> {
        self.refresh();
        let last_seen = self.history.last_seen();
        let retention = operator.then(|| self.retention()).flatten();
        let fleet = self.fleet();
        let agent = match viewer.map(|viewer| viewer.seeing(&fleet.team)) {
            None => None,
            // Nobody's list, never the one the hub's own pages read.
            Some(None) => return Vec::new(),
            Some(Some(seeing)) => Some((seeing, fleet.pool_macs().collect::<HashMap<_, _>>())),
        };
        let rules = self.pools();
        // Members are named as the hub names them now, not as the Mac heard it at pairing.
        let names: HashMap<String, String> = fleet
            .identities()
            .map(|(key, name)| (secrets::member_id(key), name.to_owned()))
            .collect();
        let hosts = lock(&self.hosts);
        let mut installs = Vec::new();
        let mut listing: Vec<serde_json::Value> = fleet
            .hosts
            .iter()
            .enumerate()
            .map(|(host_index, record)| {
                let live = hosts.get(&record.id);
                let sessions = live.is_some_and(|host| host.sessions);
                let mut devices = live.map(|host| host.devices.clone()).unwrap_or_default();
                for (index, device) in devices.iter_mut().enumerate() {
                    let Some(session) = device.session.as_mut() else { continue };
                    session.installation_event = None;
                    let receipt = session.installation.take();
                    if session.holder == HOLDER_MEMBER
                        && let Some(member) = session.member.as_mut()
                        && let Some(name) = names.get(&member.id)
                    {
                        member.name = name.clone();
                        if include_builds && session.id.is_some() && let Some(receipt) = receipt {
                            installs.push((host_index, index, receipt));
                        }
                    }
                }
                // Join the hub's tags to the Mac's for filters, pools and bookings, as at dispatch.
                let mut sources = Vec::new();
                for (index, device) in devices.iter_mut().enumerate() {
                    let given = record.device_tags.get(&device.id);
                    if let Some(joined) = given.and_then(|given| given.joined(device)) {
                        device.tags = joined.tags;
                        sources.push((index, joined.sources));
                    }
                }
                let load = live.and_then(|host| host.load);
                let observed = Instant::now();
                let stale = load.is_none_or(|load| observed.duration_since(load.received) > LOAD_STALE_AFTER);
                let fresh = load.and_then(|load| load.admission_report(observed));
                let admission = live.is_some_and(|host| host.admission);
                // Which readings are over the fleet's limit, from the same report the Mac decides
                // with; only for a Mac that applies the limit, and only while the report is
                // recent (the Mac refuses nothing without one either).
                let overload = fresh
                    .filter(|_| admission)
                    .zip(self.load_limit)
                    .map(|(load, limit)| admission::overload(&load, limit))
                    .filter(|over| over.any())
                    .map(|over| serde_json::json!({ "cpu": over.cpu, "memory": over.memory }));
                let mut row = serde_json::json!({
                    "id": record.id,
                    "name": record.name,
                    "connected": live.is_some(),
                    "tether_version": live.map(|host| host.tether_version.clone()),
                    "last_seen": if live.is_some() { Some(now()) } else { last_seen.get(&record.id).copied() },
                    "load": load.map(|load| load_json(&load, stale)),
                    "level": level(load.filter(|_| !stale).map(|load| load.report)),
                    "free": free_devices(&devices, sessions),
                    "total": devices.len(),
                    // Whether the Mac keeps one person per device: each device then says who
                    // holds it in `session` (none when free).
                    "sessions": sessions,
                    "disconnect_grace": live.is_some_and(|host| host.disconnect_grace),
                    // Whether the Mac applies the fleet's load limit, and which of its readings
                    // are over it now (none when it is under, or does not apply it).
                    "admission": admission,
                    "load_limit": self.load_limit.filter(|_| admission),
                    "overload": overload,
                    // Whether a member may end their own session on this Mac from the fleet page.
                    "ends_sessions": live.is_some_and(|host| host.end_session),
                    "transfers_sessions": live.is_some_and(|host| host.transfer_session),
                    "manages_devices": live.is_some_and(|host| host.manage_devices),
                    "device_agent": live.is_some_and(|host| host.device_agent),
                    "restart_with_build": live.is_some_and(|host| host.restart_with_build),
                    "restart_settings": live.is_some_and(|host| host.restart_settings),
                    "devices": devices,
                });
                for (index, sources) in sources {
                    row["devices"][index]["tag_sources"] = serde_json::json!(sources);
                }
                if operator {
                    let current = live.filter(|host| {
                        host.token_hash == record.token_hash && !host.cancel.is_cancelled()
                    });
                    row["agent_draining"] = current.map_or(record.drain_agents, |host| host.drain_agents).into();
                    row["agent_slots"] = serde_json::json!(current.map(|host| host.agent_leases.len()));
                    if let Some(report) = live.and_then(|host| host.updates.as_ref()) {
                        crate::updates::describe(&mut row, report);
                    }
                    if let (None, Some(rules)) = (live, &retention) {
                        let seen = last_seen.get(&record.id).copied();
                        match rules.fate(record, seen, now()) {
                            retiring::Fate::Leaves(at) => row["retires_at"] = at.into(),
                            retiring::Fate::Stays(kept) => {
                                row["kept_because"] = kept.as_str().into();
                            }
                            retiring::Fate::Open => {}
                        }
                    }
                }
                // Said only by a Mac that refuses something, so a list from before reads the same.
                if let Some(host) = live {
                    if host.tiers != Default::default() {
                        row["service_tiers"] = serde_json::json!(host.tiers.names());
                    }
                    if host.watching_off {
                        row["watching"] = false.into();
                    }
                    if let Some(system) = host.system.word() {
                        row["system"] = system.into();
                    }
                    if let Some(capacity) = &host.capacity {
                        row["capacity"] = serde_json::json!(capacity);
                    }
                }
                if live.is_some_and(|host| host.browser_disabled) {
                    row["browser_disabled"] = true.into();
                }
                // For people alone: an agent reads the screen of the device it holds.
                if let (None, Some(host)) = (&agent, live) {
                    for (index, device) in devices.iter().enumerate() {
                        if host.offers_preview(&device.id) {
                            row["devices"][index]["preview"] = true.into();
                        }
                    }
                }
                // Only this snapshot emits revisions. Every inspection, immediate
                // claim and queued claim resolves its target here before admission.
                // A reconnect creates new revisions even for an identical device.
                if let (Some((seeing, macs)), Some(host)) = (&agent, live) {
                    let mode = host.pool_mode();
                    let mac = macs.get(host.token_hash.as_str()).copied();
                    if !seeing.any(|token| rules.allows(mac, token, mode)) {
                        row["device_agent"] = false.into();
                        return row;
                    }
                    let names = rules.names_of(mac);
                    if !names.is_empty() {
                        row["pools"] = serde_json::json!(names);
                    }
                    if let Some(location) = rules.device_location(mac) {
                        row["device_location"] = serde_json::json!(location);
                    }
                    if host.service_except {
                        row["service_except"] = true.into();
                    }
                    if host.android_tiers {
                        row["emulator_tiers"] = serde_json::json!(host.tiers.names());
                    }
                    if let Some(limit) = rules.max_lease_seconds(mac) {
                        row["agent_max_lease_seconds"] = limit.get().into();
                    }
                    // How long a hold here lasts without a request. A Mac that does not take the
                    // hub's limit keeps its own, and the hub still ends one earlier.
                    let idle = self.limits().lease_idle;
                    let usual = tether_hub_link::agent::IDLE.as_secs();
                    let idle = if host.lease_idle { idle } else { idle.min(usual) };
                    if idle != usual {
                        row["agent_idle_seconds"] = idle.into();
                    }
                    row["lease_allow"] = serde_json::json!(Self::lease_allow(&rules, mac, host));
                    // A restricted port list can allow other ports but leave out Metro's.
                    row["metro_port"] = Self::metro_port(&rules, mac, host).into();
                    row["agent_draining"] = host.drain_agents.into();
                    if host.updating {
                        row["agent_updating"] = true.into();
                    }
                    row["agents_only"] = host.agents_only.into();
                    row["single_use"] = (host.single_use && devices.len() == 1).into();
                    if host.keeps_nothing {
                        row["keeps_nothing"] = true.into();
                    }
                    if host.saves_baselines && rules.saves_baselines(mac) {
                        row["save_baseline"] = true.into();
                    }
                    if !self.routes_agents(host) {
                        row["agents_excluded"] = true.into();
                    }
                    if let Some(report) = &host.baselines {
                        row["baselines"] = serde_json::json!(report);
                        // The word of its pool is for the hub alone.
                        if let Some(shown) = row["baselines"].as_object_mut() {
                            shown.remove("learns");
                        }
                    }
                    row["agent_load"] = level(fresh).into();
                    row["agent_starting"] = fresh.is_some_and(|report| report.starting_device).into();
                    for (index, device) in devices.iter().enumerate() {
                        // A lab phone shows only to a token whose pool names it. While someone
                        // holds it or the Mac cleans it, it is listed as taken, and `agent_cold`
                        // refuses every claim until the Mac says it is ready.
                        let lab_state = device.lab.as_ref().map(|lab| lab.state.as_str());
                        let granted = (lab_state.is_none()
                            || seeing.any(|token| rules.allows_lab(mac, token, device)))
                            && rules.allows_tags(mac, device);
                        if lab_state.is_some() && !granted {
                            // For `devices explain` alone, which says why.
                            row["devices"][index]["pool_refused"] = true.into();
                        }
                        if matches!(lab_state, Some("held" | "cleaning")) {
                            row["devices"][index]["reserved"] = true.into();
                        }
                        let made = seeing.has(|hash| host.made_for(&device.id, hash));
                        if made {
                            row["devices"][index]["made_for_booking"] = true.into();
                        }
                        if granted
                            && (made || !host.creates)
                            && let Some(revision) = host.agent_revisions.get(&device.id)
                        {
                            row["devices"][index]["revision"] = revision.clone().into();
                            if let Some(profile)=rules.profile(mac,&record.id,device){
                                row["devices"][index]["declared"]=serde_json::json!(profile);
                            }
                        }
                        if host.takes_no_grants() && host.agent_leases.contains_key(&device.id) {
                            row["devices"][index]["agent_held"] = true.into();
                        }
                        if let Some((waiting, priority)) = host.queue.waiting(&device.id) {
                            row["devices"][index]["queue"] =
                                serde_json::json!({"waiting": waiting, "priority": priority});
                        }
                        if host.agent_leases.contains_key(&device.id) || host.queue.pending(&device.id) {
                            row["devices"][index]["reserved"] = true.into();
                        }
                    }
                }
                row
            })
            .collect();
        drop(hosts);
        if !installs.is_empty() {
            let database = self.history.database();
            for (host, device, receipt) in installs {
                let device = &mut listing[host]["devices"][device];
                if let Some(platform) = device["platform"].as_str()
                    && let Some(build) =
                        crate::library::installed_build(&database, &receipt, platform)
                {
                    device["session"]["build"] = build;
                }
            }
        }
        listing
    }

    // Called with the hosts lock held, so an answer or socket writer can
    // only see the command after it has a reply slot. Never wait for space
    // behind a stalled writer or replay the command on another connection.
    fn queue_control<'a, T>(
        &'a self,
        id: &'a str,
        host: &mut LiveHost,
        request: u64,
        message: HubMessage,
        budget: ControlBudget,
        replies: fn(&mut LiveHost) -> &mut ControlReplies<T>,
    ) -> Result<ControlWait<'a, T>, String> {
        budget.check(&host.cancel)?;
        host.sender.try_send(message).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => "The Mac is busy. Try again shortly.",
            mpsc::error::TrySendError::Closed(_) => "This Mac is not connected to the hub.",
        })?;
        let (sender, answer) = oneshot::channel();
        replies(host).insert(
            request,
            ControlReply {
                budget: budget.clone(),
                sender,
            },
        );
        Ok(ControlWait {
            shared: self,
            host: id,
            connection: host.connection,
            cancel: host.cancel.clone(),
            request,
            budget,
            replies,
            answer,
        })
    }

    /// A queued command can outlive its caller, permission or connection.
    /// Check it immediately before committing it to the control socket.
    pub(crate) fn control_current(&self, id: &str, connection: u64, message: &HubMessage) -> bool {
        let mut hosts = lock(&self.hosts);
        let Some(host) = hosts
            .get_mut(id)
            .filter(|host| host.connection == connection && !host.cancel.is_cancelled())
        else {
            return false;
        };
        let budget = match message {
            HubMessage::OpenCircuit { circuit }
            | HubMessage::OpenAgentCircuit { circuit, .. }
            | HubMessage::OpenLeaseChannel { circuit, .. }
            | HubMessage::OpenLeaseScreen { circuit, .. } => {
                return lock(&self.circuits)
                    .get(circuit)
                    .is_some_and(|pending| pending.host == id && pending.current(connection));
            }
            HubMessage::StartPairing { request, .. } => {
                host.pairings.get(request).map(|reply| &reply.budget)
            }
            HubMessage::EndSession { request, .. }
            | HubMessage::TransferSession { request, .. } => {
                host.ends.get(request).map(|reply| &reply.budget)
            }
            HubMessage::ScreenPreview { request, .. } => {
                host.previews.get(request).map(|reply| &reply.budget)
            }
            HubMessage::RemoveBaseline { request, .. } => {
                host.removals.get(request).map(|reply| &reply.budget)
            }
            HubMessage::CreateDevice { booking, .. } => return host.still_ordered(booking),
            _ => return true,
        };
        budget.is_some_and(|budget| budget.check(&host.cancel).is_ok())
    }

    // MARK: Pairing

    /// Asks Mac `id` to open a pairing for `requester`, a browser of `member`, and waits for its
    /// code. One request per Mac at a time.
    pub async fn request_pairing(
        &self,
        id: &str,
        requester: String,
        member: &Member,
    ) -> Result<String, String> {
        let budget = ControlBudget::new(member, PAIRING_TIMEOUT);
        let (gate, cancel) = lock(&self.hosts)
            .get(id)
            .map(|host| (host.pairing.clone(), host.cancel.clone()))
            .ok_or_else(|| "This Mac is not connected to the hub.".to_owned())?;
        let _turn = budget.wait(&cancel, gate.lock()).await?;
        let request = self.next_number();
        let wait = {
            let mut hosts = lock(&self.hosts);
            let host = hosts
                .get_mut(id)
                .ok_or_else(|| "This Mac is not connected to the hub.".to_owned())?;
            if host.browser_disabled {
                let why = if host.system.is_mac() {
                    crate::page::Missing::Reserved
                } else {
                    crate::page::Missing::NoBrowser
                };
                return Err(why.sentence().into());
            }
            if !Arc::ptr_eq(&gate, &host.pairing) {
                return Err("This Mac reconnected. Request another pairing code.".into());
            }
            let message = HubMessage::StartPairing {
                request,
                requester,
                member: Some(MemberRef {
                    id: member.id.clone(),
                    name: member.name.clone(),
                }),
            };
            self.queue_control(id, host, request, message, budget, |host| {
                &mut host.pairings
            })?
        };
        wait.receive().await
    }

    /// Delivers a Mac's answer to pairing request `request`.
    pub fn answer_pairing(
        &self,
        id: &str,
        connection: u64,
        request: u64,
        result: Result<String, String>,
    ) {
        if let Some(host) = lock(&self.hosts).get_mut(id)
            && host.connection == connection
            && let Some(reply) = host.pairings.remove(&request)
        {
            let _ = reply.sender.send(result);
        }
    }

    // MARK: Ending a session

    pub async fn change_session(
        &self,
        id: &str,
        member: &Member,
        device: &str,
        session: Option<&str>,
        admin: bool,
        replacement: Option<&str>,
    ) -> Result<(), String> {
        let budget = ControlBudget::new(member, END_TIMEOUT);
        let request = self.next_number();
        let wait = {
            let mut hosts = lock(&self.hosts);
            let host = hosts
                .get_mut(id)
                .ok_or_else(|| "This Mac is not connected to the hub.".to_owned())?;
            if replacement.is_none() && !host.end_session {
                return Err(
                    "This Mac runs an older Tether that cannot end a session from here; open the device and end it there.".to_owned(),
                );
            }
            const CHANGED: &str = "The session changed. Refresh and choose it again.";
            let mut matching = host.devices.iter().filter(|entry| entry.id == device);
            let reported = matching
                .next()
                .and_then(|entry| entry.session.as_ref())
                .ok_or(CHANGED)?;
            if matching.next().is_some()
                || host.cancel.is_cancelled()
                || member.cancel.is_cancelled()
                || reported.id.as_deref() != session
                || (session.is_none() && host.requires_session_id)
            {
                return Err(CHANGED.into());
            }
            let owner = reported
                .member
                .as_ref()
                .filter(|_| {
                    reported.holder == HOLDER_MEMBER
                        && matches!(reported.state.as_str(), "held" | "waiting")
                })
                .ok_or("Only fleet member sessions can be ended here.")?;
            if owner.id != member.id && (!admin || session.is_none()) {
                return Err("Only an administrator can end another member's exact session.".into());
            }
            let target = session.map(|session| tether_hub_link::protocol::SessionTarget {
                id: session.to_owned(),
                administrator: owner.id != member.id,
            });
            let message = if let Some(replacement) = replacement {
                if !host.transfer_session || !admin {
                    return Err("Session takeover is unavailable.".into());
                }
                let target = target
                    .filter(|target| target.administrator && reported.state == "held")
                    .ok_or("Choose another member's connected session.")?;
                HubMessage::TransferSession {
                    request,
                    administrator: tether_hub_link::MemberRef {
                        id: member.id.clone(),
                        name: member.name.clone(),
                    },
                    device: device.to_owned(),
                    session: target.id,
                    replacement: replacement.to_owned(),
                }
            } else {
                HubMessage::EndSession {
                    target,
                    request,
                    member: member.id.clone(),
                    device: device.to_owned(),
                }
            };
            self.queue_control(id, host, request, message, budget, |host| &mut host.ends)?
        };
        wait.receive().await
    }

    /// Delivers a Mac's answer to end request `request`.
    pub fn answer_end(&self, id: &str, connection: u64, request: u64, result: Result<(), String>) {
        if let Some(host) = lock(&self.hosts).get_mut(id)
            && host.connection == connection
            && let Some(reply) = host.ends.remove(&request)
        {
            let _ = reply.sender.send(result);
        }
    }

    // MARK: Circuits

    /// Whether `device` on Mac `id` is being let go at the end of an agent connection or an
    /// inspection, which takes seconds at most.
    pub(crate) fn agent_releasing(&self, id: &str, device: &str) -> bool {
        lock(&self.hosts).get(id).is_some_and(|host| {
            matches!(
                host.agent_leases.get(device),
                Some(AgentSlot::Releasing { .. })
            )
        })
    }

    fn end_agent_lease(
        &self,
        id: &str,
        connection: u64,
        device: &str,
        lease: Option<&AgentLease<'_>>,
    ) {
        let mut hosts = lock(&self.hosts);
        let mut owner = None;
        if let Some(host) = hosts.get_mut(id)
            && host.connection == connection
        {
            if let Some(slot) = host.agent_leases.remove(device) {
                self.notices.events.record_detail(
                    Event::Returned,
                    Some(connection),
                    crate::journal::Detail::mac(id, Some(&host.label)).device(device),
                );
                if let Some(pending) = lease.and_then(|lease| lease.cleanup(host, &slot)) {
                    host.cleaning.insert(device.to_owned(), pending);
                } else {
                    owner = slot.owner().cloned();
                }
            }
            host.made_ended(device);
            if host.capacity.is_some() {
                // The place it had on the Mac may be what a request for another device waits for.
                host.queue.refresh();
            } else {
                host.queue.wake(device);
            }
        }
        // The account has room again: its requests waiting for any device on any Mac try again.
        if let Some(owner) = owner {
            for host in hosts.values() {
                host.queue.wake_owner(&owner);
            }
        }
    }

    /// Asks Mac `id` for a circuit and waits until it is claimed.
    pub async fn open_circuit(&self, id: &str) -> Result<Circuit, CircuitError> {
        self.dispatch_circuit(id, None, None)?.receive().await
    }

    #[cfg(test)]
    pub(crate) fn reserve_agent<'a>(
        &'a self,
        id: &'a str,
        device: &'a str,
        revision: &str,
    ) -> Result<AgentLease<'a>, CircuitError> {
        self.reserve_agent_for(id, device, revision, None)
    }

    /// Like [`Self::reserve_agent`] for an account's booking: the device counts toward
    /// `devices-per-account`, and the check and the grant are one step under the hosts lock.
    pub(crate) fn reserve_agent_for<'a>(
        &'a self,
        id: &'a str,
        device: &'a str,
        revision: &str,
        owner: Option<&str>,
    ) -> Result<AgentLease<'a>, CircuitError> {
        let mut hosts = lock(&self.hosts);
        let counts = self.apply_account_limit(&hosts);
        let host = hosts
            .get_mut(id)
            .filter(|host| self.routes_agents(host))
            .ok_or(CircuitError::NotConnected)?;
        host.check_reservation(device, revision, AgentPurpose::Automation, self.load_limit)?;
        if owner.is_some_and(|owner| counts.full(owner, host.device_platform(device))) {
            return Err(CircuitError::AccountFull);
        }
        let lease = self.grant_locked(host, id, device, revision, AgentPurpose::Automation, owner);
        if owner.is_some() {
            self.apply_account_limit(&hosts);
        }
        Ok(lease)
    }

    pub(crate) fn reserve_inspection<'a>(
        &'a self,
        id: &'a str,
        device: &'a str,
        revision: &str,
    ) -> Result<AgentLease<'a>, CircuitError> {
        let mut hosts = lock(&self.hosts);
        self.apply_account_limit(&hosts);
        let host = hosts.get_mut(id).ok_or(CircuitError::NotConnected)?;
        self.reserve_locked(host, id, device, revision, AgentPurpose::Inspection)
    }

    /// Every reason a claim of `device` would meet now, in the order [`LiveHost::check_reservation`]
    /// and the queue meet them; none when the device is free. `owner` is the account that would
    /// claim it, and `ticket` its place in the queue when it waits already.
    ///
    /// A snapshot only. Do not allocate a ticket, probe a Mac or grant a lease.
    pub(crate) fn blockers(
        &self,
        id: &str,
        device: &str,
        revision: &str,
        owner: Option<&str>,
        ticket: Option<&Arc<tokio::sync::Notify>>,
    ) -> Vec<Code> {
        let hosts = lock(&self.hosts);
        let counts = self.apply_account_limit(&hosts);
        let Some(host) = hosts.get(id) else {
            return vec![Code::HostOffline];
        };
        if !self.routes_agents(host) {
            return vec![Code::MacNotForAgents];
        }
        if !host.matches_agent(device, revision) {
            return vec![Code::StaleRevision];
        }
        let mut found = Vec::new();
        let mut add = |blocked: bool, code: Code| {
            if blocked {
                found.push(code);
            }
        };
        let held = host.creates || host.agent_leases.contains_key(device);
        add(host.drain_agents, Code::AgentDrain);
        add(host.updating, Code::Updating);
        add(
            host.overloaded_until(self.load_limit).is_some(),
            Code::HostPressure,
        );
        add(host.queue.others(device, ticket), Code::Queued);
        add(
            host.pending_circuits >= MAX_PENDING_CIRCUITS,
            Code::HostFull,
        );
        add(held, Code::Held);
        // The Mac reports the hub's own hold as a session too; that is one reason, not two.
        add(
            !held && host.agent_cold(device).is_none(),
            host.lab_reason(device).unwrap_or(Code::DeviceBusy),
        );
        if let Some(limit) = host.start_limit(device) {
            add(true, limit.code());
        }
        add(
            owner.is_some_and(|owner| counts.full(owner, host.device_platform(device))),
            Code::AccountFull,
        );
        // A full queue stands in the way only of a request that would have to wait.
        if ticket.is_none() && !found.is_empty() {
            found.extend(host.queue.full(&self.limits(), owner, None));
        }
        // Stands in nobody's way: the hub grants the device, and cannot promise that there is room.
        if host.admission
            && self.load_limit.is_some()
            && host
                .load
                .and_then(|load| load.admission_report(Instant::now()))
                .is_none()
        {
            found.push(Code::LoadUnknown);
        }
        found
    }

    /// Why a booking of `device` could not go on although nobody refused it: its Mac left or
    /// serves agents no more, or the device is no longer the one that was listed.
    pub(crate) fn gone(&self, id: &str) -> Code {
        match lock(&self.hosts).get(id) {
            None => Code::HostOffline,
            Some(host) if !self.routes_agents(host) => Code::MacNotForAgents,
            Some(_) => Code::StaleRevision,
        }
    }

    fn reserve_locked<'a>(
        &'a self,
        host: &mut LiveHost,
        id: &'a str,
        device: &'a str,
        revision: &str,
        purpose: AgentPurpose,
    ) -> Result<AgentLease<'a>, CircuitError> {
        host.check_reservation(device, revision, purpose, self.load_limit)?;
        Ok(self.grant_locked(host, id, device, revision, purpose, None))
    }

    /// Count the devices each account holds over all Macs under the hosts lock.
    fn account_usage(&self, hosts: &HashMap<String, LiveHost>) -> AccountUsage {
        let limits = self.limits();
        let mut held: HashMap<String, DeviceCounts> = HashMap::new();
        if limits.devices_per_account.is_some()
            || limits.ios_devices_per_account.is_some()
            || limits.android_devices_per_account.is_some()
        {
            for host in hosts.values() {
                // Only automation has a principal. Making and releasing a device both count.
                for owner in host.claims() {
                    let counts = held.entry(owner.principal.clone()).or_default();
                    counts.total += 1;
                    match owner.platform {
                        Some(Platform::Ios) => counts.ios += 1,
                        Some(Platform::Android) => counts.android += 1,
                        None => {}
                    }
                }
            }
        }
        AccountUsage { limits, held }
    }

    /// Mark only the waiting requests that a limit blocks, which the queue skips. Do this
    /// before a grant or a look at the queue, so the check and the grant are one step.
    fn apply_account_limit(&self, hosts: &HashMap<String, LiveHost>) -> AccountUsage {
        let usage = self.account_usage(hosts);
        for host in hosts.values() {
            host.queue
                .mark_at_limit(|owner, platform| usage.full(owner, platform));
        }
        usage
    }

    fn grant_locked<'a>(
        &'a self,
        host: &mut LiveHost,
        id: &'a str,
        device: &'a str,
        revision: &str,
        purpose: AgentPurpose,
        owner: Option<&str>,
    ) -> AgentLease<'a> {
        let disconnected = host.cancel.child_token();
        host.qa.remove(device);
        host.agent_leases.insert(
            device.to_owned(),
            AgentSlot::Active {
                revision: revision.to_owned(),
                purpose,
                phase: AgentPhase::Reserved,
                cancelled: disconnected.clone(),
                owner: owner.map(|principal| SlotOwner {
                    principal: principal.to_owned(),
                    platform: host.device_platform(device),
                }),
                rules: self.pools(),
            },
        );
        AgentLease {
            shared: self,
            host: id,
            device,
            revision: revision.to_owned(),
            connection: host.connection,
            disconnected,
            expires_at: None,
            booking_deadline: None,
            owner: owner.map(str::to_owned),
            kept: Default::default(),
            agent_circuit: Default::default(),
            release: None,
            keep_nothing: false,
        }
    }

    // All errors here precede dispatch. Once a wait exists, failure to
    // receive the circuit is ambiguous and may never select a second Mac.
    fn dispatch_circuit<'a>(
        &'a self,
        id: &'a str,
        agent: Option<&AgentLease<'_>>,
        deadline: Option<tokio::time::Instant>,
    ) -> Result<CircuitWait<'a>, CircuitError> {
        self.dispatch_grant(id, agent, deadline, DirectGrant::default())
    }

    fn dispatch_grant<'a>(
        &'a self,
        id: &'a str,
        agent: Option<&AgentLease<'_>>,
        deadline: Option<tokio::time::Instant>,
        grant: DirectGrant<'_>,
    ) -> Result<CircuitWait<'a>, CircuitError> {
        let circuit = secrets::random_secret();
        if let Some(lease) = agent {
            *lock(&lease.agent_circuit) = Some(circuit.clone());
        }
        let (deliver, delivered) = oneshot::channel();
        let mut message = match agent {
            Some(lease) => HubMessage::OpenAgentCircuit {
                circuit: circuit.clone(),
                device: lease.device.to_owned(),
                library_transfers: true,
                watch_edge: Some(tether_hub_link::watch::EDGE),
                idle_seconds: None,
                keep_nothing: lease.keep_nothing,
            },
            None => HubMessage::OpenCircuit {
                circuit: circuit.clone(),
            },
        };
        let mut cold = false;
        let (connection, claim_by) = {
            // Filtered claims take the registry before hosts, then settings and pools. No listing or file
            // reads here. Unfiltered claims and bookings retain their existing lock scope.
            let checked = grant
                .filter
                .map(|(hash, filter)| (hash, filter, lock(&self.registry)));
            let mut hosts = lock(&self.hosts);
            let host = hosts.get_mut(id).ok_or(CircuitError::NotConnected)?;
            // The idle limit in force at the grant: a hold that runs keeps it, so lowering the
            // setting never ends one. Only a Mac that lists the feature is sent it.
            if let HubMessage::OpenAgentCircuit { idle_seconds, .. } = &mut message
                && host.lease_idle
            {
                *idle_seconds = Some(self.limits().lease_idle);
            }
            if let Some(lease) = agent {
                let device = lease.device;
                if host.connection != lease.connection
                    || !host.matches_agent(device, &lease.revision)
                    || (lease.keep_nothing && !host.keeps_nothing)
                {
                    return Err(CircuitError::NotConnected);
                }
                if host.takes_no_grants() {
                    return Err(CircuitError::Busy);
                }
                if host.pressure_blocks_grant(self.load_limit) {
                    return Err(CircuitError::Overloaded);
                }
                cold = host.agent_cold(device).ok_or(CircuitError::Busy)?;
            }
            if agent.is_none() && host.browser_disabled {
                return Err(CircuitError::AutomationOnly);
            }
            if host.pending_circuits >= MAX_PENDING_CIRCUITS {
                return Err(CircuitError::Busy);
            }
            let snapshot = if let Some((hash, filter, registry)) = &checked {
                let lease = agent.ok_or(CircuitError::NotConnected)?;
                let current = lease
                    .grant_snapshot(&registry.fleet, host, hash)
                    .ok_or(CircuitError::NotConnected)?;
                if current.limit != grant.limit || !filter.matches(&current.statement) {
                    return Err(CircuitError::NotConnected);
                }
                Some(current)
            } else {
                None
            };
            // Dispatch under the same lock as identity, ownership and load
            // checks. claim_circuit takes this lock before reading circuits,
            // so even an immediate response sees the registered request.
            let dispatch = if let Some(lease) = agent {
                let Some(AgentSlot::Active {
                    phase,
                    cancelled,
                    purpose,
                    rules,
                    ..
                }) = host.agent_leases.get_mut(lease.device)
                else {
                    return Err(CircuitError::NotConnected);
                };
                if !matches!(phase, AgentPhase::Reserved) || cancelled.is_cancelled() {
                    return Err(CircuitError::NotConnected);
                }
                if cold && *purpose == AgentPurpose::Inspection {
                    return Err(CircuitError::Unavailable);
                }
                Some((phase, rules))
            } else {
                None
            };
            let now = tokio::time::Instant::now();
            if deadline.is_some_and(|until| now >= until) {
                return Err(CircuitError::QueueExpired);
            }
            // Only an attached booking can renew. Its Mac must claim the
            // circuit within the initial lease, even if the expiry task is late.
            let mut claim_by = now + CIRCUIT_CLAIM_TIMEOUT;
            if let Some(expiry) = agent.and_then(AgentLease::expiry) {
                claim_by = claim_by.min(expiry);
                if now >= claim_by {
                    return Err(CircuitError::TimedOut);
                }
            }
            host.sender
                .try_send(message)
                .map_err(|_| CircuitError::Busy)?;
            if let Some((phase, rules)) = dispatch {
                if let Some(current) = snapshot {
                    *rules = current.pools.rules().clone();
                }
                drop(checked);
                *phase = AgentPhase::Dispatched;
                let mut detail = crate::journal::Detail::mac(id, Some(&host.label));
                if let Some(lease) = agent {
                    // A booking supplies release evidence before dispatch. Direct claims
                    // supply it in their sent callback. Only a sent open needs cleanup.
                    lease.opening();
                    if let Some(release) = &lease.release
                        && let Some(worker) = host.worker_at_dispatch(lease.device, cold)
                    {
                        let _ = release.worker.set(worker.clone());
                    }
                    detail = detail.device(lease.device);
                }
                self.notices
                    .events
                    .record_detail(Event::Dispatched, Some(host.connection), detail);
            }
            host.pending_circuits += 1;
            lock(&self.circuits).insert(
                circuit.clone(),
                PendingCircuit {
                    host: id.to_owned(),
                    connection: host.connection,
                    cancelled: agent
                        .map_or(&host.cancel, |lease| &lease.disconnected)
                        .clone(),
                    claim_by,
                    deliver,
                },
            );
            (host.connection, claim_by)
        };
        Ok(CircuitWait {
            claim_by,
            shared: self,
            host: id,
            connection,
            circuit,
            delivered,
            cold,
        })
    }

    /// Takes circuit `circuit` for Mac `id`: only that Mac's current connection may, only once,
    /// and only within [`CIRCUIT_CLAIM_TIMEOUT`] of the request. A claim by another Mac leaves
    /// the circuit for its own.
    pub fn claim_circuit(
        &self,
        circuit: &str,
        id: &str,
    ) -> Result<oneshot::Sender<Circuit>, CircuitError> {
        // Match dispatch_circuit's lock order so a reconnect cannot slip between
        // checking the generation and claiming a circuit.
        let hosts = lock(&self.hosts);
        let connection = hosts.get(id).map(|host| host.connection);
        let mut circuits = lock(&self.circuits);
        let pending = circuits.get(circuit).ok_or(CircuitError::Unknown)?;
        if pending.host != id {
            return Err(CircuitError::WrongHost);
        }
        let pending = circuits.remove(circuit).ok_or(CircuitError::Unknown)?;
        if !connection.is_some_and(|number| pending.current(number)) {
            return Err(CircuitError::Unknown);
        }
        Ok(pending.deliver)
    }

    /// Forgets circuits nobody claimed in time.
    pub fn sweep(&self) {
        {
            let registry = lock(&self.registry);
            // Token expiry does not change hub.json. An idle publisher or a
            // linked run writer may never send another authenticated request.
            self.watches.enforce(&registry.fleet.team);
            for (id, host) in lock(&self.hosts).iter() {
                if !host_current(&registry.fleet, id, &host.token_hash) {
                    let reason = if registry.fleet.team.host_allowed(&host.token_hash) {
                        MAC_REMOVED
                    } else {
                        MAC_TOKEN_EXPIRED
                    };
                    self.operations.closing(
                        host.connection,
                        if reason == MAC_REMOVED {
                            "removed"
                        } else {
                            "token-expired"
                        },
                    );
                    *lock(&host.close) = Some((
                        tether_hub_link::protocol::CLOSE_TOKEN_REVOKED,
                        reason.into(),
                    ));
                    host.cancel.cancel();
                }
            }
        }
        lock(&self.circuits).retain(|_, pending| tokio::time::Instant::now() < pending.claim_by);
        self.sign_ins.sweep();
        self.uploads.sweep();
        self.build_reads.sweep();
        self.inspections.sweep();
        self.watches.sweep();
        self.previews.sweep();
        self.record_sessions(self.device_sessions.lost(now()));
        let expired = {
            let mut sessions = lock(&self.sessions);
            let before = sessions.len();
            let time = now();
            sessions.retain(|_, session| {
                let keep = session.expires_at > time;
                if !keep {
                    session.cancel.cancel();
                }
                keep
            });
            before != sessions.len()
        };
        // Sessions that could not be saved are saved as soon as the folder takes writes again,
        // not only at the next sign-in: the hub may be restarted before one comes.
        let retry = self.sessions_unsaved.load(Ordering::Relaxed)
            && now() >= self.sessions_retry_at.load(Ordering::Relaxed);
        if expired || retry {
            self.save_sessions();
        }
    }

    // MARK: Members

    /// The role and workspace of the invitation `secret` opens, while it can still be used. A
    /// shared invitation of a hub without accounts has no role and no workspace name.
    pub(crate) fn invitation(
        &self,
        secret: &str,
    ) -> Option<(Option<crate::accounts::Role>, String)> {
        if !secrets::well_formed(secret) {
            return None;
        }
        self.refresh();
        let registry = lock(&self.registry);
        let fleet = &registry.fleet;
        if fleet.has_accounts() {
            let role = fleet.team.link_role(secret, false)?;
            return Some((Some(role), fleet.team.workspace().to_owned()));
        }
        fleet
            .invites
            .iter()
            .any(|record| secrets::matches(&record.secret_hash, secret))
            .then(|| (None, String::new()))
    }

    /// The browser can check a password reset without learning whose account it is.
    pub(crate) fn valid_reset(&self, secret: &str) -> bool {
        if !secrets::well_formed(secret) {
            return false;
        }
        self.refresh();
        let registry = lock(&self.registry);
        registry.fleet.team.link_role(secret, true).is_some()
    }

    /// Opens a session for an invite secret: the new session's cookie value and the invite's
    /// name. The session the browser had, `previous`, ends and makes way for the new one; beyond
    /// that, an invite with [`INVITE_SESSIONS`] open is refused.
    pub fn join(
        &self,
        secret: &str,
        previous: Option<&str>,
    ) -> Result<(String, String), JoinRefused> {
        if !secrets::well_formed(secret) {
            return Err(JoinRefused::Invalid);
        }
        self.refresh();
        let invite = {
            let registry = lock(&self.registry);
            if registry.fleet.has_accounts() {
                return Err(JoinRefused::Invalid);
            }
            let mut found = None;
            for record in &registry.fleet.invites {
                if secrets::matches(&record.secret_hash, secret) {
                    found = Some(record.clone());
                }
            }
            found.ok_or(JoinRefused::Invalid)?
        };
        let cookie = secrets::random_secret();
        {
            let mut sessions = lock(&self.sessions);
            let time = now();
            let previous = previous
                .map(secrets::hash)
                .filter(|hash| sessions.contains_key(hash));
            let open = sessions
                .iter()
                .filter(|(hash, session)| {
                    session.invite == invite.secret_hash
                        && session.expires_at > time
                        && previous.as_ref() != Some(*hash)
                })
                .count();
            if open >= INVITE_SESSIONS {
                return Err(JoinRefused::Full);
            }
            if let Some(session) = previous.and_then(|hash| sessions.remove(&hash)) {
                session.cancel.cancel();
            }
            sessions.insert(
                secrets::hash(&cookie),
                Session {
                    invite: invite.secret_hash,
                    expires_at: time + SESSION_LIFETIME.as_secs() as i64,
                    opened: self.next_number(),
                    proxy: None,
                    cancel: CancellationToken::new(),
                },
            );
        }
        self.save_sessions();
        Ok((cookie, invite.name))
    }

    /// Opens a session for account `key`, ending its oldest sessions beyond `limit`. Only someone
    /// who knows the account's password gets here, so only its own sessions can end.
    pub fn open_session(&self, key: String, lifetime: Duration, limit: usize) -> String {
        let cookie = secrets::random_secret();
        {
            let mut sessions = lock(&self.sessions);
            let mut own: Vec<(i64, u64, String)> = sessions
                .iter()
                .filter(|(_, session)| session.invite == key)
                .map(|(hash, session)| (session.expires_at, session.opened, hash.clone()))
                .collect();
            // Every session of one identity lasts as long, so the first to expire is the oldest.
            own.sort_unstable();
            let ended = (own.len() + 1).saturating_sub(limit);
            for (_, _, hash) in own.into_iter().take(ended) {
                if let Some(session) = sessions.remove(&hash) {
                    session.cancel.cancel();
                }
            }
            sessions.insert(
                secrets::hash(&cookie),
                Session {
                    invite: key,
                    expires_at: now() + lifetime.as_secs() as i64,
                    opened: self.next_number(),
                    proxy: None,
                    cancel: CancellationToken::new(),
                },
            );
        }
        self.save_sessions();
        cookie
    }

    pub fn disconnect_member(&self, key: &str) {
        for session in lock(&self.sessions)
            .values_mut()
            .filter(|session| session.invite == key)
        {
            session.cancel.cancel();
            session.cancel = CancellationToken::new();
        }
    }

    /// The member a session cookie value belongs to.
    pub fn member(&self, cookie: &str) -> Option<Member> {
        if !secrets::well_formed(cookie) {
            return None;
        }
        self.refresh();
        let (invite, proxy, cancel) = {
            let sessions = lock(&self.sessions);
            // Looked up by the SHA-256 of the cookie: the time taken says nothing about values
            // an attacker does not already know.
            let session = sessions.get(&secrets::hash(cookie))?;
            if session.expires_at <= now() {
                return None;
            }
            (
                session.invite.clone(),
                session.proxy.clone(),
                session.cancel.clone(),
            )
        };
        let name = {
            let registry = lock(&self.registry);
            if proxy.is_some_and(|proxy| {
                !registry
                    .fleet
                    .team
                    .sign_in_reaches(&invite, &proxy.identity)
            }) {
                return None;
            }
            registry
                .fleet
                .identities()
                .find(|(key, _)| *key == invite)?
                .1
                .to_owned()
        };
        Some(Member {
            id: secrets::member_id(&invite),
            key: invite,
            name,
            cancel,
        })
    }

    /// Ends a session.
    pub fn leave(&self, cookie: &str) {
        let removed = lock(&self.sessions).remove(&secrets::hash(cookie));
        if let Some(session) = removed {
            session.cancel.cancel();
            self.save_sessions();
        }
    }

    pub fn other_sessions(&self, key: &str) -> usize {
        let instant = now();
        lock(&self.sessions)
            .values()
            .filter(|session| session.invite == key && session.expires_at > instant)
            .count()
            .saturating_sub(1)
    }

    pub fn leave_others(&self, key: &str, cookie: &str) -> Result<usize, crate::accounts::Error> {
        let current = secrets::hash(cookie);
        let mut sessions = lock(&self.sessions);
        let instant = now();
        if !sessions
            .get(&current)
            .is_some_and(|session| session.invite == key && session.expires_at > instant)
        {
            return Err(crate::accounts::Error::SignedOut);
        }
        let keep = |hash: &String, session: &Session| hash == &current || session.invite != key;
        self.persist_sessions(
            sessions
                .iter()
                .filter(|(hash, session)| keep(hash, session)),
        )?;
        let mut ended = 0;
        sessions.retain(|hash, session| {
            if keep(hash, session) {
                return true;
            }
            session.cancel.cancel();
            ended += usize::from(session.expires_at > instant);
            false
        });
        Ok(ended)
    }

    /// Ends every session of the member with `key` but the one with the hash `keep`, at once: what
    /// cannot be saved is tried again, and the sessions are over either way. Returns how many.
    pub(crate) fn leave_all_but(&self, key: &str, keep: Option<&str>) -> usize {
        let mut ended = 0;
        let instant = now();
        lock(&self.sessions).retain(|hash, session| {
            if session.invite != key || keep == Some(hash.as_str()) {
                return true;
            }
            session.cancel.cancel();
            ended += usize::from(session.expires_at > instant);
            false
        });
        self.save_sessions();
        ended
    }

    fn persist_sessions<'a>(
        &self,
        sessions: impl Iterator<Item = (&'a String, &'a Session)>,
    ) -> std::io::Result<()> {
        let records: Vec<SessionRecord> = sessions
            .map(|(hash, session)| SessionRecord {
                hash: hash.clone(),
                invite: session.invite.clone(),
                expires_at: session.expires_at,
                proxy_since: session.proxy.as_ref().map(|proxy| proxy.since),
                proxy_identity: session.proxy.as_ref().map(|proxy| proxy.identity.clone()),
            })
            .collect();
        self.state.save_sessions(records)
    }

    fn save_sessions(&self) {
        let sessions = lock(&self.sessions);
        match self.persist_sessions(sessions.iter()) {
            Ok(()) => {
                if self.sessions_unsaved.swap(false, Ordering::Relaxed) {
                    self.notices.events.record(Event::SessionsSaved, None);
                    crate::log_open(
                        crate::LogLevel::Info,
                        "saved the members' sessions again: sign-ins from now on survive a restart",
                    );
                }
            }
            Err(error) => {
                self.sessions_retry_at
                    .store(now() + SESSIONS_RETRY_SECONDS, Ordering::Relaxed);
                self.sessions_unsaved.store(true, Ordering::Relaxed);
                self.notices.log(crate::notices::Kind::Sessions, || {
                    format!(
                        "could not save the members' sessions: {error} Until they can be saved, people who sign in stay signed in only while the hub runs, and must sign in again after a restart."
                    )
                });
            }
        }
    }

    /// Whether any Mac is connected.
    pub fn has_connections(&self) -> bool {
        !lock(&self.hosts).is_empty()
    }

    /// Ends every Mac's connection, for a shutdown.
    pub fn disconnect_all(&self) {
        for host in lock(&self.hosts).values() {
            *lock(&host.close) = Some((1001, "The hub is shutting down.".into()));
            host.cancel.cancel();
        }
    }
}

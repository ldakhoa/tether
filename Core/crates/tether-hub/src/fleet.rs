//! What a running hub knows: the fleet from the state folder, the Macs connected now, the
//! circuits waiting to be claimed, and members' sessions.
//!
//! Wrong tokens and invite secrets are not counted against the address they come from: the hub
//! sits behind a reverse proxy, so every member and Mac shares that proxy's address, and a limit
//! there would let anyone lock the whole fleet out. The secrets are 256 random bits, which is
//! what keeps guessing out.
//!
//! Locks here are plain mutexes held for a few lines and never across an `await`.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use hyper::upgrade::Upgraded;
use hyper_util::rt::TokioIo;
use tether_hub_link::admission;
use tether_hub_link::protocol::{
    CIRCUIT_CLAIM_TIMEOUT, DeviceSummary, HOLDER_AGENT, HOLDER_MEMBER, HubMessage, LOAD_INTERVAL,
    LoadReport, MemberRef,
};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::WebSocketStream;
use tokio_util::sync::CancellationToken;

use crate::history::{History, Reading};
use crate::origin::OriginPolicy;
use crate::secrets;
use crate::store::{Fingerprint, Fleet, HostRecord, SessionRecord, StateDir};
use crate::webpage::WebPage;
use crate::{ConnectionPermit, log};

/// The hub's side of a circuit's WebSocket.
pub type CircuitSocket = WebSocketStream<TokioIo<Upgraded>>;

/// A claimed circuit, with the permit of the Mac's connection it came in on, which the circuit
/// holds for as long as it is used.
pub struct Circuit {
    pub socket: CircuitSocket,
    pub permit: Option<ConnectionPermit>,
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
    pub device_agent: bool,
    pub agents_only: bool,
    pub single_use: bool,
    /// It keeps one person per device and says who holds each one.
    pub sessions: bool,
    pub confirm_sessions: bool,
    /// It takes the fleet's load limit and agents' cap, refuses a free device while over the
    /// limit, and says when a device waits to start.
    pub admission: bool,
    /// It ends a member's session when the hub asks on the member's behalf.
    pub end_session: bool,
    pub transfer_session: bool,
    pub manage_devices: bool,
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
    browser_disabled: bool,
    // Legacy Macs can end their own member's hold without an ID. Never downgrade
    // once this connection advertises exact holds or reports an ID.
    requires_session_id: bool,
    disconnect_grace: bool,
    pub device_agent: bool,
    pub agents_only: bool,
    pub single_use: bool,
    /// Tells this connection from a later one of the same Mac.
    pub connection: u64,
    pub token_hash: String,
    pub sender: mpsc::Sender<HubMessage>,
    pub devices: Vec<DeviceSummary>,
    runtimes: Option<tether_hub_link::protocol::RuntimeInventory>,
    reports_runtimes: bool,
    supports_rescan: bool,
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
    pending_circuits: usize,
    agent_leases: HashMap<String, AgentSlot>,
    queue: queue::Queue,
    agent_revisions: HashMap<String, String>,
}

enum AgentPhase {
    Reserved,
    Dispatched,
    Observed(Option<String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AgentPurpose {
    Automation,
    Inspection,
}

enum AgentSlot {
    Active {
        revision: String,
        purpose: AgentPurpose,
        phase: AgentPhase,
        cancelled: CancellationToken,
    },
    Releasing,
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
    /// Handed to a [`KeptLease`], which lets the device go instead.
    kept: AtomicBool,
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
            .end_agent_lease(&self.host, self.connection, &self.device);
    }
}

impl<'a> AgentLease<'a> {
    pub(crate) fn expired(&self) -> bool {
        self.expires_at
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
        if !matches!(slot, AgentSlot::Active { revision, .. } if revision == &self.revision) {
            return false;
        }
        *slot = AgentSlot::Releasing;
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

impl Drop for AgentLease<'_> {
    fn drop(&mut self) {
        if !*self.kept.get_mut() {
            self.shared
                .end_agent_lease(self.host, self.connection, self.device);
        }
    }
}

impl LiveHost {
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

    /// A queue may span another owner's boot or shutdown. Read the
    /// dispatch state in the same critical section that sends the open.
    fn agent_cold(&self, device: &str) -> Option<bool> {
        let row = self.devices.iter().find(|row| row.id == device)?;
        if row.session.is_some() || row.start.is_some() || row.unavailable_reason.is_some() {
            return None;
        }
        match row.state.as_str() {
            "shutdown" => Some(true),
            "booted" => Some(false),
            _ => None,
        }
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
            if !tether_hub_link::protocol::agent_device_id(&row.id)
                || !matches!(
                    (row.kind.as_str(), row.platform.as_str()),
                    (
                        "simulator",
                        "iOS" | "iPadOS" | "tvOS" | "watchOS" | "visionOS"
                    ) | ("emulator", "android" | "Android")
                )
            {
                continue;
            }
            let prior = old.get(&row.id).filter(|previous| {
                previous.kind == row.kind
                    && previous.platform == row.platform
                    && previous.os_version == row.os_version
                    && previous.model == row.model
                    && previous.name == row.name
                    && previous.capabilities == row.capabilities
            });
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

#[cfg(test)]
mod circuit_tests;
#[cfg(test)]
mod close_reason_tests;
#[cfg(test)]
mod control_wait_tests;
#[cfg(test)]
mod inspection_tests;
mod pools;
mod queue;
#[cfg(test)]
mod session_save_tests;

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
}

/// Why a circuit could not be opened or claimed.
#[derive(Debug, PartialEq, Eq)]
pub enum CircuitError {
    AutomationOnly,
    Overloaded,
    NotConnected,
    Busy,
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
    pub uploads: crate::uploads::Uploads,
    /// Work that reads a stored build: sending one to a device for `install_app`, or hashing one
    /// for its first download. Kept apart from upload turns, which slow uploads hold for minutes.
    pub build_reads: crate::shares::Shares,
    /// Turns at inspecting a device, shared out by Mac rather than by person.
    pub inspections: crate::inspections::Inspections,
    pub sign_ins: crate::accounts::SignIns,
    /// Log lines about requests anyone can send, at most one of each kind a minute.
    pub(crate) notices: crate::notices::Notices,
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
    pools: pools::Pools,
    registry: Mutex<Registry>,
    hosts: Mutex<HashMap<String, LiveHost>>,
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
                session.expires_at > now() && invites.contains(&session.invite.as_str())
            })
            .map(|session| {
                (
                    session.hash,
                    Session {
                        invite: session.invite,
                        expires_at: session.expires_at,
                        opened: 0,
                        cancel: CancellationToken::new(),
                    },
                )
            })
            .collect();
        Ok(Self {
            disconnect_grace: tokio::sync::watch::Sender::new(fleet.team.disconnect_grace()),
            watches: Default::default(),
            sign_ins: crate::accounts::SignIns::default(),
            notices: crate::notices::Notices::default(),
            sessions_unsaved: Default::default(),
            sessions_retry_at: Default::default(),
            uploads: crate::uploads::Uploads::default(),
            build_reads: crate::shares::Shares::new(BUILD_READS_EACH, BUILD_READS),
            inspections: crate::inspections::Inspections::new(INSPECTIONS_EACH_MAC, INSPECTIONS),
            pools: pools::Pools::load(
                state.path(),
                std::env::var_os("TETHER_HUB_REQUIRE_DEVICE_POOLS").is_some(),
            )?,
            state,
            history,
            policy,
            trusted_proxies,
            shutdown: CancellationToken::new(),
            page,
            session_grace: rules.session_grace,
            load_limit: rules.load_limit,
            agent_devices: rules.agent_devices,
            registry: Mutex::new(Registry { fleet, fingerprint }),
            hosts: Mutex::new(HashMap::new()),
            circuits: Mutex::new(HashMap::new()),
            sessions: Mutex::new(sessions),
            counter: AtomicU64::new(1),
        })
    }

    pub fn next_number(&self) -> u64 {
        self.counter.fetch_add(1, Ordering::Relaxed)
    }

    // MARK: The fleet file

    /// Reads `hub.json` again if it changed, then ends what it no longer allows: Macs removed or
    /// given a new token, and sessions whose invite was removed.
    pub fn refresh(&self) {
        let changed = {
            let mut registry = lock(&self.registry);
            let fingerprint = self.state.fingerprint();
            if fingerprint == registry.fingerprint {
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
                        registry.fleet = fleet;
                        registry.fingerprint = fingerprint;
                        true
                    }
                    Err(error) => {
                        log(&format!("could not read the fleet: {error}"));
                        false
                    }
                }
            }
        };
        if changed {
            log("the fleet changed; applying it");
            self.enforce();
        }
    }

    fn enforce(&self) {
        let fleet = self.fleet();
        self.watches.enforce(&fleet.team);
        for (id, host) in lock(&self.hosts).iter() {
            if !host_current(&fleet, id, &host.token_hash) {
                log(&format!("Mac {id} was removed; disconnecting it"));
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
            log("ended the sessions of removed or reset members");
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

    pub(crate) fn device_principal(&self, hash: &str) -> Option<String> {
        lock(&self.registry)
            .fleet
            .team
            .device_key(hash)
            .map(secrets::member_id)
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
        let browser_disabled = features.agents_only || features.single_use;
        let device_agent = features.sessions
            && features.admission
            && features.device_agent
            && (!browser_disabled || (features.agents_only && !features.manage_devices));
        let agents_only = device_agent && features.agents_only && !features.manage_devices;
        let live = LiveHost {
            browser_disabled,
            connection,
            token_hash: record.token_hash.clone(),
            sender,
            devices: Vec::new(),
            runtimes: None,
            reports_runtimes: features.runtimes,
            supports_rescan: features.rescan,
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
            device_agent,
            agents_only,
            single_use: agents_only && features.single_use,
            load: None,
            cancel,
            close,
            pairing: Arc::new(tokio::sync::Mutex::new(())),
            pairings: HashMap::new(),
            ends: HashMap::new(),
            pending_circuits: 0,
            agent_leases: HashMap::new(),
            queue: queue::Queue::default(),
            agent_revisions: HashMap::new(),
        };
        if let Some(previous) = lock(&self.hosts).insert(record.id.clone(), live) {
            *lock(&previous.close) = Some((
                tether_hub_link::protocol::CLOSE_REPLACED,
                "Another connection with this Mac's token took its place.".into(),
            ));
            previous.cancel.cancel();
        }
        self.history.seen(&record.id, now());
        connection
    }

    /// Forgets a Mac's connection, if it is still the current one.
    pub fn disconnect_host(&self, id: &str, connection: u64) {
        let mut hosts = lock(&self.hosts);
        if hosts
            .get(id)
            .is_some_and(|host| host.connection == connection)
            && let Some(host) = hosts.remove(id)
        {
            host.cancel.cancel();
            self.history.seen(id, now());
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

    /// Keeps a Mac's devices. Who holds them is kept only from a Mac that said it keeps
    /// sessions.
    pub fn set_devices(&self, id: &str, connection: u64, devices: Vec<DeviceSummary>) {
        // Check the full report outside the reservation lock, then install
        // it only if the reporting connection is still current.
        let Some(single_use) = lock(&self.hosts)
            .get(id)
            .filter(|host| host.connection == connection)
            .map(|host| host.single_use)
        else {
            return;
        };
        let exact = devices.iter().any(|device| {
            device
                .session
                .as_ref()
                .is_some_and(|hold| hold.id.is_some())
        });
        let mut devices = tether_hub_link::protocol::bounded_inventory(devices, single_use);
        if let Some(host) = lock(&self.hosts).get_mut(id)
            && host.connection == connection
        {
            host.requires_session_id |= host.sessions && exact;
            for device in &mut devices {
                // A browser-only host or a shared USB device cannot advertise
                // virtual automation features.
                if !host.device_agent || !matches!(device.kind.as_str(), "simulator" | "emulator") {
                    device.capabilities = Default::default();
                }
                if !host.sessions {
                    device.session = None;
                }
                if !host.admission {
                    device.start = None;
                }
            }
            host.refresh_agent_revisions(&devices);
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
                let Some(AgentSlot::Active {
                    phase,
                    cancelled,
                    purpose,
                    ..
                }) = host.agent_leases.get_mut(&row.id)
                else {
                    continue;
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
                match (&*phase, &row.session) {
                    (AgentPhase::Reserved, _) | (AgentPhase::Dispatched, None) => {}
                    (AgentPhase::Dispatched, Some(session)) if session.holder == HOLDER_AGENT => {
                        *phase = AgentPhase::Observed(session.id.clone());
                    }
                    (AgentPhase::Observed(id), Some(session))
                        if session.holder == HOLDER_AGENT && *id == session.id => {}
                    _ => cancelled.cancel(),
                }
            }
            host.devices = devices;
            host.queue.inventory_changed(&host.agent_revisions);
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

    /// Notes every connected Mac as seen now. The hub calls it once a minute.
    pub fn mark_connected_seen(&self) {
        let time = now();
        for id in lock(&self.hosts).keys() {
            self.history.seen(id, time);
        }
    }

    pub fn browser_disabled(&self, id: &str) -> bool {
        lock(&self.hosts)
            .get(id)
            .is_some_and(|host| host.browser_disabled)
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
        self.build_listing(include_builds, None)
    }

    /// Internal agent selection snapshot. Never expose connection generations
    /// or provisional agent reservations as Mac-reported browser sessions.
    pub(crate) fn agent_listing(&self, hash: &str) -> Vec<serde_json::Value> {
        self.build_listing(false, Some(hash))
    }

    fn build_listing(
        &self,
        include_builds: bool,
        agent_hash: Option<&str>,
    ) -> Vec<serde_json::Value> {
        self.refresh();
        let last_seen = self.history.last_seen();
        let fleet = self.fleet();
        let agent = agent_hash
            .and_then(|hash| fleet.team.device_token_id(hash))
            .map(|id| (id, fleet.team.mac_token_ids().collect::<HashMap<_, _>>()));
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
                    "devices": devices,
                });
                if live.is_some_and(|host| host.browser_disabled) {
                    row["browser_disabled"] = true.into();
                }
                // Only this snapshot emits revisions. Every inspection, immediate
                // claim and queued claim resolves its target here before admission.
                // A reconnect creates new revisions even for an identical device.
                if let (Some((token, macs)), Some(host)) = (&agent, live) {
                    let mode = if host.single_use {
                        pools::Mode::SingleUse
                    } else if host.agents_only {
                        pools::Mode::AgentsOnly
                    } else {
                        pools::Mode::Shared
                    };
                    let mac = macs.get(host.token_hash.as_str()).copied();
                    if !self.pools.allows(mac, token, mode) {
                        row["device_agent"] = false.into();
                        return row;
                    }
                    if let Some(limit) = self.pools.max_lease_seconds(mac) {
                        row["agent_max_lease_seconds"] = limit.get().into();
                    }
                    row["agents_only"] = host.agents_only.into();
                    row["single_use"] = (host.single_use && devices.len() == 1).into();
                    row["agent_load"] = level(fresh).into();
                    row["agent_starting"] = fresh.is_some_and(|report| report.starting_device).into();
                    for (index, device) in devices.iter().enumerate() {
                        if let Some(revision) = host.agent_revisions.get(&device.id) {
                            row["devices"][index]["revision"] = revision.clone().into();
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
        let hosts = lock(&self.hosts);
        let Some(host) = hosts
            .get(id)
            .filter(|host| host.connection == connection && !host.cancel.is_cancelled())
        else {
            return false;
        };
        let budget = match message {
            HubMessage::OpenCircuit { circuit } | HubMessage::OpenAgentCircuit { circuit, .. } => {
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
                return Err("This Mac is reserved for automation.".into());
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
        lock(&self.hosts)
            .get(id)
            .is_some_and(|host| matches!(host.agent_leases.get(device), Some(AgentSlot::Releasing)))
    }

    fn end_agent_lease(&self, id: &str, connection: u64, device: &str) {
        if let Some(host) = lock(&self.hosts).get_mut(id)
            && host.connection == connection
        {
            host.agent_leases.remove(device);
            host.queue.wake(device);
        }
    }

    /// Asks Mac `id` for a circuit and waits until it is claimed.
    pub async fn open_circuit(&self, id: &str) -> Result<Circuit, CircuitError> {
        self.dispatch_circuit(id, None, None)?.receive().await
    }

    pub(crate) fn reserve_agent<'a>(
        &'a self,
        id: &'a str,
        device: &'a str,
        revision: &str,
    ) -> Result<AgentLease<'a>, CircuitError> {
        let mut hosts = lock(&self.hosts);
        let host = hosts.get_mut(id).ok_or(CircuitError::NotConnected)?;
        self.reserve_locked(host, id, device, revision, AgentPurpose::Automation)
    }

    pub(crate) fn reserve_inspection<'a>(
        &'a self,
        id: &'a str,
        device: &'a str,
        revision: &str,
    ) -> Result<AgentLease<'a>, CircuitError> {
        let mut hosts = lock(&self.hosts);
        let host = hosts.get_mut(id).ok_or(CircuitError::NotConnected)?;
        self.reserve_locked(host, id, device, revision, AgentPurpose::Inspection)
    }

    fn reserve_locked<'a>(
        &'a self,
        host: &mut LiveHost,
        id: &'a str,
        device: &'a str,
        revision: &str,
        purpose: AgentPurpose,
    ) -> Result<AgentLease<'a>, CircuitError> {
        if !host.matches_agent(device, revision) {
            return Err(CircuitError::NotConnected);
        }
        if host.overloaded_until(self.load_limit).is_some() {
            return Err(CircuitError::Overloaded);
        }
        let cold = host.agent_cold(device).ok_or(CircuitError::Busy)?;
        if host.pending_circuits >= MAX_PENDING_CIRCUITS
            || (cold && purpose == AgentPurpose::Inspection)
            || host.queue.pending(device)
            || host.agent_leases.contains_key(device)
        {
            return Err(CircuitError::Busy);
        }
        Ok(self.grant_locked(host, id, device, revision, purpose))
    }

    fn grant_locked<'a>(
        &'a self,
        host: &mut LiveHost,
        id: &'a str,
        device: &'a str,
        revision: &str,
        purpose: AgentPurpose,
    ) -> AgentLease<'a> {
        let disconnected = host.cancel.child_token();
        host.agent_leases.insert(
            device.to_owned(),
            AgentSlot::Active {
                revision: revision.to_owned(),
                purpose,
                phase: AgentPhase::Reserved,
                cancelled: disconnected.clone(),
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
            kept: Default::default(),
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
        let circuit = secrets::random_secret();
        let (deliver, delivered) = oneshot::channel();
        let message = match agent {
            Some(lease) => HubMessage::OpenAgentCircuit {
                circuit: circuit.clone(),
                device: lease.device.to_owned(),
                library_transfers: true,
                watch_edge: Some(tether_hub_link::watch::EDGE),
            },
            None => HubMessage::OpenCircuit {
                circuit: circuit.clone(),
            },
        };
        let mut cold = false;
        let (connection, claim_by) = {
            let mut hosts = lock(&self.hosts);
            let host = hosts.get_mut(id).ok_or(CircuitError::NotConnected)?;
            if let Some(lease) = agent {
                let device = lease.device;
                if host.connection != lease.connection
                    || !host.matches_agent(device, &lease.revision)
                {
                    return Err(CircuitError::NotConnected);
                }
                if host.overloaded_until(self.load_limit).is_some() {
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
            // Dispatch under the same lock as identity, ownership and load
            // checks. claim_circuit takes this lock before reading circuits,
            // so even an immediate response sees the registered request.
            let dispatch = if let Some(lease) = agent {
                let Some(AgentSlot::Active {
                    phase,
                    cancelled,
                    purpose,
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
                Some(phase)
            } else {
                None
            };
            let now = tokio::time::Instant::now();
            if deadline.is_some_and(|until| now >= until) {
                return Err(CircuitError::QueueExpired);
            }
            let mut claim_by = now + CIRCUIT_CLAIM_TIMEOUT;
            if let Some(expiry) = agent.and_then(|lease| lease.expires_at) {
                claim_by = claim_by.min(expiry);
                if now >= claim_by {
                    return Err(CircuitError::TimedOut);
                }
            }
            host.sender
                .try_send(message)
                .map_err(|_| CircuitError::Busy)?;
            if let Some(phase) = dispatch {
                *phase = AgentPhase::Dispatched;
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
        let (invite, cancel) = {
            let sessions = lock(&self.sessions);
            // Looked up by the SHA-256 of the cookie: the time taken says nothing about values
            // an attacker does not already know.
            let session = sessions.get(&secrets::hash(cookie))?;
            if session.expires_at <= now() {
                return None;
            }
            (session.invite.clone(), session.cancel.clone())
        };
        let name = lock(&self.registry)
            .fleet
            .identities()
            .find(|(key, _)| *key == invite)?
            .1
            .to_owned();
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

    fn persist_sessions<'a>(
        &self,
        sessions: impl Iterator<Item = (&'a String, &'a Session)>,
    ) -> std::io::Result<()> {
        let records: Vec<SessionRecord> = sessions
            .map(|(hash, session)| SessionRecord {
                hash: hash.clone(),
                invite: session.invite.clone(),
                expires_at: session.expires_at,
            })
            .collect();
        self.state.save_sessions(records)
    }

    fn save_sessions(&self) {
        let sessions = lock(&self.sessions);
        match self.persist_sessions(sessions.iter()) {
            Ok(()) => {
                if self.sessions_unsaved.swap(false, Ordering::Relaxed) {
                    log(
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

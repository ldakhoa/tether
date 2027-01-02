//! The Mac's side of the link: keeps a control channel open to the hub, reports devices, answers
//! pairing requests, and splices the circuits the hub asks for to the Mac's own page server.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::FuturesUnordered;
use futures_util::{Sink, SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio::sync::{Notify, Semaphore, mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep, timeout};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, Role};
use tokio_util::sync::CancellationToken;

use crate::agent::DeviceAgent;
use crate::byte_stream::WsByteStream;
use crate::creation::KindReport;
use crate::creation::creator::{Creator, INSTALLED_TIMEOUT, Order, Serving};
use crate::dial::{AddressError, DialError, Dialer, HubAddress, HubStream};
use crate::load::{LOAD_FRESH_FOR, LoadMeter, LoadSource, LoadWatch, SystemLoad};
use crate::protocol::{
    CIRCUIT_PATH_PREFIX, CLOSE_PROTOCOL_ERROR, CLOSE_REPLACED, CLOSE_TOKEN_REVOKED,
    CLOSE_UNSUPPORTED_PROTOCOL, CONTROL_PATH, DeviceSummary, FEATURE_ADMISSION,
    FEATURE_DEVICE_AGENT, FEATURE_DISCONNECT_GRACE, FEATURE_END_SESSION, FEATURE_LOAD,
    FEATURE_RUNTIMES, FEATURE_SCREEN_PREVIEWS, FEATURE_SESSIONS, FEATURE_TRANSFER_SESSION,
    HEARTBEAT_INTERVAL, HEARTBEAT_TIMEOUT, HostMessage, HubMessage, LOAD_INTERVAL,
    MAX_AGENT_DEVICES, MAX_CIRCUIT_CHUNK, MAX_DEVICES, MemberRef, PROTOCOL_VERSION,
    RuntimeInventory, control_socket_config,
};

/// What the program embedding the connector does for the hub. Every method may be called from
/// any task, several times at once.
#[async_trait::async_trait]
pub trait HostActions: Send + Sync + 'static {
    /// The first status and each transition, in order, on the link task.
    /// Return promptly. Use Connector::subscribe for a latest-value view.
    fn link_status_changed(&self, _status: LinkStatus) {}

    fn allows_agents(&self) -> bool {
        false
    }

    fn agents_only(&self) -> bool {
        false
    }

    fn single_use(&self) -> bool {
        false
    }

    /// Private startup evidence for the one device of a disposable worker.
    fn worker_preparation(&self) -> Option<crate::protocol::WorkerPreparation> {
        None
    }

    /// Whether this Mac's device agents restart a held device with the build its hold installed
    /// ([`crate::agent::RESTART_WITH_BUILD`]). Listed to the hub only with agents allowed.
    fn restarts_with_build(&self) -> bool {
        false
    }

    /// Whether the owner of this Mac lets a caller save the device it holds as a new version
    /// ([`crate::agent::SAVE_BASELINE`]). Listed to the hub only by a worker whose device goes
    /// away with its one hold.
    fn saves_baselines(&self) -> bool {
        false
    }

    /// Whether this Mac offers its enrolled lab phones (`--lab-devices`). Declared only on a Mac
    /// that allows agents and nobody else.
    fn lab_devices(&self) -> bool {
        false
    }

    fn agent(
        &self,
        _device: String,
        _size: crate::watch::FrameSize,
    ) -> Option<Arc<dyn DeviceAgent>> {
        None
    }

    /// Where the Mac keeps track of the holds agents have here, and what a client that holds a
    /// device may do through a lease channel ([`crate::lease`]). Every Mac that
    /// [allows agents](Self::allows_agents) gives a folder, whatever it offers: a build that was
    /// cut off keeps its device out only where the hold is tracked. None, the default, tracks
    /// nothing and offers nothing. Read once, when the connector starts.
    fn lease(&self) -> Option<crate::lease::scope::LeaseConfig> {
        None
    }

    /// Whether this provider permits reverse port 8081, including any simulator sandbox.
    /// The connector also checks the owner's lease configuration. No rule is opened here.
    fn offers_metro(&self) -> bool {
        false
    }

    /// Opens a pairing for one browser and returns its code (the six digits the page takes in
    /// `#pair=`), or a sentence saying why not. `requester` names the member and their browser,
    /// as the hub reports them, for the Mac to show or log. `member` says who the member is, for
    /// a Mac that keeps one person per device to keep with the pairing; a hub from before
    /// sessions gives none, and the Mac then refuses the pairing. The hub asks one at a time per
    /// Mac.
    async fn start_pairing(
        &self,
        requester: &str,
        member: Option<MemberRef>,
    ) -> Result<String, String>;

    /// The Mac's devices now. The connector sends them when they differ from what it last sent,
    /// checking every [`ConnectorConfig::device_poll_interval`] and whenever
    /// [`Connector::devices_changed`] is called.
    async fn devices(&self) -> Vec<DeviceSummary>;

    /// How much runs on the Mac now, sent with the devices when either changed. None, the
    /// default, reports nothing.
    async fn capacity(&self) -> Option<crate::capacity::MacCapacity> {
        None
    }

    fn reports_runtimes(&self) -> bool {
        false
    }

    async fn runtimes(&self) -> Option<RuntimeInventory> {
        None
    }

    /// Whether this Mac is a disposable worker of a pool with baselines to report.
    fn reports_baselines(&self) -> bool {
        false
    }

    /// The pool of a disposable worker, where a request to remove a version of its baselines goes
    /// ([`crate::baseline::removal`]).
    fn baseline_pool(&self) -> Option<std::path::PathBuf> {
        None
    }

    /// The baselines now, and what changed in the pool since any of its workers reported.
    async fn baselines(
        &self,
    ) -> Option<(
        crate::baseline::report::Report,
        Vec<crate::protocol::HostEvent>,
    )> {
        None
    }

    /// Every device this Mac could make from what is installed on it now. Asked only with
    /// [`ConnectorConfig::creation`]; None when it cannot be read now.
    async fn installed(&self) -> Option<crate::creation::Installed> {
        None
    }

    /// Why this Mac has no room to make a device of `kind` now, if so: its disk, its memory or its
    /// pool. Asked right before [`Self::create_device`], so that the hub hears it as the answer of
    /// a Mac that began nothing; without a reason the place in the pool is taken. Return promptly.
    fn no_room(&self, _kind: &str) -> Option<crate::creation::Failure> {
        None
    }

    /// Whether the pool has no place for another device of `kind` now. Only a look, which takes
    /// nothing. Return promptly.
    fn is_full(&self, _kind: &str) -> bool {
        false
    }

    /// What tells the hub that several connections are slots of this one computer.
    fn machine(&self) -> Option<String> {
        crate::machine::mark()
    }

    /// Makes a new device from an [`crate::creation::Offer`]'s own names, shut down, and returns
    /// its id. Asked once in a worker's life and never dropped halfway.
    async fn create_device(
        &self,
        _template: String,
        _runtime: String,
    ) -> Result<String, crate::creation::Failure> {
        Err(crate::creation::Failure::NotOffered)
    }

    /// Starts the device that was made, with a service tier or as this Mac starts its devices.
    async fn boot_created(
        &self,
        _tier: Option<crate::agent::services::ServiceTier>,
    ) -> Result<(), crate::creation::Failure> {
        Err(crate::creation::Failure::NotOffered)
    }

    /// Nobody uses the device that was made: delete it, also when it is still being made. Return
    /// promptly.
    fn discard_created(&self) {}

    /// Whether this host measures its devices' traits ([`crate::device_traits`]).
    fn reports_traits(&self) -> bool {
        false
    }

    fn supports_rescan(&self) -> bool {
        false
    }

    async fn rescan(&self) {}

    /// The hub that just welcomed this Mac shows device sessions and keeps one grace period for
    /// the fleet: how long a session waits for a holder who went away. Called only when
    /// [`ConnectorConfig::sessions`] is on, after each welcome that gives one.
    async fn session_grace(&self, _grace: Duration) {}

    fn supports_disconnect_grace(&self) -> bool {
        false
    }

    async fn disconnect_grace(&self, _grace: Duration) {}

    /// The ids of every member of the fleet now: end the sessions of members not among them.
    /// Called only when [`ConnectorConfig::sessions`] is on, after the welcome and whenever the
    /// hub's members change, one call at a time and in order.
    async fn members(&self, _members: Vec<String>, _administrators: Vec<String>) {}

    fn supports_confirmation(&self) -> bool {
        false
    }

    async fn roster(&self, members: Vec<String>, administrators: Vec<String>, _confirm: bool) {
        self.members(members, administrators).await;
    }

    async fn confirmed_sessions(&self, _sessions: Vec<crate::protocol::ConfirmedSession>) {}

    /// Whether this Mac asks the hub before it deletes an idle device.
    fn asks_about_unwanted_devices(&self) -> bool {
        false
    }

    /// The devices this Mac reported as unavailable that nobody holds or waits for at the hub, in
    /// answer to the report. A full replacement.
    async fn unwanted_devices(&self, _devices: Vec<String>) {}

    fn manages_devices(&self) -> bool {
        false
    }

    /// The hub that just welcomed this Mac sets the fleet's limits on what the Mac takes on.
    /// Called only when [`ConnectorConfig::sessions`] is on and the hub lists
    /// [`FEATURE_ADMISSION`], after each welcome.
    async fn admission(&self, _settings: FleetAdmission) {}

    /// Member `member` asks, from the hub's page, to end their session on device `device`. End it
    /// only when it is that member's; otherwise fail with a sentence for them. Called only when
    /// [`ConnectorConfig::sessions`] is on.
    async fn end_session(&self, _member: &str, _device: &str) -> Result<(), String> {
        Err("This Mac does not end sessions for the hub.".into())
    }

    fn supports_transfer(&self) -> bool {
        false
    }

    async fn transfer_session(
        &self,
        _administrator: MemberRef,
        _device: String,
        _session: String,
        _replacement: String,
    ) -> Result<(), String> {
        Err("This Mac cannot transfer a session.".into())
    }

    async fn end_reported_session(
        &self,
        _member: &str,
        _device: &str,
        _target: crate::protocol::SessionTarget,
    ) -> Result<(), String> {
        Err("This Mac cannot end that session.".into())
    }

    /// Whether this Mac takes stills for the hub (`--screen-previews`). Listed only on a Mac that
    /// keeps one person per device and does not serve agents alone.
    fn supports_screen_previews(&self) -> bool {
        false
    }

    /// One still of `device` as a JPEG within [`crate::preview`]'s limits, or none when it may
    /// not be pictured: it is off, starting, held by a person, being cleaned up or a real device.
    /// The Mac checks that before it takes the still and again afterwards.
    async fn screen_preview(&self, _device: &str) -> Option<Vec<u8>> {
        None
    }
}

/// The limits a hub sets for every Mac of its fleet, from its welcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FleetAdmission {
    /// A Mac over this percentage of processor or memory use takes no new session; `None` when
    /// the hub turned the limit off.
    pub load_limit_percent: Option<u32>,
    /// How many devices the agents may keep running; `None` when the hub leaves it to each Mac.
    pub agent_devices: Option<u32>,
}

/// How to reach the hub and what to connect circuits to. Its `Debug` leaves the token out.
#[derive(Clone)]
pub struct ConnectorConfig {
    /// The hub's origin, `https://fleet.example.com` (or `http://` on this Mac).
    pub hub: String,
    /// This Mac's host token, as `tether-hub host add` printed it.
    pub token: String,
    /// The Mac's own page server. It must be a loopback address: circuits connect nowhere else.
    pub page: SocketAddr,
    /// The Tether version to report.
    pub tether_version: String,
    /// How often to ask [`HostActions::devices`] for changes; `None` only when the embedding
    /// program calls [`Connector::devices_changed`] itself.
    pub device_poll_interval: Option<Duration>,
    /// Where to read this Mac's processor and memory use, reported to a hub that takes them
    /// every `load_interval`; `None` reports no load.
    pub load_source: Option<Arc<dyn LoadSource>>,
    /// How often to report the load ([`LOAD_INTERVAL`] unless a test wants it sooner).
    pub load_interval: Duration,
    /// Readings shared with the rest of the Mac. When set, the link reports these rather than
    /// reading `load_source` itself, so the hub sees the readings the Mac decides with.
    pub load_watch: Option<Arc<LoadWatch>>,
    /// Whether this Mac keeps one person per device. The hello then says so, and a hub that shows
    /// sessions is told who holds each device ([`DeviceSummary::session`]); a hub that does not
    /// is told nothing about them.
    pub sessions: bool,
    /// Headers an access proxy in front of the hub asks for, from `--hub-headers` or
    /// `TETHER_HUB_HEADERS_FILE`, read again for each connection so that a replaced file takes
    /// effect without a restart. `Debug` shows only their names.
    pub service_headers: Arc<crate::service_headers::HeaderFile>,
    /// Whether this Mac reports events ([`Connector::report_event`]). The hello then lists
    /// [`crate::protocol::FEATURE_EVENTS`]; without it, reported events wait and are dropped.
    pub reports_events: bool,
    /// Lets the hub see, and as far as the Mac's own policy allows change, the iOS runtimes and
    /// Android images of this Mac. None on a program that does not offer it.
    pub components: Option<crate::components::ComponentOptions>,
    /// Reports updates of Tether to the hub and, when its owner allows it, takes the hub's
    /// request for one. None on a program that is not updated by `tether update`.
    pub updates: Option<crate::updates::UpdateOptions>,
    /// The service tiers this Mac starts a simulator with; the hello names those it does not.
    pub tiers: crate::mac::Tiers,
    /// Whether an Android emulator starts with one of them too.
    pub android_tiers: bool,
    /// Whether anyone may open a live view of this Mac's devices. The hello says when not.
    pub watching: bool,
    /// The system this machine runs. The hello names every one but a Mac.
    pub system: crate::system::HostSystem,
    /// What the hub may have this Mac make for a booking, on a disposable worker that starts
    /// without a device. None offers nothing.
    pub creation: Option<crate::creation::Rules>,
}

impl ConnectorConfig {
    pub fn new(hub: impl Into<String>, token: impl Into<String>, page: SocketAddr) -> Self {
        Self {
            hub: hub.into(),
            token: token.into(),
            page,
            tether_version: env!("CARGO_PKG_VERSION").into(),
            device_poll_interval: Some(DEVICE_POLL_INTERVAL),
            load_source: Some(SystemLoad::shared()),
            load_interval: LOAD_INTERVAL,
            load_watch: None,
            sessions: false,
            service_headers: crate::service_headers::HeaderFile::none(),
            reports_events: false,
            components: None,
            updates: None,
            tiers: crate::mac::Tiers::default(),
            android_tiers: false,
            watching: true,
            system: crate::system::HostSystem::Mac,
            creation: None,
        }
    }
}

impl std::fmt::Debug for ConnectorConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectorConfig")
            .field("hub", &self.hub)
            .field("token", &"<redacted>")
            .field("page", &self.page)
            .field("tether_version", &self.tether_version)
            .field("device_poll_interval", &self.device_poll_interval)
            .field("reports_load", &self.load_source.is_some())
            .field("load_interval", &self.load_interval)
            .field("shares_readings", &self.load_watch.is_some())
            .field("sessions", &self.sessions)
            .field("service_headers", &self.service_headers.current())
            .field("reports_events", &self.reports_events)
            .field("components", &self.components.as_ref().map(|c| c.policy))
            .field("updates", &self.updates.as_ref().map(|u| u.allowed))
            .field("tiers", &self.tiers)
            .field("android_tiers", &self.android_tiers)
            .field("watching", &self.watching)
            .field("system", &self.system)
            .field("creation", &self.creation)
            .finish()
    }
}

/// Why a connector could not start.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    #[error(transparent)]
    Address(#[from] AddressError),
    #[error("The page address must be a loopback address such as 127.0.0.1:48632.")]
    PageNotLoopback,
    #[error("The host token is empty or not a single line of text.")]
    Token,
    #[error("{0}")]
    Tls(String),
    /// The folder for lease files could not be prepared. The sentence names no path.
    #[error(
        "Tether could not prepare its folder for the devices agents hold on this Mac. Check the Mac's free space."
    )]
    LeaseFolder,
}

/// The state of the link, for a status line in the embedding program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkStatus {
    /// Opening the control channel (first try or a retry).
    Connecting,
    /// The hub welcomed this Mac, under this id and name.
    Connected { host_id: String, host_name: String },
    /// The hub refused this Mac, for this reason; the connector retries only rarely.
    Rejected { reason: String, retry_in: Duration },
    /// The link failed or dropped, for this reason; the connector retries after `retry_in`.
    Disconnected { reason: String, retry_in: Duration },
    /// [`Connector::stop`] was called.
    Stopped,
}

/// How often a link looks at its Mac's devices when the program does not say they changed.
pub const DEVICE_POLL_INTERVAL: Duration = Duration::from_secs(5);
/// The longest wait between two attempts after an ordinary failure.
pub const MAX_RETRY_DELAY: Duration = Duration::from_secs(30);
/// The wait after the hub refused the token: it will not change its mind until someone acts.
pub const REJECTED_RETRY_DELAY: Duration = Duration::from_secs(300);
/// How long the hub has to welcome this Mac after hello.
const WELCOME_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// The longest a stopping link spends sending what is already queued before it closes.
const CLOSE_FLUSH: Duration = Duration::from_secs(1);
/// The most circuits open at once; requests beyond it are dropped and time out at the hub.
const MAX_CIRCUITS: usize = 128;
/// How long [`HostActions::start_pairing`] and [`HostActions::devices`] may take.
const ACTION_TIMEOUT: Duration = Duration::from_secs(15);

/// A running link to a hub. Dropping it stops the link, as [`Connector::stop`] does without
/// waiting.
pub struct Connector {
    status: watch::Receiver<LinkStatus>,
    events: Arc<crate::outbox::EventOutbox>,
    offered: Arc<std::sync::Mutex<crate::device_events::Offered>>,
    devices_changed: Arc<Notify>,
    cancel: CancellationToken,
    task: Option<tokio::task::JoinHandle<()>>,
    /// Looks at the update folder for as long as the link lives.
    looking: Option<tokio::task::JoinHandle<()>>,
    components: Option<Arc<crate::components::Components>>,
}

impl Connector {
    /// Starts the link on the current Tokio runtime.
    pub fn start(
        config: ConnectorConfig,
        actions: Arc<dyn HostActions>,
    ) -> Result<Self, ConfigError> {
        let address = HubAddress::parse(&config.hub)?;
        if !config.page.ip().is_loopback() {
            return Err(ConfigError::PageNotLoopback);
        }
        if config.token.trim().is_empty()
            || config.token.chars().any(|c| c.is_control() || c == ' ')
        {
            return Err(ConfigError::Token);
        }
        let dialer = Dialer::new(address)
            .map_err(|error| ConfigError::Tls(error.to_string()))?
            .with_headers(
                config.service_headers.clone(),
                crate::service_headers::HUB_VARIABLE,
            );
        let (status_tx, status) = watch::channel(LinkStatus::Connecting);
        let devices_changed = Arc::new(Notify::new());
        let (lease, metro) = match actions.lease() {
            Some(config) if actions.allows_agents() => {
                let registry = crate::lease::scope::Registry::open(&config)
                    .map_err(|_| ConfigError::LeaseFolder)?;
                registry.notify_on_change(&devices_changed);
                let metro = config.features.contains(&crate::lease::Feature::Ports)
                    && config
                        .ports
                        .as_ref()
                        .is_none_or(|list| list.contains(crate::protocol::METRO_PORT))
                    && actions.offers_metro();
                (Some(registry), metro)
            }
            _ => (None, false),
        };
        let cancel = CancellationToken::new();
        let events = Arc::new(crate::outbox::EventOutbox::default());
        let components = config
            .components
            .map(|options| Arc::new(crate::components::Components::new(options, events.clone())));
        let updates = config.updates.map(crate::updates::Updates::new);
        let looking = updates
            .clone()
            .map(|updates| tokio::spawn(updates.run(status.clone(), cancel.child_token())));
        let offered = Arc::default();
        let link = Link {
            events: events.clone(),
            components: components.clone(),
            updates,
            offered: Arc::clone(&offered),
            reports_events: config.reports_events,
            tiers: config.tiers,
            android_tiers: config.android_tiers,
            watching: config.watching,
            system: config.system,
            creation: config.creation,
            created: Arc::default(),
            dialer,
            token: config.token.trim().to_owned(),
            page: config.page,
            tether_version: config.tether_version,
            poll: config.device_poll_interval,
            load_source: config.load_source,
            load_interval: config.load_interval.max(Duration::from_millis(10)),
            load_watch: config.load_watch,
            sessions: config.sessions,
            actions,
            status: status_tx,
            devices_changed: devices_changed.clone(),
            circuits: Arc::new(Semaphore::new(MAX_CIRCUITS)),
            cancel: cancel.clone(),
            lease,
            metro,
        };
        let task = tokio::spawn(link.run());
        Ok(Self {
            status,
            events,
            offered,
            devices_changed,
            cancel,
            task: Some(task),
            looking,
            components,
        })
    }

    /// The link's state now.
    pub fn status(&self) -> LinkStatus {
        self.status.borrow().clone()
    }

    /// A snapshot of the current state. Slow receivers may skip transitions.
    /// Implement HostActions::link_status_changed to observe every transition.
    pub fn subscribe(&self) -> watch::Receiver<LinkStatus> {
        self.status.clone()
    }

    /// Reports `event` to the hub: at once when the link is up and the hub takes events, else
    /// when it is (see [`crate::outbox`]). Never blocks.
    pub fn report_event(&self, event: crate::protocol::HostEvent) {
        self.events.push(event);
    }

    /// Tether deleted `device` because of `trigger`, one of [`crate::device_events::DELETIONS`].
    /// The hub hears of it with the removal that the Mac's next lists show. Never blocks.
    pub fn device_deleted(&self, device: String, trigger: String) {
        let mut offered = self.offered.lock().unwrap_or_else(|e| e.into_inner());
        offered.deleted(device, trigger, Instant::now());
    }

    /// The queue of events for the hub, to wait until it has been sent
    /// ([`crate::outbox::EventOutbox::drained`]) before the link stops.
    pub fn event_outbox(&self) -> Arc<crate::outbox::EventOutbox> {
        self.events.clone()
    }

    /// Asks the connector to read [`HostActions::devices`] now and report any change.
    pub fn devices_changed(&self) {
        self.devices_changed.notify_one();
    }

    /// Closes the control channel and every circuit, and waits until they are closed and an
    /// installation the hub asked for has been ended.
    pub async fn stop(mut self) {
        // First, while the link may still carry the result.
        if let Some(components) = self.components.take() {
            let _ = tokio::task::spawn_blocking(components.stopper()).await;
        }
        self.cancel.cancel();
        for task in [self.task.take(), self.looking.take()]
            .into_iter()
            .flatten()
        {
            let _ = task.await;
        }
    }
}

impl Drop for Connector {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(components) = self.components.take() {
            components.cancel();
        }
    }
}

struct Link {
    /// Events waiting for the hub (see [`Connector::report_event`]).
    events: Arc<crate::outbox::EventOutbox>,
    components: Option<Arc<crate::components::Components>>,
    updates: Option<Arc<crate::updates::Updates>>,
    /// The devices this Mac offers, across connections, so that a new one tells only changes.
    offered: Arc<std::sync::Mutex<crate::device_events::Offered>>,
    reports_events: bool,
    tiers: crate::mac::Tiers,
    android_tiers: bool,
    watching: bool,
    system: crate::system::HostSystem,
    creation: Option<crate::creation::Rules>,
    /// Whether this Mac took an order for a device, across connections.
    created: Arc<std::sync::atomic::AtomicBool>,
    dialer: Dialer,
    token: String,
    page: SocketAddr,
    tether_version: String,
    poll: Option<Duration>,
    load_source: Option<Arc<dyn LoadSource>>,
    load_interval: Duration,
    load_watch: Option<Arc<LoadWatch>>,
    sessions: bool,
    actions: Arc<dyn HostActions>,
    status: watch::Sender<LinkStatus>,
    devices_changed: Arc<Notify>,
    circuits: Arc<Semaphore>,
    cancel: CancellationToken,
    /// The lease channels' registry, when the Mac's owner turned one on.
    lease: Option<Arc<crate::lease::scope::Registry>>,
    metro: bool,
}

/// How one session on the control channel ended.
enum Ended {
    Stopped,
    /// The hub refused this Mac; retry rarely.
    Rejected(String),
    /// Anything else; retry soon. `welcomed` resets the backoff.
    Dropped {
        reason: String,
        welcomed: bool,
    },
}

impl Link {
    async fn run(self) {
        let mut failures = 0u32;
        let mut circuits = JoinSet::new();
        // The watch already starts at Connecting. Notify the host before
        // polling the first dial, even if it fails immediately.
        self.actions.link_status_changed(LinkStatus::Connecting);
        loop {
            let ended = tokio::select! {
                () = self.cancel.cancelled() => Ended::Stopped,
                ended = self.session(&mut circuits) => ended,
            };
            let delay = match ended {
                Ended::Stopped => break,
                Ended::Rejected(reason) => {
                    failures = 0;
                    let delay = jittered(REJECTED_RETRY_DELAY);
                    self.publish(LinkStatus::Rejected {
                        reason,
                        retry_in: delay,
                    });
                    delay
                }
                Ended::Dropped { reason, welcomed } => {
                    failures = if welcomed { 1 } else { failures + 1 };
                    let delay = backoff(failures);
                    self.publish(LinkStatus::Disconnected {
                        reason,
                        retry_in: delay,
                    });
                    delay
                }
            };
            tokio::select! {
                () = self.cancel.cancelled() => break,
                () = sleep(delay) => {}
            }
            self.publish(LinkStatus::Connecting);
        }
        circuits.shutdown().await;
        // The ended circuits' agents still delete their holds' files and release their devices.
        if let Some(lease) = &self.lease {
            lease.wait_for_releases(crate::lease::STOP_LIMIT).await;
        }
        self.publish(LinkStatus::Stopped);
    }

    /// Makes `status` the link's state. Subscribers are woken only when it differs from the state
    /// they hold: the link starts out connecting, and says so again before every attempt.
    fn publish(&self, status: LinkStatus) {
        let changed = self.status.send_if_modified(|current| {
            if *current == status {
                return false;
            }
            *current = status.clone();
            true
        });
        // Foreign code must never run with the watch write lock held.
        if changed {
            self.actions.link_status_changed(status);
        }
    }

    async fn session(&self, circuits: &mut JoinSet<()>) -> Ended {
        let mut socket = match self
            .dialer
            .open_with_config(
                CONTROL_PATH,
                &self.token,
                control_socket_config(Role::Client),
            )
            .await
        {
            Ok(socket) => socket,
            // A Mac dials without `for_fleet`, so a refusal never carries a code here.
            Err(DialError::Rejected(reason) | DialError::Refused(reason, _)) => {
                return Ended::Rejected(reason);
            }
            Err(error) => {
                return Ended::Dropped {
                    reason: error.to_string(),
                    welcomed: false,
                };
            }
        };
        // Every circuit opened under this control connection ends with it, however it ends: the
        // hub ends its side of them too (a host's circuits close with its connection), and what a
        // roster allowed on this connection does not carry over to the next one.
        let opened_here = self.cancel.child_token();
        let _end_circuits = opened_here.clone().drop_guard();
        let mut capabilities = Vec::new();
        let mut creates = None;
        let confirm = self.sessions
            && self.actions.supports_confirmation()
            && !self.actions.agents_only()
            && !self.actions.single_use();
        if confirm {
            capabilities.push(crate::protocol::FEATURE_CONFIRM_SESSIONS.to_owned());
        }
        let updates_grace = self.sessions && self.actions.supports_disconnect_grace();
        if updates_grace {
            capabilities.push(FEATURE_DISCONNECT_GRACE.to_owned());
        }
        let previews = self.sessions
            && self.actions.supports_screen_previews()
            && !self.actions.agents_only()
            && !self.actions.single_use();
        if previews {
            capabilities.push(FEATURE_SCREEN_PREVIEWS.to_owned());
        }
        let reports_runtimes = self.actions.reports_runtimes();
        if reports_runtimes {
            capabilities.push(FEATURE_RUNTIMES.to_owned());
        }
        let reports_baselines = self.actions.reports_baselines();
        if reports_baselines {
            capabilities.push(crate::protocol::FEATURE_BASELINES.to_owned());
        }
        if self.actions.reports_traits() {
            capabilities.push(crate::device_traits::FEATURE_DEVICE_TRAITS.to_owned());
        }
        // Sessions and agents are the only paths that hold a device past one request.
        if self.sessions && self.actions.allows_agents() {
            capabilities.push(crate::protocol::FEATURE_LEASE_IDLE.to_owned());
        }
        let asks_unwanted = self.sessions
            && self.actions.asks_about_unwanted_devices()
            && !self.actions.single_use();
        if asks_unwanted {
            capabilities.push(crate::protocol::FEATURE_UNWANTED_DEVICES.to_owned());
        }
        let supports_rescan = self.actions.supports_rescan();
        if supports_rescan {
            capabilities.push(crate::protocol::FEATURE_RESCAN.to_owned());
        }
        if self.sessions {
            capabilities.extend(
                [FEATURE_SESSIONS, FEATURE_ADMISSION, FEATURE_END_SESSION].map(str::to_owned),
            );
            if self.actions.supports_transfer() {
                capabilities.push(FEATURE_TRANSFER_SESSION.to_owned());
            }
            if self.actions.manages_devices() {
                capabilities.push(crate::protocol::FEATURE_MANAGE_DEVICES.to_owned());
            }
            if self.actions.allows_agents() {
                capabilities.push(FEATURE_DEVICE_AGENT.to_owned());
                capabilities.push(crate::protocol::FEATURE_APP_CONTROL.to_owned());
                capabilities.push(crate::protocol::FEATURE_SERVICE_EXCEPT.to_owned());
                if self.android_tiers {
                    capabilities.push(crate::protocol::FEATURE_ANDROID_TIERS.to_owned());
                }
                capabilities.push(crate::protocol::FEATURE_GUEST_TOOLS.to_owned());
                capabilities.push(crate::protocol::FEATURE_FLOW_NETWORK.to_owned());
                if let Some(lease) = &self.lease {
                    capabilities.extend(
                        lease
                            .features()
                            .iter()
                            .map(|feature| feature.hello().to_owned()),
                    );
                    if lease.features().contains(&crate::lease::Feature::Ports) {
                        capabilities.push(crate::protocol::FEATURE_LEASE_PORT_LIST.to_owned());
                        if self.metro {
                            capabilities.push(crate::protocol::FEATURE_LEASE_METRO.to_owned());
                        }
                    }
                }
                if self.actions.restarts_with_build() {
                    capabilities.push(crate::protocol::FEATURE_RESTART_WITH_BUILD.to_owned());
                    capabilities.push(crate::protocol::FEATURE_RESTART_SETTINGS.to_owned());
                }
                if self.actions.agents_only() {
                    capabilities.push(crate::protocol::FEATURE_AGENTS_ONLY.to_owned());
                    if self.actions.single_use() {
                        capabilities.push(crate::protocol::FEATURE_SINGLE_USE.to_owned());
                        capabilities.push(crate::protocol::FEATURE_KEEP_NOTHING.to_owned());
                        if self.actions.saves_baselines() {
                            capabilities.push(crate::protocol::FEATURE_SAVE_BASELINE.to_owned());
                        }
                        if let Some(rules) = &self.creation
                            && !self.created.load(std::sync::atomic::Ordering::Acquire)
                        {
                            capabilities.push(crate::protocol::FEATURE_CREATE_DEVICE.to_owned());
                            creates = Some(rules);
                        }
                    } else if self.actions.lab_devices() {
                        capabilities.extend(
                            [
                                crate::lab::FEATURE_LAB_DEVICES,
                                crate::lab::FEATURE_LAB_BUILDS,
                            ]
                            .map(str::to_owned),
                        );
                    }
                }
            }
        }
        if self.reports_events {
            capabilities.push(crate::protocol::FEATURE_EVENTS.to_owned());
            capabilities.push(crate::protocol::FEATURE_SAVE_RECEIPTS.to_owned());
        }
        if self.components.is_some() {
            capabilities.push(crate::protocol::FEATURE_COMPONENTS.to_owned());
        }
        if let Some(updates) = &self.updates {
            capabilities.push(crate::protocol::FEATURE_UPDATES.to_owned());
            if updates.holds_back().await {
                capabilities.push(crate::protocol::FEATURE_UPDATING.to_owned());
            }
        }
        // What this Mac refuses, so that a Mac from before, which says nothing, refuses nothing.
        capabilities.extend(self.tiers.features().map(str::to_owned));
        if !self.watching {
            capabilities.push(crate::mac::FEATURE_WATCHING_OFF.to_owned());
        }
        capabilities.extend(self.system.feature().map(str::to_owned));
        let hello = HostMessage::Hello {
            protocol: PROTOCOL_VERSION,
            tether_version: self.tether_version.clone(),
            // A Mac that keeps sessions also keeps its devices within what it can take, and ends
            // a member's session when the hub asks for them.
            features: capabilities,
            machine: self.actions.machine(),
        };
        if let Err(error) = send_control(&mut socket, control_text(&hello)).await {
            return dropped(format!("The hub closed the link: {error}"), false);
        }
        let Welcomed {
            host_id,
            host_name,
            features,
            session_grace,
            admission,
        } = match timeout(WELCOME_TIMEOUT, welcome(&mut socket)).await {
            Err(_) => return dropped("The hub did not answer.".into(), false),
            Ok(Err(ended)) => return ended,
            Ok(Ok(welcome)) => welcome,
        };
        // Sessions are shared only when both sides keep them: a Mac whose hub does not show them
        // keeps them to itself.
        let shares_sessions =
            self.sessions && features.iter().any(|feature| feature == FEATURE_SESSIONS);
        let confirm = confirm
            && shares_sessions
            && features
                .iter()
                .any(|name| name == crate::protocol::FEATURE_CONFIRM_SESSIONS);
        if shares_sessions && let Some(grace) = session_grace {
            let _ = timeout(ACTION_TIMEOUT, self.actions.session_grace(grace)).await;
        }
        // The fleet's limits count only when both sides apply them: a Mac whose hub does not set
        // them keeps its own.
        let shares_admission =
            self.sessions && features.iter().any(|feature| feature == FEATURE_ADMISSION);
        if shares_admission {
            let _ = timeout(ACTION_TIMEOUT, self.actions.admission(admission)).await;
        }
        // Lab phones go only to a hub that understands them, from a Mac that declared them.
        let shares_lab = self.sessions
            && self.actions.allows_agents()
            && self.actions.agents_only()
            && !self.actions.single_use()
            && self.actions.lab_devices()
            && features
                .iter()
                .any(|feature| feature == crate::lab::FEATURE_LAB_DEVICES);
        let updates = self.updates.as_ref().filter(|updates| {
            let known = features
                .iter()
                .any(|feature| feature == crate::protocol::FEATURE_UPDATES);
            updates.welcomed(known);
            known
        });
        self.publish(LinkStatus::Connected { host_id, host_name });

        let (mut sink, mut stream) = socket.split();
        let (outgoing, mut queue) = mpsc::channel::<HostMessage>(16);
        let session = self.cancel.child_token();
        let _session_guard = session.clone().drop_guard();
        let (starting_tx, starting) = watch::channel(false);
        let reporter = tokio::spawn(report_devices(
            self.actions.clone(),
            outgoing.clone(),
            self.devices_changed.clone(),
            self.poll,
            Shares {
                sessions: shares_sessions,
                admission: shares_admission,
                lease: self.lease.clone(),
                lab: shares_lab,
                // A disposable worker's one device comes and goes with its job.
                changes: (self.reports_events && !self.actions.single_use())
                    .then(|| (self.offered.clone(), self.events.clone())),
            },
            starting_tx,
            session.clone(),
        ));
        let _reporter = AbortOnDrop(reporter);
        let rescan = supports_rescan
            && features
                .iter()
                .any(|item| item == crate::protocol::FEATURE_RESCAN);
        let mut last_scan = None::<Instant>;
        let refresh_runtimes = Arc::new(Notify::new());
        let _runtimes = (reports_runtimes
            && features.iter().any(|feature| feature == FEATURE_RUNTIMES))
        .then(|| {
            AbortOnDrop(tokio::spawn(report_runtimes(
                self.actions.clone(),
                outgoing.clone(),
                refresh_runtimes.clone(),
            )))
        });
        let _baselines = (reports_baselines
            && features
                .iter()
                .any(|feature| feature == crate::protocol::FEATURE_BASELINES))
        .then(|| {
            AbortOnDrop(tokio::spawn(report_baselines(
                self.actions.clone(),
                outgoing.clone(),
                self.events.clone(),
            )))
        });
        let creates = creates.filter(|_| {
            features
                .iter()
                .any(|feature| feature == crate::protocol::FEATURE_CREATE_DEVICE)
        });
        // A system that was just installed is in the catalog as soon as the hub asks for a look.
        let refresh_catalog = Arc::new(Notify::new());
        let _catalog = creates.map(|rules| {
            AbortOnDrop(tokio::spawn(report_catalog(
                self.actions.clone(),
                outgoing.clone(),
                rules.clone(),
                refresh_catalog.clone(),
            )))
        });
        let creator = creates.map(|rules| {
            Creator::new(
                self.actions.clone(),
                rules.clone(),
                self.tiers,
                self.android_tiers,
                outgoing.clone(),
                self.devices_changed.clone(),
                self.created.clone(),
            )
        });
        let (grace_tx, mut grace_rx) = watch::channel(None::<Duration>);
        let _grace = (updates_grace
            && shares_sessions
            && features
                .iter()
                .any(|feature| feature == FEATURE_DISCONNECT_GRACE))
        .then(|| {
            let actions = self.actions.clone();
            AbortOnDrop(tokio::spawn(async move {
                while grace_rx.changed().await.is_ok() {
                    let grace = *grace_rx.borrow_and_update();
                    if let Some(grace) = grace {
                        let _ = timeout(ACTION_TIMEOUT, actions.disconnect_grace(grace)).await;
                    }
                }
            }))
        });
        // Events go only to a hub that takes them, for the same reason as load below.
        let reports = self.reports_events
            && features
                .iter()
                .any(|feature| feature == crate::protocol::FEATURE_EVENTS);
        let mut receipts = SaveReceipts::new(
            reports
                && features
                    .iter()
                    .any(|feature| feature == crate::protocol::FEATURE_SAVE_RECEIPTS),
        );
        let _events = reports.then(|| {
            AbortOnDrop(tokio::spawn(crate::outbox::send_events(
                self.events.clone(),
                outgoing.clone(),
                session.clone(),
            )))
        });
        let components = self.components.as_ref().filter(|_| {
            features
                .iter()
                .any(|feature| feature == crate::protocol::FEATURE_COMPONENTS)
        });
        let _components = components.map(|components| {
            let machine = self.actions.machine();
            AbortOnDrop(tokio::spawn(components.reporter(outgoing.clone(), machine)))
        });
        let _updates =
            updates.map(|updates| AbortOnDrop(tokio::spawn(updates.reporter(outgoing.clone()))));
        // A hub from before load reports closes the link on a message it does not know, so load
        // goes only to a hub that says it takes it.
        let takes_load = features.iter().any(|feature| feature == FEATURE_LOAD);
        let _load = match (&self.load_watch, &self.load_source) {
            (Some(watch), _) if takes_load => Some(AbortOnDrop(tokio::spawn(report_load(
                Readings::Shared(watch.clone()),
                self.load_interval,
                starting,
                outgoing.clone(),
                session.clone(),
            )))),
            (None, Some(source)) if takes_load => Some(AbortOnDrop(tokio::spawn(report_load(
                Readings::Own(LoadMeter::new(source.clone())),
                self.load_interval,
                starting,
                outgoing.clone(),
                session.clone(),
            )))),
            _ => None,
        };
        // Keep end and transfer callbacks concurrent but owned by this exact
        // control connection. On any exit even an unpolled callback is dropped
        // before the next handshake. Never replay a request or its reply.
        let mut changes = FuturesUnordered::new();
        // Stills end with this connection too, and never delay a change of a session.
        let mut stills = FuturesUnordered::new();
        let mut heartbeat = tokio::time::interval(HEARTBEAT_INTERVAL);
        heartbeat.reset();
        let mut heard = Instant::now();
        loop {
            tokio::select! {
                () = session.cancelled() => {
                    // What is already queued, such as a retiring worker's last events, goes
                    // before the link closes, within a short limit.
                    let events = &self.events;
                    let flush = async {
                        while let Ok(message) = queue.try_recv() {
                            // A final save report can still reach the hub. Without its
                            // receipt the next worker must take it along again.
                            if receipts.send(&mut sink, message, events).await.is_err() {
                                return;
                            }
                        }
                    };
                    let _ = timeout(CLOSE_FLUSH, flush).await;
                    let _ = send_control(&mut sink, Message::Close(None)).await;
                    return Ended::Stopped;
                }
                Some(()) = changes.next() => {}
                Some(()) = stills.next() => {}
                Some(message) = queue.recv() => {
                    if let Err(error) = receipts.send(&mut sink, message, &self.events).await {
                        return dropped(format!("The link to the hub failed: {error}"), true);
                    }
                }
                _ = heartbeat.tick() => {
                    if heard.elapsed() > HEARTBEAT_TIMEOUT {
                        return dropped("The hub stopped answering.".into(), true);
                    }
                    // A busy database can delay a receipt. Resend that one batch
                    // without interrupting other traffic or the device's session.
                    if let Some(frame) = receipts.retry()
                        && let Err(error) = send_control(&mut sink, frame).await
                    {
                        return dropped(format!("The link to the hub failed: {error}"), true);
                    }
                    if let Err(error) = send_control(&mut sink, Message::Ping(Default::default())).await {
                        return dropped(format!("The link to the hub failed: {error}"), true);
                    }
                }
                incoming = stream.next() => {
                    heard = Instant::now();
                    let message = match incoming {
                        None => return dropped("The hub closed the link.".into(), true),
                        Some(Err(error)) => {
                            return dropped(format!("The link to the hub failed: {error}"), true);
                        }
                        Some(Ok(message)) => message,
                    };
                    match message {
                        Message::Text(text) => match serde_json::from_str::<HubMessage>(&text) {
                            Ok(HubMessage::SaveReceipt { receipt }) => {
                                receipts.confirm(receipt, &self.events);
                            }
                            Ok(HubMessage::Rescan) => {
                                if rescan && last_scan.is_none_or(|last| last.elapsed() >= crate::protocol::RESCAN_INTERVAL) {
                                    last_scan = Some(Instant::now());
                                    let actions = self.actions.clone();
                                    let changed = self.devices_changed.clone();
                                    let runtimes = refresh_runtimes.clone();
                                    refresh_catalog.notify_one();
                                    let cancelled = session.clone();
                                    circuits.spawn(async move {
                                        tokio::select! {
                                            () = cancelled.cancelled() => return,
                                            _ = timeout(ACTION_TIMEOUT, actions.rescan()) => {}
                                        }
                                        changed.notify_one();
                                        runtimes.notify_one();
                                    });
                                }
                            }
                            Ok(HubMessage::Component(request)) => {
                                if let Some(components) = components {
                                    components.take(request, &outgoing);
                                }
                            }
                            Ok(HubMessage::Update(request)) => {
                                if let Some(updates) = updates {
                                    updates.take(request);
                                }
                            }
                            Ok(HubMessage::UpdateNoted(noted)) => {
                                if let Some(updates) = updates {
                                    updates.noted(noted).await;
                                }
                            }
                            Ok(HubMessage::OpenCircuit { circuit }) => {
                                self.open_circuit(circuit, None, None, opened_here.clone(), circuits);
                            }
                            Ok(HubMessage::OpenAgentCircuit { circuit, device, library_transfers, watch_edge, idle_seconds, keep_nothing }) => {
                                if self.sessions && self.actions.allows_agents()
                                    && crate::protocol::agent_device_id(&device)
                                    // A device made for a booking is used once, and not at all
                                    // when it is on its way out.
                                    && let Ok(serving) = creator.as_ref().map(|creator| creator.serve(&device).ok_or(())).transpose()
                                    && let Some(agent) = self.actions.agent(device.clone(), crate::watch::FrameSize::negotiated(watch_edge)) {
                                    let idle = idle_seconds
                                        .filter(|seconds| (crate::agent::MIN_IDLE..=crate::agent::MAX_IDLE).contains(&Duration::from_secs(*seconds)))
                                        .map_or(crate::agent::IDLE, Duration::from_secs);
                                    // The Mac waits for what a hold still does on the device,
                                    // ends its channel and deletes its files before the device is
                                    // released.
                                    let agent = match &self.lease {
                                        Some(lease) => lease.wrap(circuit.clone(), device, agent),
                                        None => Some(agent),
                                    };
                                    if let Some(agent) = agent {
                                        let terms = crate::agent::Terms { library_transfers, idle, keep_nothing };
                                        self.open_circuit(circuit, Some((agent, terms)), serving, opened_here.clone(), circuits);
                                    }
                                }
                            }
                            Ok(HubMessage::CreateDevice { booking, entry, service_tier }) => {
                                if let Some(creator) = &creator {
                                    creator.take(Order { booking, entry, service_tier });
                                }
                            }
                            Ok(HubMessage::CancelCreation { booking }) => {
                                if let Some(creator) = &creator {
                                    creator.cancel(&booking);
                                }
                            }
                            Ok(HubMessage::OpenLeaseChannel { circuit, agent_circuit, allow, ports }) => {
                                if let Some(lease) = &self.lease
                                    && !lease.features().is_empty() {
                                    self.open_lease_channel(circuit, lease.clone(), agent_circuit, (lease.narrow(&allow), ports), opened_here.clone(), circuits);
                                }
                            }
                            Ok(HubMessage::OpenLeaseScreen { circuit, agent_circuit, jpeg_fps }) => {
                                if let Some(lease) = &self.lease
                                    && jpeg_fps.is_none_or(|fps| crate::lease::screen::JPEG_FPS.contains(&fps)) {
                                    let options = crate::lease::screen::Options { jpeg_fps };
                                    self.open_lease_screen(circuit, lease.clone(), agent_circuit, options, opened_here.clone(), circuits);
                                }
                            }
                            Ok(HubMessage::StartPairing { request, requester, member }) => {
                                let actions = self.actions.clone();
                                let outgoing = outgoing.clone();
                                let member = member.map(MemberRef::truncated);
                                tokio::spawn(async move {
                                    let reply = match timeout(ACTION_TIMEOUT, actions.start_pairing(&requester, member)).await {
                                        Ok(Ok(code)) => HostMessage::PairingCode { request, code },
                                        Ok(Err(reason)) => HostMessage::PairingFailed { request, reason },
                                        Err(_) => HostMessage::PairingFailed {
                                            request,
                                            reason: "The Mac did not open a pairing in time.".into(),
                                        },
                                    };
                                    let _ = outgoing.send(reply).await;
                                });
                            }
                            Ok(HubMessage::DisconnectGrace { seconds }) => {
                                let grace = Duration::from_secs(seconds);
                                if (crate::sessions::MIN_GRACE..=crate::sessions::MAX_GRACE).contains(&grace) {
                                    grace_tx.send_replace(Some(grace));
                                }
                            }
                            Ok(HubMessage::Members { members, administrators }) => {
                                if self.sessions {
                                    // A roster is an authorization barrier. Do not let later
                                    // pairing, circuit or takeover requests overtake revocation.
                                    let apply = self.actions.roster(members, administrators, confirm);
                                    tokio::select! {
                                        () = session.cancelled() => return Ended::Stopped,
                                        result = timeout(ACTION_TIMEOUT, apply) => {
                                            if result.is_err() {
                                                return dropped("The Mac could not apply fleet membership in time.".into(), true);
                                            }
                                        }
                                    }
                                }
                            }
                            Ok(change @ (HubMessage::TransferSession { .. } | HubMessage::EndSession { .. })) => {
                                changes.push(answer_session_change(
                                    self.actions.as_ref(), self.sessions, change, &outgoing, &session,
                                ));
                            }
                            Ok(HubMessage::ScreenPreview { request, device }) => {
                                if previews {
                                    // A hub asks for no more than this at once; one that does is
                                    // told that there is no still.
                                    let device = (stills.len() < crate::preview::AT_ONCE).then_some(device);
                                    stills.push(answer_preview(self.actions.as_ref(), request, device, &outgoing));
                                }
                            }
                            Ok(HubMessage::RemoveBaseline { request, baseline, asked }) => {
                                let pool = self.actions.baseline_pool();
                                let outgoing = outgoing.clone();
                                // Beside the link, which the hub's other messages go on over.
                                tokio::spawn(async move {
                                    use crate::baseline::removal::{Answer, ask};
                                    let answer = match pool {
                                        Some(pool) => ask(&pool, baseline, asked).await,
                                        None => Answer::NotAllowed,
                                    };
                                    let _ = outgoing.send(HostMessage::BaselineRemoval { request, answer }).await;
                                });
                            }
                            Ok(HubMessage::AskedKinds { kinds }) => {
                                if let Some(pool) = self.actions.baseline_pool() {
                                    // It writes a small file and waits for the disk. A list that
                                    // is lost comes again with the next booking of such a kind.
                                    tokio::task::spawn_blocking(move || {
                                        crate::baseline::kinds::leave(&pool, kinds)
                                    });
                                }
                            }
                            Ok(HubMessage::ConfirmedSessions { sessions }) => {
                                if confirm {
                                    if sessions.len() > MAX_DEVICES {
                                        return dropped("Too many confirmed sessions.".into(), true);
                                    }
                                    let apply = self.actions.confirmed_sessions(sessions);
                                    tokio::select! {
                                        () = session.cancelled() => return Ended::Stopped,
                                        result = timeout(ACTION_TIMEOUT, apply) => {
                                            if result.is_err() {
                                                return dropped("The Mac could not confirm sessions in time.".into(), true);
                                            }
                                        }
                                    }
                                }
                            }
                            Ok(HubMessage::UnwantedDevices { devices }) => {
                                // Too late or too long an answer is none, and the device stays.
                                if asks_unwanted && devices.len() <= MAX_DEVICES {
                                    let apply = self.actions.unwanted_devices(devices);
                                    tokio::select! {
                                        () = session.cancelled() => return Ended::Stopped,
                                        _ = timeout(ACTION_TIMEOUT, apply) => {}
                                    }
                                }
                            }
                            // A newer hub's message this version does not know, or a repeated
                            // welcome: neither needs an answer.
                            Ok(HubMessage::Welcome { .. }) | Err(_) => {}
                        },
                        Message::Close(frame) => return closed(frame),
                        _ => {}
                    }
                }
            }
            while let Some(finished) = circuits.try_join_next() {
                drop(finished);
            }
        }
    }

    /// Dials circuit `id` and splices it with a new connection to the page server, or serves
    /// `agent` on it. The circuit ends when `ended` is cancelled: when the control connection it
    /// was opened under ends, or when the connector stops.
    fn open_circuit(
        &self,
        id: String,
        agent: Option<(Arc<dyn DeviceAgent>, crate::agent::Terms)>,
        serving: Option<Serving>,
        ended: CancellationToken,
        circuits: &mut JoinSet<()>,
    ) {
        if !is_circuit_id(&id) {
            return;
        }
        let Ok(permit) = self.circuits.clone().try_acquire_owned() else {
            return;
        };
        let dialer = self.dialer.clone();
        let token = self.token.clone();
        let page = self.page;
        circuits.spawn(async move {
            let _permit = permit;
            let _serving = serving;
            if let Some((agent, terms)) = agent {
                tokio::select! {
                    () = ended.cancelled() => {}
                    () = async {
                        if let Some(socket) = dial_circuit(&dialer, &token, &id).await {
                            crate::agent::serve_on(WsByteStream::new(socket), agent, terms).await;
                        }
                    } => {}
                }
                return;
            }
            tokio::select! {
                () = ended.cancelled() => {}
                () = splice(dialer, token, page, id) => {}
            }
        });
    }

    /// Dials lease channel circuit `id` and hands it to its hold, which serves it until the hold
    /// ends. The channel counts against the connector's circuits while it lives.
    fn open_lease_channel(
        &self,
        id: String,
        lease: Arc<crate::lease::scope::Registry>,
        agent_circuit: String,
        (allow, pool_ports): (
            Vec<crate::lease::Feature>,
            Option<crate::lease::port_list::PortList>,
        ),
        ended: CancellationToken,
        circuits: &mut JoinSet<()>,
    ) {
        if !is_circuit_id(&id) {
            return;
        }
        let permit = || self.circuits.clone().try_acquire_owned().ok();
        let Some(request) = lease.request_channel(&agent_circuit, permit) else {
            return;
        };
        let dialer = self.dialer.clone();
        let token = self.token.clone();
        circuits.spawn(async move {
            // The hold's last channel may still be ending; wait for it here, off the control
            // loop, no longer than the hold and no longer than the hub waits for the circuit.
            let path = format!("{CIRCUIT_PATH_PREFIX}{id}");
            let limit = crate::protocol::CIRCUIT_CLAIM_TIMEOUT;
            let dialed = tokio::select! {
                () = ended.cancelled() => return,
                () = request.replaced() => return,
                dialed = lease.slot_and_dial(&agent_circuit, limit, dialer.open(&path, &token)) => dialed,
            };
            // Without the permit, a newer request took this one's place at the last moment.
            if let Some((deliver, socket)) = dialed
                && let Some(permit) = request.take_permit()
            {
                // The hub keeps the hold too, and cannot tell what the bytes it forwards are.
                let Some(activity) = lease.activity(&agent_circuit) else {
                    return;
                };
                let _ = deliver.send(crate::lease::scope::Delivery {
                    socket: Box::new(WsByteStream::new(socket).reporting(activity)),
                    allow,
                    pool_ports,
                    permit: Some(permit),
                });
            }
        });
    }

    /// Dials circuit `id` and hands it to its hold as the socket of its screen. The hold serves it
    /// until it ends, and lifts the fingers afterwards; the control connection only dials.
    fn open_lease_screen(
        &self,
        id: String,
        lease: Arc<crate::lease::scope::Registry>,
        agent_circuit: String,
        options: crate::lease::screen::Options,
        ended: CancellationToken,
        circuits: &mut JoinSet<()>,
    ) {
        if !is_circuit_id(&id) {
            return;
        }
        let Some(screen) = lease.screen(&agent_circuit) else {
            return;
        };
        let Ok(permit) = self.circuits.clone().try_acquire_owned() else {
            return;
        };
        let dialer = self.dialer.clone();
        let token = self.token.clone();
        circuits.spawn(async move {
            let path = format!("{CIRCUIT_PATH_PREFIX}{id}");
            let dialed = async {
                // The hold's last socket may still be lifting its fingers.
                let place = screen.place().await?;
                let socket = dialer.open(&path, &token).await.ok()?;
                Some((place, socket))
            };
            let dialed = tokio::select! {
                () = ended.cancelled() => return,
                dialed = timeout(crate::protocol::CIRCUIT_CLAIM_TIMEOUT, dialed) => dialed,
            };
            if let Ok(Some((place, socket))) = dialed {
                let socket = WsByteStream::new(socket).reporting(screen.activity());
                lease.serve_screen(&agent_circuit, Box::new(socket), options, (place, permit));
            }
        });
    }
}

/// Whether a hub may name a circuit `id`, which becomes part of a path.
fn is_circuit_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

async fn answer_session_change(
    actions: &dyn HostActions,
    sessions: bool,
    change: HubMessage,
    outgoing: &mpsc::Sender<HostMessage>,
    session: &CancellationToken,
) {
    // Stop can be observed in the same select turn as a pending first poll.
    if session.is_cancelled() {
        return;
    }
    let (request, result) = match change {
        HubMessage::TransferSession {
            request,
            administrator,
            device,
            session,
            replacement,
        } if sessions && actions.supports_transfer() => {
            let transfer = actions.transfer_session(administrator, device, session, replacement);
            let result = timeout(ACTION_TIMEOUT, transfer)
                .await
                .unwrap_or_else(|_| Err("The Mac did not confirm the transfer in time.".into()));
            (request, result)
        }
        HubMessage::EndSession {
            request,
            member,
            device,
            target,
        } => {
            let result = if sessions {
                let end = match target {
                    Some(target) => actions.end_reported_session(&member, &device, target),
                    None => actions.end_session(&member, &device),
                };
                timeout(ACTION_TIMEOUT, end)
                    .await
                    .unwrap_or_else(|_| Err("The Mac did not end the session in time.".into()))
            } else {
                Err("This Mac does not keep one person per device.".into())
            };
            (request, result)
        }
        _ => return,
    };
    let _ = outgoing
        .send(HostMessage::SessionEndAnswer {
            request,
            ended: result.is_ok(),
            reason: result.err(),
        })
        .await;
}

async fn answer_preview(
    actions: &dyn HostActions,
    request: u64,
    device: Option<String>,
    outgoing: &mpsc::Sender<HostMessage>,
) {
    let jpeg = match device {
        Some(device) => timeout(ACTION_TIMEOUT, actions.screen_preview(&device))
            .await
            .ok()
            .flatten()
            .and_then(|still| crate::preview::encode(&still)),
        None => None,
    };
    let _ = outgoing
        .send(HostMessage::ScreenPreviewAnswer { request, jpeg })
        .await;
}

/// Dials circuit `id`, no longer than the hub keeps it claimable: a hub that takes the connection
/// and never answers must not hold one of the connector's circuits.
async fn dial_circuit(
    dialer: &Dialer,
    token: &str,
    id: &str,
) -> Option<WebSocketStream<crate::dial::HubStream>> {
    let path = format!("{CIRCUIT_PATH_PREFIX}{id}");
    timeout(
        crate::protocol::CIRCUIT_CLAIM_TIMEOUT,
        dialer.open(&path, token),
    )
    .await
    .ok()?
    .ok()
}

async fn splice(dialer: Dialer, token: String, page: SocketAddr, id: String) {
    let (socket, tcp) = tokio::join!(dial_circuit(&dialer, &token, &id), TcpStream::connect(page));
    let Some(socket) = socket else { return };
    let mut circuit = WsByteStream::new(socket);
    let Ok(mut tcp) = tcp else {
        circuit.close().await;
        return;
    };
    let _ = tcp.set_nodelay(true);
    let _ = tokio::io::copy_bidirectional_with_sizes(
        &mut circuit,
        &mut tcp,
        MAX_CIRCUIT_CHUNK,
        MAX_CIRCUIT_CHUNK,
    )
    .await;
    circuit.close().await;
}

/// What a device report tells the hub beyond the base protocol.
#[derive(Clone)]
struct Shares {
    /// Who holds each device: only to a hub that shows sessions.
    sessions: bool,
    /// Which device waits to start and how much runs: only to a hub that takes the fleet's
    /// admission.
    admission: bool,
    /// Reports a device whose lease files could not be deleted as unavailable.
    lease: Option<Arc<crate::lease::scope::Registry>>,
    /// Enrolled lab phones: only to a hub that lists the lab feature.
    lab: bool,
    /// Devices that came, went or changed, told as events.
    changes: Option<OfferedChanges>,
}

async fn report_runtimes(
    actions: Arc<dyn HostActions>,
    outgoing: mpsc::Sender<HostMessage>,
    refresh: Arc<Notify>,
) {
    let mut last = None;
    loop {
        let inventory = timeout(ACTION_TIMEOUT, actions.runtimes())
            .await
            .ok()
            .flatten()
            .map(RuntimeInventory::bounded);
        if inventory != last {
            last = inventory.clone();
            if outgoing
                .send(HostMessage::Runtimes { inventory })
                .await
                .is_err()
            {
                return;
            }
        }
        let _ = timeout(Duration::from_secs(60), refresh.notified()).await;
    }
}

/// Sends a worker's baselines after the welcome and when they change. What changed goes to the
/// events, which wait until the hub took them.
async fn report_baselines(
    actions: Arc<dyn HostActions>,
    outgoing: mpsc::Sender<HostMessage>,
    events: Arc<crate::outbox::EventOutbox>,
) {
    let mut last = None;
    loop {
        // A task of its own, which goes on when the connection ends: a reading notes what it told,
        // so the changes it found must reach the events.
        let reading = tokio::spawn({
            let (actions, events) = (actions.clone(), events.clone());
            async move {
                let (report, changes) = actions.baselines().await?;
                for event in changes {
                    events.push(event);
                }
                Some(report)
            }
        });
        if let Ok(Some(report)) = reading.await {
            let report = report.bounded();
            if last.as_ref() != Some(&report) {
                last = Some(report.clone());
                if outgoing
                    .send(HostMessage::Baselines { report })
                    .await
                    .is_err()
                {
                    return;
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(60)).await;
    }
}

/// How often a slot for either platform looks whether one of them is full.
const FULL_EVERY: Duration = Duration::from_secs(2);

/// Sends what the Mac could make after the welcome and when it changes, which it looks for each
/// minute and at each `refresh`. A reading that failed
/// leaves the last answer: the Mac checks again before it makes anything.
async fn report_catalog(
    actions: Arc<dyn HostActions>,
    outgoing: mpsc::Sender<HostMessage>,
    rules: crate::creation::Rules,
    refresh: Arc<Notify>,
) {
    // The one kind of any other slot has its place kept by whoever started the worker.
    let either = rules.ios() && rules.android();
    let mut last = None;
    let mut current: Option<crate::creation::Report> = None;
    let mut read: Option<Instant> = None;
    loop {
        if read.is_none_or(|at| at.elapsed() >= Duration::from_secs(60)) {
            if let Ok(Some(installed)) = timeout(INSTALLED_TIMEOUT, actions.installed()).await {
                let (offers, cut) = rules.offers(installed.offers);
                let kinds = installed.kinds.into_iter().filter(|_| either);
                current = Some(crate::creation::Report {
                    entries: offers.into_iter().map(|offer| offer.entry).collect(),
                    cut,
                    capabilities: installed.capabilities,
                    machine: actions.machine(),
                    kinds: kinds
                        .map(|(kind, capabilities)| {
                            let full = false;
                            (kind, KindReport { capabilities, full })
                        })
                        .collect(),
                    models: rules.loadable(installed.models),
                    systems: rules.os.clone(),
                });
            }
            read = Some(Instant::now());
        }
        for (kind, one) in current.iter_mut().flat_map(|report| &mut report.kinds) {
            one.full = actions.is_full(kind);
        }
        if let Some(report) = current.as_ref().filter(|now| last.as_ref() != Some(*now)) {
            last = Some(report.clone());
            let report = report.clone();
            if (outgoing.send(HostMessage::Catalog { report }).await).is_err() {
                return;
            }
        }
        let pause = if either {
            FULL_EVERY
        } else {
            Duration::from_secs(60)
        };
        // Somebody who asks for a look knows that something changed.
        if timeout(pause, refresh.notified()).await.is_ok() {
            read = None;
        }
    }
}

/// What the Mac offered before, and where changes of it are told.
type OfferedChanges = (
    Arc<std::sync::Mutex<crate::device_events::Offered>>,
    Arc<crate::outbox::EventOutbox>,
);

/// Sends the devices after the welcome and whenever they change, and says in `starting` whether
/// one of them is starting up.
async fn report_devices(
    actions: Arc<dyn HostActions>,
    outgoing: mpsc::Sender<HostMessage>,
    changed: Arc<Notify>,
    poll: Option<Duration>,
    shares: Shares,
    starting: watch::Sender<bool>,
    cancel: CancellationToken,
) {
    let mut last = None;
    loop {
        // When a change that has to last a moment before it is told is looked at again.
        let mut settles = None;
        if let Ok(mut devices) = timeout(ACTION_TIMEOUT, actions.devices()).await {
            devices = crate::protocol::bounded_inventory(devices, actions.single_use());
            devices.retain(|device| {
                device
                    .lab
                    .as_ref()
                    .is_none_or(|lab| shares.lab && crate::lab::valid_row(device, lab))
            });
            for device in &mut devices {
                if !shares.sessions {
                    device.session = None;
                }
                if !shares.admission {
                    device.start = None;
                }
                if let Some(lease) = &shares.lease {
                    lease.mark(device);
                }
            }
            if let Some((offered, events)) = &shares.changes {
                let mut offered = offered.lock().unwrap_or_else(|e| e.into_inner());
                let changed = offered.observe(&devices, Instant::now());
                settles = changed.again;
                for event in changed.events {
                    events.push(event);
                }
            }
            starting.send_if_modified(|current| {
                let now = devices.iter().any(|device| device.state == "booting");
                std::mem::replace(current, now) != now
            });
            let capacity = if shares.admission {
                timeout(ACTION_TIMEOUT, actions.capacity())
                    .await
                    .ok()
                    .flatten()
            } else {
                None
            };
            let worker = if actions.single_use() && devices.len() == 1 {
                actions
                    .worker_preparation()
                    .filter(|w| w.device == devices[0].id)
            } else {
                None
            };
            let report = (devices, capacity, worker);
            if last.as_ref() != Some(&report) {
                last = Some(report.clone());
                let (devices, capacity, worker) = report;
                if outgoing
                    .send(HostMessage::Devices {
                        devices,
                        capacity,
                        worker,
                    })
                    .await
                    .is_err()
                {
                    return;
                }
            }
        }
        let wait = async {
            let settle = settles.map(|at| at.saturating_duration_since(Instant::now()));
            match poll.into_iter().chain(settle).min() {
                Some(interval) => {
                    let _ = timeout(interval, changed.notified()).await;
                }
                None => changed.notified().await,
            }
        };
        tokio::select! {
            () = cancel.cancelled() => return,
            () = wait => {}
        }
    }
}

/// Sends the Mac's load every `interval`, the first one interval after the welcome. A device
/// counts as starting in a report when it was starting at any time since the last one.
async fn report_load(
    mut readings: Readings,
    interval: Duration,
    mut starting: watch::Receiver<bool>,
    outgoing: mpsc::Sender<HostMessage>,
    cancel: CancellationToken,
) {
    let mut ticker = tokio::time::interval(interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticker.reset();
    let mut started_since_report = *starting.borrow_and_update();
    let mut watching = true;
    loop {
        tokio::select! {
            () = cancel.cancelled() => return,
            changed = starting.changed(), if watching => {
                match changed {
                    Ok(()) => started_since_report |= *starting.borrow_and_update(),
                    Err(_) => watching = false,
                }
                continue;
            }
            _ = ticker.tick() => {}
        }
        let starting_device = started_since_report || *starting.borrow();
        started_since_report = false;
        if let Some(report) = readings.read(starting_device)
            && outgoing.send(HostMessage::Load(report)).await.is_err()
        {
            return;
        }
    }
}

/// Where the link's load reports come from: readings shared with the rest of the Mac, or a meter
/// of the link's own.
enum Readings {
    Shared(Arc<LoadWatch>),
    Own(LoadMeter),
}

impl Readings {
    fn read(&mut self, starting_device: bool) -> Option<crate::protocol::LoadReport> {
        match self {
            Self::Shared(watch) => {
                watch
                    .latest(LOAD_FRESH_FOR)
                    .map(|reading| crate::protocol::LoadReport {
                        starting_device,
                        ..reading.report
                    })
            }
            Self::Own(meter) => meter.read(starting_device),
        }
    }
}

/// One outstanding save report per connection. The outbox holds the events,
/// and this connection keeps the exact frame to retry with the same receipt.
struct SaveReceipts {
    enabled: bool,
    number: u64,
    pending: Option<(Instant, Message)>,
}

impl SaveReceipts {
    fn new(enabled: bool) -> Self {
        Self {
            enabled,
            number: 0,
            pending: None,
        }
    }

    async fn send(
        &mut self,
        sink: &mut (impl Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin),
        mut message: HostMessage,
        outbox: &crate::outbox::EventOutbox,
    ) -> Result<(), tokio_tungstenite::tungstenite::Error> {
        let HostMessage::Events {
            events, receipt, ..
        } = &mut message
        else {
            return send_control(sink, control_text(&message)).await;
        };
        let save = events.iter().any(crate::protocol::HostEvent::ends_save);
        if save && self.enabled {
            debug_assert!(self.pending.is_none());
            self.number += 1;
            *receipt = Some(self.number);
            let frame = control_text(&message);
            send_control(sink, frame.clone()).await?;
            self.pending = Some((Instant::now(), frame));
        } else {
            send_control(sink, control_text(&message)).await?;
            outbox.delivered(save);
        }
        Ok(())
    }

    fn confirm(&mut self, receipt: u64, outbox: &crate::outbox::EventOutbox) {
        if receipt == self.number && self.pending.take().is_some() {
            outbox.delivered(true);
        }
    }

    fn retry(&mut self) -> Option<Message> {
        let (sent, frame) = self.pending.as_mut()?;
        if sent.elapsed() < HEARTBEAT_TIMEOUT {
            return None;
        }
        *sent = Instant::now();
        Some(frame.clone())
    }
}

fn control_text(message: &HostMessage) -> Message {
    Message::text(serde_json::to_string(message).expect("messages serialize"))
}

async fn send_control(
    sink: &mut (impl Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin),
    frame: Message,
) -> Result<(), tokio_tungstenite::tungstenite::Error> {
    // A pending flush blocks the heartbeat loop. Abandon the connection on
    // timeout even if a prefix was written. Never repeat the message.
    tokio::select! {
        biased;
        _ = sleep(WRITE_TIMEOUT) => Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "The hub stopped reading control messages.",
        ).into()),
        result = sink.send(frame) => result,
    }
}

/// What the hub's welcome says.
struct Welcomed {
    host_id: String,
    host_name: String,
    features: Vec<String>,
    session_grace: Option<Duration>,
    admission: FleetAdmission,
}

/// Waits for the hub's welcome: the id and name it gives this Mac, the features it takes and the
/// fleet's grace period for sessions.
async fn welcome(socket: &mut WebSocketStream<HubStream>) -> Result<Welcomed, Ended> {
    loop {
        match socket.next().await {
            None => return Err(dropped("The hub closed the link.".into(), false)),
            Some(Err(error)) => {
                return Err(dropped(
                    format!("The link to the hub failed: {error}"),
                    false,
                ));
            }
            Some(Ok(Message::Close(frame))) => return Err(closed(frame)),
            Some(Ok(Message::Text(text))) => match serde_json::from_str::<HubMessage>(&text) {
                Ok(HubMessage::Welcome {
                    host_id,
                    host_name,
                    features,
                    session_grace_seconds,
                    load_limit_percent,
                    agent_devices,
                    ..
                }) => {
                    // A grace the Mac's own option could not take is clamped into its range.
                    let session_grace = session_grace_seconds.map(|seconds| {
                        Duration::from_secs(seconds)
                            .clamp(crate::sessions::MIN_GRACE, crate::sessions::MAX_GRACE)
                    });
                    // No limit given is the default; 0 turns it off; more than 100 can never be
                    // passed, which is off as well.
                    let load_limit_percent = match load_limit_percent
                        .unwrap_or(crate::protocol::DEFAULT_LOAD_LIMIT_PERCENT)
                    {
                        0 | 100.. => None,
                        percent => Some(percent),
                    };
                    let admission = FleetAdmission {
                        load_limit_percent,
                        agent_devices: agent_devices.map(|count| count.clamp(1, MAX_AGENT_DEVICES)),
                    };
                    return Ok(Welcomed {
                        host_id,
                        host_name,
                        features,
                        session_grace,
                        admission,
                    });
                }
                _ => {
                    return Err(dropped(
                        "The hub sent something other than a welcome.".into(),
                        false,
                    ));
                }
            },
            Some(Ok(_)) => {}
        }
    }
}

fn dropped(reason: String, welcomed: bool) -> Ended {
    Ended::Dropped { reason, welcomed }
}

/// How a close frame from the hub ends the session.
fn closed(frame: Option<CloseFrame>) -> Ended {
    let Some(frame) = frame else {
        return dropped("The hub closed the link.".into(), true);
    };
    let reason = frame.reason.to_string();
    let code = u16::from(frame.code);
    let reason_or = |fallback: &str| {
        if reason.is_empty() {
            fallback.to_owned()
        } else {
            reason.clone()
        }
    };
    match code {
        CLOSE_TOKEN_REVOKED => Ended::Rejected(reason_or("The hub no longer accepts this token.")),
        CLOSE_UNSUPPORTED_PROTOCOL => Ended::Rejected(reason_or(
            "The hub runs a version of Tether this Mac cannot talk to.",
        )),
        CLOSE_REPLACED => Ended::Rejected(reason_or(
            "Another connection with this Mac's token took its place on the hub.",
        )),
        CLOSE_PROTOCOL_ERROR => dropped(reason_or("The hub refused a message."), true),
        _ if frame.code == CloseCode::Away => dropped(reason_or("The hub is restarting."), true),
        _ => dropped(reason_or("The hub closed the link."), true),
    }
}

/// The wait before attempt `failures + 1`: half a second doubled per failure up to
/// [`MAX_RETRY_DELAY`], then jittered so that many Macs do not return to a restarted hub at once.
fn backoff(failures: u32) -> Duration {
    let exponent = failures.saturating_sub(1).min(16);
    let base = Duration::from_millis(500).saturating_mul(1 << exponent);
    jittered(base.min(MAX_RETRY_DELAY))
}

/// A random duration between half of `delay` and `delay`.
fn jittered(delay: Duration) -> Duration {
    let mut byte = [0u8; 2];
    let fraction =
        if ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut byte).is_ok() {
            f64::from(u16::from_le_bytes(byte)) / f64::from(u16::MAX)
        } else {
            1.0
        };
    delay.mul_f64(0.5 + fraction / 2.0)
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod save_receipt_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn wire_size_mac_control_writes_fit_the_entire_payload_and_mask() {
        use crate::protocol::MAX_MESSAGE_BYTES;
        use tokio_tungstenite::tungstenite::Error;

        let (client, server) = tokio::io::duplex(MAX_MESSAGE_BYTES + 64);
        let mut client = WebSocketStream::from_raw_socket(
            client,
            Role::Client,
            Some(control_socket_config(Role::Client)),
        )
        .await;
        let mut server = WebSocketStream::from_raw_socket(
            server,
            Role::Server,
            Some(control_socket_config(Role::Server)),
        )
        .await;
        let message = control_text(&HostMessage::Devices {
            devices: Vec::new(),
            capacity: None,
            worker: None,
        });
        let mut body = message.into_text().unwrap().to_string();
        body.extend(std::iter::repeat_n(' ', MAX_MESSAGE_BYTES - body.len()));
        assert!(
            send_control(&mut client, Message::text(body.clone()))
                .await
                .is_ok()
        );
        let received = server.next().await.unwrap().unwrap();
        assert_eq!(received.len(), MAX_MESSAGE_BYTES);
        assert!(matches!(
            serde_json::from_str(received.to_text().unwrap()),
            Ok(HostMessage::Devices { .. })
        ));
        body.push(' ');
        assert!(matches!(
            send_control(&mut client, Message::text(body)).await,
            Err(Error::WriteBufferFull(_))
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_control_writes_do_not_block_the_next_heartbeat() {
        use tokio_tungstenite::tungstenite::{Error, protocol::Role};
        for frame in [
            Message::text("report"),
            Message::Ping(Default::default()),
            Message::Close(None),
        ] {
            let (local, _stalled) = tokio::io::duplex(1);
            let mut socket = WebSocketStream::from_raw_socket(local, Role::Client, None).await;
            let started = Instant::now();
            let error = timeout(HEARTBEAT_INTERVAL, send_control(&mut socket, frame))
                .await
                .expect("the write must finish before the next heartbeat")
                .unwrap_err();
            assert!(matches!(error, Error::Io(ref e) if e.kind() == std::io::ErrorKind::TimedOut));
            assert_eq!(started.elapsed(), WRITE_TIMEOUT);
        }
    }

    #[test]
    fn backoff_grows_to_the_cap_with_jitter() {
        for failures in 1..40 {
            let delay = backoff(failures);
            assert!(delay <= MAX_RETRY_DELAY, "{delay:?}");
            assert!(delay >= Duration::from_millis(250));
        }
        assert!(backoff(30) >= MAX_RETRY_DELAY / 2);
        assert!(backoff(1) <= Duration::from_millis(500));
    }

    #[test]
    fn close_codes_map_to_outcomes() {
        let frame = |code: u16, reason: &str| {
            Some(CloseFrame {
                code: CloseCode::from(code),
                reason: reason.to_owned().into(),
            })
        };
        assert!(matches!(closed(frame(CLOSE_REPLACED, "x")), Ended::Rejected(r) if r == "x"));
        assert!(matches!(closed(None), Ended::Dropped { .. }));
    }

    struct Nothing;

    #[async_trait::async_trait]
    impl HostActions for Nothing {
        async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
            Err("no".into())
        }
        async fn devices(&self) -> Vec<DeviceSummary> {
            Vec::new()
        }
    }

    #[test]
    fn wakes_subscribers_only_when_the_state_changes() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            // A port nothing listens on: the first attempt fails at once.
            let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = closed.local_addr().unwrap().port();
            drop(closed);
            let config = ConnectorConfig::new(
                format!("http://127.0.0.1:{port}"),
                "token",
                "127.0.0.1:48632".parse().unwrap(),
            );
            let connector = Connector::start(config, Arc::new(Nothing)).unwrap();
            let mut updates = connector.subscribe();
            // The link starts out connecting. Saying so before the first attempt is no change,
            // so the next thing a subscriber hears is how that attempt ended.
            assert_eq!(*updates.borrow_and_update(), LinkStatus::Connecting);
            updates.changed().await.unwrap();
            let next = updates.borrow_and_update().clone();
            assert!(matches!(next, LinkStatus::Disconnected { .. }), "{next:?}");
            connector.stop().await;
            assert_eq!(*updates.borrow(), LinkStatus::Stopped);
        });
    }

    /// A reverse proxy's own error page while the hub restarts is a short outage, retried within a
    /// second; only an answer that asks for a sign-in waits the long rejected delay.
    #[test]
    fn a_proxy_error_page_retries_soon_and_a_sign_in_waits() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            for (answer, signs_in) in [
                (
                    "HTTP/1.1 502 Bad Gateway\r\nContent-Type: text/html\r\nContent-Length: 20\r\n\
                     Connection: close\r\n\r\n<h1>Bad Gateway</h1>",
                    false,
                ),
                (
                    "HTTP/1.1 302 Found\r\nLocation: /oauth2/sign_in?rd=%2F\r\n\
                     Content-Length: 0\r\nConnection: close\r\n\r\n",
                    true,
                ),
            ] {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let port = listener.local_addr().unwrap().port();
                let server = tokio::spawn(async move {
                    use tokio::io::{AsyncReadExt, AsyncWriteExt};
                    loop {
                        let (mut stream, _) = listener.accept().await.unwrap();
                        let mut request = [0u8; 4096];
                        let _ = stream.read(&mut request).await;
                        let _ = stream.write_all(answer.as_bytes()).await;
                    }
                });
                let config = ConnectorConfig::new(
                    format!("http://127.0.0.1:{port}"),
                    "token",
                    "127.0.0.1:48632".parse().unwrap(),
                );
                let connector = Connector::start(config, Arc::new(Nothing)).unwrap();
                let mut updates = connector.subscribe();
                updates.changed().await.unwrap();
                let next = updates.borrow_and_update().clone();
                match next {
                    LinkStatus::Disconnected { retry_in, .. } if !signs_in => {
                        assert!(retry_in <= Duration::from_secs(1), "{retry_in:?}");
                    }
                    LinkStatus::Rejected {
                        retry_in,
                        ref reason,
                    } if signs_in => {
                        assert!(retry_in >= REJECTED_RETRY_DELAY / 2, "{retry_in:?}");
                        assert!(reason.contains("sign-in"), "{reason}");
                    }
                    other => panic!("{other:?} for {answer}"),
                }
                connector.stop().await;
                server.abort();
            }
        });
    }

    /// A hub that takes a circuit's connection and never answers it holds none of the connector's
    /// circuits for longer than it keeps the circuit claimable.
    #[tokio::test(start_paused = true)]
    async fn a_circuit_the_hub_never_answers_is_given_up() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let dialer = Dialer::new(HubAddress::parse(&origin).unwrap()).unwrap();
        let limit = crate::protocol::CIRCUIT_CLAIM_TIMEOUT;
        let dialed = timeout(limit * 2, dial_circuit(&dialer, "token", "circuit")).await;
        assert!(dialed.expect("the dial ends at its limit").is_none());
    }

    #[test]
    fn refuses_a_page_address_off_this_mac() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let config = ConnectorConfig::new(
                "http://127.0.0.1:48640",
                "token",
                "192.0.2.4:48632".parse().unwrap(),
            );
            assert_eq!(
                Connector::start(config, Arc::new(Nothing)).err(),
                Some(ConfigError::PageNotLoopback)
            );
            let config = ConnectorConfig::new(
                "http://fleet.example.com",
                "token",
                "127.0.0.1:48632".parse().unwrap(),
            );
            assert_eq!(
                Connector::start(config, Arc::new(Nothing)).err(),
                Some(ConfigError::Address(AddressError::Insecure))
            );
        });
    }

    // MARK: Load reports, with hubs from before and after them

    /// A processor a quarter busy and memory 60% used.
    #[derive(Default)]
    struct Steady(std::sync::Mutex<u64>);

    impl LoadSource for Steady {
        fn counters(&self) -> Option<crate::load::Counters> {
            let mut readings = self.0.lock().unwrap();
            *readings += 1;
            Some(crate::load::Counters {
                busy_ticks: *readings * 25,
                total_ticks: *readings * 100,
                memory_used_bytes: 600,
                memory_total_bytes: 1000,
            })
        }
    }

    /// A Mac starting its one simulator.
    struct Booting;

    #[async_trait::async_trait]
    impl HostActions for Booting {
        fn reports_runtimes(&self) -> bool {
            true
        }

        async fn runtimes(&self) -> Option<RuntimeInventory> {
            Some(RuntimeInventory {
                available: vec!["iOS 27".into()],
                missing: vec![],
            })
        }

        async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
            Err("no".into())
        }
        async fn devices(&self) -> Vec<DeviceSummary> {
            vec![DeviceSummary {
                id: "00000000-0000-0000-0000-00000000A001".into(),
                name: "Test iPhone".into(),
                kind: "simulator".into(),
                platform: "iOS".into(),
                os_version: None,
                worker_image: None,
                service_tier: None,
                capabilities: Default::default(),
                state: "booting".into(),
                session: None,
                start: None,
                model: None,
                unavailable_reason: None,
                lab: None,
                tags: Vec::new(),
                traits: Default::default(),
            }]
        }
    }

    /// A hub on a loopback port that welcomes one Mac and passes on the type of every message
    /// it sends. With `features` empty it behaves as hubs from before load reports did: it
    /// lists no features, and closes the link on a message it does not know.
    async fn hub(features: &'static [&'static str]) -> (String, mpsc::UnboundedReceiver<String>) {
        slow_hub(features, Duration::ZERO).await
    }

    /// A hub that waits `pause` before reading each message after the hello.
    async fn slow_hub(
        features: &'static [&'static str],
        pause: Duration,
    ) -> (String, mpsc::UnboundedReceiver<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (seen, types) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let mut welcome = serde_json::json!({
                "type": "welcome",
                "protocol": PROTOCOL_VERSION,
                "host_id": "studio",
                "host_name": "Studio",
            });
            if !features.is_empty() {
                welcome["features"] = serde_json::json!(features);
            }
            let mut welcomed = false;
            loop {
                if welcomed && !pause.is_zero() {
                    tokio::time::sleep(pause).await;
                }
                let Some(Ok(message)) = socket.next().await else {
                    break;
                };
                let Message::Text(text) = message else {
                    continue;
                };
                let value: serde_json::Value = serde_json::from_str(&text).unwrap();
                let kind = value["type"].as_str().unwrap_or_default().to_owned();
                if kind == "hello" {
                    welcomed = true;
                    socket
                        .send(Message::text(welcome.to_string()))
                        .await
                        .unwrap();
                }
                let known = ["hello", "devices", "pairing_code", "pairing_failed"];
                let old = features.is_empty();
                let _ = seen.send(kind.clone());
                if old && !known.contains(&kind.as_str()) {
                    let _ = socket
                        .send(Message::Close(Some(CloseFrame {
                            code: CloseCode::from(CLOSE_PROTOCOL_ERROR),
                            reason: "Unreadable message.".into(),
                        })))
                        .await;
                    return;
                }
            }
        });
        (format!("http://{address}"), types)
    }

    fn reporting(hub: String) -> ConnectorConfig {
        let mut config = ConnectorConfig::new(hub, "token", "127.0.0.1:48632".parse().unwrap());
        config.load_source = Some(Arc::new(Steady::default()));
        config.load_interval = Duration::from_millis(20);
        config
    }

    async fn connected(connector: &Connector) {
        let mut updates = connector.subscribe();
        timeout(
            Duration::from_secs(10),
            updates.wait_for(|status| matches!(status, LinkStatus::Connected { .. })),
        )
        .await
        .expect("connected in time")
        .unwrap();
    }

    #[test]
    fn sends_no_load_to_a_hub_from_before_load_reports() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (hub, mut types) = hub(&[]).await;
            let connector = Connector::start(reporting(hub), Arc::new(Booting)).unwrap();
            connected(&connector).await;
            // Twenty load intervals: a load report would have come, and the hub closed.
            sleep(Duration::from_millis(400)).await;
            assert!(
                matches!(connector.status(), LinkStatus::Connected { .. }),
                "{:?}",
                connector.status()
            );
            let mut sent = Vec::new();
            while let Ok(kind) = types.try_recv() {
                sent.push(kind);
            }
            assert_eq!(sent, ["hello", "devices"]);
            connector.stop().await;
        });
    }

    #[test]
    fn reports_load_to_a_hub_that_takes_it() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (hub, mut types) = hub(&[FEATURE_LOAD]).await;
            let connector = Connector::start(reporting(hub), Arc::new(Booting)).unwrap();
            connected(&connector).await;
            let mut loads = 0;
            while loads < 3 {
                let kind = timeout(Duration::from_secs(5), types.recv())
                    .await
                    .expect("load in time")
                    .unwrap();
                loads += usize::from(kind == "load");
            }
            connector.stop().await;
        });
    }

    fn reporting_events(hub: String) -> ConnectorConfig {
        let mut config = ConnectorConfig::new(hub, "token", "127.0.0.1:48632".parse().unwrap());
        config.reports_events = true;
        config
    }

    fn warmed() -> crate::protocol::HostEvent {
        crate::protocol::HostEvent {
            event: crate::protocol::HostEventKind::Warmed,
            at: 1_700_000_000,
            device: Some("00000000-0000-0000-0000-00000000A001".into()),
            reason: None,
            count: None,
            more: None,
        }
    }

    #[test]
    fn sends_no_events_to_a_hub_from_before_event_reports() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (hub, mut types) = hub(&[]).await;
            let connector = Connector::start(reporting_events(hub), Arc::new(Booting)).unwrap();
            connector.report_event(warmed());
            connected(&connector).await;
            connector.report_event(warmed());
            sleep(Duration::from_millis(400)).await;
            assert!(
                matches!(connector.status(), LinkStatus::Connected { .. }),
                "{:?}",
                connector.status()
            );
            let mut sent = Vec::new();
            while let Ok(kind) = types.try_recv() {
                sent.push(kind);
            }
            assert_eq!(sent, ["hello", "devices"]);
            connector.stop().await;
        });
    }

    #[test]
    fn reports_events_kept_while_offline_to_a_hub_that_takes_them() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (hub, mut types) = hub(&[crate::protocol::FEATURE_EVENTS]).await;
            let connector = Connector::start(reporting_events(hub), Arc::new(Booting)).unwrap();
            // Reported before the link is up: kept and sent once it is.
            connector.report_event(warmed());
            connected(&connector).await;
            loop {
                let kind = timeout(Duration::from_secs(5), types.recv())
                    .await
                    .expect("events in time")
                    .unwrap();
                if kind == "events" {
                    break;
                }
            }
            connector.stop().await;
        });
    }

    #[test]
    fn updates_are_reported_only_to_a_hub_that_takes_them() {
        use crate::protocol::FEATURE_UPDATES;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            for features in [&[][..], &[FEATURE_UPDATES]] {
                let folder = tempfile::tempdir().unwrap();
                let (hub, mut types) = hub(features).await;
                let mut config = reporting_events(hub);
                config.updates = Some(crate::updates::UpdateOptions {
                    allowed: false,
                    folder: tether_update::state::Folder::at(folder.path().join("Update")),
                    own: folder.path().join("bin/tether-daemon"),
                    program: folder.path().join("bin/tether"),
                    supervisor: None,
                });
                let connector = Connector::start(config, Arc::new(Booting)).unwrap();
                connected(&connector).await;
                if features.is_empty() {
                    sleep(Duration::from_millis(400)).await;
                    assert!(matches!(connector.status(), LinkStatus::Connected { .. }));
                    while let Ok(kind) = types.try_recv() {
                        assert_ne!(kind, "updates");
                    }
                } else {
                    let reported = async {
                        while let Some(kind) = types.recv().await {
                            if kind == "updates" {
                                return;
                            }
                        }
                        panic!("the link ended");
                    };
                    timeout(Duration::from_secs(60), reported)
                        .await
                        .expect("a report in time");
                }
                connector.stop().await;
            }
        });
    }

    /// A disposable worker that has no device yet and could make one.
    struct Empty;

    #[async_trait::async_trait]
    impl HostActions for Empty {
        async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
            Err("no".into())
        }
        async fn devices(&self) -> Vec<DeviceSummary> {
            Vec::new()
        }
        fn allows_agents(&self) -> bool {
            true
        }
        fn agents_only(&self) -> bool {
            true
        }
        fn single_use(&self) -> bool {
            true
        }
        async fn installed(&self) -> Option<crate::creation::Installed> {
            let phone = |model: &str| crate::creation::Offer {
                entry: crate::creation::Entry {
                    platform: "iOS".into(),
                    model_key: format!("apple/{model}"),
                    name: format!("Test {model}"),
                    form: Some("phone".into()),
                    os_version: "26.0".into(),
                    abi: None,
                    image: "com.apple.CoreSimulator.SimRuntime.iOS-26-0".into(),
                },
                template: "type".into(),
                runtime: "runtime".into(),
            };
            Some(crate::creation::Installed {
                offers: vec![phone("iphone-17"), phone("iphone-16")],
                ..Default::default()
            })
        }
    }

    #[test]
    fn what_a_worker_could_make_is_told_only_to_a_hub_that_can_ask_for_it() {
        use crate::protocol::FEATURE_CREATE_DEVICE;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let rules = r#"{"platform":"ios","models":["apple/iphone-17*"],"os":["*"]}"#;
            for (features, allowed) in [
                (&[][..], true),
                (&[FEATURE_CREATE_DEVICE], false),
                (&[FEATURE_CREATE_DEVICE], true),
            ] {
                let (hub, mut types) = hub(features).await;
                let mut config = reporting_events(hub);
                config.sessions = true;
                if allowed {
                    config.creation = Some(crate::creation::Rules::parse(rules).unwrap());
                }
                let connector = Connector::start(config, Arc::new(Empty)).unwrap();
                connected(&connector).await;
                if features.is_empty() || !allowed {
                    sleep(Duration::from_millis(400)).await;
                    assert!(matches!(connector.status(), LinkStatus::Connected { .. }));
                    while let Ok(kind) = types.try_recv() {
                        assert_ne!(kind, "catalog");
                    }
                } else {
                    let reported = async {
                        while let Some(kind) = types.recv().await {
                            if kind == "catalog" {
                                return;
                            }
                        }
                        panic!("the link ended");
                    };
                    timeout(Duration::from_secs(60), reported)
                        .await
                        .expect("a catalog in time");
                }
                connector.stop().await;
            }
        });
    }

    /// A slot for either platform on a Mac whose last place for an emulator is taken or not.
    #[derive(Default)]
    struct Either(std::sync::atomic::AtomicBool);

    #[async_trait::async_trait]
    impl HostActions for Either {
        async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
            Err("no".into())
        }
        async fn devices(&self) -> Vec<DeviceSummary> {
            Vec::new()
        }
        async fn installed(&self) -> Option<crate::creation::Installed> {
            let kinds = ["simulator", "emulator"].map(|kind| (kind.into(), Default::default()));
            Some(crate::creation::Installed {
                kinds: kinds.into(),
                ..Default::default()
            })
        }
        fn is_full(&self, kind: &str) -> bool {
            kind == "emulator" && self.0.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_slot_for_either_platform_says_soon_when_one_of_them_is_full() {
        let mac = Arc::new(Either::default());
        let (outgoing, mut told) = mpsc::channel(4);
        let rules = |platform: &str| {
            let text = format!(r#"{{"platform":"{platform}","models":["*"],"os":["*"]}}"#);
            crate::creation::Rules::parse(&text).unwrap()
        };
        let reports = AbortOnDrop(tokio::spawn(report_catalog(
            mac.clone(),
            outgoing.clone(),
            rules("any"),
            Arc::default(),
        )));
        let mut next = async || match timeout(Duration::from_secs(20), told.recv()).await {
            Ok(Some(HostMessage::Catalog { report })) => report,
            other => panic!("{other:?}"),
        };
        let first = next().await;
        assert_eq!(first.kinds.len(), 2);
        assert!(!first.is_full("emulator"));
        mac.0.store(true, std::sync::atomic::Ordering::SeqCst);
        let full = next().await;
        assert!(full.is_full("emulator") && !full.is_full("simulator"));
        mac.0.store(false, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(next().await, first);
        drop(reports);
        // A slot for one platform has its place, and says nothing of kinds.
        let _reports = AbortOnDrop(tokio::spawn(report_catalog(
            mac,
            outgoing,
            rules("ios"),
            Arc::default(),
        )));
        assert!(next().await.kinds.is_empty());
    }

    /// A link that stops sends what it already queued, such as a retiring worker's last
    /// events, before it closes.
    #[test]
    fn a_stopping_link_sends_its_queued_events_before_it_closes() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (hub, mut types) = hub(&[crate::protocol::FEATURE_EVENTS]).await;
            let connector = Connector::start(reporting_events(hub), Arc::new(Booting)).unwrap();
            connected(&connector).await;
            let outbox = connector.event_outbox();
            connector.report_event(warmed());
            // Taken for the link, then stopped at once.
            while !outbox.is_empty() {
                tokio::task::yield_now().await;
            }
            connector.stop().await;
            let mut sent = Vec::new();
            while let Ok(Some(kind)) = timeout(Duration::from_secs(2), types.recv()).await {
                sent.push(kind);
            }
            assert!(sent.iter().any(|kind| kind == "events"), "{sent:?}");
        });
    }

    #[test]
    fn events_flushed_before_a_stop_reach_a_hub_that_reads_slowly() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (hub, mut types) = slow_hub(
                &[crate::protocol::FEATURE_EVENTS],
                Duration::from_millis(200),
            )
            .await;
            let connector = Connector::start(reporting_events(hub), Arc::new(Booting)).unwrap();
            connected(&connector).await;
            // What a worker does at its end: report, wait until the report was written, stop.
            let outbox = connector.event_outbox();
            connector.report_event(warmed());
            assert!(outbox.drained(Duration::from_secs(5)).await);
            connector.stop().await;
            let mut sent = Vec::new();
            while let Ok(Some(kind)) = timeout(Duration::from_secs(3), types.recv()).await {
                sent.push(kind);
            }
            assert!(sent.iter().any(|kind| kind == "events"), "{sent:?}");
        });
    }

    #[test]
    fn a_load_report_says_a_device_was_starting() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (outgoing, mut queue) = mpsc::channel(4);
            let (starting_tx, starting) = watch::channel(false);
            let cancel = CancellationToken::new();
            let task = tokio::spawn(report_load(
                Readings::Own(LoadMeter::new(Arc::new(Steady::default()))),
                Duration::from_millis(20),
                starting,
                outgoing,
                cancel.clone(),
            ));
            let next = async |queue: &mut mpsc::Receiver<HostMessage>| match queue.recv().await {
                Some(HostMessage::Load(report)) => report,
                other => panic!("{other:?}"),
            };
            let first = next(&mut queue).await;
            assert_eq!((first.cpu_percent, first.memory_percent), (25.0, 60.0));
            assert!(!first.starting_device);
            // A device that starts and is up again before the next report still counts.
            starting_tx.send_replace(true);
            tokio::task::yield_now().await;
            starting_tx.send_replace(false);
            assert!(next(&mut queue).await.starting_device);
            assert!(!next(&mut queue).await.starting_device);
            cancel.cancel();
            task.await.unwrap();
        });
    }

    // MARK: Sessions, with Macs and hubs from before and after them

    /// A Mac with one device held by a member, recording what the hub asked of it.
    #[derive(Default)]
    struct Holding {
        negotiated: std::sync::Mutex<Vec<bool>>,
        confirmations: std::sync::Mutex<Vec<Vec<crate::protocol::ConfirmedSession>>>,
        pairings: std::sync::Mutex<Vec<Option<MemberRef>>>,
        graces: std::sync::Mutex<Vec<Duration>>,
        member_lists: std::sync::Mutex<Vec<Vec<String>>>,
        at_pairing: std::sync::Mutex<Vec<Vec<String>>>,
        admissions: std::sync::Mutex<Vec<FleetAdmission>>,
    }

    #[async_trait::async_trait]
    impl HostActions for Holding {
        fn supports_confirmation(&self) -> bool {
            true
        }

        async fn roster(&self, members: Vec<String>, admins: Vec<String>, confirm: bool) {
            self.members(members, admins).await;
            self.negotiated.lock().unwrap().push(confirm);
        }

        async fn confirmed_sessions(&self, sessions: Vec<crate::protocol::ConfirmedSession>) {
            assert_eq!(*self.negotiated.lock().unwrap(), [true]);
            self.confirmations.lock().unwrap().push(sessions);
        }

        async fn start_pairing(
            &self,
            _: &str,
            member: Option<MemberRef>,
        ) -> Result<String, String> {
            *self.at_pairing.lock().unwrap() = self.member_lists.lock().unwrap().clone();
            self.pairings.lock().unwrap().push(member);
            Ok("123456".into())
        }
        async fn devices(&self) -> Vec<DeviceSummary> {
            vec![DeviceSummary {
                id: "00000000-0000-0000-0000-00000000A001".into(),
                name: "Test iPhone".into(),
                kind: "simulator".into(),
                platform: "iOS".into(),
                os_version: None,
                worker_image: None,
                service_tier: None,
                capabilities: Default::default(),
                state: "booted".into(),
                session: Some(crate::protocol::SessionSummary {
                    installation: None,
                    installation_event: None,
                    id: None,
                    state: crate::protocol::SESSION_HELD.into(),
                    holder: crate::protocol::HOLDER_MEMBER.into(),
                    member: Some(MemberRef {
                        id: "member-1".into(),
                        name: "Test team".into(),
                    }),
                    since: 1_800_000_000,
                    until: None,
                }),
                start: Some(crate::protocol::StartSummary {
                    reason: crate::protocol::START_AFTER_ANOTHER.into(),
                    until: 1_800_000_060,
                }),
                model: None,
                unavailable_reason: None,
                lab: None,
                tags: Vec::new(),
                traits: Default::default(),
            }]
        }
        async fn session_grace(&self, grace: Duration) {
            self.graces.lock().unwrap().push(grace);
        }
        async fn members(&self, members: Vec<String>, administrators: Vec<String>) {
            assert!(administrators.is_empty());
            // Model a suspended host actor while the next hub frame arrives.
            tokio::time::sleep(Duration::from_millis(50)).await;
            self.member_lists.lock().unwrap().push(members);
        }
        async fn admission(&self, settings: FleetAdmission) {
            self.admissions.lock().unwrap().push(settings);
        }
        async fn end_session(&self, member: &str, device: &str) -> Result<(), String> {
            if member == "member-1" && device == "00000000-0000-0000-0000-00000000A001" {
                Ok(())
            } else {
                Err("That session is not yours to end.".into())
            }
        }
    }

    /// A hub that welcomes one Mac with `welcome` and then sends `then`, passing on every message
    /// the Mac sends. A hub from before sessions sends no member with a pairing request and no
    /// member list; it also ignores the hello's features, as serde does with unknown fields.
    async fn scripted_hub(
        welcome: serde_json::Value,
        then: Vec<serde_json::Value>,
    ) -> (String, mpsc::UnboundedReceiver<serde_json::Value>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (seen, messages) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            while let Some(Ok(message)) = socket.next().await {
                let Message::Text(text) = message else {
                    continue;
                };
                let value: serde_json::Value = serde_json::from_str(&text).unwrap();
                if value["type"] == "hello" {
                    let mut welcome = welcome.clone();
                    welcome["type"] = "welcome".into();
                    welcome["protocol"] = PROTOCOL_VERSION.into();
                    welcome["host_id"] = "studio".into();
                    welcome["host_name"] = "Studio".into();
                    socket
                        .send(Message::text(welcome.to_string()))
                        .await
                        .unwrap();
                    for message in &then {
                        socket
                            .send(Message::text(message.to_string()))
                            .await
                            .unwrap();
                    }
                }
                let _ = seen.send(value);
            }
        });
        (format!("http://{address}"), messages)
    }

    /// Runs a Mac that does (`sessions`) or does not keep sessions against a scripted hub until
    /// it has answered the pairing request the hub sends, and returns what the Mac sent and
    /// what the hub asked of it.
    fn link_with(
        sessions: bool,
        welcome: serde_json::Value,
        then: Vec<serde_json::Value>,
    ) -> (Vec<serde_json::Value>, Arc<Holding>) {
        link_until(sessions, welcome, then, &["pairing_code"])
    }

    /// As [`link_with`], until the Mac has sent a message of every type in `until`.
    fn link_until(
        sessions: bool,
        welcome: serde_json::Value,
        then: Vec<serde_json::Value>,
        until: &[&str],
    ) -> (Vec<serde_json::Value>, Arc<Holding>) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (hub, mut messages) = scripted_hub(welcome, then).await;
            let mut config = ConnectorConfig::new(hub, "token", "127.0.0.1:48632".parse().unwrap());
            config.load_source = None;
            config.sessions = sessions;
            let actions = Arc::new(Holding::default());
            let connector = Connector::start(config, actions.clone()).unwrap();
            let mut sent = Vec::new();
            loop {
                let message = timeout(Duration::from_secs(10), messages.recv())
                    .await
                    .expect("the Mac answered in time")
                    .unwrap();
                sent.push(message);
                // A type named twice in `until` waits for two messages of it.
                let done = until.iter().all(|kind| {
                    let wanted = until.iter().filter(|other| *other == kind).count();
                    sent.iter()
                        .filter(|message| message["type"] == *kind)
                        .count()
                        >= wanted
                });
                if done {
                    break;
                }
            }
            connector.stop().await;
            (sent, actions)
        })
    }

    fn pairing_request(member: bool) -> serde_json::Value {
        let mut request = serde_json::json!({
            "type": "start_pairing", "request": 1, "requester": "Test team (Chrome on Mac)",
        });
        if member {
            request["member"] = serde_json::json!({ "id": "member-1", "name": "Test team" });
        }
        request
    }

    #[tokio::test]
    async fn the_hello_names_only_what_a_mac_refuses() {
        use crate::system::HostSystem;
        for (tiers, watching, system, named) in [
            ("all", true, HostSystem::Mac, vec![]),
            (
                "stock",
                false,
                HostSystem::Mac,
                vec!["no_lean_tier", "no_slim_tier", "watching_off"],
            ),
            // Another machine than a Mac says so, whatever it refuses.
            ("all", true, HostSystem::LinuxX86, vec!["host_linux_x86_64"]),
        ] {
            let (hub, mut messages) = scripted_hub(serde_json::json!({}), vec![]).await;
            let mut config = ConnectorConfig::new(hub, "token", "127.0.0.1:48632".parse().unwrap());
            config.load_source = None;
            config.tiers = crate::mac::Tiers::parse(tiers, "--service-tiers").unwrap();
            config.watching = watching;
            config.system = system;
            let connector = Connector::start(config, Arc::new(Holding::default())).unwrap();
            let hello = timeout(Duration::from_secs(10), messages.recv())
                .await
                .unwrap()
                .unwrap();
            let said: Vec<&str> = hello["features"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|name| name.as_str())
                .filter(|name| {
                    name.starts_with("no_") || name.starts_with("host_") || *name == "watching_off"
                })
                .collect();
            assert_eq!(said, named);
            connector.stop().await;
        }
    }

    #[tokio::test]
    async fn only_a_mac_that_asks_hears_which_devices_nobody_wants() {
        struct Asking(bool, std::sync::Mutex<Vec<Vec<String>>>);

        #[async_trait::async_trait]
        impl HostActions for Asking {
            fn asks_about_unwanted_devices(&self) -> bool {
                self.0
            }
            async fn unwanted_devices(&self, devices: Vec<String>) {
                self.1.lock().unwrap().push(devices);
            }
            async fn devices(&self) -> Vec<DeviceSummary> {
                vec![]
            }
            async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
                Ok("123456".into())
            }
        }

        for asks in [true, false] {
            let (hub, mut messages) = scripted_hub(
                serde_json::json!({"features":["sessions"]}),
                vec![
                    serde_json::json!({"type":"unwanted_devices","devices":["phone"]}),
                    serde_json::json!({"type":"unwanted_devices","devices":vec!["x"; MAX_DEVICES + 1]}),
                    serde_json::json!({"type":"unwanted_devices","devices":[]}),
                    pairing_request(true),
                ],
            )
            .await;
            let mut config = ConnectorConfig::new(hub, "token", "127.0.0.1:48632".parse().unwrap());
            config.load_source = None;
            config.sessions = true;
            let actions = Arc::new(Asking(asks, Default::default()));
            let _connector = Connector::start(config, actions.clone()).unwrap();
            let hello = timeout(Duration::from_secs(5), async {
                let hello = messages.recv().await.unwrap();
                while messages.recv().await.unwrap()["type"] != "pairing_code" {}
                hello
            })
            .await
            .unwrap();
            let listed = hello["features"].as_array().unwrap();
            let feature = crate::protocol::FEATURE_UNWANTED_DEVICES;
            assert_eq!(listed.iter().any(|name| name == feature), asks);
            let heard = actions.1.lock().unwrap();
            // A list no hub would send is not taken.
            let expected: &[&[&str]] = if asks { &[&["phone"], &[]] } else { &[] };
            assert_eq!(*heard, expected);
        }
    }

    #[tokio::test]
    async fn the_mac_ignores_unnegotiated_and_repeated_rescans() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        #[derive(Default)]
        struct Scanner(AtomicUsize);

        #[async_trait::async_trait]
        impl HostActions for Scanner {
            fn supports_rescan(&self) -> bool {
                true
            }
            async fn rescan(&self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
            async fn devices(&self) -> Vec<DeviceSummary> {
                vec![]
            }
            async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
                Ok("123456".into())
            }
        }

        for (features, count) in [(vec![], 0), (vec!["rescan"], 1)] {
            let mut requests = vec![serde_json::json!({"type":"rescan"}); 3];
            requests.push(pairing_request(false));
            let (hub, mut messages) =
                scripted_hub(serde_json::json!({"features":features}), requests).await;
            let mut config = ConnectorConfig::new(hub, "token", "127.0.0.1:48632".parse().unwrap());
            config.load_source = None;
            let actions = Arc::new(Scanner::default());
            let connector = Connector::start(config, actions.clone()).unwrap();
            timeout(Duration::from_secs(5), async {
                while messages.recv().await.unwrap()["type"] != "pairing_code" {}
            })
            .await
            .unwrap();
            assert_eq!(actions.0.load(Ordering::SeqCst), count);
            connector.stop().await;
        }
    }

    #[test]
    fn a_mac_with_sessions_and_a_hub_with_sessions_share_them() {
        let (sent, actions) = link_with(
            true,
            serde_json::json!({ "features": ["sessions"], "session_grace_seconds": 120 }),
            vec![
                serde_json::json!({ "type": "members", "members": ["member-1"] }),
                pairing_request(true),
            ],
        );
        assert_eq!(
            sent[0]["features"],
            serde_json::json!([
                "confirm_sessions_v1",
                "sessions",
                "admission",
                "end_session"
            ])
        );
        let devices = sent.iter().find(|m| m["type"] == "devices").unwrap();
        assert_eq!(devices["devices"][0]["session"]["holder"], "member");
        assert_eq!(*actions.graces.lock().unwrap(), [Duration::from_secs(120)]);
        assert_eq!(*actions.member_lists.lock().unwrap(), [vec!["member-1"]]);
        assert_eq!(
            *actions.pairings.lock().unwrap(),
            [Some(MemberRef {
                id: "member-1".into(),
                name: "Test team".into()
            })]
        );
    }

    #[test]
    fn a_mac_with_sessions_keeps_them_from_a_hub_without() {
        // A hub from before sessions: no features, no grace, no member in the pairing request.
        let (sent, actions) = link_with(true, serde_json::json!({}), vec![pairing_request(false)]);
        let devices = sent.iter().find(|m| m["type"] == "devices").unwrap();
        assert!(devices["devices"][0].get("session").is_none(), "{devices}");
        assert!(actions.graces.lock().unwrap().is_empty());
        // Given no member, the connector passes none on, and the Mac refuses the pairing.
        assert_eq!(*actions.pairings.lock().unwrap(), [None]);
    }

    #[test]
    fn confirmation_requires_mutual_support_and_follows_the_roster() {
        for (features, confirm) in [
            (vec!["sessions"], false),
            (vec!["confirm_sessions_v1"], false),
            (vec!["sessions", "confirm_sessions_v1"], true),
        ] {
            let (_, host) = link_with(
                true,
                serde_json::json!({"features":features}),
                vec![
                    serde_json::json!({"type":"members","members":["qa"]}),
                    serde_json::json!({"type":"confirmed_sessions","sessions":[{"device":"phone","member":"qa","session":"original"}]}),
                    serde_json::json!({"type":"confirmed_sessions","sessions":[]}),
                    pairing_request(true),
                ],
            );
            assert_eq!(*host.negotiated.lock().unwrap(), [confirm]);
            let observed = host.confirmations.lock().unwrap();
            if confirm {
                assert_eq!(
                    *observed,
                    [
                        vec![crate::protocol::ConfirmedSession {
                            device: "phone".into(),
                            member: "qa".into(),
                            session: "original".into()
                        }],
                        vec![]
                    ]
                );
            } else {
                assert!(observed.is_empty());
            }
        }
    }

    #[test]
    fn pairing_waits_for_all_preceding_membership_changes() {
        let (_, actions) = link_with(
            true,
            serde_json::json!({ "features": ["sessions"] }),
            vec![
                serde_json::json!({ "type": "members", "members": ["removed"] }),
                serde_json::json!({ "type": "members", "members": ["member-1"] }),
                pairing_request(true),
            ],
        );
        assert_eq!(
            *actions.at_pairing.lock().unwrap(),
            [vec!["removed"], vec!["member-1"]]
        );
    }

    #[test]
    fn a_mac_without_sessions_ignores_what_a_hub_with_them_sends() {
        let (sent, actions) = link_with(
            false,
            serde_json::json!({ "features": ["load", "sessions"], "session_grace_seconds": 120 }),
            vec![
                serde_json::json!({ "type": "members", "members": [] }),
                pairing_request(true),
            ],
        );
        assert!(sent[0].get("features").is_none(), "{}", sent[0]);
        let devices = sent.iter().find(|m| m["type"] == "devices").unwrap();
        assert!(devices["devices"][0].get("session").is_none());
        assert!(actions.graces.lock().unwrap().is_empty());
        assert!(actions.member_lists.lock().unwrap().is_empty());
        // The pairing works; what the Mac does with the member is its own business.
        assert_eq!(sent.last().unwrap()["code"], "123456");
    }

    // MARK: Admission and ending sessions, with Macs and hubs from before and after them

    /// Which devices a Mac was asked to picture, and what it answers.
    struct Picturing {
        offered: bool,
        agents_only: bool,
        still: Option<Vec<u8>>,
        asked: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl HostActions for Picturing {
        fn agents_only(&self) -> bool {
            self.agents_only
        }
        fn supports_screen_previews(&self) -> bool {
            self.offered
        }
        async fn screen_preview(&self, device: &str) -> Option<Vec<u8>> {
            self.asked.lock().unwrap().push(device.to_owned());
            if device == "slow" {
                std::future::pending::<()>().await;
            }
            self.still.clone()
        }
        async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
            Ok("123456".into())
        }
        async fn devices(&self) -> Vec<DeviceSummary> {
            Vec::new()
        }
    }

    #[tokio::test]
    async fn stills_are_taken_only_when_offered_bounded_and_no_reason_is_given() {
        let small = crate::preview::sample(147, 320, 0);
        let run = async |offered, agents_only, still: Vec<u8>, devices: &[&str]| {
            let requests = devices
                .iter()
                .enumerate()
                .map(|(number, device)| {
                    serde_json::json!({"type":"screen_preview","request":number,"device":device})
                })
                .chain([pairing_request(false)])
                .collect();
            let (hub, mut messages) =
                scripted_hub(serde_json::json!({"features":["sessions"]}), requests).await;
            let mut config = ConnectorConfig::new(hub, "token", "127.0.0.1:48632".parse().unwrap());
            config.load_source = None;
            config.sessions = true;
            let actions = Arc::new(Picturing {
                offered,
                agents_only,
                still: Some(still),
                asked: Default::default(),
            });
            let connector = Connector::start(config, actions.clone()).unwrap();
            let mut hello = Default::default();
            let mut answers = Vec::new();
            let mut paired = false;
            let expected = if offered && !agents_only {
                devices.iter().filter(|device| **device != "slow").count()
            } else {
                0
            };
            while !paired || answers.len() < expected {
                let message = timeout(Duration::from_secs(5), messages.recv())
                    .await
                    .expect("the Mac answers in time")
                    .unwrap();
                match message["type"].as_str().unwrap() {
                    "hello" => hello = message["features"].clone(),
                    "screen_preview_answer" => answers.push(message),
                    "pairing_code" => paired = true,
                    _ => {}
                }
            }
            connector.stop().await;
            let asked = actions.asked.lock().unwrap().clone();
            (hello.to_string(), answers, asked)
        };

        let (hello, answers, asked) = run(true, false, small.clone(), &["phone"]).await;
        assert!(hello.contains(FEATURE_SCREEN_PREVIEWS));
        assert_eq!(asked, ["phone"]);
        let jpeg = answers[0]["jpeg"].as_str().unwrap();
        assert_eq!(crate::preview::decode(jpeg), Some(small.clone()));

        // What is no small JPEG is not sent, and the hub hears only that there is no still.
        let (_, answers, _) = run(true, false, b"a path or an error".to_vec(), &["phone"]).await;
        assert!(answers[0].get("jpeg").is_none(), "{}", answers[0]);

        for (offered, agents_only) in [(false, false), (true, true)] {
            let (hello, answers, asked) =
                run(offered, agents_only, small.clone(), &["phone"]).await;
            assert!(!hello.contains(FEATURE_SCREEN_PREVIEWS));
            assert!(answers.is_empty() && asked.is_empty());
        }

        // Four at once: the fifth hears at once that there is none.
        let (_, answers, asked) = run(
            true,
            false,
            small,
            &["slow", "slow", "slow", "slow", "phone"],
        )
        .await;
        assert_eq!(asked, ["slow"; crate::preview::AT_ONCE]);
        assert_eq!(answers[0]["request"], 4);
        assert!(answers[0].get("jpeg").is_none());
    }

    fn end_session(request: u64, member: &str) -> serde_json::Value {
        serde_json::json!({
            "type": "end_session", "request": request, "member": member,
            "device": "00000000-0000-0000-0000-00000000A001",
        })
    }

    #[tokio::test]
    async fn session_changes_are_dropped_with_their_control_connection() {
        use tokio::sync::oneshot;

        // Each sender lets the test finish one callback or tell that its future was dropped.
        struct Suspended {
            calls: mpsc::UnboundedSender<(String, oneshot::Sender<()>)>,
            changes: mpsc::UnboundedSender<LinkStatus>,
        }

        impl Suspended {
            async fn hold(&self, id: &str) -> Result<(), String> {
                let (finish, pending) = oneshot::channel();
                self.calls.send((id.to_owned(), finish)).unwrap();
                pending.await.unwrap();
                Ok(())
            }
        }

        #[async_trait::async_trait]
        impl HostActions for Suspended {
            fn link_status_changed(&self, status: LinkStatus) {
                self.changes.send(status).unwrap();
            }
            async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
                unreachable!()
            }
            async fn devices(&self) -> Vec<DeviceSummary> {
                vec![]
            }
            fn supports_transfer(&self) -> bool {
                true
            }
            async fn end_session(&self, member: &str, _: &str) -> Result<(), String> {
                self.hold(member).await
            }
            async fn end_reported_session(
                &self,
                _: &str,
                _: &str,
                target: crate::protocol::SessionTarget,
            ) -> Result<(), String> {
                self.hold(&target.id).await
            }
            async fn transfer_session(
                &self,
                _: MemberRef,
                _: String,
                session: String,
                _: String,
            ) -> Result<(), String> {
                self.hold(&session).await
            }
        }

        let exercise = async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut config = ConnectorConfig::new(
                format!("http://{}", listener.local_addr().unwrap()),
                "token",
                "127.0.0.1:48632".parse().unwrap(),
            );
            config.sessions = true;
            config.load_source = None;
            let (started, mut calls) = mpsc::unbounded_channel();
            let (changes, mut observed) = mpsc::unbounded_channel();
            let actions = Arc::new(Suspended {
                calls: started,
                changes,
            });
            let connector = Connector::start(config, actions.clone()).unwrap();
            let welcome = async || {
                let (stream, _) = listener.accept().await.unwrap();
                let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
                let hello = socket.next().await.unwrap().unwrap();
                assert!(matches!(
                    serde_json::from_str(hello.to_text().unwrap()),
                    Ok(HostMessage::Hello { .. })
                ));
                let greeting = serde_json::json!({
                    "type": "welcome", "protocol": PROTOCOL_VERSION, "features": ["sessions"],
                    "host_id": "studio", "host_name": "Studio"
                });
                socket
                    .send(Message::text(greeting.to_string()))
                    .await
                    .unwrap();
                socket
            };
            let mut socket = welcome().await;
            let mut exact = end_session(2, "member");
            exact["target"] = serde_json::json!({"id":"exact","administrator":false});
            let transfer = serde_json::json!({
                "type":"transfer_session", "request":3, "administrator":{"id":"admin","name":"Owner"},
                "device":"tablet","session":"transfer","replacement":"new"
            });
            let requests = [end_session(1, "legacy"), exact, transfer];
            for request in &requests {
                // A stop can win before the connector first polls a queued callback.
                let cancelled = CancellationToken::new();
                let (outgoing, mut answers) = mpsc::channel(1);
                let queued = answer_session_change(
                    actions.as_ref(),
                    true,
                    serde_json::from_value(request.clone()).unwrap(),
                    &outgoing,
                    &cancelled,
                );
                cancelled.cancel();
                queued.await;
                assert!(calls.try_recv().is_err());
                assert!(answers.try_recv().is_err());
            }
            for request in requests {
                socket
                    .send(Message::text(request.to_string()))
                    .await
                    .unwrap();
            }
            let mut pending = std::collections::BTreeMap::new();
            for _ in 0..3 {
                let (id, finish) = calls.recv().await.unwrap();
                assert!(pending.insert(id, finish).is_none());
            }
            assert_eq!(
                pending.keys().map(String::as_str).collect::<Vec<_>>(),
                ["exact", "legacy", "transfer"]
            );
            socket.close(None).await.unwrap();

            // Reuse the same connector. No work from the first session may run here.
            let mut next = welcome().await;
            for (id, finish) in pending {
                assert!(finish.is_closed(), "{id} callback survived reconnect");
            }
            next.send(Message::text(end_session(1, "fresh").to_string()))
                .await
                .unwrap();
            let (id, finish) = calls.recv().await.unwrap();
            assert_eq!(id, "fresh");
            connector.stop().await;
            assert!(finish.is_closed());
            assert!(calls.try_recv().is_err());

            // The same Mac reconnects under the same name. A watch snapshot
            // alone could hide the gap and preserve a stale permission.
            let mut events = Vec::new();
            while let Ok(event) = observed.try_recv() {
                events.push(event)
            }
            assert!(
                matches!(
                    events.as_slice(),
                    [
                        LinkStatus::Connecting,
                        LinkStatus::Connected { .. },
                        LinkStatus::Disconnected { .. },
                        LinkStatus::Connecting,
                        LinkStatus::Connected { .. },
                        LinkStatus::Stopped
                    ]
                ),
                "{events:?}"
            );
        };
        timeout(Duration::from_secs(5), exercise)
            .await
            .expect("control connection replaced in time");
    }

    #[test]
    fn a_new_mac_takes_the_limits_of_a_new_hub_and_ends_sessions_for_it() {
        let (sent, actions) = link_until(
            true,
            serde_json::json!({
                "features": ["sessions", "admission"], "session_grace_seconds": 120,
                "load_limit_percent": 70, "agent_devices": 3,
            }),
            vec![
                end_session(1, "member-1"),
                end_session(2, "member-2"),
                pairing_request(true),
            ],
            &["pairing_code", "session_end_answer", "session_end_answer"],
        );
        assert_eq!(
            *actions.admissions.lock().unwrap(),
            [FleetAdmission {
                load_limit_percent: Some(70),
                agent_devices: Some(3)
            }]
        );
        // A start that waits is shown to a hub that takes it.
        let devices = sent.iter().find(|m| m["type"] == "devices").unwrap();
        assert_eq!(devices["devices"][0]["start"]["reason"], "another_starting");
        // The member's own session ends; someone else's does not.
        let answers: Vec<_> = sent
            .iter()
            .filter(|m| m["type"] == "session_end_answer")
            .collect();
        let mine = answers.iter().find(|m| m["request"] == 1).unwrap();
        assert_eq!(mine["ended"], true);
        assert!(mine.get("reason").is_none());
        let theirs = answers.iter().find(|m| m["request"] == 2).unwrap();
        assert_eq!(theirs["ended"], false);
        assert_eq!(theirs["reason"], "That session is not yours to end.");
    }

    #[test]
    fn a_new_mac_keeps_its_own_limits_with_an_old_hub() {
        // A hub from before admission: it lists sessions only and sets no limits, so the Mac is
        // told nothing and keeps its own, and the hub is not sent the start that waits.
        let (sent, actions) = link_with(
            true,
            serde_json::json!({ "features": ["sessions"], "session_grace_seconds": 120 }),
            vec![pairing_request(true)],
        );
        assert!(actions.admissions.lock().unwrap().is_empty());
        let devices = sent.iter().find(|m| m["type"] == "devices").unwrap();
        assert!(devices["devices"][0].get("start").is_none(), "{devices}");
        assert_eq!(devices["devices"][0]["session"]["holder"], "member");
    }

    #[test]
    fn a_hub_without_a_limit_leaves_the_default_and_zero_turns_it_off() {
        let (_, defaults) = link_with(
            true,
            serde_json::json!({ "features": ["sessions", "admission"] }),
            vec![pairing_request(true)],
        );
        assert_eq!(
            *defaults.admissions.lock().unwrap(),
            [FleetAdmission {
                load_limit_percent: Some(90),
                agent_devices: None
            }]
        );
        let (_, off) = link_with(
            true,
            serde_json::json!({
                "features": ["sessions", "admission"], "load_limit_percent": 0,
                "agent_devices": 0,
            }),
            vec![pairing_request(true)],
        );
        assert_eq!(
            *off.admissions.lock().unwrap(),
            [FleetAdmission {
                load_limit_percent: None,
                agent_devices: Some(1)
            }]
        );
    }

    #[test]
    fn an_old_mac_answers_an_end_it_cannot_do_with_a_refusal() {
        // A Mac that keeps no sessions lists none of the features, so a new hub never asks; one
        // that asks anyway is told no rather than left waiting.
        let (sent, actions) = link_until(
            false,
            serde_json::json!({ "features": ["load", "sessions", "admission"], "load_limit_percent": 50 }),
            vec![end_session(1, "member-1"), pairing_request(true)],
            &["pairing_code", "session_end_answer"],
        );
        assert!(actions.admissions.lock().unwrap().is_empty());
        let answer = sent
            .iter()
            .find(|m| m["type"] == "session_end_answer")
            .unwrap();
        assert_eq!(answer["ended"], false);
        let devices = sent.iter().find(|m| m["type"] == "devices").unwrap();
        assert!(devices["devices"][0].get("start").is_none());
    }

    #[test]
    fn a_grace_out_of_range_is_clamped() {
        let (_, actions) = link_with(
            true,
            serde_json::json!({ "features": ["sessions"], "session_grace_seconds": 1 }),
            vec![pairing_request(true)],
        );
        assert_eq!(
            *actions.graces.lock().unwrap(),
            [crate::sessions::MIN_GRACE]
        );
    }
}

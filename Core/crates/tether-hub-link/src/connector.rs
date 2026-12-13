//! The Mac's side of the link: keeps a control channel open to the hub, reports devices, answers
//! pairing requests, and splices the circuits the hub asks for to the Mac's own page server.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio::sync::{Notify, Semaphore, mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep, timeout};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_util::sync::CancellationToken;

use crate::byte_stream::WsByteStream;
use crate::dial::{AddressError, DialError, Dialer, HubAddress, HubStream};
use crate::load::{LoadMeter, LoadSource, SystemLoad};
use crate::protocol::{
    CIRCUIT_PATH_PREFIX, CLOSE_PROTOCOL_ERROR, CLOSE_REPLACED, CLOSE_TOKEN_REVOKED,
    CLOSE_UNSUPPORTED_PROTOCOL, CONTROL_PATH, DeviceSummary, FEATURE_LOAD, FEATURE_SESSIONS,
    HEARTBEAT_INTERVAL, HEARTBEAT_TIMEOUT, HostMessage, HubMessage, LOAD_INTERVAL,
    MAX_CIRCUIT_CHUNK, MAX_DEVICES, MemberRef, PROTOCOL_VERSION,
};

/// What the program embedding the connector does for the hub. Every method may be called from
/// any task, several times at once.
#[async_trait::async_trait]
pub trait HostActions: Send + Sync + 'static {
    /// Opens a pairing for one browser and returns its code (the six digits the page takes in
    /// `#pair=`), or a sentence saying why not. `requester` names the member and their browser,
    /// as the hub reports them, for the Mac to show or log. `member` says who the member is, for
    /// a Mac that keeps one person per device to keep with the pairing; a hub from before
    /// sessions gives none, and the pairing is then a person of its own. The hub asks one at a
    /// time per Mac.
    async fn start_pairing(
        &self,
        requester: &str,
        member: Option<MemberRef>,
    ) -> Result<String, String>;

    /// The Mac's devices now. The connector sends them when they differ from what it last sent,
    /// checking every [`ConnectorConfig::device_poll_interval`] and whenever
    /// [`Connector::devices_changed`] is called.
    async fn devices(&self) -> Vec<DeviceSummary>;

    /// The hub that just welcomed this Mac shows device sessions and keeps one grace period for
    /// the fleet: how long a session waits for a holder who went away. Called only when
    /// [`ConnectorConfig::sessions`] is on, after each welcome that gives one.
    async fn session_grace(&self, _grace: Duration) {}

    /// The ids of every member of the fleet now: end the sessions of members not among them.
    /// Called only when [`ConnectorConfig::sessions`] is on, after the welcome and whenever the
    /// hub's members change, one call at a time and in order.
    async fn members(&self, _members: Vec<String>) {}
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
    /// Whether this Mac keeps one person per device. The hello then says so, and a hub that shows
    /// sessions is told who holds each device ([`DeviceSummary::session`]); a hub that does not
    /// is told nothing about them.
    pub sessions: bool,
}

impl ConnectorConfig {
    pub fn new(hub: impl Into<String>, token: impl Into<String>, page: SocketAddr) -> Self {
        Self {
            hub: hub.into(),
            token: token.into(),
            page,
            tether_version: env!("CARGO_PKG_VERSION").into(),
            device_poll_interval: Some(Duration::from_secs(5)),
            load_source: Some(SystemLoad::shared()),
            load_interval: LOAD_INTERVAL,
            sessions: false,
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
            .field("sessions", &self.sessions)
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

/// The longest wait between two attempts after an ordinary failure.
pub const MAX_RETRY_DELAY: Duration = Duration::from_secs(30);
/// The wait after the hub refused the token: it will not change its mind until someone acts.
pub const REJECTED_RETRY_DELAY: Duration = Duration::from_secs(300);
/// How long the hub has to welcome this Mac after hello.
const WELCOME_TIMEOUT: Duration = Duration::from_secs(10);
/// The most circuits open at once; requests beyond it are dropped and time out at the hub.
const MAX_CIRCUITS: usize = 128;
/// How long [`HostActions::start_pairing`] and [`HostActions::devices`] may take.
const ACTION_TIMEOUT: Duration = Duration::from_secs(15);

/// A running link to a hub. Dropping it stops the link, as [`Connector::stop`] does without
/// waiting.
pub struct Connector {
    status: watch::Receiver<LinkStatus>,
    devices_changed: Arc<Notify>,
    cancel: CancellationToken,
    task: Option<tokio::task::JoinHandle<()>>,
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
        let dialer = Dialer::new(address).map_err(|error| ConfigError::Tls(error.to_string()))?;
        let (status_tx, status) = watch::channel(LinkStatus::Connecting);
        let devices_changed = Arc::new(Notify::new());
        let cancel = CancellationToken::new();
        let link = Link {
            dialer,
            token: config.token.trim().to_owned(),
            page: config.page,
            tether_version: config.tether_version,
            poll: config.device_poll_interval,
            load_source: config.load_source,
            load_interval: config.load_interval.max(Duration::from_millis(10)),
            sessions: config.sessions,
            actions,
            status: status_tx,
            devices_changed: devices_changed.clone(),
            circuits: Arc::new(Semaphore::new(MAX_CIRCUITS)),
            cancel: cancel.clone(),
        };
        let task = tokio::spawn(link.run());
        Ok(Self {
            status,
            devices_changed,
            cancel,
            task: Some(task),
        })
    }

    /// The link's state now.
    pub fn status(&self) -> LinkStatus {
        self.status.borrow().clone()
    }

    /// A receiver that sees every change of the link's state.
    pub fn subscribe(&self) -> watch::Receiver<LinkStatus> {
        self.status.clone()
    }

    /// Asks the connector to read [`HostActions::devices`] now and report any change.
    pub fn devices_changed(&self) {
        self.devices_changed.notify_one();
    }

    /// Closes the control channel and every circuit, and waits until they are closed.
    pub async fn stop(mut self) {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for Connector {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

struct Link {
    dialer: Dialer,
    token: String,
    page: SocketAddr,
    tether_version: String,
    poll: Option<Duration>,
    load_source: Option<Arc<dyn LoadSource>>,
    load_interval: Duration,
    sessions: bool,
    actions: Arc<dyn HostActions>,
    status: watch::Sender<LinkStatus>,
    devices_changed: Arc<Notify>,
    circuits: Arc<Semaphore>,
    cancel: CancellationToken,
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
        loop {
            self.publish(LinkStatus::Connecting);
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
        }
        circuits.shutdown().await;
        self.publish(LinkStatus::Stopped);
    }

    /// Makes `status` the link's state. Subscribers are woken only when it differs from the state
    /// they hold: the link starts out connecting, and says so again before every attempt.
    fn publish(&self, status: LinkStatus) {
        self.status.send_if_modified(|current| {
            if *current == status {
                false
            } else {
                *current = status;
                true
            }
        });
    }

    async fn session(&self, circuits: &mut JoinSet<()>) -> Ended {
        let mut socket = match self.dialer.open(CONTROL_PATH, &self.token).await {
            Ok(socket) => socket,
            Err(DialError::Rejected(reason)) => return Ended::Rejected(reason),
            Err(DialError::Failed(reason)) => {
                return Ended::Dropped {
                    reason,
                    welcomed: false,
                };
            }
        };
        let hello = HostMessage::Hello {
            protocol: PROTOCOL_VERSION,
            tether_version: self.tether_version.clone(),
            features: if self.sessions {
                vec![FEATURE_SESSIONS.to_owned()]
            } else {
                Vec::new()
            },
        };
        if let Err(error) = send(&mut socket, &hello).await {
            return dropped(format!("The hub closed the link: {error}"), false);
        }
        let Welcomed {
            host_id,
            host_name,
            features,
            session_grace,
        } = match timeout(WELCOME_TIMEOUT, welcome(&mut socket)).await {
            Err(_) => return dropped("The hub did not answer.".into(), false),
            Ok(Err(ended)) => return ended,
            Ok(Ok(welcome)) => welcome,
        };
        // Sessions are shared only when both sides keep them: a Mac whose hub does not show them
        // keeps them to itself.
        let shares_sessions =
            self.sessions && features.iter().any(|feature| feature == FEATURE_SESSIONS);
        if shares_sessions && let Some(grace) = session_grace {
            let _ = timeout(ACTION_TIMEOUT, self.actions.session_grace(grace)).await;
        }
        self.status
            .send_replace(LinkStatus::Connected { host_id, host_name });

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
            shares_sessions,
            starting_tx,
            session.clone(),
        ));
        let _reporter = AbortOnDrop(reporter);
        // The hub's member lists, applied one at a time and in order; a list that arrives while
        // the one before is still being applied replaces any that waited.
        let (members_tx, members_rx) = watch::channel(None::<Vec<String>>);
        let _members = self.sessions.then(|| {
            AbortOnDrop(tokio::spawn(apply_members(
                self.actions.clone(),
                members_rx,
                session.clone(),
            )))
        });
        // A hub from before load reports closes the link on a message it does not know, so load
        // goes only to a hub that says it takes it.
        let _load = match &self.load_source {
            Some(source) if features.iter().any(|feature| feature == FEATURE_LOAD) => {
                Some(AbortOnDrop(tokio::spawn(report_load(
                    source.clone(),
                    self.load_interval,
                    starting,
                    outgoing.clone(),
                    session.clone(),
                ))))
            }
            _ => None,
        };
        let mut heartbeat = tokio::time::interval(HEARTBEAT_INTERVAL);
        heartbeat.reset();
        let mut heard = Instant::now();
        loop {
            tokio::select! {
                () = session.cancelled() => {
                    let _ = sink.send(Message::Close(None)).await;
                    return Ended::Stopped;
                }
                Some(message) = queue.recv() => {
                    let text = serde_json::to_string(&message).expect("messages serialize");
                    if let Err(error) = sink.send(Message::text(text)).await {
                        return dropped(format!("The link to the hub failed: {error}"), true);
                    }
                }
                _ = heartbeat.tick() => {
                    if heard.elapsed() > HEARTBEAT_TIMEOUT {
                        return dropped("The hub stopped answering.".into(), true);
                    }
                    if let Err(error) = sink.send(Message::Ping(Default::default())).await {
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
                            Ok(HubMessage::OpenCircuit { circuit }) => self.open_circuit(circuit, circuits),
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
                            Ok(HubMessage::Members { members }) => {
                                if self.sessions {
                                    members_tx.send_replace(Some(members));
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

    /// Dials circuit `id` and splices it with a new connection to the page server.
    fn open_circuit(&self, id: String, circuits: &mut JoinSet<()>) {
        let valid = !id.is_empty()
            && id.len() <= 128
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
        if !valid {
            return;
        }
        let Ok(permit) = self.circuits.clone().try_acquire_owned() else {
            return;
        };
        let dialer = self.dialer.clone();
        let token = self.token.clone();
        let page = self.page;
        let cancel = self.cancel.clone();
        circuits.spawn(async move {
            let _permit = permit;
            tokio::select! {
                () = cancel.cancelled() => {}
                () = splice(dialer, token, page, id) => {}
            }
        });
    }
}

async fn splice(dialer: Dialer, token: String, page: SocketAddr, id: String) {
    let path = format!("{CIRCUIT_PATH_PREFIX}{id}");
    let (socket, tcp) = tokio::join!(dialer.open(&path, &token), TcpStream::connect(page));
    let Ok(socket) = socket else { return };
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

/// Hands each member list the hub sends to [`HostActions::members`], in order.
async fn apply_members(
    actions: Arc<dyn HostActions>,
    mut lists: watch::Receiver<Option<Vec<String>>>,
    cancel: CancellationToken,
) {
    loop {
        tokio::select! {
            () = cancel.cancelled() => return,
            changed = lists.changed() => {
                if changed.is_err() {
                    return;
                }
            }
        }
        let Some(members) = lists.borrow_and_update().clone() else {
            continue;
        };
        let _ = timeout(ACTION_TIMEOUT, actions.members(members)).await;
    }
}

/// Sends the devices after the welcome and whenever they change, and says in `starting` whether
/// one of them is starting up. Who holds each device goes only to a hub that shows sessions
/// (`shares_sessions`).
async fn report_devices(
    actions: Arc<dyn HostActions>,
    outgoing: mpsc::Sender<HostMessage>,
    changed: Arc<Notify>,
    poll: Option<Duration>,
    shares_sessions: bool,
    starting: watch::Sender<bool>,
    cancel: CancellationToken,
) {
    let mut last: Option<Vec<DeviceSummary>> = None;
    loop {
        if let Ok(mut devices) = timeout(ACTION_TIMEOUT, actions.devices()).await {
            devices.truncate(MAX_DEVICES);
            if !shares_sessions {
                for device in &mut devices {
                    device.session = None;
                }
            }
            starting.send_if_modified(|current| {
                let now = devices.iter().any(|device| device.state == "booting");
                std::mem::replace(current, now) != now
            });
            if last.as_ref() != Some(&devices) {
                last = Some(devices.clone());
                if outgoing
                    .send(HostMessage::Devices { devices })
                    .await
                    .is_err()
                {
                    return;
                }
            }
        }
        let wait = async {
            match poll {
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
    source: Arc<dyn LoadSource>,
    interval: Duration,
    mut starting: watch::Receiver<bool>,
    outgoing: mpsc::Sender<HostMessage>,
    cancel: CancellationToken,
) {
    let mut meter = LoadMeter::new(source);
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
        if let Some(report) = meter.read(starting_device)
            && outgoing.send(HostMessage::Load(report)).await.is_err()
        {
            return;
        }
    }
}

async fn send(
    socket: &mut WebSocketStream<HubStream>,
    message: &HostMessage,
) -> Result<(), tokio_tungstenite::tungstenite::Error> {
    let text = serde_json::to_string(message).expect("messages serialize");
    socket.send(Message::text(text)).await
}

/// What the hub's welcome says.
struct Welcomed {
    host_id: String,
    host_name: String,
    features: Vec<String>,
    session_grace: Option<Duration>,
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
                    ..
                }) => {
                    // A grace the Mac's own option could not take is clamped into its range.
                    let session_grace = session_grace_seconds.map(|seconds| {
                        Duration::from_secs(seconds)
                            .clamp(crate::sessions::MIN_GRACE, crate::sessions::MAX_GRACE)
                    });
                    return Ok(Welcomed {
                        host_id,
                        host_name,
                        features,
                        session_grace,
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
mod tests {
    use super::*;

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
        assert!(matches!(
            closed(frame(CLOSE_TOKEN_REVOKED, "")),
            Ended::Rejected(_)
        ));
        assert!(matches!(closed(frame(CLOSE_REPLACED, "x")), Ended::Rejected(r) if r == "x"));
        assert!(matches!(closed(frame(1001, "")), Ended::Dropped { .. }));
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
                state: "booting".into(),
                session: None,
            }]
        }
    }

    /// A hub on a loopback port that welcomes one Mac and passes on the type of every message
    /// it sends. With `features` empty it behaves as hubs from before load reports did: it
    /// lists no features, and closes the link on a message it does not know.
    async fn hub(features: &'static [&'static str]) -> (String, mpsc::UnboundedReceiver<String>) {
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
            while let Some(Ok(message)) = socket.next().await {
                let Message::Text(text) = message else {
                    continue;
                };
                let value: serde_json::Value = serde_json::from_str(&text).unwrap();
                let kind = value["type"].as_str().unwrap_or_default().to_owned();
                if kind == "hello" {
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
                Arc::new(Steady::default()),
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
        pairings: std::sync::Mutex<Vec<Option<MemberRef>>>,
        graces: std::sync::Mutex<Vec<Duration>>,
        member_lists: std::sync::Mutex<Vec<Vec<String>>>,
    }

    #[async_trait::async_trait]
    impl HostActions for Holding {
        async fn start_pairing(
            &self,
            _: &str,
            member: Option<MemberRef>,
        ) -> Result<String, String> {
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
                state: "booted".into(),
                session: Some(crate::protocol::SessionSummary {
                    state: crate::protocol::SESSION_HELD.into(),
                    holder: crate::protocol::HOLDER_MEMBER.into(),
                    member: Some(MemberRef {
                        id: "member-1".into(),
                        name: "Test team".into(),
                    }),
                    since: 1_800_000_000,
                    until: None,
                }),
            }]
        }
        async fn session_grace(&self, grace: Duration) {
            self.graces.lock().unwrap().push(grace);
        }
        async fn members(&self, members: Vec<String>) {
            self.member_lists.lock().unwrap().push(members);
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
                let answered = message["type"] == "pairing_code";
                sent.push(message);
                if answered {
                    break;
                }
            }
            // The member list goes to its own task: let it run.
            for _ in 0..10 {
                tokio::task::yield_now().await;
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
        assert_eq!(sent[0]["features"], serde_json::json!(["sessions"]));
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
        // Given no member, the Mac treats the pairing as a person of its own.
        assert_eq!(*actions.pairings.lock().unwrap(), [None]);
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

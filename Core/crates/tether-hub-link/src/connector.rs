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
use crate::protocol::{
    CIRCUIT_PATH_PREFIX, CLOSE_PROTOCOL_ERROR, CLOSE_REPLACED, CLOSE_TOKEN_REVOKED,
    CLOSE_UNSUPPORTED_PROTOCOL, CONTROL_PATH, DeviceSummary, HEARTBEAT_INTERVAL, HEARTBEAT_TIMEOUT,
    HostMessage, HubMessage, MAX_CIRCUIT_CHUNK, MAX_DEVICES, PROTOCOL_VERSION,
};

/// What the program embedding the connector does for the hub. Both methods may be called from
/// any task, several times at once.
#[async_trait::async_trait]
pub trait HostActions: Send + Sync + 'static {
    /// Opens a pairing for one browser and returns its code (the six digits the page takes in
    /// `#pair=`), or a sentence saying why not. `requester` names the member and their browser,
    /// as the hub reports them, for the Mac to show or log. The hub asks one at a time per Mac.
    async fn start_pairing(&self, requester: &str) -> Result<String, String>;

    /// The Mac's devices now. The connector sends them when they differ from what it last sent,
    /// checking every [`ConnectorConfig::device_poll_interval`] and whenever
    /// [`Connector::devices_changed`] is called.
    async fn devices(&self) -> Vec<DeviceSummary>;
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
}

impl ConnectorConfig {
    pub fn new(hub: impl Into<String>, token: impl Into<String>, page: SocketAddr) -> Self {
        Self {
            hub: hub.into(),
            token: token.into(),
            page,
            tether_version: env!("CARGO_PKG_VERSION").into(),
            device_poll_interval: Some(Duration::from_secs(5)),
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
        };
        if let Err(error) = send(&mut socket, &hello).await {
            return dropped(format!("The hub closed the link: {error}"), false);
        }
        let (host_id, host_name) = match timeout(WELCOME_TIMEOUT, welcome(&mut socket)).await {
            Err(_) => return dropped("The hub did not answer.".into(), false),
            Ok(Err(ended)) => return ended,
            Ok(Ok(welcome)) => welcome,
        };
        self.status
            .send_replace(LinkStatus::Connected { host_id, host_name });

        let (mut sink, mut stream) = socket.split();
        let (outgoing, mut queue) = mpsc::channel::<HostMessage>(16);
        let session = self.cancel.child_token();
        let _session_guard = session.clone().drop_guard();
        let reporter = tokio::spawn(report_devices(
            self.actions.clone(),
            outgoing.clone(),
            self.devices_changed.clone(),
            self.poll,
            session.clone(),
        ));
        let _reporter = AbortOnDrop(reporter);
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
                            Ok(HubMessage::StartPairing { request, requester }) => {
                                let actions = self.actions.clone();
                                let outgoing = outgoing.clone();
                                tokio::spawn(async move {
                                    let reply = match timeout(ACTION_TIMEOUT, actions.start_pairing(&requester)).await {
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

/// Sends the devices after the welcome and whenever they change.
async fn report_devices(
    actions: Arc<dyn HostActions>,
    outgoing: mpsc::Sender<HostMessage>,
    changed: Arc<Notify>,
    poll: Option<Duration>,
    cancel: CancellationToken,
) {
    let mut last: Option<Vec<DeviceSummary>> = None;
    loop {
        if let Ok(mut devices) = timeout(ACTION_TIMEOUT, actions.devices()).await {
            devices.truncate(MAX_DEVICES);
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

async fn send(
    socket: &mut WebSocketStream<HubStream>,
    message: &HostMessage,
) -> Result<(), tokio_tungstenite::tungstenite::Error> {
    let text = serde_json::to_string(message).expect("messages serialize");
    socket.send(Message::text(text)).await
}

async fn welcome(socket: &mut WebSocketStream<HubStream>) -> Result<(String, String), Ended> {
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
                    host_id, host_name, ..
                }) => return Ok((host_id, host_name)),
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
        async fn start_pairing(&self, _: &str) -> Result<String, String> {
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
}

//! Network capture for the app's Network tab and its agent tools: the `tether-net` engine
//! behind a Swift API (`ProxyNetworkCaptureService`).
//!
//! The engine runs on its own Tokio runtime ([`net_runtime`]), not on [`crate::runtime`]: it
//! checks servers' certificates with the platform verifier, which blocks a worker thread for
//! the length of a handshake, and that must not stall the MCP server. The engine spawns its
//! tasks on whatever runtime is current when a method is called, so every call that can spawn
//! runs inside this one.
//!
//! The records for requests, headers and bodies are named plainly (`FfiNetworkRequest`, …) so
//! other bindings can reuse them; things only the engine has carry `Engine` in their names.

use std::io;
use std::sync::{Arc, OnceLock};
use std::time::SystemTime;

use tether_net::{
    Bind, Body, BodyPart, CaptureStatus, CertificateTrust, Conditions, Engine, EngineConfig, Event,
    Header, ProxyCredentials, Request, RequestKind, RequestState,
};
use tokio_util::sync::CancellationToken;

use crate::network::{FfiNetworkProxyCredentials, FfiNetworkQuery, FfiNetworkSelection};

// MARK: Runtime

/// The runtime the network engine's listeners, connections and subscriptions run on.
fn net_runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("tether-net")
            .enable_all()
            .build()
            .expect("the Tether network runtime starts")
    })
}

/// Runs `future` on [`net_runtime`] and waits for it from whatever executor polls the result.
async fn on_net_runtime<F>(future: F) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    join(net_runtime().spawn(future).await)
}

/// Runs blocking work (decoding bodies, building exports) on [`net_runtime`]'s blocking pool.
async fn blocking<T, F>(work: F) -> T
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    join(net_runtime().spawn_blocking(work).await)
}

fn join<T>(result: Result<T, tokio::task::JoinError>) -> T {
    match result {
        Ok(output) => output,
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Err(error) => panic!("the Tether network runtime shut down: {error}"),
    }
}

// MARK: Shared records

/// One header line; names are lowercase. Repeats are kept, in the order sent.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNetworkHeader {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiNetworkRequestKind {
    Http,
    WebSocket,
    Tunnel,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiNetworkRequestState {
    Pending,
    Receiving,
    Completed,
    Failed { reason: String },
}

/// One request and its response so far. Mirrors `NetworkRequest` in `TetherCore`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNetworkRequest {
    pub id: u64,
    pub device_id: String,
    pub kind: FfiNetworkRequestKind,
    pub state: FfiNetworkRequestState,
    pub method: String,
    pub url: String,
    pub host: String,
    pub http_version: Option<String>,
    pub request_headers: Vec<FfiNetworkHeader>,
    pub request_body_size: u64,
    pub status: Option<u16>,
    pub response_headers: Vec<FfiNetworkHeader>,
    pub response_body_size: u64,
    pub started_at: SystemTime,
    pub responded_at: Option<SystemTime>,
    pub finished_at: Option<SystemTime>,
    /// Set when network conditions applied: what they were and the latency they added.
    pub conditions: Option<String>,
}

/// How a device's traffic through the proxy is degraded. Mirrors `NetworkConditions` in
/// `TetherCore`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNetworkConditions {
    /// What the network log calls them, e.g. "3G".
    pub label: String,
    /// Added once per request and once per tunnel.
    pub latency_ms: u32,
    /// Device-wide limits in kbit/s; None for no limit.
    pub download_kbps: Option<u32>,
    pub upload_kbps: Option<u32>,
    /// Percent of new requests and tunnels that fail with a connection error.
    pub failure_percent: u8,
    /// Every new connection fails at once; open ones are closed.
    pub offline: bool,
    /// Host patterns the conditions are limited to; empty for every host.
    pub hosts: Vec<String>,
}

impl From<Conditions> for FfiNetworkConditions {
    fn from(c: Conditions) -> Self {
        Self {
            label: c.label,
            latency_ms: u32::try_from(c.latency.as_millis()).unwrap_or(u32::MAX),
            download_kbps: c.download_kbps,
            upload_kbps: c.upload_kbps,
            failure_percent: c.failure_percent,
            offline: c.offline,
            hosts: c.hosts,
        }
    }
}

impl From<FfiNetworkConditions> for Conditions {
    fn from(c: FfiNetworkConditions) -> Self {
        Self {
            label: c.label,
            latency: std::time::Duration::from_millis(u64::from(c.latency_ms)),
            download_kbps: c.download_kbps,
            upload_kbps: c.upload_kbps,
            failure_percent: c.failure_percent,
            offline: c.offline,
            hosts: c.hosts,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiNetworkBodyPart {
    Request,
    Response,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNetworkBody {
    /// With any content encoding removed.
    pub data: Vec<u8>,
    pub is_truncated: bool,
    pub content_type: Option<String>,
}

/// What changed in one device's capture. Mirrors `NetworkEvent` in `TetherCore`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
// Lowered into a buffer to cross to Swift anyway; boxing would only make matching clumsier.
#[allow(clippy::large_enum_variant)]
pub enum FfiNetworkEvent {
    /// Everything recorded so far, oldest first; first on every subscription and after a clear.
    Snapshot { requests: Vec<FfiNetworkRequest> },
    /// A request started or changed.
    Request { request: FfiNetworkRequest },
    /// The oldest requests were dropped to stay within the limit.
    Removed { ids: Vec<u64> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiNetworkCertificateTrust {
    Unknown,
    Trusted,
    Rejected,
}

impl From<Header> for FfiNetworkHeader {
    fn from(h: Header) -> Self {
        Self {
            name: h.name,
            value: h.value,
        }
    }
}

impl From<RequestKind> for FfiNetworkRequestKind {
    fn from(k: RequestKind) -> Self {
        match k {
            RequestKind::Http => Self::Http,
            RequestKind::WebSocket => Self::WebSocket,
            RequestKind::Tunnel => Self::Tunnel,
        }
    }
}

impl From<RequestState> for FfiNetworkRequestState {
    fn from(s: RequestState) -> Self {
        match s {
            RequestState::Pending => Self::Pending,
            RequestState::Receiving => Self::Receiving,
            RequestState::Completed => Self::Completed,
            RequestState::Failed(reason) => Self::Failed { reason },
        }
    }
}

impl From<Request> for FfiNetworkRequest {
    fn from(r: Request) -> Self {
        Self {
            id: r.id,
            device_id: r.device_id,
            kind: r.kind.into(),
            state: r.state.into(),
            method: r.method,
            url: r.url,
            host: r.host,
            http_version: r.http_version,
            request_headers: r.request_headers.into_iter().map(Into::into).collect(),
            request_body_size: r.request_body_size,
            status: r.status,
            response_headers: r.response_headers.into_iter().map(Into::into).collect(),
            response_body_size: r.response_body_size,
            started_at: r.started_at,
            responded_at: r.responded_at,
            finished_at: r.finished_at,
            conditions: r.conditions,
        }
    }
}

impl From<FfiNetworkBodyPart> for BodyPart {
    fn from(p: FfiNetworkBodyPart) -> Self {
        match p {
            FfiNetworkBodyPart::Request => Self::Request,
            FfiNetworkBodyPart::Response => Self::Response,
        }
    }
}

impl From<Body> for FfiNetworkBody {
    fn from(b: Body) -> Self {
        Self {
            data: b.data,
            is_truncated: b.is_truncated,
            content_type: b.content_type,
        }
    }
}

impl From<Event> for FfiNetworkEvent {
    fn from(e: Event) -> Self {
        match e {
            Event::Snapshot(requests) => Self::Snapshot {
                requests: requests.into_iter().map(Into::into).collect(),
            },
            Event::Request(request) => Self::Request {
                request: request.into(),
            },
            Event::Removed(ids) => Self::Removed { ids },
        }
    }
}

impl From<CertificateTrust> for FfiNetworkCertificateTrust {
    fn from(t: CertificateTrust) -> Self {
        match t {
            CertificateTrust::Unknown => Self::Unknown,
            CertificateTrust::Trusted => Self::Trusted,
            CertificateTrust::Rejected => Self::Rejected,
        }
    }
}

// MARK: Engine records

/// Which addresses a device's proxy listens on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiNetworkEngineBind {
    /// 127.0.0.1 only: a simulator on this Mac.
    Loopback,
    /// 127.0.0.1 only: an emulator that is kept from this Mac's loopback, also by the proxy.
    Guest,
    /// Every interface: a phone or tablet on the local network.
    Lan,
}

impl From<FfiNetworkEngineBind> for Bind {
    fn from(b: FfiNetworkEngineBind) -> Self {
        match b {
            FfiNetworkEngineBind::Loopback => Self::Loopback,
            FfiNetworkEngineBind::Guest => Self::Guest,
            FfiNetworkEngineBind::Lan => Self::Lan,
        }
    }
}

impl From<Bind> for FfiNetworkEngineBind {
    fn from(b: Bind) -> Self {
        match b {
            Bind::Loopback => Self::Loopback,
            Bind::Guest => Self::Guest,
            Bind::Lan => Self::Lan,
        }
    }
}

/// A device's capture as the engine sees it. Routing and the host the device reaches are
/// the Swift side's to add.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNetworkEngineStatus {
    pub device_id: String,
    pub is_capturing: bool,
    pub bind: Option<FfiNetworkEngineBind>,
    pub port: Option<u16>,
    pub has_seen_traffic: bool,
    pub has_downloaded_certificate: bool,
    pub certificate_trust: FfiNetworkCertificateTrust,
    /// The network conditions applied, while capturing.
    pub conditions: Option<FfiNetworkConditions>,
}

impl From<CaptureStatus> for FfiNetworkEngineStatus {
    fn from(s: CaptureStatus) -> Self {
        Self {
            device_id: s.device_id,
            is_capturing: s.is_capturing,
            bind: s.bind.map(Into::into),
            port: s.port,
            has_seen_traffic: s.has_seen_traffic,
            has_downloaded_certificate: s.has_downloaded_certificate,
            certificate_trust: s.certificate_trust.into(),
            conditions: s.conditions.map(Into::into),
        }
    }
}

/// How the engine is set up. Unset limits take the engine's defaults (2000 requests and
/// 8 MiB per body, 256 MiB of bodies per device).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNetworkEngineConfig {
    /// Where the root certificate and remembered ports live. Created when missing.
    pub data_dir: String,
    pub max_requests_per_device: Option<u64>,
    pub max_body_bytes: Option<u64>,
    pub max_total_body_bytes_per_device: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiNetworkEngineError {
    /// The data directory could not be created, read or written.
    #[error("{message}")]
    DataDir { path: String, message: String },
    #[error("{message}")]
    Certificate { message: String },
    /// The port is taken (or could not be opened).
    #[error("{message}")]
    Port { port: u16, message: String },
    #[error("{message}")]
    Tls { message: String },
    #[error("{message}")]
    UnknownRequest { id: u64, message: String },
    /// Network conditions were set while the device is not captured.
    #[error("{message}")]
    NotCapturing { message: String },
    /// The conditions' values are out of range; the message says which.
    #[error("{message}")]
    InvalidConditions { message: String },
    /// The proxy cannot ask for this user name and password; the message says why.
    #[error("{message}")]
    InvalidCredentials { message: String },
}

impl From<tether_net::Error> for FfiNetworkEngineError {
    fn from(e: tether_net::Error) -> Self {
        let message = e.to_string();
        match e {
            tether_net::Error::DataDir { path, .. } => Self::DataDir {
                path: path.to_string_lossy().into_owned(),
                message,
            },
            tether_net::Error::Certificate(_) => Self::Certificate { message },
            tether_net::Error::Port { port, .. } => Self::Port { port, message },
            tether_net::Error::Tls(_) => Self::Tls { message },
            tether_net::Error::UnknownRequest(id) => Self::UnknownRequest { id, message },
            tether_net::Error::NotCapturing => Self::NotCapturing { message },
            tether_net::Error::InvalidConditions(_) => Self::InvalidConditions { message },
        }
    }
}

/// Why the engine could not write an export.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiNetworkExportError {
    /// The system's error number.
    #[error("{}", io::Error::from_raw_os_error(*code))]
    NotWritten { code: i32 },
}

/// The system's "Input/output error", for a failure it gave no number for.
const EIO: i32 = 5;

impl From<io::Error> for FfiNetworkExportError {
    fn from(e: io::Error) -> Self {
        Self::NotWritten {
            code: e.raw_os_error().unwrap_or(EIO),
        }
    }
}

// MARK: Observers

/// Gets a device's events in order: a snapshot first, then every change. Called on a Rust
/// thread; must return quickly.
#[uniffi::export(with_foreign)]
pub trait FfiNetworkEngineEventObserver: Send + Sync {
    fn event(&self, event: FfiNetworkEvent);
}

/// Gets a device's status now, then after every change (changes close together may arrive as
/// one). Called on a Rust thread; must return quickly.
#[uniffi::export(with_foreign)]
pub trait FfiNetworkEngineStatusObserver: Send + Sync {
    fn status(&self, status: FfiNetworkEngineStatus);
}

/// An observer's subscription. Cancel it, or drop it, to stop the calls.
#[derive(uniffi::Object)]
pub struct FfiNetworkEngineSubscription {
    token: CancellationToken,
}

#[uniffi::export]
impl FfiNetworkEngineSubscription {
    pub fn cancel(&self) {
        self.token.cancel();
    }
}

impl Drop for FfiNetworkEngineSubscription {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

// MARK: Engine

/// Tether's network capture engine: an intercepting HTTP/HTTPS proxy per device and the
/// record of what went through it.
#[derive(uniffi::Object)]
pub struct FfiNetworkEngine {
    engine: Engine,
}

#[uniffi::export]
impl FfiNetworkEngine {
    /// Sets up the engine. Nothing is written and no port is opened until first use.
    #[uniffi::constructor]
    pub fn new(config: FfiNetworkEngineConfig) -> Result<Arc<Self>, FfiNetworkEngineError> {
        let mut engine_config = EngineConfig::new(config.data_dir);
        if let Some(n) = config.max_requests_per_device {
            engine_config.max_requests_per_device = to_usize(n);
        }
        if let Some(n) = config.max_body_bytes {
            engine_config.max_body_bytes = to_usize(n);
        }
        if let Some(n) = config.max_total_body_bytes_per_device {
            engine_config.max_total_body_bytes_per_device = to_usize(n);
        }
        Ok(Arc::new(Self {
            engine: Engine::new(engine_config)?,
        }))
    }

    /// Starts the device's proxy and returns its port: `port` when given (failing if it is
    /// taken; 0 means any free port), else the one the device had last time when it is free.
    /// Does nothing when the device is already captured with this bind.
    pub async fn start(
        &self,
        device_id: String,
        bind: FfiNetworkEngineBind,
        port: Option<u16>,
    ) -> Result<u16, FfiNetworkEngineError> {
        let engine = self.engine.clone();
        Ok(on_net_runtime(
            async move { engine.start_with_port(&device_id, bind.into(), port).await },
        )
        .await?)
    }

    /// Like `start`, but the proxy serves only clients that send these credentials: for a proxy
    /// that other devices on the network can reach. Its page with the certificate stays open.
    /// When the device is already captured with other credentials, the proxy is reopened.
    pub async fn start_protected(
        &self,
        device_id: String,
        bind: FfiNetworkEngineBind,
        port: Option<u16>,
        credentials: FfiNetworkProxyCredentials,
    ) -> Result<u16, FfiNetworkEngineError> {
        let credentials =
            ProxyCredentials::new(credentials.user, credentials.password).map_err(|message| {
                FfiNetworkEngineError::InvalidCredentials {
                    message: message.into(),
                }
            })?;
        let engine = self.engine.clone();
        Ok(on_net_runtime(async move {
            engine
                .start_protected(&device_id, bind.into(), port, credentials)
                .await
        })
        .await?)
    }

    /// Stops the device's proxy and closes its connections. What was recorded stays.
    pub async fn stop(&self, device_id: String) {
        let engine = self.engine.clone();
        on_net_runtime(async move { engine.stop(&device_id).await }).await;
    }

    /// Applies network conditions to the device's traffic through its proxy, replacing any
    /// before; None lifts them. Only while capturing; stopping capture lifts them.
    pub async fn set_conditions(
        &self,
        device_id: String,
        conditions: Option<FfiNetworkConditions>,
    ) -> Result<(), FfiNetworkEngineError> {
        let engine = self.engine.clone();
        Ok(on_net_runtime(async move {
            engine
                .set_conditions(&device_id, conditions.map(Into::into))
                .await
        })
        .await?)
    }

    /// Stops every device's proxy.
    pub async fn stop_all(&self) {
        let engine = self.engine.clone();
        on_net_runtime(async move { engine.stop_all().await }).await;
    }

    pub fn status(&self, device_id: String) -> FfiNetworkEngineStatus {
        self.engine.status(&device_id).into()
    }

    /// Everything recorded for the device, oldest first.
    pub fn requests(&self, device_id: String) -> Vec<FfiNetworkRequest> {
        self.engine
            .requests(&device_id)
            .into_iter()
            .map(Into::into)
            .collect()
    }

    /// What the query asks of the requests recorded for the device. Only the requests it brings
    /// are copied.
    pub fn select_requests(
        &self,
        device_id: String,
        query: Arc<FfiNetworkQuery>,
    ) -> FfiNetworkSelection {
        self.engine
            .read_requests(&device_id, |requests| query.select(requests))
            .into()
    }

    /// One recorded request.
    pub fn request(&self, id: u64) -> Option<FfiNetworkRequest> {
        self.engine.request(id).map(Into::into)
    }

    /// A body with its content encoding removed. None when the request has no such body, is a
    /// tunnel, is no longer recorded, or its body was dropped to save memory.
    pub async fn body(&self, id: u64, part: FfiNetworkBodyPart) -> Option<FfiNetworkBody> {
        let engine = self.engine.clone();
        blocking(move || engine.body(id, part.into()).map(Into::into)).await
    }

    /// Forgets the device's requests; subscribers get an empty snapshot.
    pub fn clear(&self, device_id: String) {
        self.engine.clear(&device_id);
    }

    /// Writes the device's requests to `file` as a HAR 1.2 document (JSON) and returns how many
    /// it wrote; with `ids`, only those. The file is incomplete until this returns, and
    /// removing it stops the export.
    pub async fn export_har(
        &self,
        device_id: String,
        ids: Option<Vec<u64>>,
        file: String,
    ) -> Result<u64, FfiNetworkExportError> {
        let engine = self.engine.clone();
        let count =
            blocking(move || engine.export_har(&device_id, ids.as_deref(), file.as_ref())).await?;
        Ok(count as u64)
    }

    /// A `curl` command that repeats the request.
    pub fn curl_command(&self, id: u64) -> Result<String, FfiNetworkEngineError> {
        Ok(self.engine.curl_command(id)?)
    }

    /// Tether's root certificate as a PEM file, created on first use.
    pub async fn root_certificate_path(&self) -> Result<String, FfiNetworkEngineError> {
        let engine = self.engine.clone();
        let path = blocking(move || engine.root_certificate_path()).await?;
        Ok(path.to_string_lossy().into_owned())
    }

    /// Calls the observer with the device's events, in order, until the subscription ends.
    pub fn subscribe_events(
        &self,
        device_id: String,
        observer: Arc<dyn FfiNetworkEngineEventObserver>,
    ) -> Arc<FfiNetworkEngineSubscription> {
        let mut stream = self.engine.subscribe(&device_id);
        let token = CancellationToken::new();
        let cancelled = token.clone();
        net_runtime().spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = cancelled.cancelled() => break,
                    event = stream.next() => match event {
                        Some(event) => observer.event(event.into()),
                        None => break,
                    },
                }
            }
        });
        Arc::new(FfiNetworkEngineSubscription { token })
    }

    /// Calls the observer with the device's status now, then after every change, until the
    /// subscription ends.
    pub fn subscribe_status(
        &self,
        device_id: String,
        observer: Arc<dyn FfiNetworkEngineStatusObserver>,
    ) -> Arc<FfiNetworkEngineSubscription> {
        let mut updates = self.engine.status_updates(&device_id);
        let token = CancellationToken::new();
        let cancelled = token.clone();
        net_runtime().spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = cancelled.cancelled() => break,
                    status = updates.next() => match status {
                        Some(status) => observer.status(status.into()),
                        None => break,
                    },
                }
            }
        });
        Arc::new(FfiNetworkEngineSubscription { token })
    }
}

#[cfg(test)]
impl FfiNetworkEngine {
    /// Puts a made-up request on record.
    pub(crate) fn record(&self, request: Request) -> u64 {
        self.engine.record(request)
    }
}

fn to_usize(n: u64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    fn credentials(user: &str, password: &str) -> FfiNetworkProxyCredentials {
        FfiNetworkProxyCredentials {
            user: user.into(),
            password: password.into(),
        }
    }

    /// The status line of the proxy's answer to `head`.
    async fn answer(port: u16, head: &str) -> String {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        stream.write_all(head.as_bytes()).await.unwrap();
        let mut bytes = vec![0; 256];
        let count = stream.read(&mut bytes).await.unwrap();
        let text = String::from_utf8_lossy(&bytes[..count]).into_owned();
        text.lines().next().unwrap_or_default().to_owned()
    }

    #[tokio::test]
    async fn a_protected_proxy_asks_for_its_password() {
        let dir = tempfile::tempdir().unwrap();
        let engine = FfiNetworkEngine::new(FfiNetworkEngineConfig {
            data_dir: dir.path().to_string_lossy().into_owned(),
            max_requests_per_device: None,
            max_body_bytes: None,
            max_total_body_bytes_per_device: None,
        })
        .unwrap();
        let start = |credentials| {
            engine.start_protected(
                "D".into(),
                FfiNetworkEngineBind::Loopback,
                Some(0),
                credentials,
            )
        };
        assert!(matches!(
            start(credentials("tether", "")).await,
            Err(FfiNetworkEngineError::InvalidCredentials { .. })
        ));
        assert!(!engine.status("D".into()).is_capturing);

        let port = start(credentials("tether", "madeuppassword"))
            .await
            .unwrap();
        let refused = answer(
            port,
            "GET http://example.com/ HTTP/1.1\r\nHost: example.com\r\n\r\n",
        )
        .await;
        assert!(refused.contains(" 407 "), "{refused}");
        assert!(engine.requests("D".into()).is_empty());
        let setup = answer(port, "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await;
        assert!(setup.contains(" 200 "), "{setup}");
        engine.stop("D".into()).await;
    }
}

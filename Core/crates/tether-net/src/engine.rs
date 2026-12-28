//! The engine: one object owning the root certificate, the store and each device's proxy.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufWriter, Write as _};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use rustls::crypto::CryptoProvider;
use rustls_pki_types::CertificateDer;
use socket2::{Domain, Protocol, Socket, Type};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::Error;
use crate::ca::Authority;
use crate::conditions::Conditions;
use crate::decode::decode;
use crate::device::DeviceState;
use crate::export::{self, WhileNamed};
use crate::model::{Bind, Body, BodyPart, CaptureStatus, Request, RequestKind, find_header};
use crate::proxy;
use crate::proxy::gate::{Gate, ProxyCredentials};
use crate::store::{EventStream, Store};

/// Hosts never intercepted by default: Apple services that pin or that devices need to work.
pub const DEFAULT_PASS_THROUGH: &[&str] = &[
    "apple.com",
    "icloud.com",
    "icloud-content.com",
    "mzstatic.com",
    "cdn-apple.com",
    "apple-cloudkit.com",
];

/// Ports tried, in order, for a device that has none remembered.
const FIRST_PORTS: std::ops::Range<u16> = 9300..9400;
const PORTS_FILE: &str = "ports.json";

/// How an [`Engine`] is set up.
#[derive(Clone, Debug)]
pub struct EngineConfig {
    /// Where the root certificate and remembered ports live. Created when missing.
    pub data_dir: PathBuf,
    /// Requests kept per device; the oldest are dropped beyond this.
    pub max_requests_per_device: usize,
    /// Bytes kept of each body; sizes still count everything.
    pub max_body_bytes: usize,
    /// Bytes of body kept per device across all its requests. Beyond this the bodies of the
    /// oldest requests are dropped (their records stay, and [`Engine::body`] returns None).
    pub max_total_body_bytes_per_device: usize,
    /// Hosts (and their subdomains) passed through unread.
    pub pass_through_suffixes: Vec<String>,
    /// More root certificates (DER) trusted for servers, besides the system's. For tests.
    pub extra_root_certificates: Vec<Vec<u8>>,
    /// Seeds the choice of which requests a failure rate fails, so tests can repeat it. None
    /// seeds from the clock.
    pub conditions_seed: Option<u64>,
}

impl EngineConfig {
    /// The defaults: 2000 requests per device, 8 MiB per body, 256 MiB of bodies per device,
    /// Apple hosts passed through.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            max_requests_per_device: 2000,
            max_body_bytes: 8 * 1024 * 1024,
            max_total_body_bytes_per_device: 256 * 1024 * 1024,
            pass_through_suffixes: DEFAULT_PASS_THROUGH
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            extra_root_certificates: Vec::new(),
            conditions_seed: None,
        }
    }
}

/// What the engine shares with its listeners and connections.
pub(crate) struct Inner {
    pub config: EngineConfig,
    pub store: Arc<Store>,
    pub provider: Arc<CryptoProvider>,
    /// TLS settings for connections to servers; ALPN is set per connection.
    pub upstream_tls: Arc<rustls::ClientConfig>,
    authority: Mutex<Option<Arc<Authority>>>,
    devices: Mutex<HashMap<String, Arc<DeviceSlot>>>,
    ports: tokio::sync::Mutex<()>,
}

impl Inner {
    /// The root certificate, loaded or created on first use.
    pub fn authority(&self) -> Result<Arc<Authority>, Error> {
        let mut slot = self.authority.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(authority) = &*slot {
            return Ok(Arc::clone(authority));
        }
        let authority = Arc::new(Authority::load_or_create(
            &self.config.data_dir,
            Arc::clone(&self.provider),
        )?);
        *slot = Some(Arc::clone(&authority));
        Ok(authority)
    }
}

struct DeviceSlot {
    state: Arc<DeviceState>,
    running: tokio::sync::Mutex<Option<Running>>,
}

struct Running {
    port: u16,
    bind: Bind,
    credentials: Option<ProxyCredentials>,
    token: CancellationToken,
    task: JoinHandle<()>,
}

impl Running {
    async fn stop(self) {
        self.token.cancel();
        let _ = self.task.await;
    }
}

/// A device's status now, then after every change.
pub struct StatusUpdates {
    rx: watch::Receiver<CaptureStatus>,
}

impl StatusUpdates {
    /// The current status on the first call, then the status after each change. Changes that
    /// happen between calls are merged into the latest.
    pub async fn next(&mut self) -> Option<CaptureStatus> {
        self.rx.changed().await.ok()?;
        Some(self.rx.borrow_and_update().clone())
    }
}

/// Tether's network capture engine: an intercepting HTTP/HTTPS proxy per device and the record
/// of what went through each. Cloning is cheap and shares everything. It runs on the caller's
/// Tokio runtime and owns none; listeners keep running until [`Engine::stop`].
#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

impl Engine {
    /// Sets up the engine. Nothing is written and no port is opened until first use.
    pub fn new(config: EngineConfig) -> Result<Self, Error> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let roots = config
            .extra_root_certificates
            .iter()
            .map(|der| CertificateDer::from(der.clone()));
        let verifier =
            rustls_platform_verifier::Verifier::new_with_extra_roots(roots, Arc::clone(&provider))
                .map_err(|e| Error::Tls(e.to_string()))?;
        let upstream_tls = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .map_err(|e| Error::Tls(e.to_string()))?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_no_client_auth();
        let store = Store::new(
            config.max_requests_per_device,
            config.max_body_bytes,
            config.max_total_body_bytes_per_device,
        );
        Ok(Self {
            inner: Arc::new(Inner {
                config,
                store: Arc::new(store),
                provider,
                upstream_tls: Arc::new(upstream_tls),
                authority: Mutex::default(),
                devices: Mutex::default(),
                ports: tokio::sync::Mutex::const_new(()),
            }),
        })
    }

    fn devices(&self) -> MutexGuard<'_, HashMap<String, Arc<DeviceSlot>>> {
        self.inner.devices.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn slot(&self, device_id: &str) -> Arc<DeviceSlot> {
        let seed = self.inner.config.conditions_seed.unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos() as u64)
        });
        let mut devices = self.devices();
        Arc::clone(devices.entry(device_id.to_owned()).or_insert_with(|| {
            Arc::new(DeviceSlot {
                state: Arc::new(DeviceState::new(device_id, seed)),
                running: tokio::sync::Mutex::const_new(None),
            })
        }))
    }

    /// Starts the device's proxy and returns its port. The port is the one the device had last
    /// time when it is free. Does nothing when the device is already captured with this bind;
    /// with another bind the listener is reopened on the same port.
    pub async fn start(&self, device_id: &str, bind: Bind) -> Result<u16, Error> {
        self.start_with_port(device_id, bind, None).await
    }

    /// Like [`Engine::start`], but on `port` when given (failing if it is taken; 0 means any
    /// free port). The port is remembered for the device.
    pub async fn start_with_port(
        &self,
        device_id: &str,
        bind: Bind,
        port: Option<u16>,
    ) -> Result<u16, Error> {
        self.open(device_id, bind, port, None).await
    }

    /// Like [`Engine::start_with_port`], but the proxy asks every client for `credentials`
    /// before it sends anything on: with [`Bind::Lan`], other devices on the network cannot
    /// use it. The setup page still answers without them. When the device
    /// is already captured with other credentials, or none, the listener is reopened on the
    /// same port.
    pub async fn start_protected(
        &self,
        device_id: &str,
        bind: Bind,
        port: Option<u16>,
        credentials: ProxyCredentials,
    ) -> Result<u16, Error> {
        self.open(device_id, bind, port, Some(credentials)).await
    }

    async fn open(
        &self,
        device_id: &str,
        bind: Bind,
        port: Option<u16>,
        credentials: Option<ProxyCredentials>,
    ) -> Result<u16, Error> {
        let slot = self.slot(device_id);
        let mut running = slot.running.lock().await;
        let mut wanted = port;
        if let Some(current) = running.take() {
            if current.bind == bind
                && current.credentials == credentials
                && port.is_none_or(|p| p == current.port)
            {
                let port = current.port;
                *running = Some(current);
                return Ok(port);
            }
            wanted = wanted.or(Some(current.port));
            current.stop().await;
        }
        self.inner.authority()?;
        let listener = self
            .open_port(device_id, bind, wanted, port.is_some())
            .await?;
        let port = listener.local_addr().map_err(Error::port(0))?.port();
        let listener = tokio::net::TcpListener::from_std(listener).map_err(Error::port(port))?;

        slot.state.reset();
        let token = CancellationToken::new();
        let task = proxy::spawn_listener(
            Arc::clone(&self.inner),
            Arc::clone(&slot.state),
            listener,
            bind,
            credentials.as_ref().map(|c| Arc::new(Gate::new(c))),
            token.clone(),
        );
        slot.state.change_status(|s| {
            s.is_capturing = true;
            s.port = Some(port);
            s.bind = Some(bind);
        });
        *running = Some(Running {
            port,
            bind,
            credentials,
            token,
            task,
        });
        Ok(port)
    }

    /// Stops the device's proxy and closes its connections. What was recorded stays until
    /// [`Engine::clear`].
    pub async fn stop(&self, device_id: &str) {
        let slot = self.slot(device_id);
        let mut running = slot.running.lock().await;
        if let Some(current) = running.take() {
            current.stop().await;
        }
        slot.state.shaper.set(None);
        slot.state.change_status(|s| {
            s.is_capturing = false;
            s.port = None;
            s.bind = None;
            s.conditions = None;
        });
    }

    /// Applies network conditions to the device's traffic through its proxy, replacing any
    /// before; None lifts them. Only while capturing: stopping capture lifts them too.
    /// Conditions that change nothing count as none.
    pub async fn set_conditions(
        &self,
        device_id: &str,
        conditions: Option<Conditions>,
    ) -> Result<(), Error> {
        let conditions = conditions
            .map(Conditions::validated)
            .transpose()
            .map_err(Error::InvalidConditions)?
            .filter(|c| !c.is_neutral());
        let slot = self.slot(device_id);
        let running = slot.running.lock().await;
        if running.is_none() {
            return Err(Error::NotCapturing);
        }
        slot.state.shaper.set(conditions.clone());
        slot.state.change_status(|s| s.conditions = conditions);
        Ok(())
    }

    /// Stops every device's proxy.
    pub async fn stop_all(&self) {
        let ids: Vec<String> = self.devices().keys().cloned().collect();
        for id in ids {
            self.stop(&id).await;
        }
    }

    pub fn status(&self, device_id: &str) -> CaptureStatus {
        self.slot(device_id).state.status()
    }

    /// The status now, then after every change.
    pub fn status_updates(&self, device_id: &str) -> StatusUpdates {
        let mut rx = self.slot(device_id).state.subscribe();
        rx.mark_changed();
        StatusUpdates { rx }
    }

    /// Everything recorded for the device, oldest first.
    pub fn requests(&self, device_id: &str) -> Vec<Request> {
        self.inner.store.snapshot(device_id)
    }

    /// Shows `read` everything recorded for the device, oldest first, without copying it.
    /// Nothing can be recorded, for any device, until `read` returns, so it should only pick
    /// what it needs.
    pub fn read_requests<T>(&self, device_id: &str, read: impl FnOnce(&[&Request]) -> T) -> T {
        self.inner.store.read(device_id, read)
    }

    /// Puts a request on record as if it had come through the device's proxy, and returns its
    /// id. `request.id` is ignored.
    #[cfg(feature = "testing")]
    pub fn record(&self, request: Request) -> u64 {
        self.inner.store.insert(request)
    }

    /// One recorded request.
    pub fn request(&self, id: u64) -> Option<Request> {
        self.inner.store.get(id)
    }

    /// A snapshot of the device's requests, then every change, in order.
    pub fn subscribe(&self, device_id: &str) -> EventStream {
        self.inner.store.subscribe(device_id)
    }

    /// A request's body with its content encoding removed. None when the request has no such
    /// body, is a tunnel, is no longer recorded, or its body was dropped to keep the device
    /// within `max_total_body_bytes_per_device`.
    pub fn body(&self, id: u64, part: BodyPart) -> Option<Body> {
        let recorded = self.inner.store.recorded(id)?;
        let request = &recorded.request;
        if request.kind == RequestKind::Tunnel {
            return None;
        }
        let (capture, headers, size) = match part {
            BodyPart::Request => (
                &recorded.request_body,
                &request.request_headers,
                request.request_body_size,
            ),
            BodyPart::Response => (
                &recorded.response_body,
                &request.response_headers,
                request.response_body_size,
            ),
        };
        if size == 0 || capture.dropped {
            return None;
        }
        let (data, cut) = decode(
            &capture.data,
            find_header(headers, "content-encoding"),
            self.decode_limit(),
        );
        Some(Body {
            data,
            is_truncated: capture.truncated || cut,
            content_type: find_header(headers, "content-type").map(str::to_owned),
        })
    }

    fn decode_limit(&self) -> usize {
        self.inner
            .config
            .max_body_bytes
            .saturating_mul(16)
            .max(16 * 1024 * 1024)
    }

    /// Forgets the device's requests. Subscribers get an empty snapshot.
    pub fn clear(&self, device_id: &str) {
        self.inner.store.clear(device_id);
    }

    /// Writes the device's requests to `file` as a HAR 1.2 document (JSON), replacing what the
    /// file holds, and returns how many it wrote; with `ids`, only those. The requests are the
    /// ones recorded when the call starts, as they are then. On an error the file is left
    /// incomplete, so write to a temporary one and move it into place. Removing the file stops
    /// the export.
    pub fn export_har(
        &self,
        device_id: &str,
        ids: Option<&[u64]>,
        file: &Path,
    ) -> io::Result<usize> {
        let recorded = self.inner.store.recorded_for_device(device_id, ids);
        let mut out = BufWriter::with_capacity(64 * 1024, WhileNamed::create(file)?);
        let count = export::write_har(recorded, self.decode_limit(), &mut out)?;
        out.flush()?;
        Ok(count)
    }

    /// A `curl` command that repeats the request.
    pub fn curl_command(&self, id: u64) -> Result<String, Error> {
        let recorded = self
            .inner
            .store
            .recorded(id)
            .ok_or(Error::UnknownRequest(id))?;
        Ok(export::curl(&recorded))
    }

    /// Tether's root certificate as a PEM file, created on first use.
    pub fn root_certificate_path(&self) -> Result<PathBuf, Error> {
        Ok(self.inner.authority()?.cert_path().to_owned())
    }

    /// Tether's root certificate in DER form, created on first use.
    pub fn root_certificate_der(&self) -> Result<Vec<u8>, Error> {
        Ok(self.inner.authority()?.cert_der().to_vec())
    }

    /// Binds a listener: on `wanted` when given, else the device's remembered port when free,
    /// else the first free port from 9300, else any. Remembers the result.
    async fn open_port(
        &self,
        device_id: &str,
        bind: Bind,
        wanted: Option<u16>,
        exact: bool,
    ) -> Result<std::net::TcpListener, Error> {
        let _guard = self.inner.ports.lock().await;
        let path = self.inner.config.data_dir.join(PORTS_FILE);
        let mut saved = read_ports(&path);
        let remembered = saved.get(device_id).copied();
        let taken_by_others: Vec<u16> = saved
            .iter()
            .filter(|(id, _)| id.as_str() != device_id)
            .map(|(_, port)| *port)
            .collect();

        let mut candidates: Vec<u16> = Vec::new();
        candidates.extend(wanted);
        if !exact {
            candidates.extend(remembered);
            candidates.extend(FIRST_PORTS.filter(|p| !taken_by_others.contains(p)));
            candidates.push(0);
        }
        let mut last_error = None;
        for port in candidates {
            if port != 0 && port_answers(port).await {
                last_error = Some((port, io::Error::from(io::ErrorKind::AddrInUse)));
                continue;
            }
            match bind_listener(bind, port) {
                Ok(listener) => {
                    let actual = listener.local_addr().map_err(Error::port(port))?.port();
                    if remembered != Some(actual) {
                        saved.insert(device_id.to_owned(), actual);
                        write_ports(&path, &saved).map_err(|e| Error::data_dir(&path, e))?;
                    }
                    return Ok(listener);
                }
                Err(e) => last_error = Some((port, e)),
            }
        }
        let (port, source) =
            last_error.unwrap_or((0, io::Error::from(io::ErrorKind::AddrNotAvailable)));
        Err(Error::Port { port, source })
    }
}

/// True when something already accepts connections on the port on this Mac. Binding with
/// SO_REUSEADDR could otherwise shadow another program's listener.
async fn port_answers(port: u16) -> bool {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    matches!(
        tokio::time::timeout(
            Duration::from_millis(300),
            tokio::net::TcpStream::connect(addr)
        )
        .await,
        Ok(Ok(_))
    )
}

fn bind_listener(bind: Bind, port: u16) -> io::Result<std::net::TcpListener> {
    match bind {
        Bind::Loopback | Bind::Guest => {
            listen(SocketAddr::from((Ipv4Addr::LOCALHOST, port)), false)
        }
        Bind::Lan => listen(SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)), true).or_else(|e| {
            match e.kind() {
                io::ErrorKind::AddrInUse => Err(e),
                _ => listen(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)), false),
            }
        }),
    }
}

fn listen(addr: SocketAddr, dual_stack: bool) -> io::Result<std::net::TcpListener> {
    let socket = Socket::new(Domain::for_address(addr), Type::STREAM, Some(Protocol::TCP))?;
    if dual_stack {
        socket.set_only_v6(false)?;
    }
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    socket.listen(1024)?;
    Ok(socket.into())
}

fn read_ports(path: &Path) -> BTreeMap<String, u16> {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_ports(path: &Path, ports: &BTreeMap<String, u16>) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let bytes = serde_json::to_vec_pretty(ports).map_err(io::Error::other)?;
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

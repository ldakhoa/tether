//! The fleet hub: one address for a team, many Macs behind it.
//!
//! Each Mac keeps serving its own browser page on its loopback port and connects out to the hub
//! with [`tether_hub_link::Connector`]. The hub shows the team a list of the Macs and their
//! devices, and serves its own copy of the browser page under `/h/<id>/`. Of Mac `<id>` it asks,
//! over circuits the Mac opens on request, only the page's settings (`config.json`), its
//! WebSocket and the files it offers for download, and it passes those on as data, never as
//! anything a browser would run (see `http`). The hub never reads the remote protocol: the
//! encrypted session runs between the browser and the Mac, and the hub forwards its ciphertext.
//!
//! The hub decides who is a member (invite links that give a session cookie) and which Macs may
//! connect (host tokens), and it delivers the page, so it is trusted with those; it never needs
//! a device's picture or input in the clear, and it keeps none of it. `docs/fleet.md` says more.

use std::collections::HashSet;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::net::TcpListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinHandle;

mod access;
mod accounts;
pub mod admin;
pub mod administration;
mod admission_command;
mod alerts;
mod archive;
pub mod command;
mod components;
mod control;
pub mod device_tags;
mod fleet;
pub mod history;
mod http;
pub mod init;
mod inspections;
mod journal;
mod launch_defaults;
pub mod lend;
mod library;
mod mail;
mod notices;
pub mod operations;
pub mod origin;
mod page;
mod prompt;
mod public_https;
mod recent_log;
mod runs;
mod saves;
pub mod secrets;
pub mod service;
mod sessions;
pub mod settings;
mod shares;
mod sign_in_proxy;
pub mod status;
pub mod store;
pub mod unkept;
mod updates;
mod uploads;
mod webhooks;
pub mod webpage;

pub use fleet::{ACCOUNT_SESSIONS, INVITE_SESSIONS, SESSION_LIFETIME};
pub use http::{MAX_CONFIG_BYTES, attachment, download_name, page_policy};
use operations::LogLevel;
use origin::{Origin, OriginPolicy};
use store::StateDir;
pub use uploads::RATE_WINDOW as UPLOAD_RATE_WINDOW;

/// The port the hub listens on unless told otherwise.
pub use tether_hub_link::health::DEFAULT_PORT;

/// Rows of one page of a list when the request names no `limit`.
pub const BUILD_PAGE_SIZE: i64 = 20;
pub const RUN_PAGE_SIZE: i64 = 50;
/// Events `logs` and `events` show when the command names no `--lines`.
pub const EVENT_LINES: usize = 100;
/// How `usage` groups its figures when the command names no `--by`.
pub fn usage_group() -> &'static str {
    operations::usage::GroupBy::default().name()
}
/// The most connections served at once.
const MAX_CONNECTIONS: usize = 4096;
/// How long a client has to send a request's head.
const HEADER_TIMEOUT: Duration = Duration::from_secs(20);

/// One of the [`MAX_CONNECTIONS`]: each request carries its connection's, and an upgraded
/// connection (a WebSocket, a circuit) keeps holding it until it closes.
pub(crate) type ConnectionPermit = Arc<OwnedSemaphorePermit>;

static QUIET: AtomicBool = AtomicBool::new(false);
/// The [`operations::LogLevel`] in effect, as a number.
static LEVEL: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(LogLevel::Info as u8);

/// Sets how much is written to the hub's log, for the whole process.
pub fn set_log_level(level: LogLevel) {
    LEVEL.store(level as u8, Ordering::Relaxed);
}

pub(crate) fn level_enabled(level: LogLevel) -> bool {
    #[cfg(test)]
    if let Some(captured) = CAPTURED_LEVEL.get() {
        return level <= captured;
    }
    level as u8 <= LEVEL.load(Ordering::Relaxed)
}

// Every line of the log has a level, and is either for the hub's own computer or `open`: then an
// administrator token reads it from elsewhere too (`GET /api/v1/admin/logs`, see `recent_log`).
// The functions without `open` are for lines that say, or could say, an address, a path, a file, a
// person's name or address, or what another program wrote. When in doubt, a line stays here.

/// Writes a line about a failure to the hub's log, at every log level.
pub fn log_error(message: &str) {
    write_log(LogLevel::Error, message, false);
}

/// Writes a line to the hub's log about something that works less well than it should.
pub(crate) fn log_warn(message: &str) {
    write_log(LogLevel::Warn, message, false);
}

/// Writes a line to the hub's log (standard error). Never give it a token, cookie, invite
/// secret or pairing code.
pub fn log(message: &str) {
    write_log(LogLevel::Info, message, false);
}

/// Writes a line that may be read from another computer: IDs, codes, names of settings and fixed
/// words only.
pub(crate) fn log_open(level: LogLevel, message: &str) {
    write_log(level, message, true);
}

fn write_log(level: LogLevel, message: &str, open: bool) {
    if !level_enabled(level) {
        return;
    }
    recent_log::RECENT.add(fleet::now(), level, message, open);
    #[cfg(test)]
    if CAPTURED.with(|captured| {
        captured
            .borrow_mut()
            .as_mut()
            .map(|lines| lines.push(message.to_owned()))
            .is_some()
    }) {
        return;
    }
    if !QUIET.load(Ordering::Relaxed) {
        eprintln!(
            "{} {message}",
            chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ")
        );
    }
}

#[cfg(test)]
thread_local! {
    static CAPTURED: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
    static CAPTURED_LEVEL: std::cell::Cell<Option<LogLevel>> = const { std::cell::Cell::new(None) };
}

/// Runs `run`, and returns what it gave and the lines it logged on this thread instead.
#[cfg(test)]
pub(crate) fn capture_log<T>(run: impl FnOnce() -> T) -> (T, Vec<String>) {
    CAPTURED.with(|captured| *captured.borrow_mut() = Some(Vec::new()));
    let value = run();
    let lines = CAPTURED.with(|captured| captured.borrow_mut().take().unwrap_or_default());
    (value, lines)
}

/// As [`capture_log`], with the log level `level` for this thread.
#[cfg(test)]
pub(crate) fn capture_log_at<T>(level: LogLevel, run: impl FnOnce() -> T) -> (T, Vec<String>) {
    CAPTURED_LEVEL.set(Some(level));
    let captured = capture_log(run);
    CAPTURED_LEVEL.set(None);
    captured
}

/// Silences [`log`] for the whole process, for tests.
pub fn set_quiet(quiet: bool) {
    QUIET.store(quiet, Ordering::Relaxed);
}

/// How to run a hub.
#[derive(Clone, Debug)]
pub struct HubConfig {
    /// The address to listen on.
    pub listen: SocketAddr,
    /// The folder holding the hub's state (`hub.json`, `sessions.json`, `hub.sqlite3`).
    pub state_dir: PathBuf,
    /// The address people open, such as `https://fleet.example.com`, when the hub is reached
    /// through a proxy that serves HTTPS. Without one, the hub answers only on loopback names.
    pub public_origin: Option<String>,
    pub trusted_proxies: HashSet<IpAddr>,
    /// The folder of the built browser page, served under `/h/<id>/`. Without one, the hub lists
    /// the Macs but cannot open them: it never falls back to a Mac's own page.
    pub web_root: Option<PathBuf>,
    /// How long a device session on a Mac of the fleet waits for a holder who went away before
    /// it ends ([`tether_hub_link::sessions::DEFAULT_GRACE`] unless set). One value for the whole
    /// fleet, sent to each Mac when it connects.
    pub session_grace: Duration,
    /// The share of processor or memory use above which a Mac of the fleet hands out no free
    /// device ([`tether_hub_link::protocol::DEFAULT_LOAD_LIMIT_PERCENT`] unless set; `None` is
    /// no limit). One value for the fleet, sent to each Mac that keeps sessions.
    pub load_limit: Option<u32>,
    /// How many devices agents may keep started on one Mac; `None` lets each Mac work it out from
    /// its memory. A Mac's own `--agent-devices` wins over it.
    pub agent_devices: Option<u32>,
    /// How long the hub averages an upload's rate over before it ends one that is too slow
    /// ([`UPLOAD_RATE_WINDOW`] unless set).
    pub upload_window: Duration,
    /// The limits a booking and its queue keep, and what to show of the settings. A running hub
    /// follows the settings file for the limits no option or variable gave.
    pub settings: settings::Applied,
    /// How long the operational history is kept, and how much the hub logs.
    pub operations: operations::Settings,
}

/// Where the hub finds the browser page when no folder is given (see [`command::Settings`]):
/// `web/` beside the `bin/` folder `executable` is in (the standalone distribution's layout, and
/// the container image's), if it holds a built `index.html`. A folder that is given is checked
/// when the hub starts.
pub fn default_web_root(executable: Option<&std::path::Path>) -> Option<PathBuf> {
    let executable = std::fs::canonicalize(executable?).ok()?;
    let bin = executable.parent()?;
    if bin.file_name()? != "bin" {
        return None;
    }
    let root = bin.parent()?.join("web");
    root.join("index.html").is_file().then_some(root)
}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("{0}")]
    Config(String),
    #[error("{0}")]
    Io(#[from] io::Error),
}

/// Checks a configuration and returns the public origin it names.
pub fn check_config(config: &HubConfig) -> Result<Option<Origin>, StartError> {
    let public = match &config.public_origin {
        None => None,
        Some(text) => Some(Origin::parse(text).ok_or_else(|| {
            StartError::Config(format!(
                "“{text}” is not an origin. Give the address people open, such as https://fleet.example.com, without a path."
            ))
        })?),
    };
    if let Some(public) = &public
        && !public.secure
        && !origin::is_loopback_name(&public.host)
    {
        return Err(StartError::Config(
                "The public origin must use https://: invite links, cookies and the Macs' tokens would otherwise cross the network in the clear. Put a proxy that serves HTTPS in front of the hub.".into(),
            ));
    }
    if !config.listen.ip().is_loopback() && !public.as_ref().is_some_and(|public| public.secure) {
        return Err(StartError::Config(format!(
            "The hub would listen on {}, which other computers can reach over HTTP. Set --public-origin https://… for a reverse proxy, or listen on 127.0.0.1 and use --https with an imported certificate.",
            config.listen
        )));
    }
    Ok(public)
}

/// A running hub.
pub struct Hub {
    shared: Arc<fleet::Shared>,
    local: SocketAddr,
    accept: JoinHandle<()>,
    maintenance: JoinHandle<()>,
    webhooks: Option<JoinHandle<()>>,
    status: Option<JoinHandle<()>>,
    socket: SocketFile,
}

/// The status socket's file, removed when dropped: when the hub stops, or fails to start after
/// binding it.
struct SocketFile(Option<PathBuf>);

impl Drop for SocketFile {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Hub {
    /// Checks the configuration, binds the address and starts serving.
    pub async fn start(config: HubConfig) -> Result<Self, StartError> {
        Self::start_with_connection_limit(config, MAX_CONNECTIONS).await
    }

    /// [`Hub::start`] serving at most `limit` connections at once, for tests.
    #[doc(hidden)]
    pub async fn start_with_connection_limit(
        config: HubConfig,
        limit: usize,
    ) -> Result<Self, StartError> {
        Self::start_with_services(config, limit, None, None, None).await
    }

    async fn start_with_services(
        config: HubConfig,
        limit: usize,
        mailer: Option<mail::Mailer>,
        https: Option<access::listener::Listener>,
        tunnel: Option<access::tunnel::Tunnel>,
    ) -> Result<Self, StartError> {
        let public = check_config(&config)?;
        let page = match &config.web_root {
            Some(folder) => Some(webpage::WebPage::load(folder).map_err(StartError::Config)?),
            None => None,
        };
        let unusable = |error: io::Error| {
            StartError::Config(format!(
                "Cannot use the state folder {}: {error}. The hub needs a folder it can write to, on a disk with free space; choose one with --state-dir.",
                config.state_dir.display()
            ))
        };
        let state = StateDir::open(&config.state_dir).map_err(unusable)?;
        let status_listener = status::bind(state.path()).map_err(|error| match error {
            StartError::Io(error) => unusable(error),
            other => other,
        })?;
        let socket = SocketFile(
            status_listener
                .as_ref()
                .map(|_| status::socket_path(state.path())),
        );
        // After the status socket, which refuses a second hub on this folder: binding the tunnel
        // removes the folders an earlier run of this hub left.
        let tunnel = match tunnel {
            Some(tunnel) => Some(tunnel.bind(state.path()).map_err(StartError::Config)?),
            None => None,
        };
        let listener = TcpListener::bind(config.listen).await.map_err(|error| {
            let remedy = match error.kind() {
                io::ErrorKind::AddrInUse => {
                    " Another program uses that port, perhaps another hub. Stop it, or choose another port with --listen."
                }
                io::ErrorKind::AddrNotAvailable => {
                    " This computer does not have that address. Choose one it has with --listen."
                }
                _ => "",
            };
            StartError::Config(format!("Cannot listen on {}: {error}.{remedy}", config.listen))
        })?;
        let local = listener.local_addr()?;
        // Remembered for the links `host add` and `invite add` print.
        let opened = match &public {
            Some(public) => public.serialized(),
            None => format!("http://localhost:{}", local.port()),
        };
        state
            .update(|fleet| {
                fleet.public_origin = Some(opened);
                Ok::<_, io::Error>(())
            })
            .map_err(unusable)?;
        match &page {
            Some(page) => log(&format!(
                "serving the browser page from {} ({} files, {} KiB)",
                page.root().display(),
                page.file_count(),
                page.total_bytes() / 1024
            )),
            None => log_warn(
                "started without the browser page, so members cannot open a Mac: build it with `make standalone-web` in a Tether checkout and start the hub with --web-root build/standalone/web",
            ),
        }
        let history = history::History::open_keeping(
            state.path(),
            fleet::now(),
            config.settings.limits.load_history,
        )
        .map_err(|error| {
            StartError::Config(history::unopenable(
                &state.path().join(history::DATABASE_FILE),
                &error,
                true,
            ))
        })?;
        set_log_level(config.operations.log_level);
        let connector = webhooks::configure(&history)?;
        let mut shared = fleet::Shared::new(
            state,
            history,
            OriginPolicy::new(public),
            config.trusted_proxies,
            page,
            fleet::FleetRules {
                session_grace: config.session_grace,
                load_limit: config.load_limit,
                agent_devices: config.agent_devices,
            },
        )?;
        shared.mailer = mailer;
        shared.uploads = uploads::Uploads::with_window(config.upload_window);
        shared.apply_settings(config.settings.clone());
        shared.start_launch_defaults().map_err(StartError::Config)?;
        shared.operations = operations::Operations::new(config.operations.clone());
        let known = operations::events::origins(&shared.history.database(), journal::ORIGIN_LIMIT)
            .unwrap_or_default();
        shared.notices.events.know(&known);
        let shared = Arc::new(shared);
        shared.notices.events.record(journal::Event::Started, None);
        if shared.page.is_none() {
            shared.notices.events.record(journal::Event::NoPage, None);
        }
        // Both listeners use the same slots, including pending TLS handshakes.
        let https_status = https.as_ref().map(access::listener::Listener::status);
        let tunnel_status = tunnel.as_ref().map(access::tunnel::Bound::status);
        let info = status::HubInfo {
            listen: local,
            public_origin: config.public_origin.clone(),
            https: https_status.clone(),
            tunnel: tunnel_status,
            started_at: fleet::now(),
        };
        // Before the first connection is taken, which may ask for the status.
        let _ = shared.hub_info.set(info.clone());
        let accept = tokio::spawn({
            let shared = shared.clone();
            async move {
                let slots = Arc::new(Semaphore::new(limit));
                let plain = accept_loop(shared.clone(), listener, slots.clone(), None);
                // The tunnel's connections use the same slots too.
                let tunnel = {
                    let (shared, slots) = (shared.clone(), slots.clone());
                    async move {
                        if let Some(tunnel) = tunnel {
                            tunnel.serve(shared, slots).await;
                        }
                    }
                };
                if let Some(https) = https {
                    tokio::join!(plain, https.serve(shared, slots), tunnel);
                } else {
                    tokio::join!(plain, tunnel);
                }
            }
        });
        let webhooks = connector.map(|tls| tokio::spawn(webhooks::run(shared.clone(), tls)));
        // Alerts run on their own: no request, booking, cleanup or shutdown waits for them.
        match alerts::delivery::Internet::new() {
            Ok(network) => {
                tokio::spawn(alerts::run(shared.clone(), https_status, Arc::new(network)));
            }
            Err(_) => log_open(
                LogLevel::Error,
                "alerts are off: could not set up TLS for them",
            ),
        }
        let status = status_listener
            .map(|listener| tokio::spawn(status::serve(shared.clone(), listener, info)));
        let maintenance = tokio::spawn({
            let shared = shared.clone();
            async move {
                let mut tick = tokio::time::interval(Duration::from_secs(1));
                let mut ticks = 0u64;
                let mut failing = false;
                loop {
                    tokio::select! {
                        () = shared.shutdown.cancelled() => return,
                        _ = tick.tick() => {
                            for line in shared.notices.flush(std::time::Instant::now()) {
                                // How many were left out, of kinds that have fixed names.
                                log_open(LogLevel::Info, &line);
                            }
                            shared.refresh();
                            shared.follow_settings();
                            shared.follow_launch_defaults();
                            shared.follow_pools();
                            shared.sweep();
                            shared.tell_changes(tokio::time::Instant::now());
                            sign_in_proxy::tick(&shared);
                            ticks += 1;
                            if ticks.is_multiple_of(60) {
                                shared.mark_connected_seen();
                            }
                            shared.history.set_keep_days(shared.limits().load_history);
                            let writer = shared.clone();
                            let written = tokio::task::spawn_blocking(move || {
                                let now = fleet::now();
                                if ticks.is_multiple_of(10) {
                                    let database = writer.history.database();
                                    runs::expire_reports(&database, now)?;
                                    writer.watches.reconcile_runs(&database)?;
                                }
                                if ticks.is_multiple_of(60) {
                                    writer.save_token_uses()?;
                                    writer.retire_hosts();
                                }
                                writer.history.flush(now)
                            })
                            .await;
                            let events = shared.clone();
                            let _ = tokio::task::spawn_blocking(move || {
                                operations::write(&events, Some(fleet::now()), ticks % 3600 == 1);
                            })
                            .await;
                            // Said once when writing starts failing and once when it works again.
                            match written {
                                Ok(Err(error)) if !failing => {
                                    failing = true;
                                    shared.notices.events.record(journal::Event::HistoryFailed, None);
                                    log_error(&format!(
                                        "could not write the load history: {error}"
                                    ));
                                }
                                Ok(Ok(())) if failing => {
                                    failing = false;
                                    shared.notices.events.record(journal::Event::HistoryRecovered, None);
                                    log_open(LogLevel::Info, "writing the load history works again");
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
        });
        log(&format!("the hub listens on {local}"));
        log(&format!(
            "the hub answers to {}{}",
            shared.policy.answers_to(),
            match shared.policy.public() {
                Some(public) => format!(
                    "; people open it at {} (--public-origin)",
                    public.serialized()
                ),
                None => "; to open it under another name, give that address with --public-origin"
                    .to_owned(),
            }
        ));
        if !shared.trusted_proxies.is_empty() {
            let mut proxies: Vec<String> = shared
                .trusted_proxies
                .iter()
                .map(ToString::to_string)
                .collect();
            proxies.sort();
            log(&format!(
                "the hub takes X-Forwarded-For and X-Forwarded-Host from {} only (--trusted-proxies)",
                proxies.join(", ")
            ));
        }
        Ok(Self {
            shared,
            local,
            accept,
            maintenance,
            webhooks,
            status,
            socket,
        })
    }

    /// The address the hub listens on.
    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }

    /// Tells every Mac the hub is going away, closes every connection and stops listening.
    pub async fn shutdown(self) {
        self.shared
            .notices
            .events
            .record(journal::Event::Stopping, None);
        self.shared.disconnect_all();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while self.shared.has_connections() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        self.shared.shutdown.cancel();
        // The bookings end with the hub: their last events and usage go into the final write.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        while !self.shared.bookings.settled() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let _ = self.accept.await;
        let _ = self.maintenance.await;
        if let Some(webhooks) = self.webhooks {
            let _ = webhooks.await;
        }
        if let Some(status) = self.status {
            let _ = status.await;
        }
        drop(self.socket);
        let shared = self.shared.clone();
        if let Ok(Err(error)) = tokio::task::spawn_blocking(move || {
            operations::write(&shared, None, false);
            shared.save_token_uses()?;
            shared.history.flush_all()
        })
        .await
        {
            log_error(&format!("could not write the load history: {error}"));
        }
        log_open(LogLevel::Info, "the hub stopped");
    }
}

async fn accept_loop(
    shared: Arc<fleet::Shared>,
    listener: TcpListener,
    connections: Arc<Semaphore>,
    tls: Option<tokio::sync::watch::Receiver<access::listener::Live>>,
) {
    loop {
        let (stream, peer) = tokio::select! {
            () = shared.shutdown.cancelled() => return,
            accepted = listener.accept() => match accepted {
                Ok(accepted) => accepted,
                Err(_) => {
                    // Out of descriptors, most likely: let some connections end.
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            },
        };
        let Ok(permit) = connections.clone().try_acquire_owned() else {
            continue;
        };
        let permit: ConnectionPermit = Arc::new(permit);
        let _ = stream.set_nodelay(true);
        let shared = shared.clone();
        let acceptor = match &tls {
            Some(live) => {
                let Some(current) = live.borrow().current() else {
                    // A failed renewal must never cause a cleartext fallback.
                    continue;
                };
                Some(current)
            }
            None => None,
        };
        tokio::spawn(async move {
            match acceptor {
                None => serve_http(shared, permit, stream, http::Via::Plain(peer.ip())).await,
                Some(acceptor) => {
                    let result = tokio::select! {
                        _ = shared.shutdown.cancelled() => return,
                        result = tokio::time::timeout(Duration::from_secs(10), acceptor.accept(stream)) => result,
                    };
                    if let Ok(Ok(secure)) = result {
                        serve_http(shared, permit, secure, http::Via::Tls(peer.ip())).await;
                    }
                }
            }
        });
    }
}

async fn serve_http<S>(
    shared: Arc<fleet::Shared>,
    permit: ConnectionPermit,
    stream: S,
    via: http::Via,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let service = service_fn({
        let shared = shared.clone();
        let permit = permit.clone();
        move |mut request: hyper::Request<hyper::body::Incoming>| {
            request.extensions_mut().insert(permit.clone());
            http::handle_via(shared.clone(), request, via.clone())
        }
    });
    let connection = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_TIMEOUT)
        .max_buf_size(64 * 1024)
        .serve_connection(TokioIo::new(stream), service)
        .with_upgrades();
    tokio::pin!(connection);
    tokio::select! {
        _ = connection.as_mut() => {}
        () = shared.shutdown.cancelled() => {}
    }
    drop(permit);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(listen: &str, public: Option<&str>) -> HubConfig {
        HubConfig {
            listen: listen.parse().unwrap(),
            state_dir: PathBuf::from("/nonexistent"),
            public_origin: public.map(str::to_owned),
            trusted_proxies: HashSet::new(),
            web_root: None,
            session_grace: tether_hub_link::sessions::DEFAULT_GRACE,
            load_limit: Some(tether_hub_link::protocol::DEFAULT_LOAD_LIMIT_PERCENT),
            agent_devices: None,
            upload_window: uploads::RATE_WINDOW,
            settings: Default::default(),
            operations: Default::default(),
        }
    }

    #[test]
    fn refuses_to_listen_openly_without_https() {
        assert!(check_config(&config("127.0.0.1:48640", None)).is_ok());
        assert!(check_config(&config("[::1]:48640", None)).is_ok());
        assert!(check_config(&config("0.0.0.0:48640", None)).is_err());
        assert!(check_config(&config("0.0.0.0:48640", Some("http://fleet.example.com"))).is_err());
        assert!(check_config(&config("0.0.0.0:48640", Some("http://localhost:48640"))).is_err());
        assert!(check_config(&config("0.0.0.0:48640", Some("https://fleet.example.com"))).is_ok());
        assert!(
            check_config(&config(
                "127.0.0.1:48640",
                Some("https://fleet.example.com/x")
            ))
            .is_err()
        );
    }
}

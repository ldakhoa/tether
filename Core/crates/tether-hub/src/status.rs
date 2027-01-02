//! `status`: what the hub knows about its Macs, for the person who runs it.
//!
//! A running hub answers `status` over a Unix socket in its state folder, `hub.sock`, and
//! nowhere else. That keeps the question on the hub's own machine and with the owner of the
//! state folder: the folder is readable by its owner only, the socket is too, and the hub also
//! checks that the program on the other end runs as the same user as the hub. A web page in a
//! browser cannot open a Unix socket, so nothing a page does reaches it, and the hub's HTTP
//! address answers no `status` at all (its `Host` and `Origin` checks are unchanged).
//!
//! When no hub answers, `status` says so and prints what the state folder knows: the Macs, when
//! each was last seen and its last minute of load.
//!
//! The answer is JSON (`status --json` prints it as it comes):
//!
//! ```json
//! {
//!   "hub": { "running": true, "version": "…", "listen": "127.0.0.1:48640", "started_at": 0,
//!            "database": { "path": "…/hub.sqlite3", "bytes": 0 } },
//!   "hosts": [ { "id": "studio-mac", "name": "Studio Mac", "connected": true,
//!                "tether_version": "…", "last_seen": 0, "level": "calm",
//!                "load": { "cpu": 12.5, "memory": 61.0, "memory_total_bytes": 0,
//!                          "starting_device": false, "reported_at": 0, "stale": false },
//!                "free": 2, "total": 4, "sessions": true,
//!                "devices": [ { "id": "…", "name": "…", "kind": "simulator", "platform": "iOS",
//!                               "os_version": "26.0", "state": "booted",
//!                               "session": { "state": "held", "holder": "member",
//!                                            "member": { "id": "m_…", "name": "…" },
//!                                            "since": 0 } } ] } ]
//! }
//! ```
//!
//! The same socket takes the owner's requests about iOS runtimes and Android images
//! (`/v1/components`, see `crate::components`), and what an administrator does without the fleet
//! page (`/v1/admin/…`, see [`crate::administration`]). Nothing else there changes anything.
//!
//! `sessions` says whether the Mac keeps one person per device. On such a Mac a device without
//! `session` is free; a session's `state` is `held` or `waiting` (with `until`), and its
//! `holder` is `member` (with `member`), `local` (someone who paired at that Mac, never named) or
//! `agent`. A Mac from before sessions says nothing about them.

use std::io::{self, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tether_update::{Stage, Version};
use tokio::net::{UnixListener, UnixStream};

use crate::StartError;
use crate::administration::{self, Action, By};
use crate::fleet::{Shared, now};
use crate::history::History;
use crate::store::StateDir;

/// The socket's file name in the state folder.
pub const SOCKET_FILE: &str = "hub.sock";
/// The longest path a Unix socket may have, with room for the terminating zero (macOS's limit
/// is the lower of the two systems').
const MAX_SOCKET_PATH: usize = 103;
/// How long `status` waits for the hub.
const STATUS_TIMEOUT: Duration = Duration::from_secs(5);
/// The largest request, mostly names of Macs, holds or tokens.
const MAX_ASK: usize = administration::MAX_BODY;

/// The socket's path for a state folder.
pub fn socket_path(state: &Path) -> PathBuf {
    state.join(SOCKET_FILE)
}

/// What the hub says about itself in `status`.
#[derive(Debug, Clone)]
pub struct HubInfo {
    pub listen: std::net::SocketAddr,
    pub public_origin: Option<String>,
    pub https: Option<tokio::sync::watch::Receiver<Value>>,
    /// The SSH tunnel's state (`--tunnel`), when there is one.
    pub tunnel: Option<tokio::sync::watch::Receiver<Value>>,
    pub started_at: i64,
}

fn already_running(state: &Path) -> StartError {
    StartError::Config(format!(
        "Another hub is running with the state folder {}. Stop it first, or give this one a folder of its own.",
        state.display()
    ))
}

/// Hold the folder itself for the lifetime of the server. A long path has no socket, and
/// `hub.lock` must remain available to commands that update a running hub's roster.
pub(crate) fn claim(state: &Path) -> Result<std::fs::File, StartError> {
    let folder = std::fs::File::open(state)?;
    match folder.try_lock() {
        Ok(()) => Ok(folder),
        Err(std::fs::TryLockError::WouldBlock) => Err(already_running(state)),
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

/// Retain the directory entry's identity, not just the expected socket name.
/// Another run may have put its own listener there by the time cleanup runs.
#[derive(PartialEq, Eq)]
pub(crate) struct SocketNode {
    path: PathBuf,
    device: u64,
    inode: u64,
}

impl SocketNode {
    pub(crate) fn remove(&self) -> io::Result<()> {
        match socket_at(&self.path)? {
            Some(current) if &current == self => std::fs::remove_file(&self.path),
            Some(_) => Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "socket changed before cleanup",
            )),
            None => Ok(()),
        }
    }
}

/// A file or link at the expected name is not a socket from an earlier run.
pub(crate) fn socket_at(path: &Path) -> io::Result<Option<SocketNode>> {
    match path.symlink_metadata() {
        Ok(file)
            if file.file_type().is_socket()
                && file.uid() == tether_service::files::current_user() =>
        {
            Ok(Some(SocketNode {
                path: path.to_owned(),
                device: file.dev(),
                inode: file.ino(),
            }))
        }
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "{} is not a socket owned by this user. Move it aside first.",
                path.display()
            ),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Only a refused connection proves an old socket is no longer listening.
pub(crate) fn stale_socket(path: &Path) -> io::Result<Option<SocketNode>> {
    let Some(node) = socket_at(path)? else {
        return Ok(None);
    };
    // An older hub may have bound this socket through a shorter path, without
    // taking the folder lock. The length limit says nothing about its liveness.
    if path.as_os_str().len() > MAX_SOCKET_PATH {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Cannot check the existing socket at {}. Stop any earlier hub and use a shorter state folder path.",
                path.display()
            ),
        ));
    }
    match std::os::unix::net::UnixStream::connect(path) {
        Ok(_) => Err(io::ErrorKind::AddrInUse.into()),
        Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => Ok(Some(node)),
        Err(error) => Err(error),
    }
}

/// Binds the status socket in `state`. A socket left by a hub that ended without cleaning up is
/// replaced; one a hub still answers on means two hubs would share the state folder, which is
/// refused. None, after a line in the log, when the folder's path is too long for a socket.
pub fn bind(state: &Path) -> Result<Option<UnixListener>, StartError> {
    let path = socket_path(state);
    match stale_socket(&path) {
        Ok(Some(stale)) => stale.remove()?,
        Ok(None) => {}
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
            return Err(already_running(state));
        }
        Err(error) => return Err(error.into()),
    }
    if path.as_os_str().len() > MAX_SOCKET_PATH {
        crate::log_warn(&format!(
            "the state folder's path is too long for the status socket ({} bytes; at most {MAX_SOCKET_PATH}), so `status` cannot reach this hub",
            path.as_os_str().len()
        ));
        return Ok(None);
    }
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    Ok(Some(listener))
}

/// Answers `status` on `listener` until the hub shuts down.
pub async fn serve(shared: Arc<Shared>, listener: UnixListener, info: HubInfo) {
    // SAFETY: geteuid has no preconditions and cannot fail.
    let owner = unsafe { libc::geteuid() };
    let info = Arc::new(info);
    loop {
        let stream = tokio::select! {
            () = shared.shutdown.cancelled() => return,
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => stream,
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            },
        };
        // The folder already keeps others out; this keeps out anyone it lets through.
        if stream.peer_cred().map(|peer| peer.uid()).ok() != Some(owner) {
            continue;
        }
        let shared = shared.clone();
        let info = info.clone();
        tokio::spawn(async move {
            let service = service_fn(move |request: Request<hyper::body::Incoming>| {
                let shared = shared.clone();
                let info = info.clone();
                async move { Ok::<_, std::convert::Infallible>(answer(&shared, &info, request).await) }
            });
            let connection = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service);
            let _ = tokio::time::timeout(STATUS_TIMEOUT * 2, connection).await;
        });
    }
}

async fn answer(
    shared: &Arc<Shared>,
    info: &HubInfo,
    request: Request<hyper::body::Incoming>,
) -> Response<Full<Bytes>> {
    let path = request.uri().path().to_owned();
    let action = path
        .strip_prefix("/v1/admin/")
        .and_then(|rest| Action::parse(request.method(), rest));
    let (status, mut body) = if let Some(action) = action {
        administer(shared, action, request).await
    } else {
        match (request.method(), path.as_str()) {
            (&Method::GET, "/v1/status") => {
                // It reads the database, which a slow query may hold for a while.
                let (shared, info) = (shared.clone(), info.clone());
                match tokio::task::spawn_blocking(move || live(&shared, &info)).await {
                    Ok(status) => (StatusCode::OK, status),
                    Err(_) => (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        json!({ "error": "The status could not be read." }),
                    ),
                }
            }
            (&Method::GET, "/v1/logs") if request.uri().query().is_none() => {
                (StatusCode::OK, shared.notices.events.snapshot())
            }
            (&Method::GET, "/v1/components") => {
                shared.refresh();
                (StatusCode::OK, crate::components::overview(shared))
            }
            (&Method::POST, "/v1/components") => match read_ask(request.into_body()).await {
                Ok(ask) => begun(crate::components::begin(shared, &ask, None)),
                Err(refused) => refused,
            },
            (&Method::GET, path) if path.starts_with("/v1/components/") => {
                match shared.components.view(&path["/v1/components/".len()..]) {
                    Some(view) => (StatusCode::OK, view),
                    None => (StatusCode::NOT_FOUND, json!({ "error": "Nothing here." })),
                }
            }
            (&Method::POST, "/v1/updates") => match read_ask(request.into_body()).await {
                Ok(ask) => begun(crate::updates::begin(shared, &ask, &By::Local)),
                Err(refused) => refused,
            },
            (&Method::GET, path) if path.starts_with("/v1/updates/") => {
                match shared.updates.view(&path["/v1/updates/".len()..]) {
                    Some(view) => (StatusCode::OK, view),
                    None => (StatusCode::NOT_FOUND, json!({ "error": "Nothing here." })),
                }
            }
            (&Method::GET, "/v1/admission") => (
                StatusCode::OK,
                match shared.admission_runs.said() {
                    Some(said) => json!({"at": said.at, "reason": said.reason, "text": said.text}),
                    None => json!({}),
                },
            ),
            _ => (StatusCode::NOT_FOUND, json!({ "error": "Nothing here." })),
        }
    };
    crate::http::describe(status, &mut body);
    let mut response = Response::new(Full::new(Bytes::from(body.to_string())));
    *response.status_mut() = status;
    response.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("application/json"),
    );
    response
}

/// Does what the owner of the state folder asks with `tether hub holds`, `release`, `settings`,
/// `token` and `device`.
async fn administer(
    shared: &Arc<Shared>,
    action: Action,
    request: Request<hyper::body::Incoming>,
) -> administration::Answer {
    let text = match administration::in_words(request.uri().query()) {
        Ok(text) => text,
        Err(refused) => return refused,
    };
    let body = if action.takes_body() {
        read(request.into_body()).await
    } else {
        None
    };
    administration::run(shared, &By::Local, action, text, body).await
}

/// The JSON of a small request; None when it cannot be read.
async fn read(body: hyper::body::Incoming) -> Option<Value> {
    let body = http_body_util::Limited::new(body, MAX_ASK).collect().await;
    serde_json::from_slice(&body.ok()?.to_bytes()).ok()
}

/// Reads what the owner of the state folder asks of the Macs, who may do at least as much as an
/// administrator.
async fn read_ask<T: serde::de::DeserializeOwned>(
    body: hyper::body::Incoming,
) -> Result<T, (StatusCode, Value)> {
    read(body)
        .await
        .and_then(|ask| serde_json::from_value(ask).ok())
        .ok_or_else(|| {
            let error = json!({ "error": "The hub cannot read the request." });
            (StatusCode::BAD_REQUEST, error)
        })
}

/// The answer to a request the hub took, or did not.
fn begun(view: Result<Value, crate::components::NotTaken>) -> (StatusCode, Value) {
    match view {
        Ok(view) => (StatusCode::ACCEPTED, view),
        Err(refused) => (refused.status, refused.body()),
    }
}

/// The running hub's answer.
pub(crate) fn live(shared: &Shared, info: &HubInfo) -> Value {
    let grace = *shared.disconnect_grace.borrow();
    let mut status = json!({
        "hub": {
            "running": true,
            "version": env!("CARGO_PKG_VERSION"),
            "listen": info.listen.to_string(),
            "public_origin": info.public_origin,
            "https": info.https.as_ref().map(|status| status.borrow().clone()),
            "tunnel": info.tunnel.as_ref().map(|status| status.borrow().clone()),
            "started_at": info.started_at,
            // How long a device session waits for a holder who went away, on every Mac.
            "session_grace_seconds": grace.unwrap_or(shared.session_grace.as_secs()),
            "default_grace_seconds": shared.session_grace.as_secs(),
            // Above this share of processor or memory use a Mac hands out no free device; null
            // is no limit. The agents' cap per Mac; null lets each Mac work it out.
            "load_limit_percent": shared.load_limit,
            "agent_devices": shared.agent_devices,
            // The settings that differ from their default, by key, and none of the paths: the
            // limits as they are now, the others as the hub started.
            "settings": shared.settings_shown(),
            "database": {
                "path": shared.history.path().display().to_string(),
                "bytes": shared.history.size_bytes(),
            },
        },
        "hosts": shared.operator_listing(),
        // Who holds a device and who waits for one (see `operations::bookings::overview`).
        "bookings": crate::operations::bookings::overview(
            shared,
            crate::operations::bookings::OVERVIEW_LIMIT,
        ),
        // Whether the event history cannot be written now: `logs` then shows only what was saved.
        "eventHistory": {"failing": shared.operations.failing()},
    });
    administration::status::add_work(shared, &mut status);
    status
}

/// What the state folder knows when no hub runs.
pub fn offline(state: &StateDir) -> Result<Value, String> {
    let fleet = state.load().map_err(|error| error.to_string())?;
    let history = History::open_to_read(state.path()).map_err(|error| {
        crate::history::unopenable(
            &state.path().join(crate::history::DATABASE_FILE),
            &error,
            false,
        )
    })?;
    let last_seen = history.as_ref().map(History::last_seen).unwrap_or_default();
    let hosts: Vec<Value> = fleet
        .hosts
        .iter()
        .map(|record| {
            let latest = history
                .as_ref()
                .and_then(|history| history.latest(&record.id).ok().flatten());
            json!({
                "id": record.id,
                "name": record.name,
                "connected": false,
                "agent_draining": record.drain_agents,
                "agent_slots": null,
                "tether_version": null,
                "last_seen": last_seen.get(&record.id),
                "level": "unknown",
                "load": null,
                "last_sample": latest.map(|sample| json!({
                    "at": sample.at,
                    "cpu": crate::fleet::round1(sample.cpu),
                    "memory": crate::fleet::round1(sample.memory),
                    "memory_total_bytes": sample.memory_total_bytes,
                })),
                "free": null,
                "total": null,
                "devices": [],
            })
        })
        .collect();
    Ok(json!({
        "hub": {
            "running": false,
            // What `settings.json` sets beyond the defaults; null when the file cannot be used.
            "settings": crate::settings::shown_in_file(state.path()).ok(),
            "database": history.as_ref().map(|history| json!({
                "path": history.path().display().to_string(),
                "bytes": history.size_bytes(),
                "unread_changes": history.unread_changes(),
            })),
        },
        "hosts": hosts,
    }))
}

/// Why a running hub's answer could not be had.
#[derive(Debug)]
pub enum AskError {
    /// No hub answers on the socket (there is none, or it is left from a hub that ended).
    NotRunning(String),
    /// A hub answered, but not as expected.
    Failed(String),
}

/// The most the recent events of a running hub may come to: every one of them with the most tags
/// it can carry (a test in `journal` builds that answer).
pub(crate) const LOG_SNAPSHOT_LIMIT: usize = 2 * 1024 * 1024;

/// Asks the hub running with state folder `state` for its status.
pub async fn ask(state: &Path) -> Result<Value, AskError> {
    query(state, "/v1/status").await
}

pub(crate) async fn query(state: &Path, route: &str) -> Result<Value, AskError> {
    match request(state, Method::GET, route, Bytes::new()).await? {
        (StatusCode::OK, value) => Ok(value),
        (status, _) => Err(AskError::Failed(format!("the hub answered {status}"))),
    }
}

/// Sends one request to the hub running with state folder `state`. An answer that is no JSON is
/// null, unless it is meant to be a success.
pub(crate) async fn request(
    state: &Path,
    method: Method,
    route: &str,
    body: Bytes,
) -> Result<(StatusCode, Value), AskError> {
    let path = socket_path(state);
    if path.as_os_str().len() > MAX_SOCKET_PATH {
        return Err(AskError::NotRunning(format!(
            "the state folder's path is too long for the status socket ({} bytes; at most {MAX_SOCKET_PATH})",
            path.as_os_str().len()
        )));
    }
    let exchange = async {
        let stream = UnixStream::connect(&path).await.map_err(|error| {
            AskError::NotRunning(format!("nothing answers on {}: {error}", path.display()))
        })?;
        let failed = |error: hyper::Error| AskError::Failed(error.to_string());
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .map_err(failed)?;
        tokio::spawn(connection);
        let request = Request::builder()
            .method(method)
            .uri(route)
            .header(http::header::HOST, "localhost")
            .body(Full::new(body))
            .expect("a valid request");
        let response = sender.send_request(request).await.map_err(failed)?;
        let status = response.status();
        let body = if route == "/v1/logs" {
            http_body_util::Limited::new(response.into_body(), LOG_SNAPSHOT_LIMIT)
                .collect()
                .await
                .map_err(|e| AskError::Failed(e.to_string()))?
                .to_bytes()
        } else {
            response
                .into_body()
                .collect()
                .await
                .map_err(failed)?
                .to_bytes()
        };
        match serde_json::from_slice(&body) {
            Ok(value) => Ok((status, value)),
            Err(_) if !status.is_success() => Ok((status, Value::Null)),
            Err(error) => Err(AskError::Failed(error.to_string())),
        }
    };
    match tokio::time::timeout(STATUS_TIMEOUT, exchange).await {
        Ok(result) => result,
        Err(_) => Err(AskError::Failed(format!(
            "the hub did not answer within {} seconds",
            STATUS_TIMEOUT.as_secs()
        ))),
    }
}

/// Runs `status` for the state folder: the running hub's answer, or what the folder knows, as a
/// table or as JSON.
pub async fn run(state: &StateDir, json_output: bool, out: &mut impl Write) -> Result<(), String> {
    let (status, why_offline) = match ask(state.path()).await {
        Ok(status) => (status, None),
        Err(AskError::NotRunning(why)) => (offline(state)?, Some(why)),
        Err(AskError::Failed(why)) => {
            return Err(format!(
                "The hub with the state folder {} did not answer: {why}.",
                state.path().display()
            ));
        }
    };
    let written = if json_output {
        writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(&status).unwrap_or_default()
        )
    } else {
        write_table(
            &status,
            Some(state.path()),
            why_offline.as_deref(),
            now(),
            out,
        )
        .and_then(|()| administration::status::write_work(&status, now(), out))
        .and_then(|()| crate::operations::bookings::write_overview(&status, out))
        .and_then(|()| match crate::operations::history_warning(&status) {
            Some(warning) => writeln!(out, "\n{warning}"),
            None => Ok(()),
        })
    };
    written.map_err(|error| error.to_string())
}

/// The status as text: a line about the hub, a table of the Macs, and each connected Mac's
/// devices. `state` is the state folder; None for a reader on another computer, who is told no
/// paths.
pub fn write_table(
    status: &Value,
    state: Option<&Path>,
    why_offline: Option<&str>,
    now: i64,
    out: &mut impl Write,
) -> io::Result<()> {
    let hub = &status["hub"];
    let database = match (
        hub["database"]["path"].as_str(),
        hub["database"]["bytes"].as_u64(),
    ) {
        (Some(path), Some(bytes)) => format!("Load history: {} in {path}.", size(bytes)),
        (None, Some(bytes)) => format!("Load history: {}.", size(bytes)),
        _ => "No load history yet.".to_owned(),
    };
    let database = if hub["database"]["unread_changes"] == true {
        format!(
            "{database} Its latest changes are not shown: they wait in the file beside it whose name ends in -wal, which can be read only in a folder that may be written to."
        )
    } else {
        database
    };
    if hub["running"] == true {
        writeln!(
            out,
            "The hub is running on {}, started {}. {database}",
            hub["listen"].as_str().unwrap_or("?"),
            ago(hub["started_at"].as_i64(), now),
        )?;
        write_tunnel(&hub["tunnel"], now, out)?;
    } else {
        writeln!(
            out,
            "No hub is running with the state folder {} ({}). What the folder knows:",
            state.unwrap_or(Path::new("?")).display(),
            why_offline.unwrap_or("no answer"),
        )?;
        writeln!(out, "{database}")?;
    }
    let hosts = status["hosts"].as_array().cloned().unwrap_or_default();
    writeln!(out)?;
    if hosts.is_empty() {
        writeln!(out, "No Macs. Add one with: host add <name>")?;
        return Ok(());
    }
    let mut from_history = false;
    let mut rows = vec![[
        "MAC".to_owned(),
        "NAME".to_owned(),
        "CONNECTED".to_owned(),
        "LOAD".to_owned(),
        "CPU".to_owned(),
        "MEMORY".to_owned(),
        "FREE".to_owned(),
        "LAST SEEN".to_owned(),
    ]];
    for host in &hosts {
        let connected = host["connected"] == true;
        let load = &host["load"];
        let fresh = load.is_object() && load["stale"] != true;
        let (level, cpu, memory) = if fresh {
            (
                host["level"].as_str().unwrap_or("unknown").to_owned(),
                percent(&load["cpu"]),
                format!(
                    "{} of {}",
                    percent(&load["memory"]),
                    size(load["memory_total_bytes"].as_u64().unwrap_or(0))
                ),
            )
        } else if let Some(sample) = host["last_sample"].as_object() {
            from_history = true;
            (
                "-".to_owned(),
                percent(&sample["cpu"]),
                percent(&sample["memory"]),
            )
        } else if connected && load.is_object() {
            (
                "no recent report".to_owned(),
                "-".to_owned(),
                "-".to_owned(),
            )
        } else if connected {
            ("not reported".to_owned(), "-".to_owned(), "-".to_owned())
        } else {
            ("-".to_owned(), "-".to_owned(), "-".to_owned())
        };
        let free = match (host["free"].as_u64(), host["total"].as_u64()) {
            (Some(free), Some(total)) if connected => format!("{free}/{total}"),
            _ => "-".to_owned(),
        };
        rows.push([
            host["id"].as_str().unwrap_or_default().to_owned(),
            host["name"].as_str().unwrap_or_default().to_owned(),
            if connected { "yes" } else { "no" }.to_owned(),
            level,
            cpu,
            memory,
            free,
            if connected {
                "now".to_owned()
            } else {
                ago(host["last_seen"].as_i64(), now)
            },
        ]);
    }
    write_rows(&rows, "", out)?;
    for host in hosts.iter().filter(|host| host["agent_draining"] == true) {
        let slots = host["agent_slots"]
            .as_u64()
            .map_or_else(|| "unknown".to_owned(), |count| count.to_string());
        writeln!(
            out,
            "{} agents draining, outstanding slots {slots}",
            plain(host["id"].as_str().unwrap_or_default())
        )?;
    }
    write_kept(&hosts, now, out)?;
    for (at, host) in hosts.iter().enumerate() {
        // The workers of a machine have one update, and one line for it.
        let machine = &host["update_machine"];
        let same = |other: &&Value| machine.is_string() && other["update_machine"] == *machine;
        if !hosts[..at].iter().any(|other| same(&other)) {
            let others = hosts[at + 1..].iter().filter(same);
            let ids = std::iter::once(host).chain(others).map(|host| &host["id"]);
            let ids: Vec<_> = ids
                .map(|id| plain(id.as_str().unwrap_or_default()))
                .collect();
            write_update(&ids.join(", "), host, out)?;
        }
    }
    if from_history {
        writeln!(
            out,
            "\nCPU and MEMORY without a load: each Mac's last minute in the load history."
        )?;
    }
    for host in hosts.iter().filter(|host| host["connected"] == true) {
        let devices = host["devices"].as_array().cloned().unwrap_or_default();
        writeln!(out)?;
        writeln!(
            out,
            "{} ({}{}):",
            plain(host["name"].as_str().unwrap_or_default()),
            plain(host["id"].as_str().unwrap_or_default()),
            host["system"]
                .as_str()
                .map(|system| format!(", {}", plain(system)))
                .unwrap_or_default()
        )?;
        if devices.is_empty() {
            writeln!(out, "  No devices.")?;
            continue;
        }
        let sessions = host["sessions"] == true;
        let mut rows = vec![[
            "DEVICE".to_owned(),
            "PLATFORM".to_owned(),
            "KIND".to_owned(),
            "STATE".to_owned(),
            if sessions { "SESSION" } else { "" }.to_owned(),
        ]];
        for device in devices {
            let platform = [&device["platform"], &device["os_version"]]
                .iter()
                .filter_map(|value| value.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            rows.push([
                device["name"].as_str().unwrap_or_default().to_owned(),
                platform,
                device["kind"].as_str().unwrap_or_default().to_owned(),
                device["state"].as_str().unwrap_or_default().to_owned(),
                if sessions {
                    session_text(&device["session"], now)
                } else {
                    String::new()
                },
            ]);
        }
        write_rows(&rows, "  ", out)?;
    }
    Ok(())
}

/// Why Macs that were away for as long as `host-retention` allows are still on the list.
pub(crate) fn write_kept(hosts: &[Value], now: i64, out: &mut impl Write) -> io::Result<()> {
    for host in hosts {
        if let Some(kept) = host["kept_because"].as_str() {
            let away = match host["last_seen"].as_i64() {
                None => "never connected".to_owned(),
                seen => format!("was last seen {}", ago(seen, now)),
            };
            writeln!(
                out,
                "{} {away} and stays on the list: {}. Remove it yourself if it is gone.",
                plain(host["id"].as_str().unwrap_or_default()),
                crate::fleet::retiring::why(kept),
            )?;
        }
    }
    Ok(())
}

/// Which version a Mac runs, which it could, and how far its update is or why it failed.
/// `id` names the Mac, or the workers of one machine.
fn write_update(id: &str, host: &Value, out: &mut impl Write) -> io::Result<()> {
    let version = |value: &Value| value.as_str().map_or_else(|| "?".to_owned(), plain);
    let runs = version(&host["tether_version"]);
    let newest = host["newest_version"].as_str().and_then(Version::parse);
    if let Some(newest) = newest.filter(|new| Version::parse(&runs).is_some_and(|own| own < *new)) {
        writeln!(out, "{id} runs Tether {runs}; {newest} is out")?;
    }
    let stage = |update: &Value| {
        serde_json::from_value::<Stage>(update["stage"].clone()).unwrap_or_default()
    };
    let update = &host["updating"];
    if update.is_object() {
        writeln!(
            out,
            "{id} updating Tether from {runs} to {}: {}",
            version(&update["version"]),
            stage(update).spoken()
        )?;
    }
    let failed = &host["update_failed"];
    if failed.is_object() {
        writeln!(
            out,
            "{id} update of Tether to {} failed ({}). {}",
            version(&failed["version"]),
            stage(failed).word(),
            plain(failed["message"].as_str().unwrap_or_default())
        )?;
    }
    Ok(())
}

/// Who holds a device, for the status table: `free`, `Test team, for 12 min`, `an agent, for
/// 3 min`, `someone at that Mac, for 1 h 5 min`, or `waiting for Test team, 4 min left`.
pub fn session_text(session: &Value, now: i64) -> String {
    if !session.is_object() {
        return "free".to_owned();
    }
    let holder = match session["holder"].as_str() {
        Some("member") => session["member"]["name"]
            .as_str()
            .unwrap_or("a member")
            .to_owned(),
        Some("local") => "someone at that Mac".to_owned(),
        Some("agent") => "an agent".to_owned(),
        _ => "someone".to_owned(),
    };
    match (session["state"].as_str(), session["until"].as_i64()) {
        (Some("waiting"), Some(until)) => {
            format!("waiting for {holder}, {} left", span(until - now))
        }
        _ => {
            let since = session["since"].as_i64().unwrap_or(now);
            format!("{holder}, for {}", span(now - since))
        }
    }
}

/// A span of seconds as people read it: `under a minute`, `12 min`, `1 h 5 min`.
pub(crate) fn span(seconds: i64) -> String {
    let minutes = seconds.max(0) / 60;
    match minutes {
        0 => "under a minute".to_owned(),
        1..60 => format!("{minutes} min"),
        _ if minutes % 60 == 0 => format!("{} h", minutes / 60),
        _ => format!("{} h {} min", minutes / 60, minutes % 60),
    }
}

/// `text` as it is safe to print: a Mac names its devices, and a name may hold characters that
/// move the cursor, clear the screen or otherwise drive the terminal of whoever reads `status`.
/// Each such character is printed as `?`.
pub(crate) fn plain(text: &str) -> String {
    text.chars()
        .map(|character| {
            if character.is_control() {
                '?'
            } else {
                character
            }
        })
        .collect()
}

pub(crate) fn write_rows<const N: usize>(
    rows: &[[String; N]],
    indent: &str,
    out: &mut impl Write,
) -> io::Result<()> {
    let rows: Vec<[String; N]> = rows
        .iter()
        .map(|row| row.each_ref().map(|cell| plain(cell)))
        .collect();
    let rows = &rows;
    let widths: Vec<usize> = (0..N)
        .map(|column| {
            rows.iter()
                .map(|row| row[column].chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    for row in rows {
        let mut line = indent.to_owned();
        for (column, cell) in row.iter().enumerate() {
            if column + 1 == N {
                line.push_str(cell);
            } else {
                line.push_str(&format!("{cell:<width$}  ", width = widths[column]));
            }
        }
        writeln!(out, "{}", line.trim_end())?;
    }
    Ok(())
}

fn percent(value: &Value) -> String {
    value
        .as_f64()
        .map_or_else(|| "-".to_owned(), |value| format!("{value:.0}%"))
}

/// A size in bytes as people read it: `4.2 MB`, `32 GB`.
pub(crate) fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 || value >= 10.0 || value.fract() < 0.05 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// A time in UTC, to the minute.
fn clock(at: Option<i64>) -> String {
    at.and_then(|at| chrono::DateTime::from_timestamp(at, 0))
        .map_or_else(
            || "-".to_owned(),
            |at| at.format("%Y-%m-%d %H:%M UTC").to_string(),
        )
}

/// How long ago `at` was, with the time itself past an hour: `5 min ago`,
/// `2026-12-13 08:12 UTC (3 h ago)`.
pub(crate) fn ago(at: Option<i64>, now: i64) -> String {
    let Some(at) = at else {
        return "never".to_owned();
    };
    let seconds = (now - at).max(0);
    match seconds {
        0..60 => "just now".to_owned(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86_400 => format!("{} ({} h ago)", clock(Some(at)), seconds / 3600),
        _ => format!("{} ({} days ago)", clock(Some(at)), seconds / 86_400),
    }
}

/// The SSH tunnel's line, if the hub has one.
fn write_tunnel(tunnel: &Value, now: i64, out: &mut impl Write) -> io::Result<()> {
    let Some(state) = tunnel["state"].as_str() else {
        return Ok(());
    };
    let state = match state {
        "starting" => "starting",
        "up" => "up",
        "unchecked" => "running but unchecked",
        _ => "down",
    };
    write!(
        out,
        "The tunnel through {} is {state}, since {}.",
        tunnel["server"].as_str().unwrap_or("?"),
        ago(tunnel["since"].as_i64(), now),
    )?;
    match tunnel["problem"].as_str() {
        Some(problem) => writeln!(out, " {problem}"),
        None => writeln!(out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_an_abandoned_status_socket_is_replaced() {
        let folder = tempfile::tempdir_in("/tmp").unwrap();
        let state = folder.path();
        let path = socket_path(state);
        std::fs::write(&path, b"keep").unwrap();
        assert!(bind(state).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"keep");
        let saved = state.join("saved");
        std::fs::rename(&path, &saved).unwrap();
        std::os::unix::fs::symlink(&saved, &path).unwrap();
        assert!(bind(state).is_err());
        assert_eq!(std::fs::read_link(&path).unwrap(), saved);
        std::fs::remove_file(&path).unwrap();
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        let _listener = bind(state).unwrap().unwrap();
        assert!(bind(state).unwrap_err().to_string().contains("Another hub"));
    }

    #[test]
    fn setup_preflight_a_previous_refusal_cannot_remove_a_new_listener() {
        let folder = tempfile::tempdir_in("/tmp").unwrap();
        let path = socket_path(folder.path());
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        let stale = stale_socket(&path).unwrap().unwrap();
        std::fs::rename(&path, folder.path().join("first")).unwrap();
        let _next = std::os::unix::net::UnixListener::bind(&path).unwrap();
        assert!(stale.remove().is_err());
        std::os::unix::net::UnixStream::connect(&path).unwrap();
    }

    #[tokio::test]
    async fn a_long_alias_cannot_hide_an_older_hubs_socket() {
        let folder = tempfile::tempdir_in("/tmp").unwrap();
        let child = folder.path().join("long".repeat(30));
        std::fs::create_dir(&child).unwrap();
        let alias = child.join("..");
        assert!(socket_path(&alias).as_os_str().len() > MAX_SOCKET_PATH);

        // An earlier hub only holds its status socket, without a folder lock.
        let path = socket_path(folder.path());
        let older = std::os::unix::net::UnixListener::bind(&path).unwrap();
        assert!(bind(&alias).is_err());
        assert!(crate::service::claim_folder(&alias).is_err());
        assert!(socket_at(&path).unwrap().is_some());
        drop(older);
        std::fs::remove_file(&path).unwrap();

        let _claim = crate::service::claim_folder(&alias).unwrap();
        assert!(bind(&alias).unwrap().is_none());
        assert!(!path.exists());
    }

    #[test]
    fn says_how_the_tunnel_is() {
        let status = json!({
            "hub": { "running": true, "listen": "127.0.0.1:48640", "started_at": NOW - 120,
                     "database": null,
                     "tunnel": { "server": "192.0.2.4:22", "remote_port": 39002,
                                 "state": "down", "since": NOW - 300,
                                 "problem": "The server refused the hub's SSH key." } },
            "hosts": [],
        });
        assert_eq!(
            table(&status, None),
            "\
The hub is running on 127.0.0.1:48640, started 2 min ago. No load history yet.
The tunnel through 192.0.2.4:22 is down, since 5 min ago. The server refused the hub's SSH key.

No Macs. Add one with: host add <name>
"
        );
        let mut out = Vec::new();
        let tunnel = json!({ "server": "192.0.2.4:22", "state": "unchecked", "since": NOW - 60,
                             "problem": "From this machine the public address leads here." });
        write_tunnel(&tunnel, NOW, &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "The tunnel through 192.0.2.4:22 is running but unchecked, since 1 min ago. \
             From this machine the public address leads here.\n"
        );
    }

    const NOW: i64 = 1_797_156_000;

    fn table(status: &Value, why: Option<&str>) -> String {
        let mut out = Vec::new();
        let folder = Path::new("/Users/someone/hub");
        write_table(status, Some(folder), why, NOW, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn prints_a_running_hubs_macs_and_devices() {
        let status = json!({
            "hub": { "running": true, "listen": "127.0.0.1:48640", "started_at": NOW - 120,
                     "database": { "path": "/Users/someone/hub/hub.sqlite3", "bytes": 4_411_392 } },
            "hosts": [
                { "id": "studio-mac", "name": "Studio Mac", "connected": true, "last_seen": NOW,
                  "level": "busy",
                  "load": { "cpu": 72.4, "memory": 61.0, "memory_total_bytes": 34_359_738_368u64,
                            "stale": false },
                  "free": 1, "total": 2,
                  "devices": [
                    { "name": "Test iPhone", "platform": "iOS", "os_version": "26.0",
                      "kind": "simulator", "state": "booted" },
                    { "name": "Test Pixel", "platform": "android", "kind": "emulator",
                      "state": "shutdown" } ] },
                { "id": "lab-mac", "name": "Lab Mac", "connected": true, "level": "unknown",
                  "load": null, "free": 0, "total": 0, "devices": [] },
                { "id": "spare-mac", "name": "Spare Mac", "connected": false,
                  "last_seen": NOW - 3 * 3600, "level": "unknown", "load": null,
                  "devices": [] },
            ],
        });
        let text = table(&status, None);
        assert_eq!(
            text,
            "\
The hub is running on 127.0.0.1:48640, started 2 min ago. Load history: 4.2 MB in /Users/someone/hub/hub.sqlite3.

MAC         NAME        CONNECTED  LOAD          CPU  MEMORY        FREE  LAST SEEN
studio-mac  Studio Mac  yes        busy          72%  61% of 32 GB  1/2   now
lab-mac     Lab Mac     yes        not reported  -    -             0/0   now
spare-mac   Spare Mac   no         -             -    -             -     2026-12-13 07:00 UTC (3 h ago)

Studio Mac (studio-mac):
  DEVICE       PLATFORM  KIND       STATE
  Test iPhone  iOS 26.0  simulator  booted
  Test Pixel   android   emulator   shutdown

Lab Mac (lab-mac):
  No devices.
"
        );
    }

    #[test]
    fn says_who_holds_each_device_of_a_mac_that_keeps_sessions() {
        let status = json!({
            "hub": { "running": true, "listen": "127.0.0.1:48640", "started_at": NOW,
                     "database": null },
            "hosts": [
                { "id": "studio-mac", "name": "Studio Mac", "connected": true, "level": "unknown",
                  "load": null, "free": 1, "total": 4, "sessions": true,
                  "devices": [
                    { "name": "Test iPhone", "platform": "iOS", "kind": "simulator",
                      "state": "booted",
                      "session": { "state": "held", "holder": "member", "since": NOW - 720,
                                   "member": { "id": "m_1", "name": "Test team" } } },
                    { "name": "Test iPad", "platform": "iPadOS", "kind": "simulator",
                      "state": "booted",
                      "session": { "state": "waiting", "holder": "member", "since": NOW - 3900,
                                   "until": NOW + 250,
                                   "member": { "id": "m_2", "name": "Other team" } } },
                    { "name": "Test Pixel", "platform": "android", "kind": "emulator",
                      "state": "booted",
                      "session": { "state": "held", "holder": "agent", "since": NOW - 30 } },
                    { "name": "Spare iPhone", "platform": "iOS", "kind": "simulator",
                      "state": "shutdown" } ] },
                { "id": "lab-mac", "name": "Lab Mac", "connected": true, "level": "unknown",
                  "load": null, "free": 1, "total": 1,
                  "devices": [ { "name": "Lab iPhone", "platform": "iOS", "kind": "simulator",
                                 "state": "shutdown" } ] },
            ],
        });
        let text = table(&status, None);
        assert!(
            text.ends_with(
                "\
Studio Mac (studio-mac):
  DEVICE        PLATFORM  KIND       STATE     SESSION
  Test iPhone   iOS       simulator  booted    Test team, for 12 min
  Test iPad     iPadOS    simulator  booted    waiting for Other team, 4 min left
  Test Pixel    android   emulator   booted    an agent, for under a minute
  Spare iPhone  iOS       simulator  shutdown  free

Lab Mac (lab-mac):
  DEVICE      PLATFORM  KIND       STATE
  Lab iPhone  iOS       simulator  shutdown
"
            ),
            "{text}"
        );
        assert_eq!(
            session_text(
                &json!({ "state": "held", "holder": "local", "since": NOW - 3900 }),
                NOW
            ),
            "someone at that Mac, for 1 h 5 min"
        );
    }

    #[test]
    fn says_when_no_hub_runs_and_prints_what_the_folder_knows() {
        let status = json!({
            "hub": { "running": false, "database": null },
            "hosts": [
                { "id": "studio-mac", "name": "Studio Mac", "connected": false,
                  "last_seen": NOW - 600, "load": null,
                  "last_sample": { "at": NOW - 660, "cpu": 12.0, "memory": 40.0 },
                  "devices": [] },
            ],
        });
        let text = table(
            &status,
            Some("nothing answers on /Users/someone/hub/hub.sock"),
        );
        assert!(
            text.starts_with(
                "No hub is running with the state folder /Users/someone/hub (nothing answers on /Users/someone/hub/hub.sock). What the folder knows:\nNo load history yet.\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("studio-mac  Studio Mac  no         -     12%  40%     -     10 min ago"),
            "{text}"
        );
        assert!(
            text.contains("each Mac's last minute in the load history"),
            "{text}"
        );
    }

    #[test]
    fn says_when_the_load_history_was_read_without_its_latest_changes() {
        let status = json!({
            "hub": { "running": false,
                     "database": { "path": "/Users/someone/copy/hub.sqlite3", "bytes": 4096,
                                   "unread_changes": true } },
            "hosts": [],
        });
        let text = table(
            &status,
            Some("nothing answers on /Users/someone/copy/hub.sock"),
        );
        assert!(
            text.contains("in /Users/someone/copy/hub.sqlite3. Its latest changes are not shown: they wait in the file beside it whose name ends in -wal"),
            "{text}"
        );
    }

    #[test]
    fn a_machine_that_is_not_a_mac_says_what_it_runs() {
        let host = |system: Value| {
            let mut row = json!({ "id": "rack", "name": "Rack", "connected": true,
                "level": "unknown", "load": null, "free": 0, "total": 0, "devices": [] });
            if !system.is_null() {
                row["system"] = system;
            }
            let hub = json!({ "running": true, "listen": "127.0.0.1:48640", "started_at": NOW });
            table(&json!({ "hub": hub, "hosts": [row] }), None)
        };
        let linux = host(json!("linux-x86_64"));
        assert!(linux.contains("\nRack (rack, linux-x86_64):\n"), "{linux}");
        assert!(host(Value::Null).contains("\nRack (rack):\n"));
    }

    #[test]
    fn prints_nothing_that_drives_the_terminal() {
        // A Mac names its devices: a name with an escape sequence must not reach the terminal.
        let status = json!({
            "hub": { "running": true, "listen": "127.0.0.1:48640", "started_at": NOW },
            "hosts": [
                { "id": "studio-mac", "name": "Studio Mac", "connected": true, "level": "unknown",
                  "load": null, "free": 0, "total": 1,
                  "devices": [
                    { "name": "Test\u{1b}[2J\u{1b}]0;title\u{7} iPhone\r\n", "platform": "iOS",
                      "os_version": "26.0\u{9b}1A", "kind": "simulator", "state": "booted" } ] },
            ],
        });
        let text = table(&status, None);
        assert!(
            text.chars()
                .all(|character| character == '\n' || !character.is_control()),
            "{text:?}"
        );
        assert!(
            text.contains("  Test?[2J?]0;title? iPhone??  iOS 26.0?1A  simulator  booted\n"),
            "{text:?}"
        );
    }

    #[test]
    fn writes_sizes_and_times_as_people_read_them() {
        assert_eq!(size(512), "512 bytes");
        assert_eq!(size(4_411_392), "4.2 MB");
        assert_eq!(size(34_359_738_368), "32 GB");
        assert_eq!(ago(Some(NOW - 30), NOW), "just now");
        assert_eq!(
            ago(Some(NOW - 2 * 86_400), NOW),
            "2026-12-11 10:00 UTC (2 days ago)"
        );
        assert_eq!(ago(None, NOW), "never");
    }
}

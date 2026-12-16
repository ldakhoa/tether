use std::collections::HashSet;
use std::io::{self, ErrorKind};
use std::sync::Arc;
use std::time::Duration;

use http::{Request, Response, StatusCode, header};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tether_hub_link::WsByteStream;
use tether_hub_link::agent::build::{self, Build, Platform};
use tether_hub_link::agent::{self, MAX_REQUEST, Reply, receive, send};
use tether_hub_link::device_filter::DeviceFilter;
use tether_hub_link::dial::{
    AUTOMATIC_QUEUE_HEADER, MAX_IDLE_PROBES, QUEUE_IDLE_HEADER, QUEUE_REFRESH_HEADER,
    QUEUE_REMAINING_HEADER, QueueMode,
};
use tether_hub_link::protocol::{MAX_CIRCUIT_CHUNK, websocket_config};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};

use super::{
    Body, ConnectionPermit, Shared, bearer, error, json_response, switching, websocket_accept,
};
use crate::{fleet::CircuitError, library, secrets};

mod inspect;
mod live;
mod outbound;

type Circuit = WsByteStream<TokioIo<hyper::upgrade::Upgraded>>;

fn agent_socket_config() -> WebSocketConfig {
    // Reject oversized frames from the header, and enforce the same cap on
    // a message split across multiple legal frames.
    websocket_config()
        .max_frame_size(Some(MAX_CIRCUIT_CHUNK))
        .max_message_size(Some(MAX_CIRCUIT_CHUNK))
}

struct Target {
    host: String,
    revision: String,
    device: String,
    summary: Value,
    lease_limit: Option<Duration>,
}

impl Target {
    fn identity(&self) -> (&str, &str, &str) {
        (&self.host, &self.device, &self.revision)
    }
}

fn targets(shared: &Shared, hash: &str) -> Option<Vec<Target>> {
    let mut hosts = shared.agent_listing(hash);
    let fleet = shared.fleet();
    fleet
        .team
        .dashboard(fleet.team.device_key(hash)?, &mut hosts)?;
    let mut targets = Vec::new();
    for host in hosts.iter().filter(|host| host["device_agent"] == true) {
        let id = host["id"].as_str()?;
        let capabilities: Vec<_> = [
            ("agents_only", "agents_only"),
            ("single_use", "single_use"),
            ("manages_devices", "manage_devices"),
            ("ends_sessions", "end_session"),
            ("transfers_sessions", "transfer_session"),
            ("disconnect_grace", "disconnect_grace"),
        ]
        .into_iter()
        .filter_map(|(flag, name)| (host[flag] == true).then_some(name))
        .collect();
        for entry in host["devices"].as_array()? {
            let device = entry["id"].as_str()?;
            let Some(revision) = entry["revision"].as_str() else {
                continue;
            };
            if !matches!(entry["kind"].as_str(), Some("simulator" | "emulator"))
                || device.is_empty()
                || device.len() > 256
                || device.trim() != device
                || device.chars().any(char::is_control)
            {
                continue;
            }
            let mut summary = json!({
                "sessionId": secrets::hash(&format!("fleet-device:{id}/{device}")),
                "revision": revision, "host": host["name"], "name": entry["originalName"].as_str().unwrap_or(entry["name"].as_str()?),
                "displayName": entry["name"], "platform": entry["platform"], "osVersion": entry["os_version"],
                "state": entry["state"], "kind": entry["kind"], "busy": !entry["session"].is_null() || !entry["start"].is_null() || entry["reserved"] == true,
                "hostLoad": host["agent_load"], "hostStarting": host["agent_starting"],
                "hostOverLimit": !host["overload"].is_null(),
                "serviceTier": entry["service_tier"], "model": entry["model"], "capabilities": capabilities,
                "hidden": entry["hidden"] == true, "favorite": entry["favorite"] == true,
            });
            let lease_limit = match host.get("agent_max_lease_seconds") {
                Some(value) => {
                    summary["maxLeaseSeconds"] = value.clone();
                    Some(Duration::from_secs(value.as_u64()?))
                }
                None => None,
            };
            targets.push(Target {
                lease_limit,
                host: id.to_owned(),
                revision: revision.to_owned(),
                device: device.to_owned(),
                summary,
            });
        }
    }
    Some(targets)
}

/// A queue request always pins the discovery revision. Reject ambiguous or
/// unknown fields before upgrading so old clients keep immediate admission.
fn wait_budget(query: Option<&str>, revision: &str) -> Option<Duration> {
    let Some(query) = query else {
        return Some(Duration::ZERO);
    };
    let mut parts = query.split('&');
    if parts.next()?.strip_prefix("revision=")? != revision {
        return None;
    }
    let Some(wait) = parts.next() else {
        return Some(Duration::ZERO);
    };
    if parts.next().is_some() {
        return None;
    }
    wait_duration(wait)
}

fn wait_duration(field: &str) -> Option<Duration> {
    let digits = field.strip_prefix("wait=")?;
    if digits.len() > 3 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let seconds = digits.parse::<u64>().ok()?;
    (1..=300)
        .contains(&seconds)
        .then(|| Duration::from_secs(seconds))
}

/// The order is the caller's preference. Never expand the candidate set
/// beyond explicit, currently authorized discovery revisions.
fn choices(
    mut devices: Vec<Target>,
    query: &str,
    mode: QueueMode,
) -> Option<(Vec<Target>, Duration, HashSet<String>)> {
    let mut fields = query.split('&');
    let wait = wait_duration(fields.next()?)?;
    let mut targets = Vec::new();
    let mut seen = HashSet::new();
    for field in fields {
        let (session, revision) = field.strip_prefix("candidate=")?.split_once('.')?;
        if seen.len() >= 4 || !seen.insert(session.to_owned()) {
            return None;
        }
        // Even discarded candidates count towards the limit. Never accept
        // malformed fields or allow the same session at two revisions.
        if mode == QueueMode::Automatic
            && ![session, revision]
                .iter()
                .all(|id| id.len() == 43 && secrets::well_formed(id))
        {
            return None;
        }
        if let Some(index) = devices.iter().position(|device| {
            device.summary["sessionId"] == session && device.revision == revision
        }) {
            targets.push(devices.swap_remove(index));
        } else if mode == QueueMode::Explicit {
            return None;
        }
    }
    // A nonempty, well-formed automatic request may have lost all matches
    // since discovery. wait_any will return NotConnected without dispatch.
    (!seen.is_empty()).then_some((targets, wait, seen))
}

// The second opt-in is separate so older clients never receive a fifth
// request and older hubs can still honor the original refresh extension.
fn refresh_slots(headers: &http::HeaderMap, mode: QueueMode, submitted: usize) -> Option<usize> {
    let enabled = |name: &'static str| {
        let mut values = headers.get_all(name).iter();
        match (values.next(), values.next()) {
            (None, _) => Some(false),
            (Some(value), None) if mode == QueueMode::Automatic && value == "1" => Some(true),
            _ => None,
        }
    };
    // Count stale submissions too, even if they never received tickets.
    let available = 4usize.checked_sub(submitted)?;
    match (enabled(QUEUE_REFRESH_HEADER)?, enabled(QUEUE_IDLE_HEADER)?) {
        (false, false) => Some(0),
        (false, true) => None,
        (true, false) => Some(available),
        (true, true) => Some(available + MAX_IDLE_PROBES),
    }
}

// New runners send a finer remaining budget alongside the old whole-second
// query. The extra header can only shorten an automatic queue request.
fn remaining_wait(headers: &http::HeaderMap, mode: QueueMode, wait: Duration) -> Option<Duration> {
    let mut values = headers.get_all(QUEUE_REMAINING_HEADER).iter();
    let Some(value) = values.next() else {
        return Some(wait);
    };
    let digits = value.as_bytes();
    if mode != QueueMode::Automatic
        || values.next().is_some()
        || digits.len() > 6
        || !digits.iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let ms = value.to_str().ok()?.parse::<u64>().ok()?;
    (1..=300_000)
        .contains(&ms)
        .then(|| wait.min(Duration::from_millis(ms)))
}

pub(super) async fn handle(shared: Arc<Shared>, request: Request<Incoming>) -> Response<Body> {
    let received = tokio::time::Instant::now();
    let headers = request.headers();
    let Some(token) = bearer(headers).filter(|token| {
        !headers.contains_key(header::ORIGIN)
            && !headers.contains_key(header::COOKIE)
            && token
                .strip_prefix("thub_api_")
                .is_some_and(secrets::well_formed)
    }) else {
        return error(
            &shared,
            StatusCode::UNAUTHORIZED,
            "Use a device control token.",
        );
    };
    let hash = secrets::hash(token);
    if !shared.allows_device_agent(&hash) {
        return error(
            &shared,
            StatusCode::FORBIDDEN,
            "Device control is not allowed.",
        );
    }
    let Some(devices) = targets(&shared, &hash) else {
        return error(
            &shared,
            StatusCode::FORBIDDEN,
            "Device control is not allowed.",
        );
    };
    let path = request.uri().path();
    if path == "/api/v1/devices" {
        let mut fields = serde_json::Map::new();
        for (key, value) in form_urlencoded::parse(request.uri().query().unwrap_or("").as_bytes()) {
            if fields
                .insert(key.into_owned(), Value::String(value.into_owned()))
                .is_some()
            {
                return error(&shared, StatusCode::BAD_REQUEST, "Repeated device filter.");
            }
        }
        let filter = match DeviceFilter::parse(&fields) {
            Ok(filter) => filter,
            Err(message) => return error(&shared, StatusCode::BAD_REQUEST, message),
        };
        let items: Vec<_> = devices
            .into_iter()
            .map(|target| target.summary)
            .filter(|row| filter.matches(row))
            .collect();
        return json_response(&shared, StatusCode::OK, json!({"items": items}));
    }
    let (session, inspection) = if let Some(session) = path.strip_prefix("/api/v1/devices/") {
        (session, None)
    } else if let Some((session, action)) = path
        .strip_prefix("/api/v1/sessions/")
        .and_then(|route| route.split_once('/'))
    {
        (session, Some(action))
    } else {
        return error(&shared, StatusCode::NOT_FOUND, "No such device operation.");
    };
    let flexible = inspection.is_none() && session == "any";
    let (targets, wait, mode, mut seen) = if flexible {
        let mut modes = headers.get_all(AUTOMATIC_QUEUE_HEADER).iter();
        let mode = match (modes.next(), modes.next()) {
            (None, _) => QueueMode::Explicit,
            (Some(value), None) if value == "1" => QueueMode::Automatic,
            _ => return error(&shared, StatusCode::BAD_REQUEST, "Invalid queue mode."),
        };
        let Some((targets, wait, seen)) =
            choices(devices, request.uri().query().unwrap_or_default(), mode)
        else {
            return error(
                &shared,
                StatusCode::CONFLICT,
                "Check candidates and wait. List devices again.",
            );
        };
        (targets, wait, mode, seen)
    } else {
        let Some(target) = devices
            .into_iter()
            .find(|target| target.summary["sessionId"] == session)
        else {
            return error(&shared, StatusCode::NOT_FOUND, "No such virtual device.");
        };
        if let Some(action) = inspection {
            return inspect::read(&shared, &hash, &target, action.to_owned(), request).await;
        }
        let Some(wait) = wait_budget(request.uri().query(), &target.revision) else {
            return error(
                &shared,
                StatusCode::CONFLICT,
                "Check the revision and queue wait. List devices again.",
            );
        };
        (vec![target], wait, QueueMode::Explicit, HashSet::new())
    };
    let Some(slots) = refresh_slots(headers, mode, seen.len()) else {
        return error(&shared, StatusCode::BAD_REQUEST, "Invalid queue refresh.");
    };
    let Some(wait) = remaining_wait(headers, mode, wait) else {
        return error(&shared, StatusCode::BAD_REQUEST, "Invalid queue budget.");
    };
    let deadline = (!wait.is_zero()).then(|| received + wait);
    let Some(accept) = websocket_accept(headers) else {
        return error(&shared, StatusCode::BAD_REQUEST, "Expected a WebSocket.");
    };
    tokio::spawn(async move {
        let _permit = request.extensions().get::<ConnectionPermit>().cloned();
        let Ok(Ok(upgraded)) = timeout(Duration::from_secs(5), hyper::upgrade::on(request)).await
        else {
            return;
        };
        if !shared.allows_device_agent(&hash) {
            return;
        }
        let client = WebSocketStream::from_raw_socket(
            TokioIo::new(upgraded),
            Role::Server,
            Some(agent_socket_config()),
        )
        .await;
        let mut client = Circuit::new(client);
        // Existing ticket futures borrow their targets. Append-only cells
        // keep those references and the dispatch indices stable.
        let extra: Vec<_> = (0..slots)
            .map(|_| std::sync::OnceLock::<Target>::new())
            .collect();
        let all = || {
            targets
                .iter()
                .chain(extra.iter().filter_map(|slot| slot.get()))
        };
        let candidates = || all().map(Target::identity);
        let admission = if let Some(until) = deadline {
            // One wait budget per account, even when CI rotates credentials.
            let Some(principal) = shared.device_principal(&hash) else {
                return;
            };
            let mut waiting = shared.wait_any(candidates(), &principal, until);
            let mut remaining = extra.iter().peekable();
            loop {
                let refresh = remaining.peek().is_some()
                    && until.saturating_duration_since(tokio::time::Instant::now())
                        > Duration::from_secs(3);
                tokio::select! {
                    biased;
                    _ = shared.shutdown.cancelled() => return,
                    _ = revoked(&shared, &hash) => return,
                    _ = client.read_u8() => return,
                    result = &mut waiting => break result,
                    _ = tokio::time::sleep(Duration::from_secs(2)), if refresh => {}
                }
                // No concurrent dispatch during the exchange. A stalled peer
                // loses all tickets. Never reinterpret partial input as an action.
                if !shared.allows_device_agent(&hash) {
                    return;
                }
                let exchange = async {
                    send(&mut client, &Reply::QueueRefresh, MAX_REQUEST).await?;
                    receive::<Option<(String, String)>>(&mut client, 256).await
                };
                let Ok(Ok(update)) = timeout(Duration::from_secs(1), exchange).await else {
                    return;
                };
                let Some((session, revision)) = update else {
                    continue;
                };
                let Some(slot) = remaining.next() else {
                    return;
                };
                if ![&session, &revision]
                    .into_iter()
                    .all(|id| id.len() == 43 && secrets::well_formed(id))
                    || !seen.insert(session.clone())
                {
                    return;
                }
                let Some(current) = self::targets(&shared, &hash) else {
                    return;
                };
                if let Some(target) = current.into_iter().find(|target| {
                    target.summary["sessionId"] == session && target.revision == revision
                }) {
                    let added = slot.get_or_init(|| target);
                    if seen.len() <= 4 {
                        waiting.append(added.identity());
                    } else {
                        waiting.probe_idle(added.identity());
                    }
                }
            }
        } else {
            let target = &targets[0];
            shared
                .reserve_agent(&target.host, &target.device, &target.revision)
                .map(|lease| (0, lease))
        };
        if !shared.allows_device_agent(&hash) {
            return;
        }
        let (index, lease) = match admission {
            Ok(lease) => lease,
            // Only wait_any is guaranteed not to have opened a circuit.
            // The same error from open_selected may follow a sent request.
            Err(CircuitError::NotConnected) if mode == QueueMode::Automatic => {
                let _ = timeout(
                    Duration::from_secs(5),
                    send(&mut client, &Reply::QueueInvalidated, MAX_REQUEST),
                )
                .await;
                return;
            }
            Err(reason) => {
                refuse_admission(&mut client, reason, !wait.is_zero()).await;
                return;
            }
        };
        let opened = tokio::select! {
            biased;
            _ = shared.shutdown.cancelled() => return,
            _ = revoked(&shared, &hash) => return,
            _ = client.read_u8() => return,
            result = lease.open_selected(index, candidates(), flexible, deadline, |i| all().nth(i).and_then(|t| t.lease_limit)) => result,
        };
        let (index, lease, circuit, cold) = match opened {
            Ok(selected) => selected,
            Err(reason) => {
                // A circuit timeout has an ambiguous outcome. Only explicit
                // pre-dispatch failures may prompt another attempt.
                if matches!(
                    reason,
                    CircuitError::Busy | CircuitError::Overloaded | CircuitError::QueueExpired
                ) {
                    refuse_admission(&mut client, reason, false).await;
                }
                return;
            }
        };
        let Some(target) = all().nth(index) else {
            return;
        };
        let _host_permit = circuit.permit;
        // Charge the selected host only, after queueing and any safe
        // reselection. Expiry drops both streams, even during an action.
        // A missing reply never authorizes retry or confirms cleanup.
        let expiry = async {
            match lease.expires_at {
                Some(until) => tokio::time::sleep_until(until).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            _ = shared.shutdown.cancelled() => {}
            _ = lease.disconnected.cancelled() => {}
            _ = expiry => {}
            _ = revoked(&shared, &hash) => {}
            _ = relay(&shared, &hash, target, cold, &lease, client, Circuit::new(circuit.socket)) => {}
        }
    });
    switching(accept)
}

async fn refuse_admission(client: &mut Circuit, reason: CircuitError, queued: bool) {
    let reply = match reason {
        CircuitError::Overloaded => Reply::Waiting {
            reason: agent::Admission::Load,
        },
        CircuitError::QueueExpired => Reply::Failed {
            message: "Device queue wait expired.".into(),
        },
        CircuitError::Busy => Reply::Failed {
            message: if queued {
                "Device queue is full."
            } else {
                agent::RESERVED
            }
            .into(),
        },
        _ => return,
    };
    let _ = timeout(Duration::from_secs(5), send(client, &reply, MAX_REQUEST)).await;
}

async fn revoked(shared: &Shared, hash: &str) {
    while shared.allows_device_agent(hash) {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

async fn relay(
    shared: &Arc<Shared>,
    hash: &str,
    target: &Target,
    cold: Option<bool>,
    lease: &crate::fleet::AgentLease<'_>,
    mut client: Circuit,
    mut host: Circuit,
) -> io::Result<()> {
    #[cfg(debug_assertions)]
    if std::env::var_os("TETHER_TEST_FLEET_WIRE").as_deref() == Some("1".as_ref()) {
        Circuit::trace_agent_pair(&mut client, &mut host);
    }
    let platform = build_platform(&target.summary);
    // A claim can be in progress on the Mac. Propagate an abandoned
    // client immediately, before accepting any input or publishing Ready.
    let hello: Reply = tokio::select! {
        biased;
        _ = client.read_u8() => return Ok(()),
        result = agent::with_deadline(Duration::from_secs(15), receive(&mut host, MAX_REQUEST)) => result??,
    };
    let permitted = || {
        shared.allows_device_agent(hash) && !lease.expired() && !lease.disconnected.is_cancelled()
    };
    // The Mac can finish a pending claim between revocation polls. Check
    // again before publishing a grant or a refusal that could prompt retry.
    if !permitted() {
        return Ok(());
    }
    let session = target.summary["sessionId"].as_str().unwrap();
    let ready = matches!(hello, Reply::Ready);
    let reply = if let Some(cold) = cold
        && ready
    {
        Reply::Selected {
            cold,
            session: session.into(),
            revision: target.revision.clone(),
        }
    } else if matches!(
        hello,
        Reply::Selected { .. } | Reply::QueueInvalidated | Reply::QueueRefresh
    ) {
        // A Mac cannot choose a target or authorize rediscovery after dispatch.
        return Ok(());
    } else {
        hello
    };
    agent::with_deadline(
        Duration::from_secs(5),
        send(
            &mut outbound::Writer::new(&mut client, permitted),
            &reply,
            MAX_REQUEST,
        ),
    )
    .await??;
    if !ready {
        return Ok(());
    }
    let mut watch = live::Watch::default();
    loop {
        let (request, timer) =
            agent::with_deadline(agent::IDLE, watch.next(&mut client, &mut host, permitted))
                .await??;
        timer.mark("dequeued");
        if !permitted() {
            return Ok(());
        }
        if let Some(reply) = watch
            .handle(shared, hash, session, &request, &mut host, permitted)
            .await?
        {
            agent::with_deadline(
                Duration::from_secs(5),
                send(
                    &mut outbound::Writer::new(&mut client, permitted),
                    &reply,
                    MAX_REQUEST,
                ),
            )
            .await??;
            continue;
        }
        timer.mark("authorized");
        let disconnect = request.disconnect();
        if disconnect {
            watch.end();
            if !lease.begin_release() {
                return Ok(());
            }
        }
        let reply = tokio::select! {
            biased;
            _ = client.read_u8() => return Ok(()),
            result = ask_device(shared, platform, request, &mut host, &timer, permitted) => result?,
        };
        agent::with_deadline(Duration::from_secs(15), async {
            let mut writer = outbound::Writer::new(&mut client, permitted);
            match reply {
                Answer::Local(reason) => send(&mut writer, &reason, MAX_REQUEST).await,
                Answer::Host(size) => writer.forward_reply(&mut host, size).await,
            }
        })
        .await??;
        timer.mark("forwarded");
        if disconnect {
            return Ok(());
        }
    }
}

// Other Apple simulators can still use Watch and device controls.
// An iOS build is not evidence of compatibility with those runtimes.
fn build_platform(summary: &Value) -> Option<Platform> {
    match (summary["kind"].as_str()?, summary["platform"].as_str()?) {
        ("simulator", "iOS" | "iPadOS") => Some(Platform::Ios),
        ("emulator", "android" | "Android") => Some(Platform::Android),
        _ => None,
    }
}

enum Answer {
    Host(u32),
    Local(Reply),
}

async fn ask_device(
    shared: &Arc<Shared>,
    platform: Option<Platform>,
    mut request: agent::Request,
    host: &mut Circuit,
    timer: &agent::local::ProofTimer,
    permitted: impl Fn() -> bool + Unpin,
) -> io::Result<Answer> {
    let resolve = request.tool == "resolve_flow_build";
    if resolve || (request.tool == "check_flow" && !request.arguments.is_empty()) {
        let refusal = || {
            Answer::Local(Reply::Failed {
                message: "The flow does not match an available build on this platform.".into(),
            })
        };
        let Some(id) = request
            .arguments
            .remove("buildId")
            .and_then(|value| value.as_i64())
            .filter(|id| *id > 0)
        else {
            return Ok(refusal());
        };
        let app = request.arguments.remove("bundle_id");
        if !request.arguments.is_empty() || app.as_ref().is_some_and(|value| !value.is_string()) {
            return Ok(refusal());
        }
        let Some(platform) = platform else {
            return Ok(refusal());
        };
        let Ok(item) = library_file(shared, id, platform).await else {
            return Ok(refusal());
        };
        if (resolve && app.is_some())
            || app.is_some_and(|value| value.as_str() != item.bundle.as_deref())
            || !permitted()
        {
            return Ok(refusal());
        }
        if resolve {
            return Ok(match item.bundle {
                Some(text) => Answer::Local(Reply::Done { text }),
                None => refusal(),
            });
        }
    }
    let unsupported = || {
        Answer::Local(Reply::Failed {
            message: "No Fleet builds are supported on this platform.".into(),
        })
    };
    if request.tool == "install_app" {
        let Some(platform) = platform else {
            return Ok(unsupported());
        };
        let result = transfer_build(shared, platform, &request, host, permitted);
        if let Some(reply) = agent::with_deadline(Duration::from_secs(120), result).await?? {
            return Ok(Answer::Local(reply));
        }
    } else {
        if let Some(id) = request.build_id() {
            let Some(platform) = platform else {
                return Ok(unsupported());
            };
            let bundle = match library_file(shared, id, platform).await {
                Ok(item) => item.bundle,
                Err(reason) => {
                    return Ok(Answer::Local(Reply::Failed {
                        message: reason.into(),
                    }));
                }
            };
            request.arguments.clear();
            request.arguments.insert("bundle_id".into(), json!(bundle));
            if request.operation().is_none() {
                return Ok(Answer::Local(Reply::Failed {
                    message: "No valid bundle ID for this build.".into(),
                }));
            }
        }
        let mut writer = outbound::Writer::new(host, permitted);
        agent::with_deadline(
            Duration::from_secs(5),
            send(&mut writer, &request, MAX_REQUEST),
        )
        .await??;
    }
    timer.mark("sent");
    let size = agent::with_deadline(request.host_reply_limit(), host.read_u32()).await??;
    timer.mark("header");
    Ok(Answer::Host(size))
}

#[derive(PartialEq)]
struct LibraryFile {
    name: String,
    bytes: u64,
    bundle: Option<String>,
}

async fn library_file(
    shared: &Arc<Shared>,
    id: i64,
    platform: Platform,
) -> Result<LibraryFile, &'static str> {
    let shared = shared.clone();
    tokio::task::spawn_blocking(move || {
        let database = shared.history.database();
        let download = library::download(&database, "builds", id, crate::fleet::now())
            .map_err(|_| "Choose an existing build whose review is not Done.")?;
        let info = library::build(&database, id, &library::Contributors::new())
            .map_err(|_| "No such build.")?;
        let expected = match platform {
            Platform::Ios => "ios",
            Platform::Android => "android",
        };
        if info["platform"] != expected {
            return Err("Choose a build matching this virtual device.");
        }
        let size = info["bytes"]
            .as_u64()
            .filter(|size| (1..=build::LIMIT).contains(size))
            .ok_or("Choose a build no larger than 500 MiB.")?;
        Ok(LibraryFile {
            name: download.file,
            bytes: size,
            bundle: info["bundle_id"].as_str().map(str::to_owned),
        })
    })
    .await
    .map_err(|_| "The build library is unavailable.")?
}

async fn transfer_build(
    shared: &Arc<Shared>,
    platform: Platform,
    request: &agent::Request,
    host: &mut Circuit,
    permitted: impl Fn() -> bool + Unpin,
) -> io::Result<Option<Reply>> {
    let refuse = |reason: &str| {
        Ok(Some(Reply::Failed {
            message: reason.to_owned(),
        }))
    };
    let Some(id) = request.build_id() else {
        return refuse("Use only a positive buildId from list_builds.");
    };
    let Ok(_permit) = shared.uploads.try_acquire() else {
        return refuse("The hub is busy. Try again later.");
    };
    let item = match library_file(shared, id, platform).await {
        Ok(item) => item,
        Err(reason) => return refuse(reason),
    };
    let bytes = item.bytes;
    let path = library::folder(&shared.history).join(&item.name);
    let Ok(mut file) = tokio::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .await
    else {
        return refuse("The build file is unavailable.");
    };
    let metadata = file.metadata().await?;
    if !metadata.is_file() || metadata.len() != bytes {
        return refuse("The build file has changed.");
    }
    send(
        &mut outbound::Writer::new(host, &permitted),
        request,
        MAX_REQUEST,
    )
    .await?;
    match receive::<Reply>(host, MAX_REQUEST).await? {
        Reply::ReceiveBuild => {}
        failure @ Reply::Failed { .. } => return Ok(Some(failure)),
        _ => return Err(ErrorKind::InvalidData.into()),
    }
    let mut writer = outbound::Writer::new(host, permitted);
    send(
        &mut writer,
        &Build {
            id,
            platform,
            bytes,
        },
        1024,
    )
    .await?;
    let digest = build::transfer(&mut file, &mut writer, bytes).await?;
    if library_file(shared, id, platform).await != Ok(item) {
        return Err(ErrorKind::PermissionDenied.into());
    }
    writer.write_all(&digest).await?;
    writer.flush().await?;
    Ok(None)
}

#[test]
fn queue_wait_is_bounded_and_requires_the_exact_revision() {
    assert_eq!(wait_budget(None, "new"), Some(Duration::ZERO));
    assert_eq!(
        wait_budget(Some("revision=new"), "new"),
        Some(Duration::ZERO)
    );
    assert_eq!(
        wait_budget(Some("revision=new&wait=300"), "new"),
        Some(Duration::from_secs(300))
    );
    for query in [
        "wait=1",
        "revision=old&wait=2",
        "revision=new&wait=0",
        "revision=new&wait=301",
        "revision=new&wait=+2",
        "revision=new&wait=2&wait=3",
        "revision=new&other=1",
    ] {
        assert!(wait_budget(Some(query), "new").is_none());
    }
}

#[test]
fn queue_rejects_unknown_duplicate_or_stale_choices_before_claiming() {
    let devices = || {
        (0..5)
            .map(|i| Target {
                host: format!("host{i}"),
                lease_limit: None,
                device: "same".into(),
                revision: "rev".into(),
                summary: json!({"sessionId":i.to_string()}),
            })
            .collect()
    };
    let (rows, wait, _) = choices(
        devices(),
        "wait=5&candidate=2.rev&candidate=0.rev",
        QueueMode::Explicit,
    )
    .unwrap();
    assert_eq!(rows[0].host, "host2");
    assert_eq!(rows[1].host, "host0");
    assert_eq!(wait, Duration::from_secs(5));
    for query in [
        "wait=0&candidate=1.rev",
        "wait=2",
        "wait=1&candidate=1.rev&candidate=1.rev",
        "wait=1&candidate=0.rev&candidate=1.stale",
        "wait=1&candidate=0.rev&candidate=9.rev",
        "wait=1&candidate=1.rev&wait=2",
        "wait=1&candidate=1.rev&candidate=2.rev&candidate=3.rev&candidate=4.rev&candidate=0.rev",
    ] {
        assert!(choices(devices(), query, QueueMode::Explicit).is_none());
    }
}

#[test]
fn automatic_queue_preserves_survivor_order_and_bounds_the_original_request() {
    let ids: Vec<_> = (0..6).map(|_| secrets::random_secret()).collect();
    let rev = secrets::random_secret();
    let stale = secrets::random_secret();
    let pick = |query: &str| {
        let devices = (0..3)
            .map(|i| Target {
                host: format!("host{i}"),
                lease_limit: None,
                device: "same".into(),
                revision: rev.clone(),
                summary: json!({"sessionId":ids[i]}),
            })
            .collect();
        choices(devices, query, QueueMode::Automatic)
    };
    let candidate = |i: usize| format!("&candidate={}.{rev}", ids[i]);
    let old = format!("&candidate={}.{stale}", ids[0]);
    let query = format!(
        "wait=3{old}{}{}{}",
        candidate(2),
        candidate(3),
        candidate(1)
    );
    let (rows, wait, seen) = pick(&query).unwrap();
    assert_eq!(seen.len(), 4);
    assert!(seen.contains(&ids[0]));
    assert_eq!(wait, Duration::from_secs(3));
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].host, "host2");
    assert_eq!(rows[1].host, "host1");
    assert!(
        pick(&format!("wait=3{old}{}", candidate(3)))
            .unwrap()
            .0
            .is_empty()
    );
    assert!(pick("wait=3").is_none());
    for invalid in [
        format!("wait=3{old}{}", candidate(0)),
        format!("wait=3{old}{old}{}", candidate(1)),
        format!("{query}{}", candidate(4)),
        format!("wait=3&candidate=typo.{rev}{}", candidate(1)),
        format!("wait=3&candidate={}.bad{}", ids[0], candidate(1)),
        format!("wait=3{}&wait=4", candidate(1)),
    ] {
        assert!(pick(&invalid).is_none());
    }
}

#[test]
fn remaining_wait_is_bounded_unambiguous_and_cannot_extend_the_queue() {
    let mut headers = http::HeaderMap::new();
    let budget = Duration::from_secs(1);
    let check = |headers: &http::HeaderMap| remaining_wait(headers, QueueMode::Automatic, budget);
    assert_eq!(check(&headers), Some(budget));
    for invalid in ["", "0", "300001", "1.5", "+1", " 3", "1,2", "0000001"] {
        headers.insert(QUEUE_REMAINING_HEADER, invalid.parse().unwrap());
        assert_eq!(check(&headers), None);
    }
    headers.insert(QUEUE_REMAINING_HEADER, "300000".parse().unwrap());
    assert_eq!(check(&headers), Some(budget));
    headers.insert(QUEUE_REMAINING_HEADER, "1".parse().unwrap());
    assert_eq!(check(&headers), Some(Duration::from_millis(1)));
    assert_eq!(remaining_wait(&headers, QueueMode::Explicit, budget), None);
    headers.append(QUEUE_REMAINING_HEADER, "2".parse().unwrap());
    assert_eq!(check(&headers), None);
}

#[test]
fn idle_probes_require_both_opt_ins_and_preserve_legacy_slot_limits() {
    let mut headers = http::HeaderMap::new();
    let slots = |headers: &http::HeaderMap, n| refresh_slots(headers, QueueMode::Automatic, n);
    assert_eq!(slots(&headers, 1), Some(0));
    headers.insert(QUEUE_IDLE_HEADER, "1".parse().unwrap());
    assert_eq!(slots(&headers, 4), None);
    headers.insert(QUEUE_REFRESH_HEADER, "1".parse().unwrap());
    assert_eq!(slots(&headers, 4), Some(4));
    assert_eq!(slots(&headers, 1), Some(7));
    assert_eq!(slots(&headers, 5), None);
    assert_eq!(refresh_slots(&headers, QueueMode::Explicit, 1), None);
    headers.append(QUEUE_IDLE_HEADER, "1".parse().unwrap());
    assert_eq!(slots(&headers, 1), None);
    headers.insert(QUEUE_IDLE_HEADER, "2".parse().unwrap());
    assert_eq!(slots(&headers, 1), None);
    headers.remove(QUEUE_IDLE_HEADER);
    assert_eq!(slots(&headers, 4), Some(0));
    assert_eq!(slots(&headers, 1), Some(3));
}

#[test]
fn library_builds_require_a_matching_mobile_platform_and_kind() {
    let platform = |kind: &str, os: &str| build_platform(&json!({"kind":kind, "platform":os}));
    for os in ["iOS", "iPadOS"] {
        assert!(matches!(platform("simulator", os), Some(Platform::Ios)));
        assert!(platform("emulator", os).is_none());
    }
    for os in ["android", "Android"] {
        assert!(matches!(platform("emulator", os), Some(Platform::Android)));
        assert!(platform("simulator", os).is_none());
    }
    for os in ["watchOS", "tvOS", "visionOS", "other", ""] {
        assert!(platform("simulator", os).is_none());
    }
    assert!(platform("physical", "iOS").is_none());
    assert!(build_platform(&json!({"kind":"simulator"})).is_none());
}

#[tokio::test]
async fn wire_size_agent_caps_single_frames_and_reassembled_messages() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::{
        Error, Message,
        error::CapacityError,
        protocol::frame::{
            Frame,
            coding::{Data, OpCode},
        },
    };

    let limit = MAX_CIRCUIT_CHUNK;
    for extra in [0, 1] {
        let (peer, host) = tokio::io::duplex(limit + 64);
        let mut client = WebSocketStream::from_raw_socket(peer, Role::Client, None).await;
        let mut server =
            WebSocketStream::from_raw_socket(host, Role::Server, Some(agent_socket_config())).await;
        if extra == 0 {
            client.send(Message::binary(vec![1; limit])).await.unwrap();
            assert_eq!(server.next().await.unwrap().unwrap().len(), limit);
        }
        for (opcode, size, last) in [
            (Data::Binary, limit - 1, false),
            (Data::Continue, 1 + extra, true),
        ] {
            let frame = Frame::message(vec![1; size], OpCode::Data(opcode), last);
            client.send(Message::Frame(frame)).await.unwrap();
        }
        let message = server.next().await.unwrap();
        if extra == 0 {
            assert_eq!(message.unwrap().len(), limit);
        } else {
            assert!(matches!(
                message,
                Err(Error::Capacity(CapacityError::MessageTooLong { .. }))
            ));
        }
    }

    // The frame header alone must trigger rejection before buffering its payload.
    let (mut peer, host) = tokio::io::duplex(14);
    let mut server =
        WebSocketStream::from_raw_socket(host, Role::Server, Some(agent_socket_config())).await;
    peer.write_all(&[0x82, 0xff]).await.unwrap();
    peer.write_u64((limit + 1) as u64).await.unwrap();
    peer.write_all(&[0; 4]).await.unwrap();
    drop(peer);
    assert!(matches!(
        server.next().await,
        Some(Err(Error::Capacity(CapacityError::MessageTooLong { size, max_size })))
            if size == limit + 1 && max_size == limit
    ));
}

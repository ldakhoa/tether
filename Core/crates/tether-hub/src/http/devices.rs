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
use tether_hub_link::agent::{self, MAX_REPLY, MAX_REQUEST, Reply, receive, send};
use tether_hub_link::agent_label;
use tether_hub_link::baseline::report::keep_newest;
use tether_hub_link::capacity::{REASONS_ARGUMENT, REASONS_HEADER, START_SECONDS};
use tether_hub_link::device_filter::{DeviceFilter, HOST_CAPABILITIES, SCREEN_H264};
use tether_hub_link::dial::{
    AUTOMATIC_QUEUE_HEADER, MAX_IDLE_PROBES, QUEUE_IDLE_HEADER, QUEUE_REFRESH_HEADER,
    QUEUE_REMAINING_HEADER, QueueMode,
};
use tether_hub_link::lab::REAL_DEVICES_HEADER;
use tether_hub_link::lease::Feature;
use tether_hub_link::protocol::websocket_config;
use tether_hub_link::refusal::Code;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::Role;

use super::{
    Body, ConnectionPermit, Shared, bearer, error, json_response, refuse, switching,
    websocket_accept,
};
use crate::fleet::viewer::Viewer;
use crate::{fleet::CircuitError, library, secrets};

mod admitting;
mod booking;
pub(super) use booking::page_screen;
pub(super) use booking::{ADMINISTERED as ADMINISTERED_BOOKINGS, administer as administer_booking};
pub(crate) use booking::{Bookings, Ended as BookingEnded, released as watch_release, saves_ended};
mod channel;
pub(crate) use channel::LeaseKeys;
mod baselines;
mod catalog;
mod downloads;
mod explain;
mod inspect;
mod launching;
mod live;
mod outbound;
mod own;
pub(super) use own::{
    booking as own_booking, bookings as own_bookings, read as own_devices, report as own_report,
};
mod retagged;
mod runs;
mod screen;
pub(super) use runs::Runs;
mod slots;
pub(crate) use slots::DirectHolds;
mod token;
mod waiting;

type Circuit = WsByteStream<TokioIo<hyper::upgrade::Upgraded>>;

struct Target {
    host: String,
    revision: String,
    device: String,
    summary: Value,
    lease_limit: Option<Duration>,
    /// The device pools it was listed under ([`Shared::pool_rules`]).
    rules: u64,
    /// Its Mac also serves people while `agents-only-macs` is on: listed apart, never claimed.
    excluded: bool,
}

impl Target {
    fn identity(&self) -> (&str, &str, &str) {
        (&self.host, &self.device, &self.revision)
    }

    fn session(&self) -> &str {
        self.summary["sessionId"].as_str().unwrap_or_default()
    }
}

/// The refusal of real devices on a hub whose operator put none in a pool.
const REAL_NEEDS_POOL: &str = "Real devices go only to tokens a device pool names. Ask the hub's operator to add the phone to your token's pool.";

/// Whether the request asks for real devices ([`REAL_DEVICES_HEADER`] is `1`); None for any
/// other value, or the header given twice.
fn real_devices(headers: &http::HeaderMap) -> Option<bool> {
    let mut values = headers.get_all(REAL_DEVICES_HEADER).iter();
    match (values.next(), values.next()) {
        (None, _) => Some(false),
        (Some(value), None) if value == "1" => Some(true),
        _ => None,
    }
}

/// Whether the client knows the reasons that came with a Mac's own limits. Everyone else reads
/// the older `capacity` for them.
fn knows_limits(headers: &http::HeaderMap) -> bool {
    headers
        .get(REASONS_HEADER)
        .is_some_and(|value| value == "1")
}

/// The devices `hash` may claim: with `real`, only enrolled lab phones its device pool names;
/// otherwise only simulators and emulators. One answer never holds both.
fn targets_of(shared: &Shared, hash: &str, real: bool) -> Option<Vec<Target>> {
    let mut targets = visible(shared, hash, real)?;
    targets.retain(|target| !target.excluded);
    Some(targets)
}

/// The traits of a listing's device under the names the API uses.
fn measured_traits(traits: &Value) -> Option<Value> {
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
    (!shown.is_empty()).then_some(Value::Object(shown))
}

/// [`targets_of`] with the devices `agents-only-macs` leaves out, marked as `excluded`. They can
/// be read and explained, not claimed.
fn visible<'a>(shared: &Shared, viewer: impl Into<Viewer<'a>>, real: bool) -> Option<Vec<Target>> {
    let viewer = viewer.into();
    // From before the listing: rules that change meanwhile count as others.
    let rules = shared.pool_rules();
    let mut hosts = shared.agent_listing(viewer);
    let fleet = shared.fleet();
    fleet
        .team
        .dashboard(viewer.account(&fleet.team)?, &mut hosts)?;
    let mut targets = Vec::new();
    for host in hosts.iter().filter(|host| host["device_agent"] == true) {
        let id = host["id"].as_str()?;
        for entry in host["devices"].as_array()? {
            let device = entry["id"].as_str()?;
            let Some(revision) = entry["revision"].as_str() else {
                continue;
            };
            let wanted = if real {
                entry["kind"] == "physical" && entry["lab"].is_object()
            } else {
                matches!(entry["kind"].as_str(), Some("simulator" | "emulator"))
                    && entry["lab"].is_null()
            };
            if !wanted || !tether_hub_link::protocol::agent_device_id(device) {
                continue;
            }
            let (summary, lease_limit) = describe(shared, id, host, entry, revision, real)?;
            targets.push(Target {
                lease_limit,
                rules,
                excluded: host["agents_excluded"] == true,
                host: id.to_owned(),
                revision: revision.to_owned(),
                device: device.to_owned(),
                summary,
            });
        }
    }
    Some(targets)
}

/// The row of the device `entry` of the Mac `host`, whose id is `id`, and the longest hold the
/// Mac's pool allows. The same words describe a device a Mac could make ([`catalog`]).
fn describe(
    shared: &Shared,
    id: &str,
    host: &Value,
    entry: &Value,
    revision: &str,
    real: bool,
) -> Option<(Value, Option<Duration>)> {
    let device = entry["id"].as_str()?;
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
    summary["metro"] = booking::metro::offer(
        &summary,
        host["agents_excluded"] != true
            && host["metro_port"] == true
            && capabilities.contains(&Feature::Ports.name()),
    );
    // What the Mac says of its devices, left out when it says nothing.
    if let Some(tags) = entry.get("tags") {
        summary["tags"] = tags.clone();
    }
    // Whose word each tag is, left out when all are the Mac's.
    if let Some(sources) = entry.get("tag_sources") {
        summary["tagSources"] = sources.clone();
    }
    // An emulator's are said even when they are all: without them it takes none.
    let tiers = match entry["kind"].as_str() {
        Some("simulator") => host.get("service_tiers"),
        Some("emulator") => host.get("emulator_tiers"),
        _ => None,
    };
    if let Some(tiers) = tiers {
        summary["serviceTiers"] = tiers.clone();
    }
    if entry["kind"] == "simulator" && host["service_except"] == true {
        summary["serviceExcept"] = true.into();
    }
    // The groups the operator put the Mac in, for `pool` in a request.
    if let Some(pools) = host.get("pools") {
        summary["pools"] = pools.clone();
    }
    if host["watching"] == false {
        summary["watching"] = false.into();
    }
    if let Some(system) = host.get("system") {
        summary["hostSystem"] = system.clone();
    }
    // Left out at the usual six minutes.
    if !real && let Some(seconds) = host["capacity"]["start_seconds"].as_u64() {
        summary["startSeconds"] = seconds.into();
    }
    if !real && host["restart_with_build"] == true {
        summary["restartWithBuild"] = true.into();
        if host["restart_settings"] == true {
            summary["restartSettings"] = true.into();
        }
    }
    if host["agent_draining"] == true {
        summary["busy"] = true.into();
        summary["agentDraining"] = true.into();
        summary["agentHeld"] = (entry["agent_held"] == true).into();
    }
    if host["agent_updating"] == true {
        summary["busy"] = true.into();
        summary["updating"] = true.into();
        summary["agentHeld"] = (entry["agent_held"] == true).into();
    }
    if host["single_use"] == true
        && let Some(image) = entry["worker_image"].as_str()
    {
        summary["workerImage"] = image.into();
    }
    // How many requests wait for the device, and the highest priority among them.
    if let Some(queue) = entry.get("queue") {
        summary["queue"] = queue.clone();
    }
    // Whether a booking with retention `none` can have it.
    if host["single_use"] == true && host["keeps_nothing"] == true {
        summary["keepsNothing"] = true.into();
    }
    // Whether its holder may save it as a version when the hold ends.
    if host["single_use"] == true && host["save_baseline"] == true {
        summary["saveBaseline"] = true.into();
    }
    if host["single_use"] == true && host["baselines"]["device"].is_object() {
        summary["baseline"] = host["baselines"]["device"].clone();
    }
    // A worker made it for one of this token's bookings, and nothing else can have it.
    if entry["made_for_booking"] == true {
        summary["madeForBooking"] = true.into();
    }
    if let Some(declared) = entry.get("declared") {
        summary["declared"] = declared.clone();
    }
    if let Some(location) = host.get("device_location") {
        summary["declared"]["device_location"] = location.clone();
    }
    // What the Mac measured, left out when it measures nothing.
    if let Some(traits) = measured_traits(&entry["traits"]) {
        summary["traits"] = traits;
    }
    // Where the operator's word and the Mac's measurement differ, for the operator to
    // correct: the device meets neither value until then.
    let conflicts = explain::conflicts(&summary);
    if !conflicts.is_empty() {
        summary["conflicts"] = json!(conflicts);
    }
    if real {
        // Tags, lab state and why the phone is absent; nothing that identifies it.
        summary["lab"] = entry["lab"].clone();
    }
    // What a request that names no wait queues for. Left out when the hub has it
    // queue for nothing.
    if let Some(wait) = shared.limits().queue_wait {
        summary["queueWaitSeconds"] = wait.into();
    }
    // Left out at the usual five minutes.
    if let Some(idle) = host.get("agent_idle_seconds") {
        summary["idleTimeoutSeconds"] = idle.clone();
    }
    // What a booking on this device can last: the Mac's pool cap, if any, under the
    // hub's `lease-max`. Left out when neither differs from the usual hour.
    let ceiling = shared.limits().lease_max;
    let lease_limit = match host.get("agent_max_lease_seconds") {
        Some(value) => {
            let cap = value.as_u64()?;
            summary["maxLeaseSeconds"] = cap.min(ceiling).into();
            Some(Duration::from_secs(cap))
        }
        None => {
            if ceiling != crate::settings::Limits::default().lease_max {
                summary["maxLeaseSeconds"] = ceiling.into();
            }
            None
        }
    };
    Some((summary, lease_limit))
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
    if digits.len() > 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let seconds = digits.parse::<u64>().ok()?;
    // The most any hub takes; the `queue-wait-max` setting is applied to the request.
    (1..=crate::settings::QUEUE_WAIT_MAX.1)
        .contains(&seconds)
        .then(|| Duration::from_secs(seconds))
}

struct Choices {
    targets: Vec<Target>,
    wait: Duration,
    seen: HashSet<String>,
    prefer_warm: bool,
}

/// The order is the caller's preference. Never expand the candidate set
/// beyond explicit, currently authorized discovery revisions.
fn choices(
    mut devices: Vec<Target>,
    query: &str,
    mode: QueueMode,
    pool: bool,
) -> Result<Choices, Code> {
    let limit = if pool {
        if mode != QueueMode::Explicit {
            return Err(Code::Conflict);
        }
        tether_hub_link::dial::MAX_POOL_TARGETS
    } else {
        4
    };
    let mut fields = query.split('&').peekable();
    let wait = fields
        .next()
        .and_then(wait_duration)
        .ok_or(Code::Conflict)?;
    let prefer_warm = pool && fields.next_if_eq(&"routing=warm").is_some();
    let mut targets = Vec::new();
    let mut seen = HashSet::new();
    for field in fields {
        let (session, revision) = field
            .strip_prefix("candidate=")
            .and_then(|pair| pair.split_once('.'))
            .ok_or(Code::Conflict)?;
        if seen.len() >= limit || !seen.insert(session.to_owned()) {
            return Err(Code::Conflict);
        }
        // Even discarded candidates count towards the limit. Never accept
        // malformed fields or allow the same session at two revisions.
        if mode == QueueMode::Automatic
            && ![session, revision]
                .iter()
                .all(|id| id.len() == 43 && secrets::well_formed(id))
        {
            return Err(Code::Conflict);
        }
        if let Some(index) = devices.iter().position(|device| {
            device.summary["sessionId"] == session && device.revision == revision
        }) {
            targets.push(devices.swap_remove(index));
        } else if mode == QueueMode::Explicit {
            return Err(Code::StaleRevision);
        }
    }
    // A nonempty, well-formed automatic request may have lost all matches
    // since discovery. wait_any will return NotConnected without dispatch.
    if seen.len() < if prefer_warm { 2 } else { 1 } {
        return Err(Code::Conflict);
    }
    Ok(Choices {
        targets,
        wait,
        seen,
        prefer_warm,
    })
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
    let available = 4usize.saturating_sub(submitted);
    if submitted > 4 && mode == QueueMode::Automatic {
        return None;
    }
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
        || digits.len() > 7
        || !digits.iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let ms = value.to_str().ok()?.parse::<u64>().ok()?;
    (1..=crate::settings::QUEUE_WAIT_MAX.1 * 1000)
        .contains(&ms)
        .then(|| wait.min(Duration::from_millis(ms)))
}

/// Dashboard users may inspect the scope of their own active device tokens.
/// Only a public token ID reaches the page. This route cannot open a circuit.
pub(super) async fn dashboard_readiness(
    shared: &Arc<Shared>,
    request: &Request<Incoming>,
) -> Response<Body> {
    let Some(member) = super::member(shared, request.headers()) else {
        return super::not_member(shared);
    };
    let Some(mut fields) = explain::fields(request.uri()) else {
        return error(shared, StatusCode::BAD_REQUEST, "Repeated device filter.");
    };
    let id = fields.remove("tokenId");
    let fleet = shared.fleet();
    let Some(devices) = id
        .as_ref()
        .and_then(Value::as_str)
        .and_then(|id| fleet.team.own_device_token(&member.key, id))
        .and_then(|hash| visible(shared, hash, false))
    else {
        return error(
            shared,
            StatusCode::FORBIDDEN,
            "Device control is not allowed.",
        );
    };
    explain::report(
        shared,
        devices,
        fields,
        fleet
            .team
            .own_device_token(
                &member.key,
                id.as_ref().and_then(Value::as_str).unwrap_or_default(),
            )
            .unwrap_or_default(),
        Some(&secrets::member_id(&member.key)),
        false,
    )
    .await
}

/// The refusal of a token that may not control devices: one made for something else, or one the
/// hub does not know (any more). A token for the operational history counts as unknown here, as
/// it does on every other route.
fn not_allowed(shared: &Shared, hash: &str) -> Response<Body> {
    refuse(
        shared,
        StatusCode::FORBIDDEN,
        if shared.allows_api_key(hash) {
            Code::WrongScope
        } else {
            Code::TokenRevoked
        },
        "Device control is not allowed.",
        None,
    )
}

pub(super) async fn handle(shared: Arc<Shared>, request: Request<Incoming>) -> Response<Body> {
    let received = tokio::time::Instant::now();
    let headers = request.headers();
    let script = !headers.contains_key(header::ORIGIN) && !headers.contains_key(header::COOKIE);
    let sent = bearer(headers).filter(|_| script);
    let well_formed =
        |token: &str, prefix| (token.strip_prefix(prefix)).is_some_and(secrets::well_formed);
    if let Some(secret) = sent.filter(|token| well_formed(token, booking::GUEST_PREFIX)) {
        let secret = secrets::hash(secret);
        return booking::guest(shared, secret, request).await;
    }
    let Some(token) = sent.filter(|token| well_formed(token, "thub_api_")) else {
        return error(
            &shared,
            StatusCode::UNAUTHORIZED,
            "Use a device control token.",
        );
    };
    let hash = secrets::hash(token);
    // Any token may ask about itself.
    if request.uri().path() == token::TOKEN_PATH {
        return token::describe(&shared, &hash);
    }
    if !shared.allows_device_agent(&hash) {
        return not_allowed(&shared, &hash);
    }
    if request.uri().path() == token::STATUS_PATH {
        return token::fleet_status(&shared, &hash);
    }
    if request.uri().path().starts_with("/api/v1/bookings/") {
        return booking::handle(shared, hash, request, None).await;
    }
    if request.uri().path() == tether_hub_link::lease::CHANNEL_PATH {
        return channel::open(shared, hash, request).await;
    }
    if request.uri().path() == "/api/v1/baselines" {
        return baselines::list(&shared, &hash);
    }
    if request.uri().path() == "/api/v1/catalog" {
        return catalog::list(&shared, &hash, request.uri());
    }
    // The apps and the names of what a launch of each gets, never the values.
    if request.uri().path() == "/api/v1/launch-defaults" {
        return json_response(&shared, StatusCode::OK, shared.launch_defaults().names());
    }
    let Some(real) = real_devices(headers) else {
        return error(
            &shared,
            StatusCode::BAD_REQUEST,
            "Invalid real device request.",
        );
    };
    if real && !shared.has_device_pools() {
        return refuse(
            &shared,
            StatusCode::FORBIDDEN,
            Code::PoolRefused,
            REAL_NEEDS_POOL,
            None,
        );
    }
    // From before the devices are listed, so that no change of their tags is missed.
    let mut tag_changes = shared.tags_changed();
    let Some(mut devices) = visible(&shared, &hash, real) else {
        return not_allowed(&shared, &hash);
    };
    let path = request.uri().path();
    if matches!(path, "/api/v1/devices" | "/api/v1/devices/explain") {
        let Some(fields) = explain::fields(request.uri()) else {
            return error(&shared, StatusCode::BAD_REQUEST, "Repeated device filter.");
        };
        if path.ends_with("/explain") {
            let owner = shared.device_principal(&hash);
            return explain::report(&shared, devices, fields, &hash, owner.as_deref(), real).await;
        }
        let filter = match DeviceFilter::parse(&fields) {
            Ok(filter) => filter,
            Err(message) => return error(&shared, StatusCode::BAD_REQUEST, message),
        };
        devices.retain(|target| filter.matches(&target.summary));
        if let Some(wanted) = filter.baseline() {
            keep_newest(&mut devices, wanted, |target| &target.summary["baseline"]);
        }
        let excluded: Vec<Value> = devices
            .extract_if(.., |target| target.excluded)
            .map(|target| {
                let mut row = target.summary;
                row["reason"] = Code::MacNotForAgents.word().into();
                row
            })
            .collect();
        let rows: Vec<_> = devices
            .into_iter()
            .map(|target| (target.host, target.summary))
            .collect();
        let items = crate::operations::usage::with_connect_figures(&shared, rows).await;
        let mut answer = json!({"items": items});
        if !excluded.is_empty() {
            answer["excluded"] = excluded.into();
        }
        return json_response(&shared, StatusCode::OK, answer);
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
    let pool = inspection.is_none() && session == "pool";
    let flexible = pool || (inspection.is_none() && session == "any");
    let excluded: HashSet<String> = if inspection.is_none() {
        devices
            .extract_if(.., |target| target.excluded)
            .filter_map(|target| target.summary["sessionId"].as_str().map(str::to_owned))
            .collect()
    } else {
        HashSet::new()
    };
    let mut told = None;
    let (targets, wait, mode, mut seen) = if flexible {
        let mut modes = headers.get_all(AUTOMATIC_QUEUE_HEADER).iter();
        let mode = match (modes.next(), modes.next()) {
            (None, _) => QueueMode::Explicit,
            (Some(value), None) if value == "1" => QueueMode::Automatic,
            _ => return error(&shared, StatusCode::BAD_REQUEST, "Invalid queue mode."),
        };
        let query = request.uri().query().unwrap_or_default();
        let Choices {
            mut targets,
            wait,
            seen,
            prefer_warm,
        } = match choices(devices, query, mode, pool) {
            Ok(choices) => choices,
            Err(code) => {
                let asked = |field: &str| {
                    field
                        .strip_prefix("candidate=")
                        .and_then(|field| field.split_once('.'))
                        .is_some_and(|(session, _)| excluded.contains(session))
                };
                if query.split('&').any(asked) {
                    return admitting::not_for_agents(&shared);
                }
                return refuse(
                    &shared,
                    StatusCode::CONFLICT,
                    code,
                    "Check candidates and wait. List devices again.",
                    None,
                );
            }
        };
        let routing = waiting::routing(&shared.limits(), headers, prefer_warm);
        told = routing.told;
        if routing.warm {
            booking::prefer_warm(&shared, &hash, &mut targets);
        }
        (targets, wait, mode, seen)
    } else {
        let Some(target) = devices
            .into_iter()
            .find(|target| target.summary["sessionId"] == session)
        else {
            if excluded.contains(session) {
                return admitting::not_for_agents(&shared);
            }
            return refuse(
                &shared,
                StatusCode::NOT_FOUND,
                Code::NoSuchDevice,
                "No such virtual device.",
                None,
            );
        };
        if let Some(action) = inspection {
            return inspect::read(&shared, &hash, &target, action.to_owned(), request).await;
        }
        let Some(wait) = wait_budget(request.uri().query(), &target.revision) else {
            let stale = request.uri().query().is_some_and(|query| {
                let first = query.split('&').next().unwrap_or_default();
                first
                    .strip_prefix("revision=")
                    .is_some_and(|revision| revision != target.revision)
            });
            return refuse(
                &shared,
                StatusCode::CONFLICT,
                if stale {
                    Code::StaleRevision
                } else {
                    Code::Conflict
                },
                "Check the revision and queue wait. List devices again.",
                None,
            );
        };
        (vec![target], wait, QueueMode::Explicit, HashSet::new())
    };
    let Some(slots) = refresh_slots(headers, mode, seen.len()) else {
        return error(&shared, StatusCode::BAD_REQUEST, "Invalid queue refresh.");
    };
    let wait = match waiting::connect_wait(&shared.limits(), headers, wait) {
        Ok(wait) => wait,
        Err(sentence) => {
            return refuse(
                &shared,
                StatusCode::BAD_REQUEST,
                Code::WaitTooLong,
                &sentence,
                None,
            );
        }
    };
    let Some(wait) = remaining_wait(headers, mode, wait) else {
        return error(&shared, StatusCode::BAD_REQUEST, "Invalid queue budget.");
    };
    let deadline = (!wait.is_zero()).then(|| received + wait);
    let Some(accept) = websocket_accept(headers) else {
        return error(&shared, StatusCode::BAD_REQUEST, "Expected a WebSocket.");
    };
    // The operator's program decides before the connection is accepted, while nothing is held or
    // waited for. The client's wait starts when it is done.
    let requirements = json!({
        "sessions": targets.iter().map(|target| &target.summary["sessionId"]).collect::<Vec<_>>(),
        "waitSeconds": wait.as_secs(),
    });
    let asked = tokio::time::Instant::now();
    let admitting::Admitted {
        priority,
        holding,
        metadata,
    } = match admitting::connect(&shared, &hash, headers, flexible, requirements, &targets).await {
        Ok(admitted) => admitted,
        Err(refusal) => return refusal,
    };
    let deadline = deadline.map(|deadline| deadline + asked.elapsed());
    let knows_limits = knows_limits(headers);
    let agent = (headers.get(agent_label::HEADER))
        .and_then(|value| agent_label::from_header(value.as_bytes()));
    let operator = (holding.as_ref()).map_or_else(Default::default, |holding| holding.operator());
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
            Some(websocket_config()),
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
        // The candidates, by place, that a change of tags took from the token meanwhile.
        let mut withdrawn = HashSet::new();
        let slot = shared.direct_holds.enter(&hash, deadline.is_some());
        let admission = if let Some(until) = deadline {
            // One wait budget per account, even when CI rotates credentials.
            let Some(principal) = shared.device_principal(&hash) else {
                return;
            };
            let mut waiting = shared
                .wait_any(candidates(), &principal, until)
                .with_priority(priority);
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
                    _ = operator.asked() => {
                        tell_ended(&mut client, &operator).await;
                        return;
                    }
                    result = &mut waiting => break result,
                    Ok(()) = tag_changes.changed() => {
                        withdrawn = retagged::withdrawn(&shared, &hash, real, all());
                        for (place, target) in all().enumerate() {
                            if withdrawn.contains(&place) {
                                waiting.remove(target.identity());
                            }
                        }
                        continue;
                    }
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
                let Some(current) = self::targets_of(&shared, &hash, real) else {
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
            let principal = shared.device_principal(&hash);
            shared
                .reserve_agent_for(
                    &target.host,
                    &target.device,
                    &target.revision,
                    principal.as_deref(),
                )
                .map(|lease| (0, lease))
        };
        if !shared.allows_device_agent(&hash) {
            return;
        }
        // The change may have come together with the grant, of which the Mac knows nothing yet.
        if tag_changes.has_changed().unwrap_or(false) {
            withdrawn = retagged::withdrawn(&shared, &hash, real, all());
        }
        let admission = admission.and_then(|(index, lease)| {
            if withdrawn.contains(&index) {
                Err(CircuitError::NotConnected)
            } else {
                Ok((index, lease))
            }
        });
        let (index, lease) = match admission {
            Ok(lease) => {
                slot.holds();
                lease
            }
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
                refuse_admission(&mut client, reason, !wait.is_zero(), knows_limits).await;
                return;
            }
        };
        // Places count, so a withdrawn candidate keeps its own, with a revision no device has.
        let withdrawn = &withdrawn;
        let offered = || {
            candidates()
                .enumerate()
                .map(move |(place, (host, device, revision))| {
                    let revision = if withdrawn.contains(&place) {
                        ""
                    } else {
                        revision
                    };
                    (host, device, revision)
                })
        };
        let limit = |place: usize| {
            all()
                .nth(place)
                .and_then(|target| shared.pool_limit(&target.host))
        };
        let opened = tokio::select! {
            biased;
            _ = shared.shutdown.cancelled() => return,
            _ = revoked(&shared, &hash) => return,
            _ = client.read_u8() => return,
            // The Mac may prepare the device already. It hears of the end as it does when the
            // client leaves, and the release waits for its word.
            _ = operator.asked() => {
                tell_ended(&mut client, &operator).await;
                return;
            }
            result = lease.open_selected(index, offered(), flexible, deadline, limit, |place, lease| {
                let (Some(holding), Some(target)) = (&holding, all().nth(place)) else {
                    return;
                };
                // From here on only the Mac can say that the device is free again.
                let release = Arc::<crate::fleet::Release>::default();
                lease.release = Some(release.clone());
                lease.opening();
                holding.placed(crate::fleet::holders::Place {
                    host: target.host.clone(),
                    device: target.device.clone(),
                    until: lease.expires_at,
                    release,
                });
            }) => result,
        };
        let (index, lease, circuit, cold) = match opened {
            Ok(selected) => selected,
            Err(reason) => {
                // A circuit timeout has an ambiguous outcome. Only explicit
                // pre-dispatch failures may prompt another attempt.
                if matches!(
                    reason,
                    CircuitError::Busy
                        | CircuitError::AccountFull
                        | CircuitError::Overloaded
                        | CircuitError::Limit(_)
                        | CircuitError::QueueExpired
                ) {
                    refuse_admission(&mut client, reason, false, knows_limits).await;
                }
                return;
            }
        };
        let Some(target) = all().nth(index) else {
            return;
        };
        if let Some(holding) = &holding {
            holding.granted(target.summary["name"].as_str());
        }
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
            // The relay tells the client between two requests. One that runs is cut off after a
            // moment, and its outcome stays unknown to the client, as it is.
            _ = async {
                operator.asked().await;
                tokio::time::sleep(OPERATOR_GRACE).await;
            } => {}
            _ = relay(&shared, &hash, target, RelayMode::Direct(cold.map(|cold| (cold, told)), knows_limits, &operator, agent.as_deref()), &lease, client, Circuit::new(circuit.socket)) => {}
        }
    });
    let mut response = switching(accept);
    if let Some(word) = metadata {
        response.headers_mut().insert(
            tether_hub_link::metadata::HEADER,
            http::HeaderValue::from_static(word),
        );
    }
    response
}

async fn refuse_admission(
    client: &mut Circuit,
    reason: CircuitError,
    queued: bool,
    knows_limits: bool,
) {
    let reply = match reason {
        CircuitError::Overloaded => Reply::Waiting {
            reason: agent::Admission::Load,
        },
        CircuitError::Limit(limit) => Reply::Waiting {
            reason: limit.admission(knows_limits),
        },
        CircuitError::QueueExpired => Reply::Failed {
            message: agent::QUEUE_EXPIRED.into(),
        },
        CircuitError::AccountFull => Reply::Failed {
            message: agent::ACCOUNT_FULL.into(),
        },
        CircuitError::Busy => Reply::Failed {
            message: if queued {
                agent::QUEUE_FULL
            } else {
                agent::RESERVED
            }
            .into(),
        },
        _ => return,
    };
    let _ = timeout(Duration::from_secs(5), send(client, &reply, MAX_REQUEST)).await;
}

/// How long an action that runs while an administrator ends its hold may still take.
const OPERATOR_GRACE: Duration = Duration::from_secs(3);

/// The definite answer of a wait or a hold an administrator ended: nothing was sent for whatever
/// the client asks next.
async fn tell_ended(client: &mut Circuit, operator: &crate::fleet::holders::OperatorEnd) {
    let reply = Reply::Failed {
        message: operator.message(),
    };
    let _ = timeout(Duration::from_secs(2), send(client, &reply, MAX_REQUEST)).await;
}

async fn revoked(shared: &Shared, hash: &str) {
    while shared.allows_device_agent(hash) {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Both with whether the client knows the reasons of a Mac's limits ([`knows_limits`]).
enum RelayMode<'a> {
    /// For a request that could get any of several devices: whether the one it got was cold, and
    /// the rule it was chosen by, if the client asked for it.
    Direct(
        Option<(bool, Option<&'static str>)>,
        bool,
        &'a crate::fleet::holders::OperatorEnd,
        /// The name the caller's agent gave itself.
        Option<&'a str>,
    ),
    Booking(&'a booking::Measurements, bool),
}

async fn relay(
    shared: &Arc<Shared>,
    hash: &str,
    target: &Target,
    mode: RelayMode<'_>,
    lease: &crate::fleet::AgentLease<'_>,
    mut client: Circuit,
    mut host: Circuit,
) -> io::Result<()> {
    #[cfg(debug_assertions)]
    if std::env::var_os("TETHER_TEST_FLEET_WIRE").as_deref() == Some("1".as_ref()) {
        Circuit::trace_agent_pair(&mut client, &mut host);
    }
    let (selected, measurements, knows_limits, operator, agent) = match mode {
        RelayMode::Direct(selected, knows, operator, agent) => {
            (selected, None, knows, Some(operator), agent)
        }
        RelayMode::Booking(sample, knows) => (None, Some(sample), knows, None, None),
    };
    // A booking is ended through its own `stop`.
    let ended = || operator.filter(|operator| operator.is_asked());
    // Other Apple simulators can still use Watch and device controls: no build is for them.
    let runs = Runs::of(&target.summary);
    let phone = target.summary["kind"] == "physical";
    let restarts = target.summary["restartWithBuild"] == true;
    let restart_settings = target.summary["restartSettings"] == true;
    let owner = shared.device_owner(hash).unwrap_or_default();
    // A claim can be in progress on the Mac. Propagate an abandoned
    // client immediately, before accepting any input or publishing Ready.
    let hello: Reply = tokio::select! {
        biased;
        _ = client.read_u8() => return Ok(()),
        result = agent::with_deadline(Duration::from_secs(15), receive(&mut host, MAX_REQUEST)) => result??,
    };
    let permitted = || {
        measurements.is_none_or(|m| !m.stop.is_cancelled())
            && ended().is_none()
            && shared.allows_device_agent(hash)
            && !lease.expired()
            && !lease.disconnected.is_cancelled()
    };
    // The Mac can finish a pending claim between revocation polls. Check
    // again before publishing a grant or a refusal that could prompt retry.
    if !permitted() {
        if let Some(operator) = ended() {
            tell_ended(&mut client, operator).await;
        }
        return Ok(());
    }
    let session = target.summary["sessionId"].as_str().unwrap();
    let ready = matches!(hello, Reply::Ready);
    let reply = if let Some((cold, rule)) = selected
        && ready
    {
        Reply::Selected {
            cold,
            session: session.into(),
            revision: target.revision.clone(),
            routing: rule.map(str::to_owned),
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
    // Forgets this hold's channel key and ends its channel when the relay ends, however it ends.
    let channel_scope = channel::Scope::new(shared);
    // Before the client hears that it has the device, so that it can open the screen at once.
    if ready
        && let Some(m) = measurements
        && let Some(doorway) = channel_scope.screen(&target.summary, lease)
    {
        let _ = m.screen.set(Arc::new(doorway));
    }
    agent::with_deadline(
        Duration::from_secs(5),
        send(
            &mut outbound::Writer::new(&mut client, permitted),
            &reply,
            MAX_REQUEST,
        ),
    )
    .await??;
    if let Some(m) = measurements {
        let status = match reply {
            Reply::Ready => "ready",
            Reply::Waiting { .. } => "waiting",
            Reply::Failed { .. } => "refused",
            _ => return Ok(()),
        };
        let _ = m.grant.set((status, m.elapsed()));
    }
    if !ready {
        return Ok(());
    }
    // A booking keeps its own record. This one is for a device taken without one.
    let _hold = measurements.is_none().then(|| {
        let mut facts = crate::operations::bookings::Facts::new(
            shared,
            hash,
            "",
            (&target.host, &target.device, &target.summary),
            None,
        );
        facts.kind = crate::operations::bookings::Kind::Agent;
        facts.agent = agent.map(str::to_owned);
        crate::sessions::direct(shared, facts, lease.expires_at, || {
            if shared.shutdown.is_cancelled() {
                "ended"
            } else if ended().is_some() {
                "ended-by-administrator"
            } else if !shared.allows_device_agent(hash) {
                "revoked"
            } else if lease.expired() {
                "lease-expired"
            } else if lease.disconnected.is_cancelled() {
                if lease.host_gone() {
                    "mac-lost"
                } else {
                    "unavailable"
                }
            } else {
                "ended"
            }
        })
    });
    let mut watch = live::Watch::new(lease.keep_nothing);
    // Taken when the hold starts: lowering `lease-idle` never ends a hold that runs.
    let idle_limit = Duration::from_secs(shared.limits().lease_idle);
    // Whether an app on the device was started with the hub's launch defaults.
    let mut defaults_sent = false;
    loop {
        // What the Mac reports of the hold's lease channel counts as activity, as it does there.
        let mut idle = tokio::time::Instant::now() + idle_limit;
        let (mut request, timer) = tokio::select! {
            biased;
            // Nothing runs now, so the client can be told for certain.
            operator = async {
                match operator {
                    Some(operator) => {
                        operator.asked().await;
                        operator
                    }
                    None => std::future::pending().await,
                }
            } => {
                tell_ended(&mut client, operator).await;
                return Ok(());
            }
            next = tether_hub_link::lease::activity::until(
                &mut idle,
                idle_limit,
                Some(channel_scope.activity()),
                watch.next(&mut client, &mut host, permitted, measurements),
            ) => next??,
        };
        if tokio::time::Instant::now() >= idle {
            return Ok(());
        }
        timer.mark("dequeued");
        if !permitted() {
            if let Some(operator) = ended() {
                tell_ended(&mut client, operator).await;
            }
            return Ok(());
        }
        if let Some(reply) = watch
            .handle(
                shared,
                hash,
                &target.summary,
                &request,
                &mut host,
                || super::watch::Hold {
                    host: target.host.clone(),
                    device: target.device.clone(),
                    owner: owner.clone(),
                    cap: lease.expires_at,
                    deadline: lease.booking_deadline.clone(),
                },
                permitted,
            )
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
        if request.tool == tether_hub_link::lease::TOOL && request.arguments.is_empty() {
            // A guest opens the channel with its own secret, for what the owner allowed.
            let guest = measurements.and_then(|m| m.guest.as_ref());
            let reply = channel::grant(
                &channel_scope,
                guest.map_or(hash, |guest| guest.secret.as_str()),
                guest.map(|guest| guest.allow.as_slice()),
                &target.summary,
                lease,
            );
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
        if request.tool == agent::SAVE_BASELINE {
            // Nothing here looks at the client: a save that began is not cancelled by leaving.
            let saved = booking::save(
                shared,
                measurements,
                lease,
                defaults_sent,
                request,
                &mut host,
            );
            let (reply, over) = match saved.await? {
                Ok(began) => (began, true),
                Err(refused) => (refused, false),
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
            if over {
                return Ok(());
            }
            continue;
        }
        // The requests the hub adds its launch defaults to.
        let launch = request.tool == "launch_app"
            || request.tool == agent::RESTART_WITH_BUILD && restart_settings;
        if request.tool == "boot_device" {
            // The hub's word, never the client's: a Mac from before the limits does not know it.
            request.arguments.remove(REASONS_ARGUMENT);
            if knows_limits && request.immediate_start() && lease.longest_start().is_some() {
                request
                    .arguments
                    .insert(REASONS_ARGUMENT.into(), Value::Bool(true));
            }
        }
        let disconnect = request.disconnect();
        let tier = measurements.and_then(|_| request.service_tier());
        let boot = (measurements.is_some() && request.tool == "boot_device")
            .then(tokio::time::Instant::now);
        if disconnect {
            watch.end();
            if !lease.begin_release() {
                return Ok(());
            }
            if let Some(m) = measurements {
                let _ = m.release_started.set(tokio::time::Instant::now());
            }
        }
        let reply = tokio::select! {
            biased;
            _ = client.read_u8() => return Ok(()),
            result = ask_device(shared, &owner, (runs.as_ref(), lease, Taken { phone, restarts, restart_settings }), request, &mut host, &timer, permitted) => result?,
        };
        let host_reply = matches!(reply, Answer::Host(_) | Answer::Noted(_));
        defaults_sent |= launch && matches!(reply, Answer::Noted(_));
        let observe = !disconnect
            && measurements.is_some_and(|m| {
                m.replies.need_result() || (boot.is_some() && m.boot_done.get().is_none())
            });
        let result = agent::with_deadline(Duration::from_secs(15), async {
            let mut writer = outbound::Writer::new(&mut client, permitted);
            match reply {
                Answer::Local(reason) => send(&mut writer, &reason, MAX_REQUEST)
                    .await
                    .map(|()| outbound::ReplyResult::Unknown),
                Answer::Noted(reply) => send(&mut writer, &reply, agent::MAX_REPLY)
                    .await
                    .map(|()| outbound::ReplyResult::of(&reply)),
                // The answer to a disconnect is short, and says whether the Mac cleaned up.
                Answer::Host(size) if disconnect && size as usize <= MAX_REQUEST => {
                    let mut answer = vec![0; size as usize];
                    host.read_exact(&mut answer).await?;
                    if matches!(serde_json::from_slice(&answer), Ok(Reply::Released)) {
                        lease.confirm_release();
                        if let Some(m) = measurements
                            && let Some(start) = m.release_started.get()
                        {
                            let _ = m.cleanup_ms.set(start.elapsed().as_millis() as u64);
                        }
                    }
                    writer
                        .forward_reply(&mut answer.as_slice(), size, false)
                        .await
                }
                // So is the answer to a start with chosen services: the receipt says that it
                // succeeded.
                Answer::Host(size) if tier.is_some() && size as usize <= MAX_REQUEST => {
                    let mut answer = vec![0; size as usize];
                    host.read_exact(&mut answer).await?;
                    if let Some(m) = measurements {
                        let done =
                            matches!(serde_json::from_slice(&answer), Ok(Reply::Done { .. }));
                        *m.tier.lock().unwrap_or_else(|e| e.into_inner()) =
                            tier.clone().filter(|_| done);
                    }
                    writer
                        .forward_reply(&mut answer.as_slice(), size, observe)
                        .await
                }
                Answer::Host(size) => writer.forward_reply(&mut host, size, observe).await,
            }
        })
        .await??;
        timer.mark("forwarded");
        if let Some(m) = measurements
            && host_reply
            && !disconnect
        {
            m.replies.record(result, m.elapsed());
            if let Some(start) = boot {
                let _ = m.boot_reply.set(start.elapsed().as_millis() as u64);
                if result == outbound::ReplyResult::Done {
                    let _ = m.boot_done.set(());
                }
            }
        }
        if disconnect {
            return Ok(());
        }
    }
}

/// What the hub knows of the held device that decides which requests go to its Mac.
struct Taken {
    /// An enrolled lab phone.
    phone: bool,
    /// Its Mac restarts it with a build in one request.
    restarts: bool,
    /// And takes the launch's arguments and variables with that request.
    restart_settings: bool,
}

impl Taken {
    /// Why an app is not installed on this phone or uninstalled from it. A Mac from before builds
    /// for lab phones would close the hold over one, so it is sent none.
    fn app_refusal(&self, tool: &str, lab_builds: impl Fn() -> bool) -> Option<&'static str> {
        (self.phone && matches!(tool, "install_app" | agent::UNINSTALL_APP) && !lab_builds())
            .then_some(agent::LAB_BUILDS_UNSUPPORTED)
    }

    /// Whether the Mac takes `tool` without the feature for steps inside a device: on a phone,
    /// uninstalling belongs to the builds.
    fn uninstalls_from_phone(&self, tool: &str) -> bool {
        self.phone && tool == agent::UNINSTALL_APP
    }
}

enum Answer {
    Host(u32),
    Local(Reply),
    /// The Mac's answer, read by the hub to add to it.
    Noted(Reply),
}

async fn ask_device(
    shared: &Arc<Shared>,
    owner: &str,
    (runs, lease, taken): (Option<&Runs>, &crate::fleet::AgentLease<'_>, Taken),
    mut request: agent::Request,
    host: &mut Circuit,
    timer: &agent::local::ProofTimer,
    permitted: impl Fn() -> bool + Unpin,
) -> io::Result<Answer> {
    // Only a Mac that lists the feature takes these. A flow asks before its first step
    // (`check_flow` with `appControl`), a direct tool call is refused on its own.
    if let Some(message) = request
        .app_control_refusal(lease.app_control())
        .or_else(|| {
            let supported = taken.uninstalls_from_phone(&request.tool) || lease.guest_tools();
            request.guest_refusal(supported)
        })
        .or_else(|| request.network_refusal(lease.flow_network()))
    {
        return Ok(Answer::Local(Reply::Failed {
            message: message.into(),
        }));
    }
    if let Some(message) = taken.app_refusal(&request.tool, || lease.lab_builds()) {
        return Ok(Answer::Local(Reply::Failed {
            message: message.into(),
        }));
    }
    let takes_variables = runs.is_some_and(Runs::takes_variables);
    let variables = request.tool == "launch_app" && request.arguments.contains_key("environment");
    let requires_ios = request.tool == "check_flow"
        && request.arguments.get("requiresIos") == Some(&Value::Bool(true));
    if (variables || requires_ios) && !takes_variables {
        return Ok(Answer::Local(Reply::Failed {
            message: "Launch variables require an iOS simulator. No app was launched.".into(),
        }));
    }
    if requires_ios {
        request.arguments.remove("requiresIos");
    }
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
        if resolve
            && let Some(required) = request.arguments.remove("requireDisposable")
            && (required != Value::Bool(true) || !lease.disposable_qa())
        {
            return Ok(refusal());
        }
        let verify =
            !resolve && request.arguments.get("requireInstalled") == Some(&Value::Bool(true));
        if verify {
            request.arguments.remove("requireInstalled");
        }
        if !request.arguments.is_empty() || app.as_ref().is_some_and(|value| !value.is_string()) {
            return Ok(refusal());
        }
        let Some(runs) = runs else {
            return Ok(refusal());
        };
        let Ok(item) = library_file(shared, id, runs).await else {
            return Ok(refusal());
        };
        if (resolve && app.is_some())
            || app
                .as_ref()
                .is_some_and(|value| value.as_str() != item.bundle.as_deref())
            || !permitted()
        {
            return Ok(refusal());
        }
        if verify {
            let (Some(app), Some(digest)) = (app, item.digest) else {
                return Ok(refusal());
            };
            // Only the hub can bind a request to the pinned archive. The
            // external check_flow grammar rejects user-supplied receipts.
            request.arguments.insert("bundle_id".into(), app);
            request
                .arguments
                .insert("installation".into(), json!(format!("{id}:{digest}")));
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
    if request.tool == agent::RESTART_WITH_BUILD {
        let refuse = |reason: &str| {
            Ok(Answer::Local(Reply::Failed {
                message: reason.to_owned(),
            }))
        };
        if !taken.restarts {
            return refuse(agent::RESTART_UNSUPPORTED);
        }
        // The client names the build only. The hub adds the build's own app.
        let Some(id) = request.build_id().filter(|_| request.arguments.len() == 1) else {
            return refuse("Use only a positive buildId from list_builds.");
        };
        let Some(runs) = runs else {
            return Ok(unsupported());
        };
        let item = match library_file(shared, id, runs).await {
            Ok(item) => item,
            Err(reason) => return refuse(reason),
        };
        let Some(app) = item.bundle.filter(|app| agent::exact_app_id(app)) else {
            return refuse("No valid bundle ID for this build.");
        };
        request.arguments.insert("bundle_id".into(), json!(app));
    }
    // The hub's launch defaults for a restart with a build, when the Mac was sent any or had to
    // go without one.
    let mut restart_added = None;
    if request.tool == agent::RESTART_WITH_BUILD && taken.restart_settings {
        match launching::add_to_restart(&shared.launch_defaults(), takes_variables, &mut request) {
            Ok(added) => restart_added = added,
            Err(message) => return Ok(Answer::Local(Reply::Failed { message })),
        }
    }
    if matches!(
        request.tool.as_str(),
        "install_app" | agent::RESTART_WITH_BUILD
    ) {
        let Some(runs) = runs else {
            return Ok(unsupported());
        };
        // What an emulator runs may be known only since it started.
        let now = (!taken.phone).then(|| Runs::virtual_device(runs.platform, lease.abis()));
        let runs = now.as_ref().unwrap_or(runs);
        let added = restart_added.as_ref();
        let result = transfer_build(shared, owner, runs, &request, added, host, permitted);
        if let Some(reply) = agent::with_deadline(Duration::from_secs(120), result).await?? {
            return Ok(Answer::Local(reply));
        }
    } else {
        if let Some(id) = request.build_id() {
            let Some(runs) = runs else {
                return Ok(unsupported());
            };
            let bundle = match library_file(shared, id, runs).await {
                Ok(item) => item.bundle,
                Err(reason) => {
                    return Ok(Answer::Local(Reply::Failed {
                        message: reason.into(),
                    }));
                }
            };
            request.arguments.remove("buildId");
            request.arguments.insert("bundle_id".into(), json!(bundle));
            if request.operation().is_none() {
                return Ok(Answer::Local(Reply::Failed {
                    message: "No valid bundle ID for this build.".into(),
                }));
            }
        }
        if request.tool == "launch_app" {
            let limit = request.host_reply_limit(lease.longest_start().unwrap_or(START_SECONDS));
            let defaults = shared.launch_defaults();
            let launched = launching::with_defaults(
                &defaults,
                takes_variables,
                &mut request,
                limit,
                host,
                &permitted,
            );
            if let Some(reply) = launched.await? {
                timer.mark("sent");
                timer.mark("header");
                return Ok(Answer::Noted(reply));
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
    let limit = request.host_reply_limit(lease.longest_start().unwrap_or(START_SECONDS));
    if let Some(added) = &restart_added {
        let reply = agent::with_deadline(limit, receive(host, MAX_REPLY)).await??;
        timer.mark("header");
        return Ok(Answer::Noted(launching::restart_answer(reply, added)));
    }
    if request.tool == agent::RESTART_WITH_BUILD
        && !taken.restart_settings
        && let Some(app) = request.arguments.get("bundle_id").and_then(Value::as_str)
        && shared.launch_defaults().lists(app)
    {
        return Ok(Answer::Noted(launching::not_applied(limit, host).await?));
    }
    let size = agent::with_deadline(limit, host.read_u32()).await??;
    timer.mark("header");
    Ok(Answer::Host(size))
}

#[derive(PartialEq)]
pub(super) struct LibraryFile {
    pub(super) name: String,
    bytes: u64,
    pub(super) bundle: Option<String>,
    pub(super) digest: Option<String>,
    /// The ABIs of an APK's native libraries, comma separated.
    abis: Option<String>,
    platform: Platform,
    /// An iOS app signed for real devices. An APK says nothing: it serves emulators and phones.
    for_devices: bool,
    /// The lowest iOS version an app says it runs on.
    minimum_os: Option<String>,
}

/// The build `id` for a device of the kind of `runs`; a sentence when it is made for another.
pub(super) async fn library_file(
    shared: &Arc<Shared>,
    id: i64,
    runs: &Runs,
) -> Result<LibraryFile, &'static str> {
    let item = stored_file(shared, id).await?;
    match item.wrong_target(runs) {
        Some(reason) => Err(reason),
        None => Ok(item),
    }
}

/// The build `id`, whatever device it is for.
async fn stored_file(shared: &Arc<Shared>, id: i64) -> Result<LibraryFile, &'static str> {
    let shared = shared.clone();
    tokio::task::spawn_blocking(move || stored_file_in(&shared.history.database(), id))
        .await
        .map_err(|_| "The build library is unavailable.")?
}

/// Bookings already hold the database when they check a new pin.
fn stored_file_in(database: &rusqlite::Connection, id: i64) -> Result<LibraryFile, &'static str> {
    let download = library::download(database, "builds", id, crate::fleet::now())
        .map_err(|_| "Choose an existing build whose review is not Done.")?;
    let info = library::build(database, id, &library::Contributors::new())
        .map_err(|_| "No such build.")?;
    let platform = match info["platform"].as_str() {
        Some("ios") => Platform::Ios,
        Some("android") => Platform::Android,
        _ => return Err("No such build."),
    };
    let size = info["bytes"]
        .as_u64()
        .filter(|size| (1..=build::LIMIT).contains(size))
        .ok_or("Choose a build no larger than 500 MiB.")?;
    Ok(LibraryFile {
        name: download.file,
        digest: library::archive_digest(database, id)
            .map_err(|_| "Cannot check the build digest.")?,
        bytes: size,
        bundle: info["bundle_id"].as_str().map(str::to_owned),
        abis: info["abis"].as_array().map(|list| {
            let names: Vec<_> = list.iter().filter_map(Value::as_str).collect();
            names.join(",")
        }),
        platform,
        for_devices: info["target"] == "device",
        minimum_os: info["minimum_os"].as_str().map(str::to_owned),
    })
}

/// Sends a stored build to the Mac for `install_app`, in one of `owner`'s turns to read builds.
async fn transfer_build(
    shared: &Arc<Shared>,
    owner: &str,
    runs: &Runs,
    request: &agent::Request,
    added: Option<&crate::launch_defaults::Added>,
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
    let Some(_turn) = shared
        .build_reads
        .take(owner, crate::fleet::BUILD_READ_WAIT)
        .await
    else {
        return refuse("The hub is busy. Try again later.");
    };
    let item = match library_file(shared, id, runs).await {
        Ok(item) => item,
        Err(reason) => return refuse(reason),
    };
    if let Some(reason) = item.refusal(runs) {
        return refuse(&reason);
    }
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
        // The Mac's words, unlike the refusals above, which are this hub's own.
        failure @ Reply::Failed { .. } => {
            return Ok(Some(match added {
                Some(added) => launching::restart_answer(failure, added),
                None => failure,
            }));
        }
        _ => return Err(ErrorKind::InvalidData.into()),
    }
    let mut writer = outbound::Writer::new(host, permitted);
    send(
        &mut writer,
        &Build {
            id,
            platform: runs.platform,
            bytes,
            target: runs.target,
        },
        1024,
    )
    .await?;
    let digest = build::transfer(&mut file, &mut writer, bytes).await?;
    // Do not send the final digest (which lets the Mac install) unless
    // these exact bytes match the pinned build and the review is still open.
    let expected = build::sha256_hex(&digest);
    if item.digest.as_ref().is_some_and(|value| value != &expected) {
        return Err(ErrorKind::InvalidData.into());
    }
    if item.digest.is_none() {
        // Legacy upload with no previous download. Pin it on its first transfer.
        let worker = shared.clone();
        let file = item.name.clone();
        let value = expected.clone();
        let saved = tokio::task::spawn_blocking(move || {
            library::remember_package(&worker.history.database(), &file, &value, false)
        })
        .await?
        .map_err(io::Error::other)?;
        if !saved {
            return Err(ErrorKind::PermissionDenied.into());
        }
    }
    let item = LibraryFile {
        digest: Some(expected),
        ..item
    };
    if library_file(shared, id, runs).await != Ok(item) {
        return Err(ErrorKind::PermissionDenied.into());
    }
    writer.write_all(&digest).await?;
    writer.flush().await?;
    Ok(None)
}

#[test]
fn apps_come_and_go_only_on_phones_of_a_mac_that_knows_builds_for_them() {
    let refusal = |phone, lab_builds, tool| {
        Taken {
            phone,
            restarts: false,
            restart_settings: false,
        }
        .app_refusal(tool, || lab_builds)
    };
    for tool in ["install_app", agent::UNINSTALL_APP] {
        assert_eq!(refusal(true, true, tool), None);
        assert_eq!(
            refusal(true, false, tool),
            Some(agent::LAB_BUILDS_UNSUPPORTED)
        );
    }
    for lab_builds in [true, false] {
        assert_eq!(refusal(false, lab_builds, "install_app"), None);
        assert_eq!(refusal(false, lab_builds, agent::UNINSTALL_APP), None);
        assert_eq!(refusal(true, lab_builds, "launch_app"), None);
    }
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
        "revision=new&wait=3601",
        "revision=new&wait=00001",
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
                rules: 0,
                excluded: false,
                device: "same".into(),
                revision: "rev".into(),
                summary: json!({"sessionId":i.to_string()}),
            })
            .collect()
    };
    let Choices {
        targets: rows,
        wait,
        ..
    } = choices(
        devices(),
        "wait=5&candidate=2.rev&candidate=0.rev",
        QueueMode::Explicit,
        false,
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
        assert!(choices(devices(), query, QueueMode::Explicit, false).is_err());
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
                rules: 0,
                excluded: false,
                device: "same".into(),
                revision: rev.clone(),
                summary: json!({"sessionId":ids[i]}),
            })
            .collect();
        choices(devices, query, QueueMode::Automatic, false)
    };
    let candidate = |i: usize| format!("&candidate={}.{rev}", ids[i]);
    let old = format!("&candidate={}.{stale}", ids[0]);
    let query = format!(
        "wait=3{old}{}{}{}",
        candidate(2),
        candidate(3),
        candidate(1)
    );
    let Choices {
        targets: rows,
        wait,
        seen,
        ..
    } = pick(&query).unwrap();
    assert_eq!(seen.len(), 4);
    assert!(seen.contains(&ids[0]));
    assert_eq!(wait, Duration::from_secs(3));
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].host, "host2");
    assert_eq!(rows[1].host, "host1");
    assert!(
        pick(&format!("wait=3{old}{}", candidate(3)))
            .unwrap()
            .targets
            .is_empty()
    );
    assert!(pick("wait=3").is_err());
    for invalid in [
        format!("wait=3{old}{}", candidate(0)),
        format!("wait=3{old}{old}{}", candidate(1)),
        format!("{query}{}", candidate(4)),
        format!("wait=3&candidate=typo.{rev}{}", candidate(1)),
        format!("wait=3&candidate={}.bad{}", ids[0], candidate(1)),
        format!("wait=3{}&wait=4", candidate(1)),
    ] {
        assert!(pick(&invalid).is_err());
    }
}

#[test]
fn remaining_wait_is_bounded_unambiguous_and_cannot_extend_the_queue() {
    let mut headers = http::HeaderMap::new();
    let budget = Duration::from_secs(1);
    let check = |headers: &http::HeaderMap| remaining_wait(headers, QueueMode::Automatic, budget);
    assert_eq!(check(&headers), Some(budget));
    for invalid in ["", "0", "3600001", "1.5", "+1", " 3", "1,2", "00000001"] {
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

use super::{
    Body, Code, DeviceFilter, Response, Shared, StatusCode, Target, Value, error, json,
    json_response, secrets,
};
use serde_json::Map;
use std::collections::BTreeSet;

use crate::device_tags::FROM_HUB;
use tether_hub_link::device_filter::{Requirements, device_tags};
use tether_hub_link::system::{HostSystem, about_a_machine};

/// The most kinds of device an answer lists as `available`.
const AVAILABLE: usize = 100;

/// One reason a claim would not work now, for a person and for a script. The person reads of the
/// machine that has the device, which is not always a Mac.
fn blocker(code: Code, system: Option<HostSystem>) -> Value {
    let message = match system {
        Some(system) => system.says(code.meaning()),
        None => about_a_machine(code.meaning()).into(),
    };
    json!({"code": code.word(), "message": message, "retryable": code.retryable()})
}

pub(super) fn fields(uri: &http::Uri) -> Option<Map<String, Value>> {
    let mut fields = Map::new();
    for (key, value) in form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()) {
        if fields
            .insert(key.into_owned(), Value::String(value.into_owned()))
            .is_some()
        {
            return None;
        }
    }
    Some(fields)
}

/// How one device answers a request's requirements.
#[derive(Default)]
pub(super) struct Evaluation {
    pub missing: Vec<String>,
    /// Requirements nobody said anything about: neither met nor refuted.
    pub unknown: Vec<String>,
    evidence: Map<String, Value>,
}

impl Evaluation {
    /// What stands in the way, the first being the code a booking gets. A requirement that is
    /// refuted comes before one nobody spoke about.
    pub fn unmet(&self) -> impl Iterator<Item = Code> {
        let refuted = (!self.missing.is_empty()).then_some(Code::Requirements);
        let unknown = (!self.unknown.is_empty()).then_some(Code::Unreported);
        refuted.into_iter().chain(unknown)
    }
}

/// What the Mac of `row` measured of the trait `key`: one value, or every architecture the device
/// runs. Empty when it did not say. A disposable device's image names its architecture too, for
/// a Mac that reports no traits.
fn measured<'a>(row: &'a Value, key: &str) -> Vec<&'a str> {
    let image = row["workerImage"].as_str();
    match key {
        "abi" => {
            let listed: Vec<_> = row["traits"]["abi"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            if !listed.is_empty() {
                return listed;
            }
            image
                .filter(|id| id.starts_with("android-"))
                .and_then(|id| id.rsplit('.').next())
                .into_iter()
                .collect()
        }
        "image" => image.into_iter().collect(),
        "gpu" | "form" | "modelKey" | "retention" => {
            row["traits"][key].as_str().into_iter().collect()
        }
        _ => Vec::new(),
    }
}

/// The traits the operator's profile declares otherwise than the Mac measured them, in order. A
/// declaration never replaces a measurement, and the device meets neither value until the
/// profile is corrected.
pub(super) fn conflicts(row: &Value) -> Vec<&str> {
    let Some(declared) = row["declared"].as_object() else {
        return Vec::new();
    };
    declared
        .iter()
        .filter(|(key, value)| {
            let measured = measured(row, key);
            !measured.is_empty()
                && value
                    .as_str()
                    .is_none_or(|declared| !measured.contains(&declared))
        })
        .map(|(key, _)| key.as_str())
        .collect()
}

/// Compares `row`, one device of the listing, with `requested`. Discovery's explanation and a
/// booking's `require` both decide with this.
pub(super) fn evaluate(row: &Value, requested: &Requirements) -> Evaluation {
    let mut found = Evaluation::default();
    let conflicts = conflicts(row);
    for (key, expected) in &requested.traits {
        let known = measured(row, key);
        if !known.is_empty() {
            let conflict = conflicts.contains(&key.as_str());
            if conflict || !known.contains(&expected.as_str()) {
                found.missing.push(key.clone());
            }
            let mut evidence = json!({"actual": known.join(","), "source": "connector"});
            if conflict {
                evidence["declared"] = row["declared"][key].clone();
                evidence["conflict"] = true.into();
            }
            found.evidence.insert(key.clone(), evidence);
            continue;
        }
        // A host's single-use mode describes the guest lifecycle.
        // It provides no evidence about host isolation.
        let (actual, source) = match (key.as_str(), expected.as_str()) {
            ("isolation", "single_use" | "vm") => {
                let single = row["capabilities"]
                    .as_array()
                    .is_some_and(|features| features.iter().any(|v| v == "single_use"));
                (
                    Some(if single { "single_use" } else { "shared" }),
                    "connector",
                )
            }
            ("isolation", _) => (None, "unknown"),
            _ => match row["declared"][key].as_str() {
                Some(value) => (Some(value), "operator"),
                None => (None, "unknown"),
            },
        };
        if actual.is_none() {
            found.unknown.push(key.clone());
        } else if actual != Some(expected.as_str()) {
            found.missing.push(key.clone());
        }
        found
            .evidence
            .insert(key.clone(), json!({"actual":actual, "source":source}));
    }
    if !requested.tags.is_empty() {
        let tags = device_tags(row);
        if !requested.tags.iter().all(|tag| tags.contains(tag.as_str())) {
            found.missing.push("tag".to_owned());
        }
        // Whose word it is that a tag asked for is there. A Mac's word stands before the hub's.
        let sources = &row["tagSources"];
        let hub_alone = |tag: &String| sources[tag] == json!([FROM_HUB]);
        let source = if requested.tags.iter().any(hub_alone) {
            "operator"
        } else {
            "connector"
        };
        let mut evidence = json!({"actual":tags, "source":source});
        if sources.is_object() {
            evidence["sources"] = sources.clone();
        }
        found.evidence.insert("tag".to_owned(), evidence);
    }
    found
}

pub(super) async fn report(
    shared: &std::sync::Arc<Shared>,
    devices: Vec<Target>,
    mut fields: Map<String, Value>,
    hash: &str,
    owner: Option<&str>,
) -> Response<Body> {
    let session = fields.remove("sessionId");
    let revision = fields.remove("revision");
    if (revision.is_some() && session.is_none())
        || session.iter().chain(&revision).any(|value| {
            !value
                .as_str()
                .is_some_and(|s| s.len() == 43 && secrets::well_formed(s))
        })
    {
        return error(
            shared,
            StatusCode::BAD_REQUEST,
            "Check the session ID and revision.",
        );
    }
    let requested = match fields.remove("require") {
        Some(raw) => match Requirements::parse(raw.as_str().unwrap_or_default()) {
            Ok(values) => values,
            Err(message) => return error(shared, StatusCode::BAD_REQUEST, message),
        },
        None => Default::default(),
    };
    let checks = match DeviceFilter::requirements(&fields) {
        Ok(checks) => checks,
        Err(message) => return error(shared, StatusCode::BAD_REQUEST, message),
    };
    // What the pools offer at all, for an answer in which nothing matches.
    let available: BTreeSet<[Option<String>; 4]> = devices
        .iter()
        .filter(|target| !target.excluded)
        .map(|target| {
            ["platform", "kind", "model", "osVersion"]
                .map(|name| target.summary[name].as_str().map(str::to_owned))
        })
        .collect();
    let rows = devices
        .iter()
        .map(|target| (target.host.clone(), target.summary.clone()))
        .collect();
    let rows = crate::operations::usage::with_connect_figures(shared, rows).await;
    let mut items = Vec::new();
    for (target, mut row) in devices.into_iter().zip(rows) {
        if session.as_ref().is_some_and(|id| row["sessionId"] != *id) {
            continue;
        }
        let mut missing: Vec<_> = checks
            .iter()
            .filter(|(_, check)| !check.matches(&row))
            .map(|(key, _)| key.clone())
            .collect();
        let mut found = evaluate(&row, &requested);
        for key in std::mem::take(&mut found.missing) {
            if !missing.contains(&key) {
                missing.push(key);
            }
        }
        found.missing = missing;
        let mut blockers = Vec::new();
        if revision.as_ref().is_some_and(|rev| row["revision"] != *rev) {
            blockers.push(Code::StaleRevision);
        }
        // In the order a booking checks: whether agents may have the Mac, what the device is, and
        // then what holds it up now.
        let hub = shared.blockers(&target.host, &target.device, &target.revision, owner, None);
        if hub.contains(&Code::MacNotForAgents) {
            blockers.push(Code::MacNotForAgents);
        }
        blockers.extend(found.unmet());
        for code in hub {
            if !blockers.contains(&code) {
                blockers.push(code);
            }
        }
        row["requirements"] = Value::Object(found.evidence);
        row["unknown"] = json!(found.unknown);
        let reason = blockers.first().map_or("available", |code| code.word());
        let system = HostSystem::from_word(row["hostSystem"].as_str());
        row["blockers"] = blockers.iter().map(|code| blocker(*code, system)).collect();
        row["status"] = match reason {
            "available" => "ready",
            "requirements" | "mac_not_for_agents" => "incompatible",
            "stale_revision"
            | "host_offline"
            | "platform_unavailable"
            | "load_unknown"
            | "unreported" => "unknown",
            _ => "busy",
        }
        .into();
        row["reason"] = reason.into();
        row["missing"] = json!(found.missing);
        items.push(row);
    }
    // A device this token listed earlier, whose Mac or platform is away.
    if items.is_empty()
        && let Some(id) = session.as_ref().and_then(Value::as_str)
        && let Some(away) = shared.away_device(hash, id, revision.as_ref().and_then(Value::as_str))
    {
        items.push(away_row(id, away, &requested));
    }
    let unmatched = items.iter().all(|row| row["status"] == "incompatible");
    let missing_runtime = unmatched
        .then(|| missing_runtime(shared, hash, &fields))
        .flatten();
    let (status, advice) = [
        (
            "ready",
            "Claim a ready session with its revision. Availability can change.",
        ),
        (
            "busy",
            "Wait for a matching device or explicitly choose another.",
        ),
        (
            "unknown",
            "Refresh discovery and check pool access and host connectivity.",
        ),
        (
            "incompatible",
            "Review the missing requirements or select another pool.",
        ),
    ]
    .into_iter()
    .find(|(state, _)| items.iter().any(|row| row["status"] == *state))
    .unwrap_or(("unknown", "Check pool access and refresh discovery."));
    let advice = if status == "busy" && items.iter().any(|row| row["reason"] == "agent_drain") {
        "Agent admission is paused on a matching host. Choose another or wait for the operator to resume it."
    } else if status == "busy" && items.iter().any(|row| row["reason"] == "updating") {
        "Tether on a matching host is being updated. Choose another or wait: the host gives out devices again by itself."
    } else if status == "unknown" && items.iter().any(|row| row["reason"] == "unreported") {
        "Check unreported requirements with the operator before claiming."
    } else if missing_runtime == Some(true) {
        "No Mac of your pools has this system version. Ask for another, or ask the operator to install it."
    } else if status == "incompatible"
        && items
            .iter()
            .any(|row| row["reason"] == "mac_not_for_agents")
    {
        "This hub gives agents only devices on Macs that serve agents alone. Choose another device."
    } else {
        advice
    };
    let mut answer = json!({
        "status": status, "advice": advice, "items": items,
        "slots": super::token::slots_of(shared, hash, owner),
        "hosts": shared.agent_hosts(hash),
    });
    if unmatched {
        answer["available"] = available
            .into_iter()
            .take(AVAILABLE)
            .map(|[platform, kind, model, os]| {
                json!({"platform": platform, "kind": kind, "model": model, "osVersion": os})
            })
            .collect();
        answer["missingRuntime"] = json!(missing_runtime);
    }
    json_response(shared, StatusCode::OK, answer)
}

/// A device that is away, in the form of the listed ones. What nobody reports now is unknown, and
/// the device is not free.
fn away_row(session: &str, away: crate::fleet::away::AwayDevice, asked: &Requirements) -> Value {
    let row = &away.row;
    let tag = (!asked.tags.is_empty()).then_some("tag");
    let requirements: Map<String, Value> = asked
        .traits
        .keys()
        .map(String::as_str)
        .chain(tag)
        .map(|key| (key.to_owned(), json!({"actual": null, "source": "unknown"})))
        .collect();
    let mut shown = json!({
        "sessionId": session, "revision": away.revision, "host": away.label,
        "name": row.name, "displayName": row.name, "platform": row.platform,
        "osVersion": row.os_version, "state": "unavailable", "kind": row.kind, "busy": true,
        "hostLoad": "unknown", "hostStarting": false, "hostOverLimit": false,
        "serviceTier": row.service_tier, "model": row.model, "capabilities": [],
        "hidden": false, "favorite": false,
        "unknown": requirements.keys().cloned().collect::<Vec<_>>(),
        "requirements": requirements,
        "status": if away.code == Code::MacNotForAgents { "incompatible" } else { "unknown" },
        "reason": away.code.word(), "missing": [],
        // Only a Mac's devices come back: another machine's are for one lease each.
        "blockers": [blocker(away.code, Some(HostSystem::Mac))],
    });
    if let Some(traits) = super::measured_traits(&json!(row.traits)) {
        shown["traits"] = traits;
    }
    shown
}

/// Whether the system version the caller asked for is on none of the token's Macs; None when the
/// caller named no system or a Mac does not say what it has.
fn missing_runtime(shared: &Shared, hash: &str, fields: &Map<String, Value>) -> Option<bool> {
    let system: Map<String, Value> = fields
        .iter()
        .filter(|(key, _)| matches!(key.as_str(), "platform" | "minOs" | "maxOs"))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if system.is_empty() {
        return None;
    }
    let filter = DeviceFilter::parse(&system).ok()?;
    shared.missing_runtime(hash, |system, version| {
        filter.matches(&json!({"platform": system, "osVersion": version}))
    })
}

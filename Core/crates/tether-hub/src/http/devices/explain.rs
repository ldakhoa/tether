use super::{
    Body, Code, DeviceFilter, Response, Shared, StatusCode, Target, Value, error, json,
    json_response, secrets,
};
use serde_json::Map;
use std::collections::BTreeSet;
use tether_hub_link::device_filter::{Requirements, device_tags};

/// The most kinds of device an answer lists as `available`.
const AVAILABLE: usize = 100;

/// One reason a claim would not work now, for a person and for a script.
fn blocker(code: Code) -> Value {
    json!({"code": code.word(), "message": code.meaning(), "retryable": code.retryable()})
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

/// Compares `row`, one device of the listing, with `requested`. Discovery's explanation and a
/// booking's `require` both decide with this.
pub(super) fn evaluate(row: &Value, requested: &Requirements) -> Evaluation {
    let mut found = Evaluation::default();
    for (key, expected) in &requested.traits {
        // A host's single-use mode describes the guest lifecycle.
        // It provides no evidence about host isolation.
        let (actual, source) = match (key.as_str(), expected.as_str()) {
            ("isolation", "single_use") => {
                let single = row["capabilities"]
                    .as_array()
                    .is_some_and(|features| features.iter().any(|v| v == "single_use"));
                (
                    Some(if single { "single_use" } else { "shared" }),
                    "connector",
                )
            }
            ("isolation", _) => (None, "unknown"),
            ("image", _) if row["workerImage"].is_string() => {
                (row["workerImage"].as_str(), "connector")
            }
            ("abi", _)
                if row["workerImage"]
                    .as_str()
                    .is_some_and(|v| v.starts_with("android-")) =>
            {
                (
                    row["workerImage"]
                        .as_str()
                        .and_then(|v| v.rsplit('.').next()),
                    "connector",
                )
            }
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
        found.evidence.insert(
            "tag".to_owned(),
            json!({"actual":tags, "source":"connector"}),
        );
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
        row["blockers"] = blockers.iter().copied().map(blocker).collect();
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
    json!({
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
        "blockers": [blocker(away.code)],
    })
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

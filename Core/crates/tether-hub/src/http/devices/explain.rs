use super::downloads::{self, Offer, Switch};
use super::{
    Body, Code, DeviceFilter, Response, Runs, Shared, StatusCode, Target, Value, error, json,
    json_response, secrets, stored_file,
};
use serde_json::Map;
use std::collections::BTreeSet;

use crate::device_tags::FROM_HUB;
use crate::fleet::viewer::Viewer;
use tether_components::Component;
use tether_hub_link::choice::Match;
use tether_hub_link::device_filter::{Requirements, device_tags};
use tether_hub_link::system::{HostSystem, about_a_machine};

/// The most kinds of device an answer lists as `available`.
const AVAILABLE: usize = 100;
/// The most devices an answer lists as `creatable`.
const CREATABLE: usize = 20;

/// One reason a claim would not work now, for a person and for a script. The person reads of the
/// machine that has the device, which is not always a Mac.
fn blocker(code: Code, system: Option<HostSystem>) -> Value {
    let message = match system {
        Some(system) => system.says(code.meaning()),
        None => about_a_machine(code.meaning()).into(),
    };
    json!({"code": code.word(), "message": message, "retryable": code.retryable()})
}

/// Why the device of `row` has no adb for a hold, for somebody who asked for a device with it.
fn without_adb(row: &Value) -> &'static str {
    let can = |name: &str| {
        (row["capabilities"].as_array())
            .is_some_and(|names| names.iter().any(|listed| listed == name))
    };
    if row["kind"] != "emulator" {
        "Only an Android emulator has adb for the one who holds it."
    } else if !can("agents_only") || !can("single_use") {
        "adb is offered only on an emulator that is deleted when its hold ends, because no cleanup finds everything a shell can leave behind."
    } else {
        "The owner of its machine did not turn adb on with --fleet-agent-adb, or your token's pool does not allow it."
    }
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

/// What stands in the way when adb is all that the first device lacks: the sentence its
/// `requirements` blocker ends with.
fn lacks_adb_alone(items: &[Value]) -> Option<String> {
    let row = (items.iter()).find(|row| row["missing"] == json!(["adb"]))?;
    let blockers = row["blockers"].as_array()?;
    let blocker = blockers.iter().find(|one| one["code"] == "requirements")?;
    let message = blocker["message"].as_str()?;
    (message.ends_with(without_adb(row))).then(|| without_adb(row).to_owned())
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
        // An enrolled phone's or tablet's form is what its Mac says of it.
        "form" => (row["traits"]["form"].as_str())
            .or(row["lab"]["form"].as_str())
            .into_iter()
            .collect(),
        "gpu" | "modelKey" | "retention" => row["traits"][key].as_str().into_iter().collect(),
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
        if key == "egress" {
            // The hub narrows these capabilities to the ones the pool permits on this device.
            // An agent must still opt in and set the system proxy during its hold.
            let offers = |feature: &str| {
                row["capabilities"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|name| name == feature))
            };
            let proxy = row["kind"] == "emulator"
                && row["platform"]
                    .as_str()
                    .is_some_and(|name| name.eq_ignore_ascii_case("android"))
                && ["single_use", "agents_only", "egress", "ports"]
                    .into_iter()
                    .all(offers);
            let supported = proxy && expected == "system_proxy";
            if !supported {
                found.missing.push(key.clone());
            }
            found.evidence.insert(
                key.clone(),
                json!({
                    "actual": if proxy { "system_proxy" } else { "unsupported" },
                    "source": "connector", "supported": supported,
                }),
            );
            continue;
        }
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

#[test]
fn only_a_disposable_android_offer_can_support_the_system_proxy() {
    let requirement = |text| Requirements::parse(text).unwrap();
    let proxy = requirement("egress=system_proxy");
    let all = requirement("egress=all_traffic");
    let mut row = json!({
        "platform":"android","kind":"emulator",
        "capabilities":["single_use","agents_only","egress","ports"],
        "tags":["eu","egress"],"declared":{"network":"all_traffic"},
    });
    let actual = evaluate(&row, &proxy);
    assert!(actual.unmet().next().is_none());
    assert_eq!(actual.evidence["egress"]["actual"], "system_proxy");
    let stronger = evaluate(&row, &all);
    assert_eq!(stronger.unmet().next(), Some(Code::Requirements));
    assert_eq!(stronger.evidence["egress"]["supported"], false);
    let location = evaluate(&row, &requirement("device_location=eu"));
    assert_eq!(location.unmet().next(), Some(Code::Unreported));
    for field in ["kind", "platform", "capabilities"] {
        let mut incomplete = row.clone();
        incomplete.as_object_mut().unwrap().remove(field);
        assert_eq!(
            evaluate(&incomplete, &proxy).unmet().next(),
            Some(Code::Requirements)
        );
    }
    row["capabilities"] = json!(["egress"]);
    assert_eq!(
        evaluate(&row, &proxy).evidence["egress"]["actual"],
        "unsupported"
    );
}

/// The answer for `viewer`. With `real`, `devices` are the lab phones its pool names.
pub(super) async fn report(
    shared: &std::sync::Arc<Shared>,
    devices: Vec<Target>,
    mut fields: Map<String, Value>,
    viewer: impl Into<Viewer<'_>>,
    owner: Option<&str>,
    real: bool,
) -> Response<Body> {
    let viewer = viewer.into();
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
    let requested = match Requirements::take(&mut fields) {
        Ok(values) => values,
        Err(message) => return error(shared, StatusCode::BAD_REQUEST, message),
    };
    let build = match fields.remove("buildId") {
        None => None,
        Some(id) => {
            let id = id.as_str().unwrap_or_default();
            let Some(id) = (id.parse().ok()).filter(|id: &i64| *id > 0) else {
                return error(
                    shared,
                    StatusCode::BAD_REQUEST,
                    "Use only a positive buildId from list_builds.",
                );
            };
            match stored_file(shared, id).await {
                Ok(build) => Some(build),
                Err(reason) => return error(shared, StatusCode::NOT_FOUND, reason),
            }
        }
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
    let newest = newest_baseline(&rows, &fields, &checks, &requested);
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
        // Only a device that could have set the newest version can miss out on
        // it. Keep an unreported trait distinct from a baseline mismatch.
        let mut found = evaluate(&row, &requested);
        if missing.is_empty()
            && found.unmet().next().is_none()
            && newest.is_some_and(|newest| row["baseline"]["version"].as_u64() != Some(newest))
        {
            missing.push("baseline".to_owned());
        }
        for key in std::mem::take(&mut found.missing) {
            if !missing.contains(&key) {
                missing.push(key);
            }
        }
        found.missing = missing;
        let without_adb = (checks.iter())
            .any(|(key, check)| key == "adb" && !check.matches(&row))
            .then(|| without_adb(&row));
        let mut blockers = Vec::new();
        if revision.as_ref().is_some_and(|rev| row["revision"] != *rev) {
            blockers.push(Code::StaleRevision);
            row["metro"] = super::booking::metro::unavailable();
            for evidence in found.evidence.values_mut() {
                evidence["stale"] = true.into();
            }
        }
        // In the order a booking checks: whether agents may have the Mac, what the device is, and
        // then what holds it up now.
        let hub = shared.blockers(&target.host, &target.device, &target.revision, owner, None);
        if hub.contains(&Code::MacNotForAgents) {
            blockers.push(Code::MacNotForAgents);
        }
        blockers.extend(found.unmet());
        if let Some(build) = &build {
            blockers.extend(build.mismatch(Runs::of(&row).as_ref()));
        }
        for code in hub {
            if !blockers.contains(&code) {
                blockers.push(code);
            }
        }
        row["requirements"] = Value::Object(found.evidence);
        row["unknown"] = json!(found.unknown);
        let reason = blockers.first().map_or("available", |code| code.word());
        let system = HostSystem::from_word(row["hostSystem"].as_str());
        row["blockers"] = (blockers.iter())
            .map(|code| {
                let mut blocker = blocker(*code, system);
                if let (Code::Requirements, Some(why)) = (code, without_adb) {
                    let message = blocker["message"].as_str().unwrap_or_default();
                    blocker["message"] = format!("{message} {why}").into();
                }
                blocker
            })
            .collect();
        row["status"] = match reason {
            "available" => "ready",
            "requirements" | "mac_not_for_agents" | "wrong_target" | "wrong_abi" | "os_too_old" => {
                "incompatible"
            }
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
    if real {
        items.extend(
            refused_phones(shared, viewer)
                .into_iter()
                .filter(|row| session.as_ref().is_none_or(|id| row["sessionId"] == *id)),
        );
    }
    // A device this token listed earlier, whose Mac or platform is away.
    if items.is_empty()
        && let Some(id) = session.as_ref().and_then(Value::as_str)
        && let Some(away) =
            shared.away_device(viewer, id, revision.as_ref().and_then(Value::as_str))
    {
        items.push(away_row(id, away, &requested));
    }
    let unmatched = items.iter().all(|row| row["status"] == "incompatible");
    let missing_runtime = unmatched
        .then(|| missing_runtime(shared, viewer, &fields))
        .flatten();
    // A lab phone cannot be made, and a caller who named a session means that one.
    let fits = |row: &Value| {
        checks.iter().all(|(_, check)| check.matches(row))
            && evaluate(row, &requested).unmet().next().is_none()
            && (build.as_ref()).is_none_or(|build| build.mismatch(Runs::of(row).as_ref()).is_none())
    };
    let could_be_made = unmatched && !real && session.is_none();
    let creatable = if could_be_made {
        creatable(shared, viewer, fits)
    } else {
        Vec::new()
    };
    let downloadable = (could_be_made && creatable.is_empty())
        .then(|| downloadable(shared, viewer, &fields, &requested, fits))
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
    let reasons = |codes: &[Code]| {
        (items.iter().filter(|row| row["status"] == status))
            .any(|row| codes.iter().any(|code| row["reason"] == code.word()))
    };
    // Every phone in the way waits for a person: waiting alone would not help.
    let needs_a_person = (items.iter().filter(|row| row["status"] == "busy")).all(|row| {
        [Code::DeviceLocked, Code::DeviceAbsent, Code::DeviceBlocked]
            .iter()
            .any(|code| row["reason"] == code.word())
    });
    let lacking;
    let advice = if requested
        .traits
        .get("egress")
        .is_some_and(|value| value == "all_traffic")
    {
        "Routing all traffic is unsupported. The Android system proxy carries only traffic from apps that use it."
    } else if !creatable.is_empty() {
        "No device fits, but a Mac can make one. Book it with match.create, or with --create."
    } else if let Some(found) = &downloadable {
        lacking = found.advice();
        lacking.as_str()
    } else if status == "busy" && needs_a_person {
        "A lab phone needs someone at its Mac. Choose another, or ask the operator to look at it."
    } else if status == "incompatible"
        && reasons(&[Code::WrongTarget, Code::WrongAbi, Code::OsTooOld])
    {
        "The build does not run on these devices. Choose another build or other devices."
    } else if status == "incompatible" && reasons(&[Code::PoolRefused]) {
        "Your token's pool does not name these lab phones. Choose another, or ask the operator to add one."
    } else if status == "busy" && items.iter().any(|row| row["reason"] == "agent_drain") {
        "Agent admission is paused on a matching host. Choose another or wait for the operator to resume it."
    } else if status == "busy" && items.iter().any(|row| row["reason"] == "updating") {
        "Tether on a matching host is being updated. Choose another or wait: the host gives out devices again by itself."
    } else if status == "unknown" && items.iter().any(|row| row["reason"] == "unreported") {
        "Check unreported requirements with the operator before claiming."
    } else if missing_runtime == Some(true) {
        lacking = format!(
            "No Mac of your pools has {}. Ask for another version, or ask a Mac's operator to install it.",
            system_asked_for(&fields)
        );
        lacking.as_str()
    } else if status == "incompatible"
        && items
            .iter()
            .any(|row| row["reason"] == "mac_not_for_agents")
    {
        "This hub gives agents only devices on Macs that serve agents alone. Choose another device."
    } else if status == "incompatible"
        && let Some(why) = lacks_adb_alone(&items)
    {
        lacking = why;
        lacking.as_str()
    } else {
        advice
    };
    let mut answer = json!({
        "status": status, "advice": advice, "items": items,
        "slots": super::token::slots_of(shared, viewer, owner),
        "hosts": shared.agent_hosts(viewer),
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
        if !creatable.is_empty() {
            answer["creatable"] = creatable.into();
        }
        if let Some(found) = &downloadable {
            answer["downloadable"] = found.shown();
        }
    }
    json_response(shared, StatusCode::OK, answer)
}

/// The version that a baseline asked for by its name alone means: the newest among the devices
/// that are what the caller asks for otherwise.
fn newest_baseline(
    rows: &[Value],
    fields: &Map<String, Value>,
    checks: &[(String, DeviceFilter)],
    requested: &Requirements,
) -> Option<u64> {
    let wanted = fields.get("baseline")?.as_str()?;
    if wanted.contains('@') {
        return None;
    }
    rows.iter()
        .filter(|row| {
            checks.iter().all(|(_, check)| check.matches(row))
                && evaluate(row, requested).unmet().next().is_none()
        })
        .filter_map(|row| row["baseline"]["version"].as_u64())
        .max()
}

/// The devices that `fits` and that a Mac could make for a booking, each once, and whether one could
/// be made now. Those of one Mac come with the newest systems first.
fn creatable(shared: &Shared, viewer: Viewer<'_>, fits: impl Fn(&Value) -> bool) -> Vec<Value> {
    let makers = super::catalog::makers(shared, viewer).unwrap_or_default();
    let mut seen = std::collections::BTreeMap::<_, usize>::new();
    let mut found: Vec<Value> = Vec::new();
    for maker in &makers {
        for entry in &maker.catalog.report.entries {
            if !maker
                .describe(shared, entry)
                .is_some_and(|(row, _)| fits(&row))
            {
                continue;
            }
            // Preserve catalog order and identity, including distinct images of the same OS.
            let key = (entry, maker.location());
            let open = maker.is_open(entry);
            if let Some(&index) = seen.get(&key) {
                if open {
                    found[index]["open"] = true.into();
                }
            } else if found.len() < CREATABLE {
                seen.insert(key, found.len());
                let mut row = json!({
                    "platform": entry.platform, "kind": entry.kind(), "model": entry.name,
                    "modelKey": entry.model_key, "osVersion": entry.os_version,
                    "image": entry.image, "open": open,
                });
                if let Some(abi) = &entry.abi {
                    row["abi"] = abi.as_str().into();
                }
                if let Some(location) = maker.location() {
                    row["deviceLocation"] = location.into();
                }
                found.push(row);
            }
        }
    }
    found
}

/// A system that no Mac of the token has and that would let one make what is asked for.
struct Downloadable {
    component: Component,
    /// On how many computers it would.
    macs: usize,
    /// Who does not let a booking install it, on all of them.
    missing: Option<Switch>,
}

impl Downloadable {
    fn shown(&self) -> Value {
        let mut shown = json!({
            "platform": self.component.platform().as_str(), "version": self.component.version(),
            "macs": self.macs, "missing": self.missing.map(Switch::word),
        });
        if let Some(tag) = self.component.tag() {
            shown["tag"] = tag.as_str().into();
        }
        shown
    }

    fn advice(&self) -> String {
        let system = &self.component;
        match self.missing {
            None => format!(
                "No Mac of your pools has {system}, but one can install it and make the device. \
                 Book it with match.create and match.allowDownload, or with --create and \
                 --allow-download."
            ),
            Some(switch) => format!(
                "No Mac of your pools has {system}. {} A booking with --allow-download could have \
                 it installed then.",
                switch.sentence()
            ),
        }
    }
}

/// Whether installing one system would let a Mac of the token make a device that `fits`. This looks
/// only at what the Macs said before, and asks nobody for anything.
fn downloadable(
    shared: &Shared,
    viewer: Viewer<'_>,
    fields: &Map<String, Value>,
    requested: &Requirements,
    fits: impl Fn(&Value) -> bool,
) -> Option<Downloadable> {
    let field = |name: &str| fields.get(name).and_then(Value::as_str).map(str::to_owned);
    let asked = Match {
        platform: field("platform"),
        kind: field("kind"),
        // A filter has no field for one version: the oldest that would do is what is installed.
        os_version: field("minOs"),
        image: requested.traits.get("image").cloned(),
        image_tag: field("imageTag"),
        ..Match::default()
    };
    let components = asked.components();
    let makers = super::catalog::makers(shared, viewer).unwrap_or_default();
    let offers = downloads::offers(shared, &makers, &components);
    let fitting: Vec<&Offer> = (offers.iter())
        .filter(|offer| {
            let maker = &offer.maker;
            (maker.catalog.report.entries.iter()).any(|entry| {
                maker
                    .describe(shared, entry)
                    .is_some_and(|(row, _)| fits(&row))
            })
        })
        .collect();
    let of = |component: &Component, allowed: bool| {
        let macs: BTreeSet<&str> = fitting
            .iter()
            .filter(|offer| offer.component == *component && offer.installer.is_ok() == allowed)
            .map(|offer| (offer.maker.catalog.report.machine.as_deref()).unwrap_or(&offer.maker.id))
            .collect();
        macs.len()
    };
    let allowed = fitting.iter().find(|offer| offer.installer.is_ok());
    let missing = (fitting.iter())
        .filter_map(|offer| offer.installer.as_ref().err())
        .max()
        .copied();
    let found = match allowed {
        Some(offer) => offer,
        None => {
            (fitting.iter()).find(|offer| offer.installer.as_ref().err() == missing.as_ref())?
        }
    };
    Some(Downloadable {
        component: found.component.clone(),
        macs: of(&found.component, allowed.is_some()),
        missing: missing.filter(|_| allowed.is_none()),
    })
}

/// The system the caller asked for, in words: `iOS 26.1 or later`. The filter was read before, so
/// its versions are versions.
fn system_asked_for(fields: &Map<String, Value>) -> String {
    let field = |name: &str| fields.get(name).and_then(Value::as_str);
    let system = match field("platform") {
        Some(name) if name.eq_ignore_ascii_case("ios") => "iOS",
        Some(name) if name.eq_ignore_ascii_case("android") => "Android",
        _ => "a system",
    };
    match (field("minOs"), field("maxOs")) {
        (Some(from), Some(to)) if from == to => format!("{system} {from}"),
        (Some(from), Some(to)) => format!("{system} {from} to {to}"),
        (Some(from), None) => format!("{system} {from} or later"),
        (None, Some(to)) => format!("{system} {to} or earlier"),
        (None, None) => system.to_owned(),
    }
}

/// The lab phones of the Macs this token may use that its pool does not name, in the form of the
/// listed ones. Each is only its alias, its platform and that reason: what else the Mac says of a
/// phone is for those who may have it. No revision, so nothing can be asked of it.
fn refused_phones(shared: &Shared, viewer: Viewer<'_>) -> Vec<Value> {
    let mut rows = Vec::new();
    for host in shared.agent_listing(viewer) {
        let (Some(id), true) = (host["id"].as_str(), host["device_agent"] == true) else {
            continue;
        };
        let system = HostSystem::from_word(host["system"].as_str());
        for entry in host["devices"].as_array().into_iter().flatten() {
            let (Some(device), true) = (entry["id"].as_str(), entry["pool_refused"] == true) else {
                continue;
            };
            rows.push(json!({
                "sessionId": secrets::hash(&format!("fleet-device:{id}/{device}")),
                "revision": null, "host": host["name"], "name": device, "displayName": device,
                "platform": entry["platform"], "osVersion": null, "state": "unavailable",
                "kind": "physical", "busy": true, "hostLoad": "unknown", "hostStarting": false,
                "hostOverLimit": false, "serviceTier": null, "model": null, "capabilities": [],
                "hidden": false, "favorite": false, "requirements": {}, "unknown": [],
                "status": "incompatible", "reason": Code::PoolRefused.word(), "missing": [],
                "blockers": [blocker(Code::PoolRefused, system)],
            }));
        }
    }
    rows
}

/// A device that is away, in the form of the listed ones. What nobody reports now is unknown, and
/// the device is not free.
fn away_row(session: &str, away: crate::fleet::away::AwayDevice, asked: &Requirements) -> Value {
    let row = &away.row;
    let tag = (!asked.tags.is_empty()).then_some("tag");
    let mut requirements: Map<String, Value> = asked
        .traits
        .keys()
        .map(String::as_str)
        .chain(tag)
        .map(|key| (key.to_owned(), json!({"actual": null, "source": "unknown"})))
        .collect();
    let traits = super::measured_traits(&json!(row.traits));
    if let Some(known) = &traits {
        for (key, evidence) in &mut requirements {
            if let Some(last) = known.get(key) {
                evidence["stale"] = true.into();
                evidence["lastKnown"] = last.clone();
            }
        }
    }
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
    if let Some(traits) = traits {
        shown["traits"] = traits;
    }
    shown
}

/// Whether the system version the caller asked for is on none of the token's Macs; None when the
/// caller named no system or a Mac does not say what it has.
fn missing_runtime(
    shared: &Shared,
    viewer: Viewer<'_>,
    fields: &Map<String, Value>,
) -> Option<bool> {
    let system: Map<String, Value> = fields
        .iter()
        .filter(|(key, _)| matches!(key.as_str(), "platform" | "minOs" | "maxOs"))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if system.is_empty() {
        return None;
    }
    let filter = DeviceFilter::parse(&system).ok()?;
    shared.missing_runtime(viewer, |system, version| {
        filter.matches(&json!({"platform": system, "osVersion": version}))
    })
}

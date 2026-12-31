//! `connect_device` for a request the hub has to book first: the hub chooses the device, starts it
//! in a service tier, or shows a label with it. The booking is made, waited for and attached in
//! one call, so an agent sees one tool that holds a device.

use std::sync::Arc;

use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Map, Value, json};
use tether_hub_link::choice::{self, Candidate, Match};
use tether_hub_link::dial::LONGEST_WAIT_SECONDS;
use tether_hub_link::names;
use tether_hub_link::refusal::Code;
use tokio_util::sync::CancellationToken;

use super::Fleet;
use super::devices::{Devices, Install, coded, valid_session};
use super::standing::{Short, asked, look};
use crate::caller::{self, Run};
use crate::choosing;
use crate::http_client::HttpClient;
use crate::problem::Problem;

/// The length to ask for on a hub that does not say how long a booking may be.
const USUAL_CEILING: u64 = 3600;

/// Both kinds of install need the receipt even if the caller also names the device.
fn installing(arguments: &Map<String, Value>) -> bool {
    arguments.contains_key("preloadBuildId") || arguments.contains_key("installUrl")
}

pub(super) fn needed(arguments: &Map<String, Value>) -> bool {
    ["match", "device", "os", "serviceTier", "label", "retention"]
        .iter()
        .any(|field| arguments.contains_key(*field))
        || arguments.contains_key("bookingId")
            && (!arguments.contains_key("sessionId") || installing(arguments))
}

/// Whether `arguments` read as a request for a device. One that does not is refused, and must not
/// cost a request that waits its place in line.
pub(super) fn reads(arguments: &Map<String, Value>, physical: bool) -> bool {
    if !needed(arguments) {
        return (arguments.get("sessionId").and_then(Value::as_str)).is_some_and(valid_session);
    }
    let mut arguments = arguments.clone();
    (physical || short(&mut arguments).is_ok()) && plan(arguments, physical, None).is_ok()
}

/// What the hub is asked, and what stays for the attach.
struct Plan {
    booking: String,
    /// None to attach a booking that exists.
    selection: Option<Value>,
    /// None leaves the wait to the hub.
    wait: Option<u64>,
    /// `typing`, `capture`, `preloadBuildId`, and `installUrl` with its digest.
    rest: Map<String, Value>,
}

/// `baseline` is what a virtual device starts from when `match` does not say.
fn plan(
    mut arguments: Map<String, Value>,
    physical: bool,
    baseline: Option<&str>,
) -> Result<Plan, &'static str> {
    const FIELDS: &str = "Check the fields of connect_device.";
    if arguments.contains_key("reset") {
        return Err("reset needs a device that is held already.");
    }
    if let Some(booking) = arguments.remove("bookingId") {
        let id = booking
            .as_str()
            .filter(|id| tether_hub_link::dial::booking_timestamp(id).is_some())
            .ok_or("Check the bookingId.")?;
        let known = [
            "typing",
            "capture",
            "preloadBuildId",
            "installUrl",
            "installSha256",
        ];
        let pin = ["sessionId", "revision"];
        let pinned = installing(&arguments)
            && pin.iter().all(|key| {
                arguments
                    .get(*key)
                    .and_then(Value::as_str)
                    .is_some_and(valid_session)
            });
        if arguments
            .keys()
            .any(|key| !(known.contains(&key.as_str()) || pinned && pin.contains(&key.as_str())))
        {
            return Err("A bookingId fixes the device and how it is held. Leave out the rest.");
        }
        return Ok(Plan {
            booking: id.to_owned(),
            selection: None,
            wait: Some(LONGEST_WAIT_SECONDS),
            rest: arguments,
        });
    }
    let wait = match arguments.remove("waitSeconds") {
        None => None,
        Some(wait) => Some(
            wait.as_u64()
                .filter(|seconds| *seconds <= LONGEST_WAIT_SECONDS)
                .ok_or("waitSeconds takes 0 to 3600.")?,
        ),
    };
    let mut selection = match arguments.remove("match") {
        Some(mut wanted) => {
            if physical {
                // This server claims real phones only, so a caller need not say so.
                let fields = wanted.as_object_mut().ok_or(FIELDS)?;
                if fields
                    .get("kind")
                    .is_some_and(|kind| kind != choice::REAL_DEVICE)
                {
                    return Err("This server claims lab phones only. Check the device kind.");
                }
                fields.insert("kind".into(), json!(choice::REAL_DEVICE));
            }
            let mut wanted: Match = serde_json::from_value(wanted).map_err(|_| FIELDS)?;
            if wanted.read()?.real && !physical {
                return Err("This server claims virtual devices only.");
            }
            if !physical && !wanted.create && wanted.baseline.is_none() {
                wanted.baseline = baseline.map(str::to_owned);
            }
            if arguments.contains_key("installUrl") {
                choosing::apk_match(&mut wanted)?;
            } else {
                choosing::check(&wanted)?;
            }
            json!({"match": wanted})
        }
        None if physical => {
            return Err("A lab phone has no service tier, and takes a label only with match.");
        }
        None => {
            let id = |value: Option<Value>| {
                value
                    .and_then(|id| id.as_str().map(str::to_owned))
                    .filter(|id| valid_session(id))
                    .ok_or("Give match, or sessionId with its revision from list_devices.")
            };
            let first = Candidate {
                session_id: id(arguments.remove("sessionId"))?,
                revision: id(arguments.remove("revision"))?,
            };
            match arguments.remove("alternatives") {
                None => json!(first),
                Some(others) => {
                    // The hub takes a booted device first anyway.
                    if arguments.remove("routing").is_some_and(|way| way != "warm") {
                        return Err(
                            "With serviceTier or label the hub takes a booted device first. Leave out routing list.",
                        );
                    }
                    let mut list = vec![first];
                    list.extend(
                        serde_json::from_value::<Vec<Candidate>>(others).map_err(|_| FIELDS)?,
                    );
                    if !choice::valid_candidates(&list) {
                        return Err("Give each of the alternatives once, 15 devices at most.");
                    }
                    json!({"candidates": list})
                }
            }
        }
    };
    if let Some(wait) = wait {
        selection["waitSeconds"] = json!(wait);
    }
    if let Some(tier) = arguments.remove("serviceTier") {
        if physical {
            return Err("A lab phone has no service tier.");
        }
        tether_hub_link::agent::services::ServiceTier::asked(&tier)?;
        selection["serviceTier"] = tier;
    }
    if let Some(label) = arguments.remove("label") {
        if !label.as_str().is_some_and(choice::valid_label) {
            return Err(choice::LABEL_RULE);
        }
        selection["label"] = label;
    }
    if let Some(retention) = arguments.remove("retention") {
        if physical {
            return Err("A lab phone is kept, so it has no retention.");
        }
        if retention != choice::KEEP_NOTHING {
            return Err(choice::RETENTION_RULE);
        }
        selection["retention"] = retention;
    }
    if let Some(pairs) = arguments.remove("metadata") {
        let pairs = tether_hub_link::metadata::check(&pairs).map_err(|_| FIELDS)?;
        if !pairs.is_empty() {
            selection["metadata"] = json!(pairs);
        }
    }
    let kept = ["typing", "capture", "installUrl", "installSha256"];
    if arguments.keys().any(|key| !kept.contains(&key.as_str())) {
        return Err("Use match, or sessionId with its revision and alternatives, not both.");
    }
    Ok(Plan {
        booking: crate::library::booking_id(),
        selection: Some(selection),
        wait,
        rest: arguments,
    })
}

/// Reads `device` and `os`, the short way to say which device. What they leave out is what
/// `borrow` leaves out: the newest system, any phone, and a device that may be made. The rest of
/// `match` still narrows it.
fn short(arguments: &mut Map<String, Value>) -> Result<Option<Short>, &'static str> {
    if !(arguments.contains_key("device") || arguments.contains_key("os")) {
        return Ok(None);
    }
    let whole = asked(arguments);
    let look = look(arguments.remove("waitSeconds").as_ref())?;
    // Nothing is installed before the device has started, and it starts once it is held.
    if ["preloadBuildId", "installUrl", "installSha256"]
        .iter()
        .any(|key| arguments.contains_key(*key))
    {
        return Err(
            "preloadBuildId and installUrl do not go with device or os. Install the build once the device is there.",
        );
    }
    let device = arguments.remove("device");
    let os = arguments.remove("os");
    let wanted = arguments.entry("match").or_insert_with(|| json!({}));
    let Some(wanted) = wanted.as_object_mut() else {
        return Err("Check the fields of connect_device.");
    };
    if ["device", "os"].iter().any(|key| wanted.contains_key(*key)) {
        return Err("Give device and os beside match, not in it.");
    }
    match device {
        Some(device) => {
            wanted.insert("device".into(), device);
        }
        None if wanted.contains_key("platform") => {
            if !["model", "form"]
                .iter()
                .any(|key| wanted.contains_key(*key))
            {
                wanted.insert("form".into(), json!("phone"));
            }
        }
        None => return Err("os needs a device, or a platform in match."),
    }
    if !["osVersion", "minOs", "maxOs"]
        .iter()
        .any(|key| wanted.contains_key(*key))
    {
        wanted.insert("os".into(), os.unwrap_or_else(|| json!(names::NEWEST)));
    } else if os.is_some() {
        return Err("Give os, or osVersion, minOs and maxOs, not both.");
    }
    if !wanted.contains_key("baseline") {
        wanted.entry("create").or_insert(json!(true));
    }
    Ok(Some(Short { asked: whole, look }))
}

/// Checks that the hub reads all of `selection`, and adds what every booking of this server has.
pub(super) fn prepare(
    client: &HttpClient,
    mut selection: Value,
    run: Option<Run>,
) -> Result<Value, Problem> {
    let known = crate::library::token_status(client);
    let status = match known {
        Ok(status) if choosing::names(&status, choosing::BY_MATCH) => status,
        Err(problem) if !problem.is(Code::HubTooOld) => return Err(problem),
        _ => {
            return Err(choosing::too_old("match, serviceTier, retention and label"));
        }
    };
    if selection.get("retention").is_some() && !choosing::names(&status, choosing::KEEPS_NOTHING) {
        return Err(choosing::too_old("retention"));
    }
    if let Some((_, field)) = choosing::unknown_to(&status, &selection["match"]) {
        return Err(choosing::too_old(field));
    }
    // As long as the hub allows, as a hold without a booking: an idle one ends sooner.
    selection["leaseSeconds"] = json!(choosing::ceiling(&status).unwrap_or(USUAL_CEILING));
    if let Some(run) = caller::run_to_book(client, run)? {
        selection["runId"] = json!(run);
    }
    Ok(selection)
}

/// Makes the booking and waits until its device is there.
pub(crate) fn reserve(
    client: &HttpClient,
    id: &str,
    selection: Option<Value>,
    wait: Option<u64>,
    run: Option<Run>,
    cancel: &CancellationToken,
) -> Result<Value, Problem> {
    let selection = match selection {
        None => None,
        Some(selection) => Some(prepare(client, selection, run)?),
    };
    crate::library::reserve(client, id, selection, wait, &|| cancel.is_cancelled())
}

impl Fleet {
    /// A direct install has no booking receipt. Check every choice in one
    /// listing before leaving a queue or fetching the APK, and claim only
    /// the revisions checked here. An adopted booking has its own receipt
    /// and its holder might not be allowed to list devices.
    pub(super) async fn pin_apk(
        &self,
        arguments: &mut Map<String, Value>,
        cancel: &CancellationToken,
    ) -> Result<(), Problem> {
        if !arguments.contains_key("installUrl")
            || !arguments.contains_key("sessionId")
            || arguments.contains_key("bookingId")
        {
            return Ok(());
        }
        let list = async {
            let client = self.client.clone();
            tokio::task::spawn_blocking(move || {
                crate::library::list(&client, "devices", &Map::new())
            })
            .await
            .unwrap_or_else(|_| Err(Problem::new(Code::Interrupted, "Fleet reader stopped.")))
        };
        let listing = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(Problem::new(Code::Cancelled, "Cancelled before downloading the APK.")),
            listed = list => listed?,
        };
        let check = |id: &Value, revision: Option<&Value>| {
            let mut rows = listing["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|row| row["sessionId"] == *id);
            let Some(row) = rows.next() else {
                return Err(Problem::new(
                    Code::NoSuchDevice,
                    "The requested device is not listed. Nothing was downloaded.",
                ));
            };
            if rows.next().is_some()
                || !row["revision"].as_str().is_some_and(valid_session)
                || revision.is_some_and(|pin| pin != &row["revision"])
            {
                return Err(Problem::new(
                    Code::StaleRevision,
                    "Check the sessionId and revision in list_devices. Nothing was downloaded.",
                ));
            }
            if !choosing::apk_target(row) {
                return Err(Problem::new(
                    Code::WrongTarget,
                    "Every installUrl target must be an Android emulator. Nothing was downloaded.",
                ));
            }
            Ok(row["revision"].clone())
        };
        let revision = check(&arguments["sessionId"], arguments.get("revision"))?;
        for other in arguments
            .get("alternatives")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            check(&other["sessionId"], other.get("revision"))?;
        }
        arguments.entry("revision").or_insert(revision);
        Ok(())
    }

    pub(super) async fn connect_booked(
        &self,
        devices: &Arc<Devices>,
        mut arguments: Map<String, Value>,
        cancel: &CancellationToken,
    ) -> Result<CallToolResult, McpError> {
        let short = if self.physical {
            None
        } else {
            short(&mut arguments).map_err(|message| McpError::invalid_params(message, None))?
        };
        let Plan {
            booking,
            selection,
            wait,
            rest,
        } = plan(arguments, self.physical, self.baseline.as_deref())
            .map_err(|message| McpError::invalid_params(message, None))?;
        if devices.shares_live()
            && (selection.as_ref()).is_some_and(|asked| asked.get("retention").is_some())
        {
            return Err(McpError::invalid_params(
                "This server shares the live view (--share-live), which retention none rules out.",
                None,
            ));
        }
        if let Some(occupied) = devices.occupied() {
            return Ok(occupied);
        }
        if let (Some(short), Some(selection)) = (short, &selection) {
            let selection = selection.clone();
            return self
                .stand_in_line(devices, short, booking, selection, rest, cancel)
                .await;
        }
        // Downloaded before the booking is made: a download that fails books nothing.
        let mut rest = rest;
        let install = match devices.fetch_install(&mut rest, cancel).await {
            Ok(install) => install,
            Err(answer) => return *answer,
        };
        let stopped = || McpError::internal_error("Fleet reader stopped.", None);
        let made_here = selection.is_some();
        let (client, id, token) = (self.client.clone(), booking.clone(), cancel.clone());
        let run = self.run.clone();
        let reserved = tokio::task::spawn_blocking(move || {
            reserve(&client, &id, selection, wait, run, &token)
        })
        .await
        .map_err(|_| stopped())?;
        let receipt = match reserved {
            Ok(receipt) => receipt,
            Err(problem) => return Ok(coded(problem.message(), &problem.refusal)),
        };
        let how = How {
            rest,
            install,
            made_here,
        };
        attach(&self.client, devices, booking, &receipt, how, cancel).await
    }
}

/// How the device of a booking is attached.
pub(super) struct How {
    /// The fields of the call that no booking has.
    pub rest: Map<String, Value>,
    /// Installed once the device is held.
    pub install: Option<Install>,
    /// The booking was made for this call, and ends when it cannot be attached.
    pub made_here: bool,
}

/// The owner's optional build check is a constraint, never an instruction to install.
fn agrees(rest: &Map<String, Value>, receipt: &Value) -> bool {
    ["sessionId", "revision", "preloadBuildId"]
        .iter()
        .all(|field| {
            rest.get(*field).is_none_or(|asked| {
                // A booking without a build check still accepts the explicit install it always did.
                (*field == "preloadBuildId" && receipt.get(*field).is_none())
                    || receipt[*field] == *asked
            })
        })
}

/// Attaches the device of a booking that has one.
pub(super) async fn attach(
    client: &Arc<HttpClient>,
    devices: &Devices,
    booking: String,
    receipt: &Value,
    how: How,
    cancel: &CancellationToken,
) -> Result<CallToolResult, McpError> {
    let How {
        rest,
        install,
        made_here,
    } = how;
    if !agrees(&rest, receipt) {
        if made_here {
            cancel_booking(client.clone(), booking).await;
        }
        return Ok(coded(
            "The session, revision or preloadBuildId differs from the booking. Check get_booking before attaching. Nothing was installed.",
            &Code::Changed.into(),
        ));
    }
    // A supplied booking may be for any platform. Even a new one must confirm the target
    // before we consume its one attachment or send the package to the host.
    if install.is_some() && !choosing::apk_target(&receipt["device"]) {
        if made_here {
            cancel_booking(client.clone(), booking).await;
        }
        return Ok(coded(
            "The booking does not confirm an Android emulator for installUrl. Nothing was attached or installed.",
            &Code::WrongTarget.into(),
        ));
    }
    if !receipt["sessionId"].as_str().is_some_and(valid_session) {
        if made_here {
            cancel_booking(client.clone(), booking).await;
        }
        return Ok(coded(
            "This hub does not say which device a booking has. Pass its sessionId and revision too.",
            &Code::HubTooOld.into(),
        ));
    }
    let mut attach = rest;
    for key in ["sessionId", "revision"] {
        attach.insert(key.into(), receipt[key].clone());
    }
    attach.insert("bookingId".into(), json!(booking));
    let tier = receipt["serviceTier"]["asked"].is_object();
    if tier {
        attach.insert(
            "serviceTier".into(),
            receipt["serviceTier"]["asked"].clone(),
        );
    }
    if receipt["retention"].is_string() {
        attach.insert("retention".into(), receipt["retention"].clone());
    }
    let result = devices
        .call_installing("connect_device", attach, install, cancel)
        .await;
    let held = matches!(&result, Ok(result) if result.is_error != Some(true));
    let client = client.clone();
    if !held {
        if made_here {
            cancel_booking(client, booking).await;
        }
        return result;
    }
    // The idle and start limits of this Mac, which a caller that listed nothing lacks.
    if let Ok(Ok(page)) =
        tokio::task::spawn_blocking(move || crate::library::list(&client, "devices", &Map::new()))
            .await
    {
        devices.note_idle_limits(&page.to_string());
    }
    result.map(|result| described(result, devices, &booking, receipt, tier))
}

pub(super) async fn cancel_booking(client: Arc<HttpClient>, id: String) {
    let _ = tokio::task::spawn_blocking(move || {
        crate::library::booking(&client, "cancel", &id, Value::Null)
    })
    .await;
}

/// Only the attached client knows whether it exposes the port tool.
fn attached_metro(device: &mut Value, ports: bool) {
    if device["metro"]["mechanism"] != "reverse" {
        return;
    }
    let metro = &mut device["metro"];
    metro["preparation"] = "check_client".into();
    metro["next"] = if ports {
        "Boot the device if needed, then check Metro with device_ports action metro on this hold."
    } else {
        "This client cannot prepare the route. Use Fleet MCP with --allow-ports for the next hold."
    }
    .into();
}

/// Adds what the booking says to the answer of the attach.
fn described(
    mut result: CallToolResult,
    devices: &Devices,
    booking: &str,
    receipt: &Value,
    tier: bool,
) -> CallToolResult {
    let ready = result
        .content
        .first()
        .and_then(|block| block.as_text())
        .and_then(|text| serde_json::from_str::<Value>(&text.text).ok());
    let Some(mut ready) = ready.filter(Value::is_object) else {
        return result;
    };
    if let Some(id) = ready["sessionId"].as_str() {
        ready["idleTimeoutSeconds"] = json!(devices.idle_limit(id));
    }
    ready["bookingId"] = json!(booking);
    ready["device"] = receipt["device"].clone();
    attached_metro(
        &mut ready["device"],
        devices.tools.iter().any(|tool| tool.name == "device_ports"),
    );
    if tier {
        ready["serviceTier"] = receipt["serviceTier"].clone();
        ready["next"] = json!(
            "Call boot_device: it starts the device in the service tier you asked for, and restarts one that runs in another."
        );
    }
    result.content[0] = ContentBlock::text(ready.to_string());
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(arguments: Value, physical: bool) -> Result<(Option<Value>, Value), &'static str> {
        let arguments = arguments.as_object().unwrap().clone();
        assert!(needed(&arguments), "{arguments:?}");
        plan(arguments, physical, None).map(|plan| (plan.selection, Value::Object(plan.rest)))
    }

    #[test]
    fn apk_matches_keep_the_filters_and_require_an_android_emulator() {
        let install =
            json!({"installUrl":"https://example.com/app.apk","installSha256":"0".repeat(64)});
        for mut wanted in [
            json!({}),
            json!({"pool":"mobile","require":"tag=ci","model":"Pixel 9"}),
            json!({"platform":"android","baseline":"notes@2"}),
            json!({"kind":"emulator","create":true}),
        ] {
            let mut request = install.clone();
            request["match"] = wanted.clone();
            let (selection, rest) = read(request, false).unwrap();
            wanted["platform"] = json!("android");
            wanted["kind"] = json!("emulator");
            assert_eq!(selection.unwrap(), json!({"match":wanted}));
            assert_eq!(rest, install);
        }
        for wrong in [json!({"platform":"ios"}), json!({"kind":"simulator"})] {
            let mut request = install.clone();
            request["match"] = wrong.clone();
            assert!(read(request, false).is_err());
            let ordinary = json!({"match":wrong});
            assert_eq!(read(ordinary.clone(), false).unwrap().0.unwrap(), ordinary);
        }
    }

    #[test]
    fn apk_on_a_pinned_booking_still_checks_the_receipt() {
        let mut request = json!({"sessionId":"s".repeat(43),"revision":"r".repeat(43),
            "installUrl":"https://example.com/app.apk"});
        assert!(!needed(request.as_object().unwrap()));
        request["bookingId"] = crate::library::booking_id().into();
        let (selection, rest) = read(request.clone(), false).unwrap();
        assert!(selection.is_none());
        let rest = rest.as_object().unwrap();
        assert!(agrees(rest, &request));
        request["revision"] = json!("x".repeat(43));
        assert!(!agrees(rest, &request));
        request.as_object_mut().unwrap().remove("revision");
        assert!(read(request, false).is_err());
    }

    #[test]
    fn a_phone_server_never_turns_a_virtual_match_into_a_real_claim() {
        for kind in [json!("simulator"), json!("emulator"), Value::Null, json!(1)] {
            let request = json!({"match":{"kind":kind, "platform":"android"}});
            assert!(!reads(request.as_object().unwrap(), true), "{request}");
            assert!(read(request, true).is_err());
        }
        for wanted in [json!({"platform":"android"}), json!({"kind":"device"})] {
            let (selection, _) = read(json!({"match":wanted}), true).unwrap();
            assert_eq!(selection.unwrap()["match"]["kind"], choice::REAL_DEVICE);
        }
    }

    #[test]
    fn the_servers_own_baseline_fills_a_match_that_names_none() {
        let start = |wanted: Value, physical| {
            let arguments = json!({"match": wanted}).as_object().unwrap().clone();
            let plan = plan(arguments, physical, Some("shop")).unwrap();
            plan.selection.unwrap()["match"]["baseline"].clone()
        };
        assert_eq!(start(json!({"platform":"ios"}), false), "shop");
        assert_eq!(start(json!({"baseline":"phone@2"}), false), "phone@2");
        // A device made for the booking starts from nothing, and a phone is what it is.
        assert_eq!(start(json!({"create":true}), false), Value::Null);
        assert_eq!(start(json!({}), true), Value::Null);
        // A named device is taken as it is.
        let (id, revision) = ("a".repeat(43), "r".repeat(43));
        let named = json!({"sessionId":id,"revision":revision,"label":"One"});
        let plan = plan(named.as_object().unwrap().clone(), false, Some("shop")).unwrap();
        assert!(plan.selection.unwrap().get("match").is_none());
    }

    #[test]
    fn a_plain_connect_needs_no_booking() {
        let id = "a".repeat(43);
        for plain in [
            json!({"sessionId": id}),
            json!({"sessionId": id, "revision": id, "bookingId": "x"}),
            json!({"sessionId": id, "revision": id, "waitSeconds": 5, "typing": "keys"}),
        ] {
            assert!(!needed(plain.as_object().unwrap()), "{plain}");
        }
    }

    #[test]
    fn attached_metro_describes_only_tools_available_on_this_client() {
        for ports in [false, true] {
            let mut offer = json!({"metro": {"mechanism":"reverse","preparation":"unprepared"}});
            attached_metro(&mut offer, ports);
            let metro = &offer["metro"];
            assert_eq!(metro["preparation"], "check_client");
            let next = metro["next"].as_str().unwrap();
            assert_eq!(next.contains("device_ports"), ports);
            assert_eq!(next.contains("--allow-ports"), !ports);
            for mut other in [Value::Null, json!({}), json!({"metro":{"mechanism":null}})] {
                let original = other.clone();
                attached_metro(&mut other, ports);
                assert_eq!(original, other);
            }
        }
    }

    #[test]
    fn an_explicit_preload_rechecks_the_pin_and_build_before_consuming_an_attachment() {
        let (session, revision) = ("s".repeat(43), "r".repeat(43));
        let mut request = json!({"sessionId":session,"revision":revision,
            "bookingId":crate::library::booking_id(),"preloadBuildId":17});
        let args = request.as_object().unwrap();
        assert!(needed(args));
        let plan = plan(args.clone(), false, None).unwrap();
        assert!(plan.selection.is_none());
        assert!(agrees(&plan.rest, &request));
        for (field, changed) in [
            ("preloadBuildId", json!(18)),
            ("sessionId", json!("x".repeat(43))),
            ("revision", json!("y".repeat(43))),
        ] {
            let mut different = request.clone();
            different[field] = changed;
            assert!(!agrees(&plan.rest, &different));
        }
        let mut without_install = plan.rest.clone();
        without_install.remove("preloadBuildId");
        assert!(agrees(&without_install, &request));
        request.as_object_mut().unwrap().remove("preloadBuildId");
        assert!(agrees(&plan.rest, &request));
    }

    #[test]
    fn one_call_becomes_one_booking_and_the_rest_waits_for_the_attach() {
        let (a, b, r) = ("a".repeat(43), "b".repeat(43), "r".repeat(43));
        let (asked, rest) = read(
            json!({"match":{"platform":"ios","pool":"mobile"},"label":"Checkout",
                "serviceTier":{"name":"lean","except":["push"]},"retention":"none","waitSeconds":9,"capture":true}),
            false,
        )
        .unwrap();
        assert_eq!(
            asked.unwrap(),
            json!({"match":{"platform":"ios","pool":"mobile"},"label":"Checkout",
                "serviceTier":{"name":"lean","except":["push"]},"retention":"none","waitSeconds":9})
        );
        assert_eq!(rest, json!({"capture":true}));
        let (asked, _) = read(json!({"sessionId":a,"revision":r,"label":"One"}), false).unwrap();
        assert_eq!(
            asked.unwrap(),
            json!({"sessionId":a,"revision":r,"label":"One"})
        );
        let (asked, _) = read(
            json!({"sessionId":a,"revision":r,"label":"Two",
                "alternatives":[{"sessionId":b,"revision":r}],"routing":"warm"}),
            false,
        )
        .unwrap();
        assert_eq!(asked.unwrap()["candidates"][1]["sessionId"], b);
        // Zero never waits; without waitSeconds the hub's own wait applies.
        let (asked, _) = read(json!({"match":{},"waitSeconds":0}), false).unwrap();
        assert_eq!(asked.unwrap(), json!({"match":{},"waitSeconds":0}));
        let made = json!({"match":{"platform":"ios","create":true}});
        let (asked, _) = read(made.clone(), false).unwrap();
        assert_eq!(asked.unwrap(), made);
        // An existing booking is only looked up.
        let id = crate::library::booking_id();
        let (asked, rest) = read(json!({"bookingId":id,"preloadBuildId":7}), false).unwrap();
        assert_eq!((asked, rest), (None, json!({"preloadBuildId":7})));
    }

    #[test]
    fn a_name_is_enough_and_has_the_defaults_of_borrow() {
        let read = |value: Value| {
            let mut arguments = value.as_object().unwrap().clone();
            assert!(needed(&arguments));
            let short = short(&mut arguments)?.unwrap();
            let plan = plan(arguments, false, None)?;
            Ok::<_, &'static str>((short.look, plan.selection.unwrap(), plan.rest))
        };
        let (look, asked, rest) = read(json!({"device":"iPhone 17 Pro","os":"27.1",
            "label":"Checkout","typing":"keys"}))
        .unwrap();
        assert_eq!(look, 45);
        assert_eq!(
            asked,
            json!({"match":{"device":"iPhone 17 Pro","os":"27.1","create":true},"label":"Checkout"})
        );
        assert_eq!(Value::Object(rest), json!({"typing":"keys"}));
        let (look, asked, _) = read(json!({"device":"Pixel 9","waitSeconds":0,
            "match":{"pool":"ci","create":false}}))
        .unwrap();
        assert_eq!(look, 0);
        assert_eq!(
            asked["match"],
            json!({"device":"Pixel 9","os":"newest","pool":"ci"})
        );
        let (_, asked, _) = read(json!({"os":"16","match":{"platform":"android"}})).unwrap();
        assert_eq!(
            asked["match"],
            json!({"platform":"android","form":"phone","os":"16","create":true})
        );
        let (_, asked, _) = read(json!({"device":"iPhone 17","os":"27.1",
            "match":{"allowDownload":true}}))
        .unwrap();
        assert_eq!(
            asked["match"],
            json!({"device":"iPhone 17","os":"27.1","create":true,"allowDownload":true})
        );
        let good = json!({"device":"iPhone 17"});
        assert!(reads(good.as_object().unwrap(), false));
        assert!(!reads(good.as_object().unwrap(), true));
        for wrong in [
            json!({"os":"27"}),
            json!({"device":"iPhone 17","waitSeconds":600}),
            json!({"device":"iPhone 17","os":"27","match":{"minOs":"26"}}),
            json!({"device":"iPhone 17","match":{"device":"iPhone 16"}}),
            json!({"device":"iPhone 17","match":{"model":"iPhone 17"}}),
            json!({"device":"iPhone 17","sessionId":"a".repeat(43)}),
            json!({"device":17}),
            json!({"device":"iPhone 17","match":{"allowDownload":true}}),
            json!({"device":"iPhone 17","os":"27.1","match":{"create":false,"allowDownload":true}}),
            json!({"device":"iPhone 17","preloadBuildId":7}),
            json!({"device":"Pixel 9","installUrl":"https://example.com/app.apk"}),
            json!({"device":"iPhone 17","os":"new"}),
        ] {
            assert!(read(wrong.clone()).is_err(), "{wrong}");
            assert!(!reads(wrong.as_object().unwrap(), false), "{wrong}");
        }
    }

    #[test]
    fn only_a_server_for_real_phones_asks_for_one() {
        assert!(read(json!({"match":{"kind":"device"}}), false).is_err());
        let (asked, _) = read(json!({"match":{"platform":"ios"}}), true).unwrap();
        assert_eq!(asked.unwrap()["match"]["kind"], "device");
        let (asked, _) = read(json!({"match":{"kind":"device"}}), true).unwrap();
        assert_eq!(asked.unwrap()["match"]["kind"], "device");
        // A conflict cannot authorize either a virtual device or a lab phone.
        assert_eq!(
            read(json!({"match":{"kind":"simulator"}}), true).unwrap_err(),
            "This server claims lab phones only. Check the device kind."
        );
        assert!(read(json!({"match":{},"serviceTier":{"name":"lean"}}), true).is_err());
        assert!(read(json!({"match":{},"retention":"none"}), true).is_err());
        assert!(read(json!({"match":{},"retention":"kept"}), false).is_err());
    }

    #[test]
    fn a_request_that_says_two_things_is_refused() {
        let (a, r) = ("a".repeat(43), "r".repeat(43));
        for bad in [
            json!({"match":{},"sessionId":a}),
            json!({"match":{},"alternatives":[]}),
            json!({"match":{"color":"red"}}),
            json!({"match":{"create":"yes"}}),
            json!({"match":{"osVersion":"27.1","allowDownload":true}}),
            json!({"match":{"minOs":"27.1","create":true,"allowDownload":true}}),
            json!({"match":{"create":true,"baseline":"shop"}}),
            json!({"match":{},"waitSeconds":3601}),
            json!({"match":{},"waitSeconds":-1}),
            json!({"label":"In order","sessionId":a,"revision":r,"routing":"list",
                "alternatives":[{"sessionId":"b".repeat(43),"revision":r}]}),
            json!({"match":{},"reset":true}),
            json!({"match":{},"label":"a\nb"}),
            json!({"match":{},"serviceTier":{"name":"lean","keep":[],"except":[]}}),
            json!({"label":"No device"}),
            json!({"label":"No revision","sessionId":a}),
            json!({"label":"Twice","sessionId":a,"revision":r,
                "alternatives":[{"sessionId":a,"revision":r}]}),
            json!({"bookingId":"17"}),
            json!({"bookingId":crate::library::booking_id(),"label":"Late"}),
        ] {
            assert!(read(bad.clone(), false).is_err(), "{bad}");
        }
    }
}

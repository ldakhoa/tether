//! A device reset: another disposable simulator or emulator like the one held, for the next replay
//! of a flow.
//!
//! A disposable device is new for each hold and its Mac deletes it afterwards, so nothing the last
//! replay left behind, in any app or setting, reaches the next one. The hub is asked for one with a
//! booking, as `connect_device` with `match` asks: it chooses the device, and its limits, pools and
//! admission rules apply as to any other. The held device is let go by the caller, and only once
//! the new one is ready.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use tether_hub_link::agent::services::ServiceTier;
use tether_hub_link::baseline::report::Summary;
use tether_hub_link::choice::{KEEP_NOTHING, Match, Wanted, takes_service_tier};
use tether_hub_link::device_filter::DeviceFilter;
use tether_hub_link::device_traits::valid_model_key;
use tether_hub_link::refusal::Code;
use tokio_util::sync::CancellationToken;

use crate::caller::Run;
use crate::fleet_mcp::booked;
use crate::fleet_mcp::devices::valid_session;
use crate::http_client::HttpClient;
use crate::library;
use crate::problem::Problem;

/// What the listing says of a device that is deleted after its hold.
pub(crate) const DISPOSABLE: &str = "single_use";

pub(crate) const KEPT: &str = "A device reset needs a disposable simulator or emulator (capability single_use), which is new for each hold. The held device is one that stays, so it was not replaced. Hold a disposable one, or use the app reset.";
pub(crate) const NONE_FREE: &str = "No other disposable device like the held one is free, so the held one was not replaced. Wait until its pool has another one, or use the app reset.";
const UNLISTED: &str = "The hub does not list the held device any more, so it was not replaced. List the devices and connect again.";

/// The usual and the longest pause between two looks at the hub's list. The pause grows after the hub
/// refused a booking, because every refused one counts toward the account's hourly quota, and
/// shrinks again with each look that led to none.
const PAUSE: Duration = Duration::from_secs(2);
const LONGEST_PAUSE: Duration = Duration::from_secs(15);

/// The selection this MCP server made. A booking ID from another caller cannot supply it.
#[derive(Clone, Default)]
pub(crate) struct Original {
    pub criteria: Match,
    /// The granted version, or the first confirmed replacement's version on older hubs.
    pub confirmed_baseline: Option<String>,
    pub metadata: Map<String, Value>,
    pub tier: Option<ServiceTier>,
    pub keep_nothing: bool,
}

fn baseline_id(row: &Value) -> Option<String> {
    serde_json::from_value::<Summary>(row["baseline"].clone())
        .ok()
        .map(|baseline| baseline.id())
}

impl Original {
    /// Keep all original requirements. On older hubs, bind the next replay to
    /// the version seen on the new device after a successful handover.
    pub(crate) fn on_replacement(mut self: Arc<Self>, row: &Value) -> Arc<Self> {
        if self.confirmed_baseline.is_none()
            && let Some(id) = baseline_id(row)
        {
            Arc::make_mut(&mut self).confirmed_baseline = Some(id);
        }
        self
    }
}

/// A grant may resolve a name to a version. Older hubs omit this field.
/// The top-level baseline describes a later save, never the original grant.
pub(crate) fn granted_baseline<'a>(
    receipt: &'a Value,
    wanted: Option<&str>,
) -> Result<Option<&'a str>, &'static str> {
    const INVALID: &str =
        "The booking reported an invalid or different baseline. No device was attached.";
    let Some(value) = receipt["device"].get("baselineId") else {
        return Ok(None);
    };
    let id = value.as_str().ok_or(INVALID)?;
    let (name, _) = tether_hub_link::baseline::version(id).map_err(|_| INVALID)?;
    if wanted.is_some_and(|asked| asked != name && asked != id) {
        return Err(INVALID);
    }
    Ok(Some(id))
}

/// A booking that omits a requested service or retention promise cannot replace a hold.
pub(crate) fn same_terms(receipt: &Value, tier: Option<&ServiceTier>, keep_nothing: bool) -> bool {
    let service = &receipt["serviceTier"]["asked"];
    let services = match tier {
        Some(expected) => crate::choosing::read_tier(service).as_ref() == Some(expected),
        None => service.is_null(),
    };
    services
        && if keep_nothing {
            receipt["retention"] == KEEP_NOTHING
        } else {
            receipt["retention"].is_null()
        }
}

/// What the caller asks of the new device, beside being like the one it holds.
#[derive(Clone, Default)]
pub(crate) struct Asked {
    /// The caller's filters for the first device, checked again on each replacement.
    pub filters: Map<String, Value>,
    /// The match of a booking made by this MCP server, including its requirements.
    pub original: Option<Arc<Original>>,
    /// Which revision of the session is held now. The next hold supplies its own.
    pub held_revision: Option<String>,
    pub tier: Option<ServiceTier>,
    /// Whether the held device was booked with retention `none`, which then goes for the new one.
    pub keep_nothing: bool,
    /// The pairs for the hub's admission program.
    pub metadata: Map<String, Value>,
    pub run: Option<Run>,
    /// How long to look for a free one. Zero looks once.
    pub wait: Duration,
}

impl Asked {
    /// Both device and model can name a key. A label from the listing cannot supply it.
    fn model_key(&self) -> Option<&str> {
        self.original
            .as_ref()
            .and_then(|one| {
                one.criteria
                    .model
                    .as_deref()
                    .or(one.criteria.device.as_deref())
            })
            .or_else(|| self.filters.get("model")?.as_str())
            .filter(|key| valid_model_key(key))
    }

    fn matches_key(&self, row: &Value) -> bool {
        self.model_key()
            .is_none_or(|key| row["traits"]["modelKey"] == key)
    }
}

/// A device that is reserved for this caller for a few seconds, to be attached with its booking.
pub(crate) struct Fresh {
    pub booking: String,
    pub id: String,
    pub revision: String,
    /// The device in the hub's list.
    pub row: Value,
}

fn disposable(row: &Value) -> bool {
    row["capabilities"]
        .as_array()
        .is_some_and(|names| names.iter().any(|name| name == DISPOSABLE))
}

/// What a device of the same pool as `row` is: the same model and system, made from the same
/// baseline or image, on a Mac of the same group, and disposable.
fn like(row: &Value, asked: &Asked) -> Result<Match, Problem> {
    if !disposable(row) {
        return Err(Problem::new(Code::Requirements, KEPT));
    }
    let text = |key: &str| {
        row[key]
            .as_str()
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let filter = |name: &str| asked.filters.get(name)?.as_str();
    // Device names and OS ranges resolved to this held model and version. Never repeat a
    // request to create a device or download its system when looking for a replacement.
    let original = asked
        .original
        .as_ref()
        .map(|one| one.criteria.clone())
        .unwrap_or_default();
    let model = text("model");
    let os_version = text("osVersion");
    if !matches!(
        (row["kind"].as_str(), row["platform"].as_str()),
        (Some("simulator"), Some("iOS" | "iPadOS"))
            | (Some("emulator"), Some("Android" | "android"))
    ) || (original.device.is_some() && model.is_none())
        || (original.os.is_some() && os_version.is_none())
    {
        return Err(Problem::new(
            Code::Unreported,
            "The hub did not identify the held model and system. No replacement was attached.",
        ));
    }
    // Several keys can share the held label. The hub must select by the requested key.
    let model = asked.model_key().map(str::to_owned).or(model);
    let names = |list: Option<&str>| {
        (list.into_iter().flat_map(|list| list.split(',')))
            .map(|name| name.trim().to_owned())
            .collect::<Vec<_>>()
    };
    let mut capabilities = names(
        original
            .capabilities
            .as_deref()
            .or_else(|| filter("capabilities")),
    );
    if !capabilities.iter().any(|name| name == DISPOSABLE) {
        capabilities.push(DISPOSABLE.into());
    }
    let mut tags: Vec<_> = (names(filter("tag")).iter())
        .map(|tag| format!("tag={tag}"))
        .collect();
    tags.sort();
    tags.dedup();
    let baseline = baseline_id(row);
    if original
        .baseline
        .as_deref()
        .or_else(|| filter("baseline"))
        .is_some_and(|wanted| !tether_hub_link::baseline::report::answers(&row["baseline"], wanted))
        || (!row["baseline"].is_null() && baseline.is_none())
    {
        return Err(Problem::new(
            Code::StaleRevision,
            "The held device no longer reports the requested baseline. No replacement was attached.",
        ));
    }
    // An explicit image can also appear in require. Do not add that trait a second time.
    let image = if original
        .read()
        .map_err(|reason| Problem::new(Code::Requirements, reason))?
        .requirements
        .traits
        .contains_key("image")
    {
        original.image
    } else {
        text("workerImage").filter(|_| baseline.is_none())
    };
    Ok(Match {
        platform: match row["platform"].as_str() {
            Some("iOS" | "iPadOS") => Some("ios".into()),
            Some("Android" | "android") => Some("android".into()),
            _ => None,
        },
        kind: text("kind"),
        model,
        os_version,
        capabilities: Some(capabilities.join(",")),
        require: original
            .require
            .or_else(|| (!tags.is_empty()).then(|| tags.join(","))),
        image,
        baseline,
        form: original.form.or_else(|| filter("form").map(str::to_owned)),
        image_tag: original
            .image_tag
            .or_else(|| filter("imageTag").map(str::to_owned)),
        pool: original.pool.or_else(|| {
            filter("pool")
                .or_else(|| row["pools"][0].as_str())
                .map(str::to_owned)
        }),
        ..Match::default()
    })
}

/// Check the same filters before booking and again on the reserved row, which can be busy.
struct Replacement<'a> {
    held: &'a str,
    asked: &'a Asked,
    wanted: Match,
    read: Wanted,
    label: Option<String>,
    filters: DeviceFilter,
}

impl<'a> Replacement<'a> {
    fn new(held: &'a str, row: &Value, asked: &'a Asked) -> Result<Self, Problem> {
        let wanted = like(row, asked)?;
        let read = wanted.read().map_err(|reason| {
            Problem::new(
                Code::Unreported,
                format!("Cannot request a matching replacement for the held device. {reason}"),
            )
        })?;
        // Wanted::matches leaves requirements to the hub. Recheck the public labels on
        // both listings too, even when a label changed without a new device revision.
        let mut fields = asked.filters.clone();
        if let Some(original) = &asked.original {
            let criteria = &original.criteria;
            for (key, value) in [
                ("platform", criteria.platform.as_ref()),
                ("kind", criteria.kind.as_ref()),
                ("model", criteria.model.as_ref()),
                (
                    "minOs",
                    criteria.min_os.as_ref().or(criteria.os_version.as_ref()),
                ),
                (
                    "maxOs",
                    criteria.max_os.as_ref().or(criteria.os_version.as_ref()),
                ),
            ] {
                if let Some(value) = value {
                    fields.insert(key.into(), json!(value));
                }
            }
            if let Some(form) = read.requirements.traits.get("form") {
                fields.insert("form".into(), json!(form));
            }
            if !read.requirements.tags.is_empty() {
                fields.insert("tag".into(), json!(read.requirements.tags.join(",")));
            }
        }
        // Check the held label separately. A filter on model accepts either the
        // label or the measured key, even when the two happen to be spelled alike.
        let label = asked
            .model_key()
            .and_then(|_| row["model"].as_str())
            .filter(|label| !label.is_empty())
            .map(str::to_owned);
        let filters = DeviceFilter::parse(&fields)
            .map_err(|reason| Problem::new(Code::Requirements, reason))?;
        Ok(Self {
            held,
            asked,
            wanted,
            read,
            label,
            filters,
        })
    }

    fn fits(&self, row: &Value) -> bool {
        row["sessionId"] != self.held
            && row["sessionId"].as_str().is_some_and(valid_session)
            && row["revision"].as_str().is_some_and(valid_session)
            && self.asked.matches_key(row)
            && self
                .label
                .as_deref()
                .is_none_or(|label| row["model"] == label)
            && self
                .asked
                .tier
                .as_ref()
                .is_none_or(|tier| takes_service_tier(row, tier))
            && (!self.asked.keep_nothing
                || row["keepsNothing"] == true && row["traits"]["retention"] == "discarded")
            && self
                .read
                .requirements
                .traits
                .iter()
                .all(|(key, value)| still_listed(row, key, value))
            && self.read.matches(row)
            && self.filters.matches(row)
    }

    fn free(&self, row: &Value) -> bool {
        row["busy"] != true && self.fits(row)
    }
}

/// Public labels can change independently of the session revision. The hub checks
/// all requirements again, including isolation and egress policy.
fn still_listed(row: &Value, key: &str, expected: &str) -> bool {
    let declared = &row["declared"][key];
    let measured = match key {
        "image" => &row["workerImage"],
        "gpu" | "retention" | "modelKey" => &row["traits"][key],
        "device_location" | "network" | "play_services" | "adb" | "metro" => {
            return declared == expected;
        }
        "abi" => {
            if let Some(abis) = row["traits"]["abi"]
                .as_array()
                .filter(|abis| !abis.is_empty())
            {
                return abis.iter().any(|abi| abi == expected)
                    && (declared.is_null() || abis.contains(declared));
            }
            if let Some(image) = row["workerImage"]
                .as_str()
                .filter(|id| id.starts_with("android-"))
            {
                return image.rsplit('.').next() == Some(expected)
                    && (declared.is_null() || declared == expected);
            }
            return declared == expected;
        }
        _ => return true,
    };
    (measured == expected && (declared.is_null() || declared == measured))
        || (measured.is_null() && declared == expected && key != "image")
}

/// Whether `problem` says that this moment has no such device, and another one may.
fn may_pass(problem: &Problem) -> bool {
    matches!(
        problem.code(),
        Some(
            Code::DeviceBusy
                | Code::QueueExpired
                | Code::Requirements
                | Code::Unreported
                | Code::NoSuchDevice
                | Code::HostOffline
                | Code::HostPressure
                | Code::LoadUnknown
                | Code::IosLimit
                | Code::AndroidLimit
                | Code::RunningLimit
                | Code::AgentLimit
        )
    )
}

/// How long to wait before the next look, after a pause of `pause`.
fn next_pause(pause: Duration, refused: bool) -> Duration {
    if refused {
        (pause * 2).min(LONGEST_PAUSE)
    } else {
        (pause / 2).max(PAUSE)
    }
}

/// Whether `problem` says that the hub could not be asked at this moment, as while it restarts.
fn out_of_reach(problem: &Problem) -> bool {
    match problem.status {
        Some(status) => matches!(status, 502..=504),
        None => matches!(
            problem.code(),
            Some(Code::HubUnreachable | Code::ConnectionLost)
        ),
    }
}

fn rows(client: &HttpClient) -> Result<Vec<Value>, Problem> {
    let mut page = library::page(client, "/api/v1/devices")?;
    match page["items"].take() {
        Value::Array(rows) => Ok(rows),
        _ => Err(Problem::new(Code::NoSuchDevice, UNLISTED)),
    }
}

/// A different revision of the same session cannot say which device to replace.
fn anchor<'a>(rows: &'a [Value], held: &str, asked: &Asked) -> Result<&'a Value, Problem> {
    let mut named = rows.iter().filter(|row| row["sessionId"] == held);
    let row = named
        .next()
        .ok_or_else(|| Problem::new(Code::NoSuchDevice, UNLISTED))?;
    if named.next().is_some()
        || !asked.matches_key(row)
        || asked
            .original
            .as_ref()
            .and_then(|original| original.confirmed_baseline.as_deref())
            .is_some_and(|id| baseline_id(row).as_deref() != Some(id))
        || asked
            .held_revision
            .as_deref()
            .is_none_or(|revision| !valid_session(revision) || row["revision"] != revision)
    {
        return Err(Problem::new(
            Code::StaleRevision,
            "The held device changed or is listed more than once. No replacement was attached. Check the device list.",
        ));
    }
    Ok(row)
}

fn cancelled() -> Problem {
    Problem::new(
        Code::Cancelled,
        "Cancelled. The held device was not changed.",
    )
}

/// Reserves another disposable device like `held`. Nothing happens to `held`.
///
/// Another one is booked only while the list shows a free one, so a long wait does not fill the
/// hub's list of bookings with refused ones. The first look has to succeed. A later one that does
/// not reach the hub is made again until the time is up.
pub(crate) fn reserve(
    client: &HttpClient,
    held: &str,
    asked: &Asked,
    cancel: &CancellationToken,
) -> Result<Fresh, Problem> {
    let deadline = Instant::now() + asked.wait;
    let mut pause = PAUSE;
    let mut listed = rows(client)?;
    let mut unasked = None;
    let row = anchor(&listed, held, asked)?;
    let replacement = Replacement::new(held, row, asked)?;
    loop {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let mut refused = false;
        if listed.iter().any(|row| replacement.free(row)) {
            let booking = library::booking_id();
            let selection = selection(&replacement.wanted, asked);
            match booked::reserve(
                client,
                &booking,
                Some(selection),
                Some(0),
                asked.run.clone(),
                cancel,
            ) {
                Err(problem) if may_pass(&problem) => refused = true,
                Err(problem) => return Err(problem),
                // Once reserved, every failure is terminal. The caller cannot assume
                // cancellation succeeded and book another device.
                Ok(receipt) => {
                    return confirm(client, &replacement, &booking, &receipt)
                        .inspect_err(|_| cancel_booking(client, &booking));
                }
            }
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(unasked.unwrap_or_else(|| Problem::new(Code::DeviceBusy, NONE_FREE)));
        }
        pause = next_pause(pause, refused);
        sleep(pause.min(left), cancel);
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        (listed, unasked) = match rows(client) {
            Ok(rows) => {
                anchor(&rows, held, asked)?;
                (rows, None)
            }
            Err(problem) if out_of_reach(&problem) => (Vec::new(), Some(problem)),
            Err(problem) => return Err(problem),
        };
    }
}

fn selection(wanted: &Match, asked: &Asked) -> Value {
    let mut selection = json!({"match": wanted, "waitSeconds": 0});
    if let Some(tier) = &asked.tier {
        selection["serviceTier"] = crate::choosing::asked_tier(tier);
    }
    if asked.keep_nothing {
        selection["retention"] = json!(KEEP_NOTHING);
    }
    if !asked.metadata.is_empty() {
        selection["metadata"] = json!(asked.metadata);
    }
    selection
}

/// Checks the exact device named by a successful reservation against a new listing.
fn confirm(
    client: &HttpClient,
    replacement: &Replacement<'_>,
    booking: &str,
    receipt: &Value,
) -> Result<Fresh, Problem> {
    let asked = replacement.asked;
    let name = |key: &str| {
        receipt[key]
            .as_str()
            .filter(|name| valid_session(name))
            .map(str::to_owned)
    };
    let Some((id, revision)) = name("sessionId").zip(name("revision")) else {
        return Err(Problem::new(
            Code::HubTooOld,
            "This hub does not say which device a booking has. Update the hub.",
        ));
    };
    let baseline = granted_baseline(receipt, replacement.wanted.baseline.as_deref())
        .map_err(|reason| Problem::new(Code::StaleRevision, reason))?;
    let rows = rows(client)?;
    anchor(&rows, replacement.held, asked)?;
    let mut named = rows.into_iter().filter(|row| row["sessionId"] == id);
    if let Some(row) = named.next()
        && named.next().is_none()
        && row["revision"] == revision
        && baseline.is_none_or(|id| baseline_id(&row).as_deref() == Some(id))
        && replacement.fits(&row)
        && same_terms(receipt, asked.tier.as_ref(), asked.keep_nothing)
    {
        Ok(Fresh {
            booking: booking.to_owned(),
            id,
            revision,
            row,
        })
    } else {
        Err(Problem::new(
            Code::StaleRevision,
            "The reserved device changed or does not match the request. No replacement was attached. Check the device list and its filters.",
        ))
    }
}

/// Lets go of a booking that was not attached. One that was ends with its connection.
pub(crate) fn cancel_booking(client: &HttpClient, id: &str) {
    let _ = library::booking(client, "cancel", id, Value::Null);
}

fn sleep(time: Duration, cancel: &CancellationToken) {
    let until = Instant::now() + time;
    while !cancel.is_cancelled() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(letter: &str) -> Value {
        json!({"sessionId": letter.repeat(43), "revision": letter.repeat(43), "platform": "iOS",
            "kind": "simulator", "model": "iPhone 17", "osVersion": "26.5", "busy": false,
            "state": "booted", "capabilities": ["agents_only", "single_use"], "pools": ["nightly"],
            "workerImage": "phone-26", "tags": ["ci"]})
    }

    #[test]
    fn another_device_is_of_the_same_pool_and_disposable() {
        let mut held = row("A");
        let asked = Asked {
            filters: Map::from_iter([
                ("capabilities".into(), json!("agents_only")),
                ("tag".into(), json!("ci, gpu")),
            ]),
            ..Asked::default()
        };
        assert_eq!(
            json!(like(&held, &asked).unwrap()),
            json!({"platform": "ios", "kind": "simulator", "model": "iPhone 17",
                "osVersion": "26.5", "capabilities": "agents_only,single_use",
                "require": "tag=ci,tag=gpu", "image": "phone-26", "pool": "nightly"})
        );
        // The version of a baseline says more than the image it was made from.
        held["baseline"] = json!({"name": "signed-in", "version": 3, "kind": "image",
            "platform": "ios", "digest": "0".repeat(64)});
        let wanted = json!(like(&held, &Asked::default()).unwrap());
        assert_eq!(wanted["baseline"], "signed-in@3");
        assert_eq!(wanted["capabilities"], "single_use");
        assert!(wanted.get("image").is_none() && wanted.get("require").is_none());
        let bare = json!({"platform": "Android", "kind": "emulator",
            "capabilities": ["single_use"], "model": null, "osVersion": "15"});
        assert_eq!(
            json!(like(&bare, &Asked::default()).unwrap()),
            json!({"platform": "android", "kind": "emulator", "osVersion": "15",
                "capabilities": "single_use"})
        );
    }

    #[test]
    fn a_device_that_stays_has_no_device_reset() {
        for capabilities in [json!(null), json!([]), json!(["agents_only"])] {
            let mut held = row("A");
            held["capabilities"] = capabilities;
            let problem = like(&held, &Asked::default()).unwrap_err();
            assert_eq!(problem.message(), KEPT);
        }
    }

    #[test]
    fn only_a_free_device_like_the_held_one_is_booked() {
        let held = row("A");
        let asked = Asked::default();
        let replacement =
            Replacement::new(held["sessionId"].as_str().unwrap(), &held, &asked).unwrap();
        let fits = |row: &Value| replacement.free(row);
        assert!(fits(&row("B")));
        assert!(!fits(&held));
        for (field, other) in [
            ("busy", json!(true)),
            ("model", json!("iPhone Air")),
            ("osVersion", json!("26.4")),
            ("capabilities", json!(["agents_only"])),
            ("workerImage", json!("phone-25")),
            ("pools", json!(["other"])),
        ] {
            let mut different = row("B");
            different[field] = other;
            assert!(!fits(&different), "{field}");
        }
    }

    #[test]
    fn a_requested_model_key_reaches_the_booking_and_the_held_label_still_matters() {
        let keyed = |letter: &str, key: &str| {
            let mut entry = row(letter);
            entry["traits"] = json!({"modelKey": key});
            entry
        };
        let key = "apple/iphone-17";
        let held = keyed("A", key);
        let id = held["sessionId"].as_str().unwrap();
        let same = keyed("B", key);
        let other = keyed("C", "apple/iphone-17-pro");
        let mut renamed = keyed("D", key);
        renamed["model"] = json!("iPhone Air");
        for asked in [
            Asked {
                filters: Map::from_iter([("model".into(), json!(key))]),
                ..Asked::default()
            },
            Asked {
                original: Some(Arc::new(Original {
                    criteria: Match {
                        model: Some(key.into()),
                        ..Match::default()
                    },
                    ..Original::default()
                })),
                ..Asked::default()
            },
            Asked {
                original: Some(Arc::new(Original {
                    criteria: Match {
                        device: Some(key.into()),
                        ..Match::default()
                    },
                    ..Original::default()
                })),
                ..Asked::default()
            },
        ] {
            let replacement = Replacement::new(id, &held, &asked).unwrap();
            let booking = selection(&replacement.wanted, &asked);
            assert_eq!(booking["match"]["model"], key);
            // An eligible row can prompt the hub to book a different one.
            assert!(replacement.read.matches(&same) && replacement.free(&same));
            assert!(!replacement.read.matches(&other));
            assert!(!replacement.read.matches(&row("E")));
            assert!(!replacement.fits(&other));
            assert!(!replacement.fits(&renamed));
        }

        // An ordinary label never adds a key requirement.
        let asked = Asked {
            filters: Map::from_iter([("model".into(), json!("iPhone 17"))]),
            ..Asked::default()
        };
        let replacement = Replacement::new(id, &held, &asked).unwrap();
        assert_eq!(replacement.wanted.model.as_deref(), Some("iPhone 17"));
        assert!(replacement.free(&other));
        assert!(!replacement.fits(&renamed));
    }

    #[test]
    fn a_requested_model_key_is_not_a_label_even_when_they_are_spelled_the_same() {
        let key = "apple/iphone-17";
        let keyed = |letter: &str| {
            let mut entry = row(letter);
            entry["model"] = json!(key);
            entry["traits"] = json!({"modelKey": key});
            entry
        };
        let held = keyed("A");
        let id = held["sessionId"].as_str().unwrap();
        let asked = Asked {
            original: Some(Arc::new(Original {
                criteria: Match {
                    device: Some(key.into()),
                    ..Match::default()
                },
                ..Original::default()
            })),
            held_revision: Some(id.to_owned()),
            ..Asked::default()
        };
        let replacement = Replacement::new(id, &held, &asked).unwrap();
        let candidate = keyed("B");
        let receipt = json!({"sessionId":candidate["sessionId"], "revision":candidate["revision"]});
        let check = |held: &Value, candidate: &Value| {
            let listing = json!({"items":[held, candidate]}).to_string();
            let (client, server) = hub(vec![("200 OK", listing)]);
            let result = confirm(&client, &replacement, "booking", &receipt);
            server.join().unwrap();
            result.err().map(|problem| problem.code().unwrap())
        };
        assert!(replacement.free(&candidate));
        assert_eq!(check(&held, &candidate), None);
        for reported in [Value::Null, json!("apple/iphone-17-pro")] {
            let mut changed = candidate.clone();
            changed["traits"]["modelKey"] = reported.clone();
            assert!(!replacement.free(&changed));
            assert_eq!(check(&held, &changed), Some(Code::StaleRevision));
            let mut switched = held.clone();
            switched["traits"]["modelKey"] = reported;
            assert_eq!(check(&switched, &candidate), Some(Code::StaleRevision));
        }
        let mut renamed = candidate;
        renamed["model"] = json!("iPhone 17");
        assert!(!replacement.free(&renamed));
        assert_eq!(check(&held, &renamed), Some(Code::StaleRevision));
    }

    #[test]
    fn a_device_family_still_uses_the_label_on_an_older_host() {
        let asked = Asked {
            original: Some(Arc::new(Original {
                criteria: Match {
                    device: Some("iPhone".into()),
                    ..Match::default()
                },
                ..Original::default()
            })),
            ..Asked::default()
        };
        let held = row("A");
        let id = held["sessionId"].as_str().unwrap();
        let replacement = Replacement::new(id, &held, &asked).unwrap();
        assert_eq!(replacement.wanted.model.as_deref(), Some("iPhone 17"));
        assert!(replacement.free(&row("B")));
    }

    #[test]
    fn the_pause_grows_after_a_refusal_and_shrinks_step_by_step() {
        assert_eq!(next_pause(PAUSE, false), PAUSE);
        let mut pause = PAUSE;
        for seconds in [4, 8, 15, 15] {
            pause = next_pause(pause, true);
            assert_eq!(pause, Duration::from_secs(seconds));
        }
        for millis in [7500, 3750, 2000, 2000] {
            pause = next_pause(pause, false);
            assert_eq!(pause, Duration::from_millis(millis));
        }
    }

    /// A hub on loopback that gives each request the next of `answers`: a status and a body.
    fn hub(answers: Vec<(&'static str, String)>) -> (HttpClient, std::thread::JoinHandle<()>) {
        use std::io::{BufRead, BufReader, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for (status, body) in answers {
                let mut reader = BufReader::new(listener.accept().unwrap().0);
                let mut line = String::new();
                while line != "\r\n" {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                }
                let length = body.len();
                write!(
                    reader.get_mut(),
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                )
                .unwrap();
            }
        });
        let client = HttpClient::hub(&origin, "--hub", Some("example-token")).unwrap();
        (client, server)
    }

    #[test]
    fn a_look_that_does_not_reach_the_hub_does_not_end_the_wait() {
        let held = row("A");
        let id = held["sessionId"].as_str().unwrap();
        let list = || ("200 OK", json!({"items": [held]}).to_string());
        let down = || ("503 Service Unavailable", String::new());
        let refused = || ("401 Unauthorized", String::new());
        let wait = |answers, millis| {
            let (client, server) = hub(answers);
            let asked = Asked {
                held_revision: Some(id.to_owned()),
                wait: Duration::from_millis(millis),
                ..Asked::default()
            };
            let problem = reserve(&client, id, &asked, &CancellationToken::new())
                .err()
                .unwrap();
            server.join().unwrap();
            problem
        };
        // The look after the failed one finds the hub again, and still no free device.
        assert_eq!(
            wait(vec![list(), down(), list()], 3000).message(),
            NONE_FREE
        );
        // The last look says why nothing was found.
        assert_eq!(wait(vec![list(), down()], 100).status, Some(503));
        // The first look, and a refusal, end the wait at once.
        assert_eq!(wait(vec![down()], 60_000).status, Some(503));
        assert_eq!(wait(vec![list(), refused()], 100).status, Some(401));
    }

    #[test]
    fn the_new_device_is_booked_with_what_the_first_one_was() {
        let wanted = like(&row("A"), &Asked::default()).unwrap();
        let plain = selection(&wanted, &Asked::default());
        assert_eq!(plain, json!({"match": wanted, "waitSeconds": 0}));
        let asked = Asked {
            tier: Some(ServiceTier::new("lean", Vec::new()).unwrap()),
            keep_nothing: true,
            ..Asked::default()
        };
        let told = selection(&wanted, &asked);
        assert_eq!(told["serviceTier"]["name"], "lean");
        assert_eq!(told["retention"], "none");
    }

    #[test]
    fn a_limit_of_the_caller_is_said_at_once() {
        assert!(may_pass(&Problem::new(Code::DeviceBusy, "")));
        for code in [Code::Forbidden, Code::HubUnreachable, Code::Cancelled] {
            assert!(!may_pass(&Problem::new(code, "")));
        }
    }
}

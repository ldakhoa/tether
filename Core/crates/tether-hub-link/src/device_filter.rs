//! Selection constraints shared by the hub and clients that may talk to older hubs.
//! These narrow a discovery snapshot. A match never authorizes a device action.
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::baseline::report;

mod grant;
pub use grant::{append_grant, split_grant};

/// The six policy and protocol flags come only from the authenticated host
/// handshake. Device rows cannot opt into a dedicated pool or elevated access.
pub const HOST_CAPABILITIES: &[(&str, &str)] = &[
    ("agents_only", "agents_only"),
    ("single_use", "single_use"),
    ("manages_devices", "manage_devices"),
    ("ends_sessions", "end_session"),
    ("transfers_sessions", "transfer_session"),
    ("disconnect_grace", "disconnect_grace"),
];

/// What a hold offers on a device beside its tools ([`crate::lease`]): what the Mac offers,
/// narrowed by the hub's pool for the token. The hub adds them; device rows cannot.
pub const LEASE_CAPABILITIES: &[&str] = &["files", "ports", "adb", "commands", "screen", "egress"];

/// An Android device that runs native code for `arm64-v8a` and no other ABI: an emulator on a
/// Mac with Apple silicon.
pub const ARM64_ONLY: &str = "abi_arm64";

/// An Android device that runs native code for Intel processors and none for ARM: an emulator on
/// an x86_64 machine whose system image translates no ARM code.
pub const X86_ONLY: &str = "abi_x86_64";

/// The screen socket of this device gives H.264 and not only JPEG. A machine that is not a Mac
/// says it of its device; every device of a Mac has it, so the hub adds it there. Either way only
/// where the socket itself (`screen` in [`LEASE_CAPABILITIES`]) is offered.
pub const SCREEN_H264: &str = "screen_h264";

/// The ABIs whose native code a virtual device runs. The capability for a single ABI comes before
/// the measured list, because an older image also lists 32-bit code that its processor does not
/// run.
#[must_use]
pub fn virtual_abis(has: impl Fn(&str) -> bool, measured: Vec<String>) -> Vec<String> {
    [(ARM64_ONLY, "arm64-v8a"), (X86_ONLY, "x86_64")]
        .into_iter()
        .find(|(name, _)| has(name))
        .map_or(measured, |(_, abi)| vec![abi.to_owned()])
}

/// Report only features the provider knows before claiming this exact device.
/// This describes support, never permission or the success of a future call.
pub const DEVICE_CAPABILITIES: &[&str] = &[
    "display",
    "touch",
    "keyboard",
    "hardware_buttons",
    "ui_tree",
    "apps",
    "open_url",
    "multi_touch",
    "system_actions",
    "app_data",
    "diagnostic_reports",
    "logs",
    "rotation",
    "settings",
    "location",
    "foldable",
    "digital_crown",
    "action_button",
    "emulator_events",
    "sandboxed",
    ARM64_ONLY,
    X86_ONLY,
    SCREEN_H264,
];

/// A stable, bounded set even when a newer adapter announces unknown values.
/// Neither unrecognized strings nor host flags reach the inventory.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Vec<String>")]
pub struct DeviceCapabilities(BTreeSet<String>);

impl From<Vec<String>> for DeviceCapabilities {
    fn from(names: Vec<String>) -> Self {
        Self(
            names
                .into_iter()
                .filter(|name| DEVICE_CAPABILITIES.contains(&name.as_str()))
                .collect(),
        )
    }
}

impl DeviceCapabilities {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn contains(&self, name: &str) -> bool {
        self.0.contains(name)
    }

    /// Whether both sets are the same once `names` are left out of each.
    pub fn same_except(&self, other: &Self, names: &[&str]) -> bool {
        let rest = |set: &Self| -> Vec<String> {
            (set.0.iter().filter(|one| !names.contains(&one.as_str())))
                .cloned()
                .collect()
        };
        rest(self) == rest(other)
    }

    pub fn insert(&mut self, name: &str) {
        if DEVICE_CAPABILITIES.contains(&name) {
            self.0.insert(name.to_owned());
        }
    }
}

/// Where a worker and its devices are, as declared by the pool operator. This says nothing
/// about the location an app sees, where its traffic leaves, or where data is kept.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceLocation {
    Eu,
    Us,
}

impl std::str::FromStr for DeviceLocation {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "eu" => Ok(Self::Eu),
            "us" => Ok(Self::Us),
            _ => Err("A device location must be eu or us."),
        }
    }
}

impl<'de> Deserialize<'de> for DeviceLocation {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        String::deserialize(input)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// Exact, public inventory labels for a readiness check. Keep these
/// separate from capability flags, permissions and automatic placement.
pub fn profile_traits(
    text: &str,
) -> Result<std::collections::BTreeMap<String, String>, &'static str> {
    const INVALID: &str = "Check the requested device traits.";
    if text.len() > 512 {
        return Err(INVALID);
    }
    let mut fields = std::collections::BTreeMap::new();
    for field in text.split(',') {
        let (key, value) = field.split_once('=').ok_or(INVALID)?;
        let valid = match key {
            "form" | "abi" | "image" | "gpu" | "network" => {
                !value.is_empty()
                    && value.len() <= 96
                    && value.bytes().all(|c| {
                        c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b'+')
                    })
            }
            "metro" | "adb" | "play_services" => matches!(value, "yes" | "no"),
            "device_location" => value.parse::<DeviceLocation>().is_ok(),
            "egress" => matches!(value, "system_proxy" | "all_traffic"),
            // No host gives a lease a virtual machine of its own, so `vm` is a valid question that
            // no device answers.
            "isolation" => matches!(value, "single_use" | "host" | "vm"),
            "modelKey" => crate::device_traits::valid_model_key(value),
            "retention" => crate::device_traits::valid_retention(value),
            _ => false,
        };
        if !valid || fields.insert(key.to_owned(), value.to_owned()).is_some() {
            return Err(INVALID);
        }
    }
    Ok(fields)
}

/// What `--require` and a booking's `require` ask of one device: exact traits, and tags it must
/// all carry (`tag=ci,tag=gpu`). A tag matches what the Mac says of its device
/// ([`crate::mac`]) and what an enrolled lab phone carries. Asking for one chooses a device and
/// gives no right to it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Requirements {
    pub traits: std::collections::BTreeMap<String, String>,
    pub tags: Vec<String>,
}

impl Requirements {
    /// Take the optional requirements from a catalog or readiness query.
    pub fn take(fields: &mut Map<String, Value>) -> Result<Self, &'static str> {
        match fields.remove("require") {
            Some(value) => Self::parse(value.as_str().unwrap_or_default()),
            None => Ok(Self::default()),
        }
    }

    pub fn parse(text: &str) -> Result<Self, &'static str> {
        const INVALID: &str = "Check the requested device traits.";
        if text.len() > 512 {
            return Err(INVALID);
        }
        let mut tags = Vec::new();
        let mut traits = Vec::new();
        for field in text.split(',') {
            match field.strip_prefix("tag=") {
                Some(tag) => add_tag(&mut tags, tag).map_err(|()| INVALID)?,
                None => traits.push(field),
            }
        }
        Ok(Self {
            traits: if traits.is_empty() {
                Default::default()
            } else {
                profile_traits(&traits.join(","))?
            },
            tags,
        })
    }
}

fn add_tag(tags: &mut Vec<String>, tag: &str) -> Result<(), ()> {
    if !crate::mac::valid_wanted_tag(tag)
        || tags.len() == crate::mac::MAX_TAGS
        || tags.iter().any(|other| other == tag)
    {
        return Err(());
    }
    tags.push(tag.to_owned());
    Ok(())
}

/// The tags of a device in a hub's list: what its Mac says, and a lab phone's own.
pub fn device_tags(item: &Value) -> BTreeSet<&str> {
    [&item["tags"], &item["lab"]["tags"]]
        .into_iter()
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// Whether the Mac of `item` takes a start with `tier`. A list without `serviceTiers` is from a
/// Mac that takes all of them, or an Android emulator whose Mac offers it no tiers: a request for
/// one starts it as it is.
pub fn takes_tier(item: &Value, tier: &str) -> bool {
    match item["serviceTiers"].as_array() {
        Some(accepted) => accepted.iter().any(|name| name == tier),
        None => true,
    }
}

pub(crate) type Version = [u32; 3];

pub(crate) fn version(text: &str) -> Option<Version> {
    let mut numbers = [0; 3];
    for (i, part) in text.split('.').enumerate() {
        if !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *numbers.get_mut(i)? = part.parse().ok()?;
    }
    Some(numbers)
}

/// Whether the system version `has` is older than `needs`. None when either is not a version.
pub fn older_system(has: &str, needs: &str) -> Option<bool> {
    Some(version(has)? < version(needs)?)
}

#[derive(Default)]
pub struct DeviceFilter {
    platform: Option<String>,
    kind: Option<String>,
    model: Option<String>,
    measured_model_only: bool,
    min: Option<Version>,
    max: Option<Version>,
    capabilities: Vec<String>,
    tags: Vec<String>,
    tier: Option<String>,
    pool: Option<String>,
    form: Option<String>,
    image_tag: Option<String>,
    baseline: Option<String>,
}

pub const BASELINE_RULE: &str = "Name a baseline as name or name@version.";

/// The form factor of a listed device: what its Mac measured or says of a lab phone, and what
/// the operator declared where the Mac says nothing. None where the two differ, as for `require`.
fn form_of(item: &Value) -> Option<&str> {
    let measured = (item["traits"]["form"].as_str()).or(item["lab"]["form"].as_str());
    let declared = item["declared"]["form"].as_str();
    match (measured, declared) {
        (Some(measured), Some(declared)) if measured != declared => None,
        _ => measured.or(declared),
    }
}

/// Whether `text` can be the tag of an Android system image, such as `google_apis`.
fn valid_image_tag(text: &str) -> bool {
    text.len() <= 64
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

impl DeviceFilter {
    /// Filters and exact requirements on the devices a worker could make.
    pub fn catalog(mut fields: Map<String, Value>) -> Result<(Self, Requirements), &'static str> {
        let requirements = Requirements::take(&mut fields)?;
        Ok((Self::parse(&fields)?, requirements))
    }

    /// Select candidates for a booking or direct claim. A canonical key requires the
    /// host's current measurement, even when the label spells that key. Discovery
    /// with [`Self::parse`] accepts either.
    pub fn for_booking(fields: &Map<String, Value>) -> Result<Self, &'static str> {
        let mut filter = Self::parse(fields)?;
        filter.measured_model_only = filter
            .model
            .as_deref()
            .is_some_and(crate::device_traits::valid_model_key);
        Ok(filter)
    }

    pub fn parse(fields: &Map<String, Value>) -> Result<Self, &'static str> {
        let mut filter = Self::default();
        for (key, value) in fields {
            let text = value.as_str().ok_or("Device filters must be strings.")?;
            if text.is_empty()
                || text.len() > 512
                || text.trim() != text
                || text.chars().any(char::is_control)
            {
                return Err("Invalid device filter value.");
            }
            match key.as_str() {
                "platform" if matches!(text, "ios" | "android") => {
                    filter.platform = Some(text.to_owned())
                }
                "kind" if matches!(text, "simulator" | "emulator") => {
                    filter.kind = Some(text.to_owned())
                }
                "model" => filter.model = Some(text.to_owned()),
                "minOs" => filter.min = Some(version(text).ok_or("Invalid minimum OS version.")?),
                "maxOs" => filter.max = Some(version(text).ok_or("Invalid maximum OS version.")?),
                "capabilities" => {
                    for name in text.split(',') {
                        if !(DEVICE_CAPABILITIES.contains(&name)
                            || LEASE_CAPABILITIES.contains(&name)
                            || HOST_CAPABILITIES.iter().any(|&(_, known)| known == name))
                            || filter.capabilities.iter().any(|value| value == name)
                        {
                            return Err("Unknown or repeated device capability.");
                        }
                        filter.capabilities.push(name.to_owned());
                    }
                }
                "tag" => {
                    for tag in text.split(',') {
                        add_tag(&mut filter.tags, tag)
                            .map_err(|()| "Unknown or repeated device tag.")?;
                    }
                }
                "serviceTier" if crate::mac::TIERS.contains(&text) => {
                    filter.tier = Some(text.to_owned())
                }
                "pool" if crate::choice::valid_pool_name(text) => {
                    filter.pool = Some(text.to_owned())
                }
                "form" if crate::device_traits::FORMS.contains(&text) => {
                    filter.form = Some(text.to_owned())
                }
                "imageTag" if valid_image_tag(text) => filter.image_tag = Some(text.to_owned()),
                "baseline" if report::valid_wanted(text) => filter.baseline = Some(text.to_owned()),
                "baseline" => return Err(BASELINE_RULE),
                _ => return Err("Invalid device filter."),
            }
        }
        if matches!((filter.min, filter.max), (Some(low), Some(high)) if low > high) {
            return Err("Minimum OS version exceeds maximum.");
        }
        Ok(filter)
    }

    /// Explain whether a booking would match. Validate all fields together before
    /// reporting each one separately, including a model key that needs a measurement.
    pub fn requirements(fields: &Map<String, Value>) -> Result<Vec<(String, Self)>, &'static str> {
        Self::for_booking(fields)?;
        let mut checks = Vec::new();
        for (key, value) in fields {
            if key == "capabilities" {
                for name in value.as_str().ok_or("Invalid capabilities.")?.split(',') {
                    checks.push((
                        name.to_owned(),
                        Self {
                            capabilities: vec![name.to_owned()],
                            ..Self::default()
                        },
                    ));
                }
            } else {
                checks.push((
                    key.clone(),
                    Self::for_booking(&Map::from_iter([(key.clone(), value.clone())]))?,
                ));
            }
        }
        Ok(checks)
    }

    pub fn requires_worker_revision(&self) -> bool {
        self.capabilities
            .iter()
            .any(|c| matches!(c.as_str(), "agents_only" | "single_use"))
    }

    pub fn requires_revision(&self) -> bool {
        self.requires_worker_revision()
            || self
                .capabilities
                .iter()
                .any(|name| DEVICE_CAPABILITIES.contains(&name.as_str()))
    }

    pub fn matches(&self, item: &Value) -> bool {
        if self.requires_revision() && item["revision"].as_str().is_none_or(str::is_empty) {
            return false;
        }
        self.matches_statement(item)
            && self.matches_metadata(
                item["platform"].as_str(),
                item["kind"].as_str(),
                item["model"].as_str(),
                item["traits"]["modelKey"].as_str(),
                item["osVersion"].as_str(),
                item["capabilities"].as_array().map_or(&[], Vec::as_slice),
            )
    }

    /// Whether what the Mac says of the device `item` fits, its tags, its service tiers, its form,
    /// its image and its baseline, and whether the operator put the Mac in the group asked for.
    pub fn matches_statement(&self, item: &Value) -> bool {
        let tags = device_tags(item);
        self.tags.iter().all(|tag| tags.contains(tag.as_str()))
            && self
                .tier
                .as_deref()
                .is_none_or(|tier| takes_tier(item, tier))
            && self.pool.as_ref().is_none_or(|name| {
                item["pools"]
                    .as_array()
                    .is_some_and(|pools| pools.iter().any(|pool| pool == name.as_str()))
            })
            && self
                .form
                .as_deref()
                .is_none_or(|form| form_of(item) == Some(form))
            && self.image_tag.as_deref().is_none_or(|tag| {
                item["workerImage"]
                    .as_str()
                    .and_then(crate::creation::image_tag)
                    == Some(tag)
            })
            && self
                .baseline
                .as_deref()
                .is_none_or(|wanted| report::answers(&item["baseline"], wanted))
    }

    /// The baseline asked for, `name` or `name@version`. A name alone means its newest version,
    /// which one device cannot tell: see [`report::keep_newest`].
    pub fn baseline(&self) -> Option<&str> {
        self.baseline.as_deref()
    }

    /// Discovery accepts the exact label or the normalised key. A grant that pins a key
    /// needs the measurement even when the label happens to spell that key.
    pub fn matches_metadata(
        &self,
        platform: Option<&str>,
        kind: Option<&str>,
        model: Option<&str>,
        model_key: Option<&str>,
        os: Option<&str>,
        capabilities: &[Value],
    ) -> bool {
        if let Some(required) = self.platform.as_deref() {
            let family = match platform {
                Some("iOS" | "iPadOS") => "ios",
                Some("Android" | "android") => "android",
                _ => return false,
            };
            if family != required {
                return false;
            }
        }
        if self
            .kind
            .as_deref()
            .is_some_and(|required| kind != Some(required))
            || self.model.as_deref().is_some_and(|required| {
                model_key != Some(required) && (self.measured_model_only || model != Some(required))
            })
        {
            return false;
        }
        if self.min.is_some() || self.max.is_some() {
            let Some(os) = os.and_then(version) else {
                return false;
            };
            if self.min.is_some_and(|low| os < low) || self.max.is_some_and(|high| os > high) {
                return false;
            }
        }
        self.capabilities
            .iter()
            .all(|required| capabilities.iter().any(|name| name == required.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn inventory_capabilities_are_canonical_and_cannot_set_mac_policy() {
        let raw = json!([
            "foldable",
            "logs",
            "logs",
            "single_use",
            "x-private",
            "LOGS"
        ]);
        let known: DeviceCapabilities = serde_json::from_value(raw).unwrap();
        assert!(known.contains("logs"));
        assert!(!known.contains("single_use"));
        assert_eq!(
            serde_json::to_value(known).unwrap(),
            json!(["foldable", "logs"])
        );
        assert!(serde_json::from_value::<DeviceCapabilities>(json!(["apps", 7])).is_err());
        let all = DEVICE_CAPABILITIES.join(",");
        let filter =
            DeviceFilter::parse(json!({"capabilities": all}).as_object().unwrap()).unwrap();
        let mut item = json!({"capabilities":DEVICE_CAPABILITIES});
        assert!(!filter.matches(&item));
        item["revision"] = json!("current");
        assert!(filter.matches(&item));
        for &name in DEVICE_CAPABILITIES {
            let remaining: Vec<_> = DEVICE_CAPABILITIES
                .iter()
                .copied()
                .filter(|&c| c != name)
                .collect();
            item["capabilities"] = json!(remaining);
            assert!(!filter.matches(&item), "missing {name}");
        }
        for (field, known) in HOST_CAPABILITIES {
            assert!(!DEVICE_CAPABILITIES.contains(field));
            assert!(!DEVICE_CAPABILITIES.contains(known));
        }
        for bad in ["apps,apps", "logs,private", "Touch", "touch, logs"] {
            assert!(
                DeviceFilter::parse(json!({"capabilities": bad}).as_object().unwrap()).is_err()
            );
        }
    }

    #[test]
    fn a_form_and_an_image_tag_are_what_is_known_of_the_device() {
        let filter = |fields: Value| DeviceFilter::parse(fields.as_object().unwrap());
        let tablet = filter(json!({"form": "tablet"})).unwrap();
        for (row, fits) in [
            (json!({"traits": {"form": "tablet"}}), true),
            (json!({"traits": {"form": "phone"}}), false),
            (json!({"lab": {"form": "tablet"}}), true),
            (json!({"declared": {"form": "tablet"}}), true),
            // The operator and the Mac disagree, so it is neither.
            (
                json!({"traits": {"form": "tablet"}, "declared": {"form": "phone"}}),
                false,
            ),
            (json!({}), false),
        ] {
            assert_eq!(tablet.matches(&row), fits, "{row}");
        }
        let play = filter(json!({"imageTag": "google_apis_playstore"})).unwrap();
        let image = |tag: &str| json!({"workerImage": format!("android-36.{tag}.arm64-v8a")});
        assert!(play.matches(&image("google_apis_playstore")));
        assert!(!play.matches(&image("google_apis")));
        assert!(!play.matches(&json!({"workerImage": "iOS-26-4"})));
        assert!(!play.matches(&json!({})));
        for bad in [
            json!({"form": "robot"}),
            json!({"imageTag": "google apis"}),
            json!({"imageTag": "../image"}),
        ] {
            assert!(filter(bad.clone()).is_err(), "{bad}");
        }
        // Each is named on its own when a device does not have it.
        let both = json!({"form": "tablet", "imageTag": "default"});
        let checks = DeviceFilter::requirements(both.as_object().unwrap()).unwrap();
        let names: Vec<_> = checks.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["form", "imageTag"]);
    }

    #[test]
    fn a_baseline_is_the_one_the_device_was_made_from() {
        let row = json!({"baseline": {"name": "shop", "version": 2, "kind": "image",
            "platform": "ios", "digest": "0".repeat(64)}});
        let filter =
            |wanted: &str| DeviceFilter::parse(json!({"baseline": wanted}).as_object().unwrap());
        for (wanted, fits) in [("shop", true), ("shop@2", true), ("shop@1", false)] {
            assert_eq!(filter(wanted).unwrap().matches(&row), fits, "{wanted}");
        }
        // A device that was made from none, or a Mac that says nothing.
        assert!(!filter("shop").unwrap().matches(&json!({})));
        assert_eq!(filter("Shop!").err(), Some(BASELINE_RULE));
    }

    #[test]
    fn worker_filters_require_a_current_host_and_all_requested_features() {
        let fields = json!({"capabilities":"agents_only,single_use"});
        let filter = DeviceFilter::parse(fields.as_object().unwrap()).unwrap();
        let mut item = json!({"capabilities":["agents_only","single_use"]});
        assert!(!filter.matches(&item));
        item["revision"] = json!("R".repeat(43));
        assert!(filter.matches(&item));
        item["capabilities"] = json!(["agents_only"]);
        assert!(!filter.matches(&item));
        item["capabilities"] = json!([]);
        assert!(!filter.matches(&item));
    }

    #[test]
    fn requirements_intersect_and_missing_information_never_matches() {
        let fields = json!({"platform":"ios","kind":"simulator","model":"Tablet","minOs":"18.9",
            "maxOs":"18.10.0","capabilities":"end_session,transfer_session"});
        let filter = DeviceFilter::parse(fields.as_object().unwrap()).unwrap();
        let item = json!({"platform":"iPadOS","kind":"simulator","model":"Tablet","osVersion":"18.10",
            "capabilities":["transfer_session","end_session","other"]});
        assert!(filter.matches(&item));
        for key in item.as_object().unwrap().keys() {
            let mut missing = item.clone();
            missing.as_object_mut().unwrap().remove(key);
            assert!(!filter.matches(&missing));
        }
        let mut changed = item.clone();
        changed["capabilities"] = json!(["end_session"]);
        assert!(!filter.matches(&changed));
        for os in ["18.8.99", "18.10.1", "18.9 beta", "18..9", "18.10.0.0"] {
            let mut changed = item.clone();
            changed["osVersion"] = json!(os);
            assert!(!filter.matches(&changed));
        }
    }

    #[test]
    fn a_model_is_its_label_or_its_key() {
        let item = json!({"model": "iPhone 17 Pro", "traits": {"modelKey": "apple/iphone-17-pro"}});
        let filter = |model: &str| {
            DeviceFilter::parse(json!({ "model": model }).as_object().unwrap()).unwrap()
        };
        assert!(filter("iPhone 17 Pro").matches(&item));
        assert!(filter("apple/iphone-17-pro").matches(&item));
        for other in ["iphone 17 pro", "iphone-17-pro", "apple/iphone-17"] {
            assert!(!filter(other).matches(&item), "{other}");
        }
        // An older Mac gives the label alone.
        let old = json!({"model": "iPhone 17 Pro"});
        assert!(filter("iPhone 17 Pro").matches(&old));
        assert!(!filter("apple/iphone-17-pro").matches(&old));
    }

    #[test]
    fn explaining_a_model_uses_booking_rules_even_when_the_label_is_a_key() {
        let key = "apple/iphone-17";
        let mut row = json!({"model":key, "declared":{"modelKey":key}});
        let fields = json!({"model":key});
        let fields = fields.as_object().unwrap();
        let list = DeviceFilter::parse(fields).unwrap();
        let booking = DeviceFilter::for_booking(fields).unwrap();
        let checks = DeviceFilter::requirements(fields).unwrap();
        let [(name, check)] = checks.as_slice() else {
            panic!("expected one model requirement");
        };
        assert_eq!(name, "model");
        for measured in [Value::Null, json!("apple/iphone-17-pro"), json!(key)] {
            row["traits"] = json!({"modelKey":measured});
            assert!(list.matches(&row));
            assert_eq!(check.matches(&row), measured == key);
            assert_eq!(check.matches(&row), booking.matches(&row));
        }
        let label = json!({"model":"iPhone 17"});
        let checks = DeviceFilter::requirements(label.as_object().unwrap()).unwrap();
        assert!(checks[0].1.matches(&label));
    }

    #[test]
    fn measured_traits_have_a_closed_vocabulary_and_a_vm_is_a_valid_question() {
        for good in [
            "modelKey=google/pixel-9",
            "retention=kept",
            "retention=discarded,form=watch",
            "isolation=vm",
            "device_location=eu",
            "device_location=us,egress=system_proxy",
            "egress=all_traffic",
        ] {
            assert!(profile_traits(good).is_ok(), "{good}");
        }
        for bad in [
            "modelKey=Pixel 9",
            "modelKey=pixel-9",
            "modelKey=google/Pixel-9",
            "model_key=google/pixel-9",
            "retention=forever",
            "device_location=US",
            "device_location=any",
            "device_location=eu,device_location=us",
            "egress=proxy",
            "form=a/b",
        ] {
            assert!(profile_traits(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn tags_must_all_be_there_whoever_gave_them() {
        let filter =
            |tags: &str| DeviceFilter::parse(json!({ "tag": tags }).as_object().unwrap()).unwrap();
        let mac = json!({"tags":["ci","gpu.m4"]});
        let phone = json!({"tags":["ci"],"lab":{"tags":["_shelf"]}});
        assert!(filter("ci").matches(&mac) && filter("ci").matches(&phone));
        assert!(filter("gpu.m4,ci").matches(&mac) && !filter("gpu.m4,ci").matches(&phone));
        assert!(filter("ci,_shelf").matches(&phone));
        // A Mac or a hub from before says nothing, and nothing matches.
        assert!(!filter("ci").matches(&json!({})));
        assert!(!filter("ci").matches(&json!({"tags":"ci"})));
    }

    #[test]
    fn a_tier_a_mac_does_not_take_does_not_match_and_an_older_mac_takes_all() {
        let filter = |tier: &str| {
            DeviceFilter::parse(json!({ "serviceTier": tier }).as_object().unwrap()).unwrap()
        };
        let some = json!({"kind":"simulator","serviceTiers":["stock","lean"]});
        assert!(filter("lean").matches(&some) && !filter("slim").matches(&some));
        assert!(!filter("stock").matches(&json!({"serviceTiers":[]})));
        assert!(filter("slim").matches(&json!({"kind":"simulator"})));
        assert!(filter("slim").matches(&json!({"kind":"emulator"})));
    }

    #[test]
    fn requirements_hold_traits_and_repeated_tags_and_a_pool_profile_never_a_tag() {
        let both = Requirements::parse("tag=ci,gpu=metal,tag=gpu.m4").unwrap();
        assert_eq!(both.tags, ["ci", "gpu.m4"]);
        assert_eq!(both.traits.len(), 1);
        assert!(Requirements::parse("tag=ci").unwrap().traits.is_empty());
        let many = |count: usize| {
            (0..count)
                .map(|i| format!("tag=t{i}"))
                .collect::<Vec<_>>()
                .join(",")
        };
        assert!(Requirements::parse(&many(16)).is_ok());
        for bad in [
            "",
            "tag=",
            "tag=CI",
            "tag=ci,tag=ci",
            "tag=ci,",
            "tags=ci",
            "ci",
        ]
        .map(str::to_owned)
        .into_iter()
        .chain([many(17)])
        {
            assert!(Requirements::parse(&bad).is_err(), "{bad}");
        }
        // The operator's profile declares traits; a tag is the Mac's to give.
        assert!(profile_traits("tag=ci").is_err());
    }

    #[test]
    fn malformed_constraints_fail_closed() {
        for invalid in [
            json!({"minOs":"19","maxOs":"18.9"}),
            json!({"minOs":"+12"}),
            json!({"maxOs":"4294967296"}),
            json!({"model":" "}),
            json!({"model":"A\nB"}),
            json!({"platform":"windows"}),
            json!({"kind":"physical"}),
            json!({"minOS":"12"}),
            json!({"capabilities":"end_session,end_session"}),
            json!({"capabilities":"unknown"}),
            json!({"capabilities":true}),
            json!({"tag":"CI"}),
            json!({"tag":"ci,ci"}),
            json!({"tag":"ci, gpu"}),
            json!({"serviceTier":"reduced"}),
            json!({"pool":"no name"}),
        ] {
            assert!(DeviceFilter::parse(invalid.as_object().unwrap()).is_err());
        }
    }
}

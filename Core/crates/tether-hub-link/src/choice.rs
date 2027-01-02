//! What a booking may ask for instead of one named device: criteria ([`Match`]) or a short list
//! of devices the caller already chose ([`Candidate`]), with a service tier and a label.
//!
//! The hub and its clients read these with the same code, so a request that a client accepts is
//! not refused by the hub for its shape. A match chooses a device and gives no right to it.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use tether_components::{Component, Platform};

use crate::agent::services::ServiceTier;
use crate::creation::{component, component_of};
use crate::device_filter::{DeviceFilter, Requirements, takes_tier};
use crate::names::Names;

/// The most devices one request may name.
pub const MAX_CANDIDATES: usize = 15;
/// The longest name an operator may give a group of Macs.
pub const MAX_POOL_NAME: usize = 32;
/// The longest label of a booking, in characters.
pub const MAX_LABEL: usize = 80;
/// The `kind` that asks for a real phone or tablet of a lab. Without it a request never gets one.
pub const REAL_DEVICE: &str = "device";

pub const LABEL_RULE: &str = "A label is 1 to 80 printable characters.";

/// The only retention a booking can ask for: a device that is deleted after its hold, and nothing
/// of the hold stored or shared.
pub const KEEP_NOTHING: &str = "none";

pub const RETENTION_RULE: &str = "retention can only be none; leave it out for the usual rules.";
pub const MAX_META: usize = 8;
const MAX_META_KEY: usize = 40;
pub const META_RULE: &str = "meta takes at most 8 pairs: a key of 1 to 40 letters, digits, \
    '.', '_' or '-', and a value of 1 to 80 printable characters.";

/// Whether `name` can name a group of Macs in `device-pools.json`.
pub fn valid_pool_name(name: &str) -> bool {
    (1..=MAX_POOL_NAME).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Whether `meta` can be kept with a booking. Its values follow the rule of a label.
pub fn valid_meta(meta: &std::collections::BTreeMap<String, String>) -> bool {
    meta.len() <= MAX_META
        && meta.iter().all(|(key, value)| {
            (1..=MAX_META_KEY).contains(&key.len())
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
                && valid_label(value)
        })
}

/// Whether `text` can label a booking: it is shown to people, so nothing that hides or turns text.
pub fn valid_label(text: &str) -> bool {
    (1..=MAX_LABEL).contains(&text.chars().count()) && shows_all_it_says(text)
}

/// Whether `text` has nothing that hides, turns or pads what a person reads.
pub(crate) fn shows_all_it_says(text: &str) -> bool {
    text.trim() == text
        && !text.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}' | '\u{feff}'
                )
                || matches!(c, '\u{200e}' | '\u{200f}' | '\u{e0000}'..='\u{e007f}')
                || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}')
        })
}

/// One device a caller chose from the list.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Candidate {
    pub session_id: String,
    pub revision: String,
}

/// Whether `list` names 1 to [`MAX_CANDIDATES`] different devices.
pub fn valid_candidates(list: &[Candidate]) -> bool {
    let id = |text: &str| {
        text.len() == 43
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    };
    (1..=MAX_CANDIDATES).contains(&list.len())
        && list.iter().enumerate().all(|(index, one)| {
            id(&one.session_id)
                && id(&one.revision)
                && list[..index]
                    .iter()
                    .all(|other| other.session_id != one.session_id)
        })
}

/// What a device must be. Every field given has to hold; none is any virtual device.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Match {
    /// `ios` or `android`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// `simulator`, `emulator` or [`REAL_DEVICE`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// A model as a person names it, or a family of them: `iPhone 17 Pro`, `iPad` ([`Names`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// A system version as a person writes it: `27.1`, `27`, `26.2+`, `26-27`, `api35`, `newest`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    /// Exactly this system version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_os: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_os: Option<String>,
    /// Names separated by commas, as in `devices list`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<String>,
    /// The form factor, such as `phone` or `tablet`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<String>,
    /// Traits and tags, as in `devices explain`: `tag=ci,gpu=metal`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub require: Option<String>,
    /// The public name of a disposable device's image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// The tag of a disposable Android device's system image, such as `google_apis`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_tag: Option<String>,
    /// The baseline a disposable device was made from: `name` or `name@version`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<String>,
    /// A group of Macs the operator named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
    /// Whether a Mac may make the device for the booking when none that exists is free. Without
    /// it a booking gets only a device that is there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub create: bool,
    /// Whether that Mac may first install the system the request names, when no Mac that could
    /// make the device has it. The hub and the Mac must allow it too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_download: bool,
}

/// A [`Match`] that was read. What the hub alone can judge is left to it: `requirements` by the
/// traits it knows of a device.
pub struct Wanted {
    filter: DeviceFilter,
    pub requirements: Requirements,
    /// What `device` and `os` say. Until its models were found nothing matches it.
    pub names: Option<Names>,
    /// Whether a lab's real devices are meant, and then nothing else.
    pub real: bool,
}

impl Match {
    pub fn read(&self) -> Result<Wanted, &'static str> {
        let real = self.kind.as_deref() == Some(REAL_DEVICE);
        if self.create && real {
            return Err("A real device cannot be made. Leave create out, or ask for another kind.");
        }
        if self.allow_download && !self.create {
            return Err("allowDownload is for a device a Mac makes. Give create with it.");
        }
        if self.create && self.baseline.is_some() {
            return Err("A device made for a booking has no baseline. Give create or baseline.");
        }
        if self.os_version.is_some() && (self.min_os.is_some() || self.max_os.is_some()) {
            return Err("Give osVersion, or minOs and maxOs, not both.");
        }
        if self.device.is_some() && self.model.is_some() {
            return Err("Give device or model, not both.");
        }
        if self.os.is_some()
            && [&self.os_version, &self.min_os, &self.max_os]
                .iter()
                .any(|given| given.is_some())
        {
            return Err("Give os, or osVersion, minOs and maxOs, not both.");
        }
        let names = Names::read(self.device.as_deref(), self.os.as_deref())?;
        let exact = self.os_version.as_ref();
        let fields: Map<String, Value> = [
            ("platform", self.platform.as_ref()),
            ("kind", self.kind.as_ref().filter(|_| !real)),
            ("model", self.model.as_ref()),
            ("minOs", self.min_os.as_ref().or(exact)),
            ("maxOs", self.max_os.as_ref().or(exact)),
            ("capabilities", self.capabilities.as_ref()),
            ("pool", self.pool.as_ref()),
            ("imageTag", self.image_tag.as_ref()),
            ("baseline", self.baseline.as_ref()),
        ]
        .into_iter()
        .filter_map(|(name, value)| Some((name.to_owned(), value?.as_str().into())))
        .collect();
        let filter = DeviceFilter::for_booking(&fields)?;
        // `form` and `image` are traits with a field of their own.
        let traits: Vec<String> = [("form", &self.form), ("image", &self.image)]
            .into_iter()
            .filter_map(|(name, value)| Some(format!("{name}={}", value.as_deref()?)))
            .chain(self.require.clone())
            .collect();
        let requirements = if traits.is_empty() {
            Requirements::default()
        } else {
            Requirements::parse(&traits.join(","))?
        };
        Ok(Wanted {
            filter,
            requirements,
            names,
            real,
        })
    }
}

impl Match {
    /// The systems a Mac could install for this request: the one version it names, on each
    /// platform it can mean, iOS first. None for a request that leaves the version open.
    pub fn components(&self) -> Vec<Component> {
        if let Some(image) = &self.image {
            return component_of(image).into_iter().collect();
        }
        let Some(version) = self.os.as_deref().or(self.os_version.as_deref()) else {
            return Vec::new();
        };
        let named = match (self.platform.as_deref(), self.kind.as_deref()) {
            (Some(name), _) if name.eq_ignore_ascii_case("android") => Some(Platform::Android),
            (Some(_), _) | (None, Some("simulator")) => Some(Platform::Ios),
            (None, Some("emulator")) => Some(Platform::Android),
            (None, _) => None,
        };
        [Platform::Ios, Platform::Android]
            .into_iter()
            .filter(|platform| named.is_none_or(|named| named == *platform))
            .filter_map(|platform| component(platform, version, self.image_tag.as_deref()))
            .collect()
    }
}

impl Wanted {
    /// Whether `row`, a device of the hub's list, is what the request asks for, apart from
    /// `requirements`. A device whose Mac says nothing about a field does not match it.
    pub fn matches(&self, row: &Value) -> bool {
        self.filter.matches(row) && self.names.as_ref().is_none_or(|names| names.fits_row(row))
    }
}

/// Whether the device `row` can run with `tier` for a new holder. A simulator has tiers, and an
/// Android emulator when its Mac says which. One made from a baseline keeps the tier it was saved
/// with, so it fits only if that is the one.
pub fn takes_service_tier(row: &Value, tier: &ServiceTier) -> bool {
    let kind = row["kind"].as_str().unwrap_or_default();
    let said = kind == "simulator" || row["serviceTiers"].is_array();
    if !matches!(kind, "simulator" | "emulator") || !said || !takes_tier(row, tier.name()) {
        return false;
    }
    if row["baseline"].is_object() {
        return tier.is_plain()
            && row["state"] == "booted"
            && row["serviceTier"].as_str().unwrap_or("stock") == tier.name();
    }
    (!tier.has_except() || row["serviceExcept"] == true)
        && tier.fits(
            kind,
            row["platform"].as_str().unwrap_or_default(),
            row["osVersion"].as_str().unwrap_or_default(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn wanted(value: Value) -> Result<Wanted, &'static str> {
        serde_json::from_value::<Match>(value)
            .map_err(|_| "shape")
            .and_then(|asked| asked.read())
    }

    #[test]
    fn a_download_is_for_one_named_system_on_a_device_a_mac_makes() {
        let keys = |value: Value| -> Vec<String> {
            let asked: Match = serde_json::from_value(value).unwrap();
            asked.components().iter().map(Component::key).collect()
        };
        for (value, expected) in [
            (json!({"platform": "ios", "os": "27.1"}), vec!["ios-27.1"]),
            (
                json!({"platform": "ios", "osVersion": "27"}),
                vec!["ios-27.0"],
            ),
            (json!({"os": "api35"}), vec!["android-35-google_apis"]),
            (
                json!({"kind": "emulator", "os": "16", "imageTag": "default"}),
                vec!["android-36-default"],
            ),
            // Without a platform the models decide which is meant.
            (
                json!({"os": "16"}),
                vec!["ios-16.0", "android-36-google_apis"],
            ),
            (
                json!({"image": "android-35.google_apis.arm64-v8a"}),
                vec!["android-35-google_apis"],
            ),
            (
                json!({"image": "com.apple.CoreSimulator.SimRuntime.iOS-26-4"}),
                vec!["ios-26.4"],
            ),
            (json!({"image": "/Users/someone"}), vec![]),
            (json!({"platform": "ios", "os": "26.2+"}), vec![]),
            (json!({"platform": "ios", "os": "newest"}), vec![]),
            (json!({"platform": "ios", "minOs": "27.1"}), vec![]),
            (json!({"platform": "ios"}), vec![]),
        ] {
            assert_eq!(keys(value.clone()), expected, "{value}");
        }
        assert!(wanted(json!({"os": "27.1", "create": true, "allowDownload": true})).is_ok());
        assert!(wanted(json!({"os": "27.1", "allowDownload": true})).is_err());
        // A request that does not ask for it reads as before.
        let asked: Match = serde_json::from_value(json!({"os": "27.1", "create": true})).unwrap();
        assert_eq!(json!(asked), json!({"os": "27.1", "create": true}));
    }

    #[test]
    fn every_field_given_must_hold_and_a_field_nobody_reports_never_does() {
        let row = json!({
            "platform": "iOS", "kind": "simulator", "model": "Test", "osVersion": "26.0",
            "pools": ["mobile", "nightly"], "capabilities": ["touch"], "revision": "r",
            "baseline": {"name": "signed-in", "version": 3, "kind": "image", "platform": "ios",
                "digest": "0".repeat(64)},
        });
        for (field, right, wrong) in [
            ("platform", "ios", "android"),
            ("kind", "simulator", "emulator"),
            ("model", "Test", "Other"),
            ("osVersion", "26.0.0", "26.1"),
            ("minOs", "25", "27"),
            ("maxOs", "26", "25.9"),
            ("capabilities", "touch", "logs"),
            ("baseline", "signed-in", "signed"),
            ("baseline", "signed-in@3", "signed-in@2"),
            ("pool", "nightly", "Mobile"),
        ] {
            assert!(
                wanted(json!({field: right})).unwrap().matches(&row),
                "{field}"
            );
            assert!(
                !wanted(json!({field: wrong})).unwrap().matches(&row),
                "{field}"
            );
            // As an older Mac or hub leaves it: nothing said.
            assert!(
                !wanted(json!({field: right})).unwrap().matches(&json!({})),
                "{field}"
            );
        }
        assert!(wanted(json!({})).unwrap().matches(&json!({})));
    }

    #[test]
    fn a_booking_model_key_needs_a_measurement_even_when_the_label_and_profile_agree() {
        let key = "apple/iphone-17";
        let booking = wanted(json!({"model":key})).unwrap();
        let fields = json!({"model":key});
        let discovery = DeviceFilter::parse(fields.as_object().unwrap()).unwrap();
        let mut row = json!({"model":key,"declared":{"modelKey":key}});
        for measured in [Value::Null, json!("apple/iphone-17-pro"), json!(key)] {
            row["traits"] = json!({"modelKey":measured});
            assert!(discovery.matches(&row));
            assert_eq!(booking.matches(&row), measured == key);
        }
        row["model"] = json!("iPhone 17");
        assert!(booking.matches(&row));
        row["traits"] = Value::Null;
        assert!(wanted(json!({"model":"iPhone 17"})).unwrap().matches(&row));
    }

    #[test]
    fn a_device_key_requires_the_exact_reported_model() {
        use crate::names::{Model, Unfound};

        let key = "apple/iphone-17";
        let pro = json!({"platform":"iOS","model":"iPhone 17 Pro",
            "traits":{"modelKey":"apple/iphone-17-pro"}});
        let label = json!({"platform":"iOS","model":key,"declared":{"modelKey":key}});
        let phone = json!({"platform":"iOS","model":"iPhone 17","traits":{"modelKey":key}});
        let mut asked = wanted(json!({"device":key})).unwrap();
        let names = asked.names.as_mut().unwrap();
        for row in [&pro, &label] {
            let model = Model::of(row).unwrap();
            assert!(matches!(names.find(&[model], None), Err(Unfound::Model(_))));
        }
        let all = [&pro, &label, &phone].map(|row| Model::of(row).unwrap());
        names.find(&all, None).unwrap();
        assert!(asked.matches(&phone));
        assert!(!asked.matches(&pro));
        assert!(!asked.matches(&label));

        let mut short = wanted(json!({"device":"17 Pro"})).unwrap();
        short.names.as_mut().unwrap().find(&all, None).unwrap();
        assert!(short.matches(&pro));
    }

    #[test]
    fn a_name_matches_once_its_model_was_found() {
        let row = json!({"platform": "iOS", "kind": "simulator", "model": "iPhone 17 Pro",
            "osVersion": "27.1", "traits": {"modelKey": "apple/iphone-17-pro"}});
        let mut asked = wanted(json!({"device": "iphone 17 pro", "os": "27"})).unwrap();
        assert!(!asked.matches(&row));
        let model = crate::names::Model::of(&row).unwrap();
        asked.names.as_mut().unwrap().find(&[model], None).unwrap();
        assert!(asked.matches(&row) && !asked.matches(&json!({"model": "iPhone 17 Pro"})));
        // The other fields hold too.
        let mut other = wanted(json!({"device": "iPhone 17 Pro", "platform": "android"})).unwrap();
        let model = crate::names::Model::of(&row).unwrap();
        other.names.as_mut().unwrap().find(&[model], None).unwrap();
        assert!(!other.matches(&row));
    }

    #[test]
    fn form_image_and_require_are_one_set_of_requirements() {
        let asked =
            wanted(json!({"form": "tablet", "image": "ios-26", "require": "tag=ci,gpu=metal"}))
                .unwrap()
                .requirements;
        assert_eq!(asked.tags, ["ci"]);
        assert_eq!(asked.traits["form"], "tablet");
        assert_eq!(asked.traits["image"], "ios-26");
        assert_eq!(asked.traits["gpu"], "metal");
    }

    #[test]
    fn making_a_device_is_asked_for_and_a_request_without_it_reads_as_before() {
        let asked: Match =
            serde_json::from_value(json!({"platform": "ios", "create": true})).unwrap();
        assert!(asked.create && asked.read().is_ok());
        assert_eq!(json!(asked), json!({"platform": "ios", "create": true}));
        let plain: Match = serde_json::from_value(json!({"platform": "ios"})).unwrap();
        assert!(!plain.create);
        assert_eq!(json!(plain), json!({"platform": "ios"}));
    }

    #[test]
    fn only_the_word_device_means_a_real_one() {
        assert!(wanted(json!({"kind": "device"})).unwrap().real);
        for other in [
            json!({}),
            json!({"kind": "simulator"}),
            json!({"kind": "emulator"}),
        ] {
            assert!(!wanted(other).unwrap().real);
        }
    }

    #[test]
    fn a_request_that_cannot_be_read_is_refused() {
        for bad in [
            json!({"kind": "physical"}),
            json!({"kind": ["device"]}),
            json!({"system": "26"}),
            json!({"os": "26-"}),
            json!({"os": "26", "minOs": "25"}),
            json!({"os": "26", "osVersion": "26"}),
            json!({"device": ""}),
            json!({"device": "iPhone 17", "model": "iPhone 17"}),
            json!({"osVersion": "26", "minOs": "25"}),
            json!({"minOs": "27", "maxOs": "26"}),
            json!({"form": "tablet", "require": "form=phone"}),
            json!({"form": "a,b=c"}),
            json!({"require": ""}),
            json!({"baseline": "signed-in@"}),
            json!({"baseline": "signed-in@0"}),
            json!({"baseline": "../x"}),
            json!({"pool": ""}),
            json!({"pool": "p".repeat(33)}),
            json!({"pool": "a b"}),
            json!({"create": true, "kind": "device"}),
            json!({"create": true, "baseline": "signed-in"}),
            json!({"create": "yes"}),
        ] {
            assert!(wanted(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_list_names_one_to_fifteen_different_devices() {
        let list = |count: usize| -> Vec<Candidate> {
            (0..count)
                .map(|n| Candidate {
                    session_id: format!("{n:043}"),
                    revision: "r".repeat(43),
                })
                .collect()
        };
        assert!(valid_candidates(&list(1)) && valid_candidates(&list(15)));
        assert!(!valid_candidates(&[]) && !valid_candidates(&list(16)));
        let mut twice = list(2);
        twice[1].session_id = twice[0].session_id.clone();
        assert!(!valid_candidates(&twice));
        let mut short = list(1);
        short[0].revision.pop();
        assert!(!valid_candidates(&short));
    }

    #[test]
    fn a_label_is_short_and_shows_all_it_says() {
        for good in ["Checkout, PR 42", "ü", "x".repeat(80).as_str()] {
            assert!(valid_label(good), "{good}");
        }
        for bad in [
            "",
            " a",
            "a\n",
            "a\u{202e}b",
            "a\u{200b}b",
            "a\u{61c}b",
            "a\u{e0041}b",
            "x".repeat(81).as_str(),
        ] {
            assert!(!valid_label(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_tier_fits_only_where_the_device_can_run_it() {
        let tier = |value| ServiceTier::asked(&value).unwrap();
        let lean = tier(json!({"name": "lean"}));
        let less = tier(json!({"name": "lean", "except": ["photos"]}));
        let row = json!({"kind": "simulator", "platform": "iOS", "osVersion": "26.0", "state": "shutdown"});
        // A Mac from before says nothing: it takes the tiers, and nobody may ask it for `except`.
        assert!(takes_service_tier(&row, &lean) && !takes_service_tier(&row, &less));
        let with = |field: &str, value: Value| {
            let mut row = row.clone();
            row[field] = value;
            row
        };
        assert!(takes_service_tier(
            &with("serviceExcept", json!(true)),
            &less
        ));
        assert!(!takes_service_tier(
            &with("serviceTiers", json!(["stock"])),
            &lean
        ));
        assert!(!takes_service_tier(
            &with("osVersion", json!("18.4")),
            &lean
        ));
        assert!(!takes_service_tier(&with("osVersion", Value::Null), &lean));
        assert!(!takes_service_tier(&with("kind", json!("emulator")), &lean));
        // An emulator takes a tier only where its Mac says so.
        let mut pixel = json!({"kind": "emulator", "platform": "android", "osVersion": "15", "state": "shutdown"});
        assert!(!takes_service_tier(&pixel, &lean));
        pixel["serviceTiers"] = json!(["stock", "lean"]);
        assert!(takes_service_tier(&pixel, &lean) && !takes_service_tier(&pixel, &less));
        assert!(!takes_service_tier(&pixel, &tier(json!({"name": "slim"}))));
        assert!(!takes_service_tier(
            &pixel,
            &tier(json!({"name": "lean", "keep": ["push"]}))
        ));
        // A saved device is not started again in another way.
        let mut saved = with("baseline", json!({"name": "signed-in"}));
        assert!(!takes_service_tier(&saved, &lean));
        saved["state"] = json!("booted");
        assert!(takes_service_tier(&saved, &tier(json!({"name": "stock"}))));
        saved["serviceTier"] = json!("lean");
        assert!(takes_service_tier(&saved, &lean));
        assert!(!takes_service_tier(
            &saved,
            &tier(json!({"name": "lean", "keep": ["push"]}))
        ));
    }
}

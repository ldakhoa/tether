//! Devices that do not exist yet: what a Mac's operator lets the hub have made ([`Rules`]), what
//! of it the Mac could make now ([`Offer`]), and the catalog a hub is told ([`Report`]).
//!
//! A Mac offers what is installed on it and allowed by its operator. Nothing is guessed and
//! nothing is downloaded for it. Apart from that it names the models it could make with a system
//! it does not have ([`Loadable`]). The Mac keeps the rules and holds every request to them again, so
//! a hub cannot ask for more than its catalog says.
//!
//! A worker without a device takes one order ([`crate::protocol::HubMessage::CreateDevice`]) and
//! tells how it goes ([`Progress`]). The device is for that booking alone and goes with it.

pub(crate) mod creator;
mod loadable;

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::device_filter::{DeviceCapabilities, older_system};
use crate::device_traits::{DeviceTraits, RETENTION_DISCARDED, valid_model_key};
use crate::protocol::valid_catalog_image;

pub use loadable::{Loadable, MOST_MODELS, component, component_of};

/// The most entries a Mac reports.
pub const MOST: usize = 256;
/// The most a Mac's entries take up as JSON.
pub const MAX_BYTES: usize = 64 << 10;
/// The longest text of an operator's rules.
pub const MAX_RULES: usize = 4096;
/// How long a Mac takes to make and start a device at most.
pub const CREATE_LIMIT: Duration = Duration::from_secs(600);
/// How long a finished device waits on the Mac for its booking. The hub's own limit is shorter.
pub const READY_LIMIT: Duration = Duration::from_secs(120);
/// The longest a hub prepares a device for one booking, so how long a client waits for it on top
/// of the queue.
pub const PREPARE_LIMIT: Duration = Duration::from_secs(780);
/// The most a client believes of a limit a hub tells it.
const BELIEVED: Duration = Duration::from_secs(3600);
/// What a client gives the hub to say how it ended.
const ANSWER: Duration = Duration::from_secs(30);

/// How long a client still waits for the device of the booking with this receipt: what the hub
/// allows for making it, without what has passed. None unless one is being made. Ask once for a
/// booking, when it turns `preparing`, so that the wait has an end whatever the hub says later.
pub fn time_left(receipt: &Value) -> Option<Duration> {
    if receipt["status"] != "preparing" {
        return None;
    }
    let told = |field: &str| (receipt["creation"][field].as_u64()).map(Duration::from_millis);
    let limit = told("limitMs").unwrap_or(PREPARE_LIMIT).min(BELIEVED);
    Some(limit.saturating_sub(told("ms").unwrap_or_default()) + ANSWER)
}
const MAX_PATTERNS: usize = 32;
const MAX_PATTERN: usize = 64;
const MAX_NAME: usize = 100;

const RULES: &str = "create needs a platform (ios, android or any), models such as apple/iphone-17* and os such as 26.*, 1 to 32 of each.";

/// One device a Mac could make: a model with an installed system it runs.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// `iOS`, `iPadOS` or `android`, as a device of that kind is listed.
    pub platform: String,
    /// The normalised model ([`crate::device_traits::model_key`]).
    pub model_key: String,
    /// The model as people know it, which the finished device carries as its `model`.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<String>,
    pub os_version: String,
    /// The architecture the device runs code for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abi: Option<String>,
    /// The public name of the runtime or system image, as a disposable device's `workerImage`.
    pub image: String,
}

/// The kinds of device a Mac makes.
pub const SIMULATOR: &str = "simulator";
pub const EMULATOR: &str = "emulator";

impl Entry {
    pub fn kind(&self) -> &'static str {
        if self.is_android() {
            EMULATOR
        } else {
            SIMULATOR
        }
    }

    fn is_android(&self) -> bool {
        self.platform == "android"
    }

    /// The tag of an Android system image, such as `google_apis`.
    pub fn image_tag(&self) -> Option<&str> {
        image_tag(&self.image)
    }

    /// Whether every field is one a hub may keep and show. A name or key is never shortened into
    /// another one.
    pub fn valid(&self) -> bool {
        matches!(self.platform.as_str(), "iOS" | "iPadOS" | "android")
            && valid_model_key(&self.model_key)
            && (1..=MAX_NAME).contains(&self.name.chars().count())
            && crate::choice::shows_all_it_says(&self.name)
            && self.os_version.len() <= 16
            && older_system(&self.os_version, "0").is_some()
            && valid_catalog_image(self.kind(), &self.platform, &self.image)
            && {
                let traits = self.traits();
                traits.clone().bounded() == traits
            }
    }

    /// What is known of the device before it exists. What draws its screen is measured later.
    pub fn traits(&self) -> DeviceTraits {
        DeviceTraits {
            abi: self.abi.iter().cloned().collect(),
            gpu: None,
            form: self.form.clone(),
            model_key: Some(self.model_key.clone()),
            retention: Some(RETENTION_DISCARDED.to_owned()),
        }
    }
}

/// The tag in the public name of an Android system image.
pub fn image_tag(image: &str) -> Option<&str> {
    image.strip_prefix("android-")?.split('.').nth(1)
}

/// An entry with the Mac's own names for it, which stay on the Mac.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Offer {
    pub entry: Entry,
    /// The device type or hardware profile.
    pub template: String,
    /// The runtime or the system image's folder in the SDK.
    pub runtime: String,
}

/// What is installed on a Mac: every device it could make, and what each of them can do.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Installed {
    pub offers: Vec<Offer>,
    /// What every one of them can do.
    pub capabilities: DeviceCapabilities,
    /// What every device of a kind can do, on a Mac with more than one kind.
    pub kinds: BTreeMap<String, DeviceCapabilities>,
    /// Every model its tools know, with the systems each could run.
    pub models: Vec<Loadable>,
}

/// What the operator lets the hub have made on a slot, from the workers file or
/// `--fleet-create`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    /// `ios`, `android` or `any`: a slot for either, which becomes what the first booking asks for.
    pub platform: String,
    /// Model keys, where `*` stands for any text.
    pub models: Vec<String>,
    /// System versions, where `*` stands for any text.
    pub os: Vec<String>,
}

impl Rules {
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        if text.len() > MAX_RULES {
            return Err(RULES);
        }
        let rules: Self = serde_json::from_str(text).map_err(|_| RULES)?;
        rules.check()?;
        Ok(rules)
    }

    pub fn check(&self) -> Result<(), &'static str> {
        let patterns = |list: &[String], allowed: fn(u8) -> bool| {
            (1..=MAX_PATTERNS).contains(&list.len())
                && list
                    .iter()
                    .enumerate()
                    .all(|(index, one)| valid_pattern(one, allowed) && !list[..index].contains(one))
        };
        let model =
            |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'/');
        (matches!(self.platform.as_str(), "ios" | "android" | "any")
            && patterns(&self.models, model)
            && patterns(&self.os, in_version))
        .then_some(())
        .ok_or(RULES)
    }

    /// Whether the slot can become an iPhone or iPad simulator.
    pub fn ios(&self) -> bool {
        self.platform != "android"
    }

    /// Whether the slot can become an Android emulator.
    pub fn android(&self) -> bool {
        self.platform != "ios"
    }

    pub fn allow(&self, entry: &Entry) -> bool {
        (if entry.is_android() {
            self.android()
        } else {
            self.ios()
        }) && self.allow_kind(&entry.model_key, &entry.os_version)
    }

    pub(crate) fn allow_kind(&self, model_key: &str, os_version: &str) -> bool {
        self.models.iter().any(|one| fits(one, model_key))
            && self.os.iter().any(|one| fits(one, os_version))
    }

    /// What of `installed` the operator offers, the newest systems first, each entry once and
    /// within the bounds of a [`Report`]. Says whether something was left out for those bounds.
    pub fn offers(&self, installed: Vec<Offer>) -> (Vec<Offer>, bool) {
        let mut offers: Vec<Offer> = installed
            .into_iter()
            .filter(|offer| offer.entry.valid() && self.allow(&offer.entry))
            .collect();
        offers.sort_by(|a, b| order(&a.entry, &b.entry));
        offers.dedup_by(|a, b| a.entry == b.entry);
        let kept = within_bounds(offers.iter().map(|offer| &offer.entry));
        let cut = kept < offers.len();
        offers.truncate(kept);
        (offers, cut)
    }
}

fn valid_pattern(text: &str, allowed: fn(u8) -> bool) -> bool {
    (1..=MAX_PATTERN).contains(&text.len()) && text.bytes().all(|b| b == b'*' || allowed(b))
}

fn in_version(b: u8) -> bool {
    b.is_ascii_digit() || b == b'.'
}

/// Newest system first, then by model.
fn order(a: &Entry, b: &Entry) -> std::cmp::Ordering {
    let newer = |a: &Entry, b: &Entry| older_system(&b.os_version, &a.os_version) == Some(true);
    if newer(a, b) {
        std::cmp::Ordering::Less
    } else if newer(b, a) {
        std::cmp::Ordering::Greater
    } else {
        a.cmp(b)
    }
}

/// How many of `entries`, from the first, a report holds.
fn within_bounds<'a>(entries: impl Iterator<Item = &'a Entry>) -> usize {
    let mut bytes = 0;
    entries
        .take(MOST)
        .take_while(|entry| {
            bytes += serde_json::to_vec(entry).map_or(MAX_BYTES, |json| json.len() + 1);
            bytes <= MAX_BYTES
        })
        .count()
}

/// Whether `text` is what `pattern` describes, where `*` stands for any text, also none.
fn fits(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        // Without a star the pattern is the text itself.
        return rest.is_empty();
    };
    for part in parts {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// What a Mac tells its hub it could make, in [`crate::protocol::HostMessage::Catalog`].
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Report {
    pub entries: Vec<Entry>,
    /// Whether the Mac could make more than a report holds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
    /// What every one of these devices can do.
    #[serde(default, skip_serializing_if = "DeviceCapabilities::is_empty")]
    pub capabilities: DeviceCapabilities,
    /// Which computer this is ([`crate::machine`]): its slots share its disk and its memory. Never
    /// shown to a client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// What holds for the devices of one kind, from a slot that can become either.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kinds: BTreeMap<String, KindReport>,
    /// The models its operator offers, for a system that is not installed yet. None from an older
    /// Mac.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<Loadable>,
    /// The operator's patterns for the systems of those.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub systems: Vec<String>,
}

/// What a slot for more than one kind of device says of one of them.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct KindReport {
    /// What every device of this kind can do.
    #[serde(default)]
    pub capabilities: DeviceCapabilities,
    /// Whether as many devices of this kind run on the Mac as may. The slot is still open for the
    /// other kind.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub full: bool,
}

impl Report {
    /// What every device of `kind` can do.
    pub fn capabilities_of(&self, kind: &str) -> &DeviceCapabilities {
        (self.kinds.get(kind)).map_or(&self.capabilities, |one| &one.capabilities)
    }

    /// Whether the Mac has as many devices of `kind` as it may.
    pub fn is_full(&self, kind: &str) -> bool {
        self.kinds.get(kind).is_some_and(|one| one.full)
    }

    /// What the Mac could make if `component` were installed, as far as its operator offers it.
    pub fn with(&self, component: &tether_components::Component) -> Vec<Entry> {
        self.models
            .iter()
            .filter_map(|model| model.with(component))
            .filter(|entry| loadable::offers_system(&self.systems, entry))
            .collect()
    }

    /// The report as a hub keeps it: only well-formed entries, each once, within the bounds.
    pub fn bounded(mut self) -> Self {
        self.entries.retain(Entry::valid);
        self.entries.sort_by(order);
        self.entries.dedup();
        let kept = within_bounds(self.entries.iter());
        self.cut |= kept < self.entries.len();
        self.entries.truncate(kept);
        self.machine = self.machine.filter(|mark| crate::machine::valid(mark));
        self.kinds
            .retain(|kind, _| matches!(kind.as_str(), SIMULATOR | EMULATOR));
        self.models = loadable::bounded(self.models);
        self.systems.retain(|one| valid_pattern(one, in_version));
        self.systems.truncate(MAX_PATTERNS);
        self
    }
}

/// Why a Mac made no device.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    /// Its operator does not offer that device or service tier, or it is no longer installed.
    NotOffered,
    /// It makes one already, cannot say what is installed, or stayed too busy for the finished
    /// device.
    Busy,
    /// The worker pool has no free place or is being drained.
    PoolFull,
    LowDisk,
    LowMemory,
    /// The simulator or emulator tools failed to make it.
    Create,
    /// It was made and did not start.
    Boot,
    Cancelled,
    TimedOut,
    #[serde(other)]
    Unknown,
}

impl Failure {
    /// Every reason this version names, for a document or test to list.
    pub const ALL: [Self; 9] = [
        Self::NotOffered,
        Self::Busy,
        Self::PoolFull,
        Self::LowDisk,
        Self::LowMemory,
        Self::Create,
        Self::Boot,
        Self::Cancelled,
        Self::TimedOut,
    ];

    /// The word for it in a booking's answer.
    pub fn name(self) -> &'static str {
        match self {
            Self::NotOffered => "not_offered",
            Self::Busy => "busy",
            Self::PoolFull => "pool_full",
            Self::LowDisk => "low_disk",
            Self::LowMemory => "low_memory",
            Self::Create => "create",
            Self::Boot => "boot",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed_out",
            Self::Unknown => "unknown",
        }
    }

    /// Whether the reason is the Mac's room, which can be there again in a while, and not the
    /// device or the request.
    pub fn is_no_room(self) -> bool {
        matches!(self, Self::LowDisk | Self::LowMemory | Self::PoolFull)
    }

    pub fn parse(name: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|one| one.name() == name)
            .unwrap_or(Self::Unknown)
    }
}

/// How far a Mac is with a device for a booking.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum Progress {
    Creating,
    Booting,
    /// The device runs and is in the Mac's list under this id.
    Ready {
        device: String,
    },
    Failed {
        reason: Failure,
    },
    #[serde(other)]
    Unknown,
}

/// The id of a booking, as a hub makes them.
pub fn valid_booking(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Reads an entry a client or a hub sent back, which must be whole.
pub fn read_entry(value: &Value) -> Option<Entry> {
    Entry::deserialize(value).ok().filter(Entry::valid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_waits_as_long_as_the_hub_allows_for_making_the_device() {
        let left = |receipt: &str| {
            time_left(&serde_json::from_str(receipt).unwrap()).map(|left| left.as_secs())
        };
        for (receipt, seconds) in [
            (r#"{"status":"pending"}"#, None),
            (
                r#"{"status":"reserved","creation":{"ms":9,"limitMs":99}}"#,
                None,
            ),
            (
                r#"{"status":"preparing","creation":{"ms":60000,"limitMs":400000}}"#,
                Some(370),
            ),
            (
                r#"{"status":"preparing","creation":{"ms":500000,"limitMs":400000}}"#,
                Some(30),
            ),
            // One that says no limit, and one that says an absurd one.
            (
                r#"{"status":"preparing","creation":{"stage":"asked"}}"#,
                Some(810),
            ),
            (
                r#"{"status":"preparing","creation":{"ms":0,"limitMs":99999999999}}"#,
                Some(3630),
            ),
        ] {
            assert_eq!(left(receipt), seconds, "{receipt}");
        }
    }

    fn phone(model: &str, os: &str) -> Entry {
        Entry {
            platform: "iOS".into(),
            model_key: format!("apple/{model}"),
            name: format!("Test {model}"),
            form: Some("phone".into()),
            os_version: os.into(),
            abi: Some("arm64".into()),
            image: format!(
                "com.apple.CoreSimulator.SimRuntime.iOS-{}",
                os.replace('.', "-")
            ),
        }
    }

    fn pixel() -> Entry {
        Entry {
            platform: "android".into(),
            model_key: "google/pixel-9".into(),
            name: "Pixel 9".into(),
            form: Some("phone".into()),
            os_version: "16".into(),
            abi: Some("arm64-v8a".into()),
            image: "android-36.google_apis.arm64-v8a".into(),
        }
    }

    fn offer(entry: Entry) -> Offer {
        Offer {
            entry,
            template: "type".into(),
            runtime: "runtime".into(),
        }
    }

    fn rules(platform: &str, models: &[&str], os: &[&str]) -> Rules {
        let list = |list: &[&str]| list.iter().map(|one| one.to_string()).collect();
        Rules {
            platform: platform.into(),
            models: list(models),
            os: list(os),
        }
    }

    #[test]
    fn a_star_stands_for_any_text_and_nothing_else_is_special() {
        for (pattern, text, fit) in [
            ("apple/iphone-17*", "apple/iphone-17", true),
            ("apple/iphone-17*", "apple/iphone-17-pro", true),
            ("apple/iphone-17*", "apple/iphone-16", false),
            ("apple/iphone-17", "apple/iphone-17-pro", false),
            ("*", "google/pixel-9", true),
            ("*-pro", "apple/iphone-17-pro", true),
            ("*-pro", "apple/iphone-17-pro-max", false),
            ("*pro*max", "apple/iphone-17-pro-max", true),
            ("26.*", "26.4", true),
            ("26.*", "26.4.1", true),
            ("26.*", "26", false),
            ("26.*", "126.4", false),
            // The first and the last part never share a letter of the text.
            ("aba*ba", "aba", false),
            ("a**b", "ab", true),
        ] {
            assert_eq!(fits(pattern, text), fit, "{pattern} {text}");
        }
    }

    #[test]
    fn rules_name_a_platform_models_and_systems() {
        let good = r#"{"platform":"ios","models":["apple/iphone-17*"],"os":["26.*"]}"#;
        assert_eq!(
            Rules::parse(good),
            Ok(rules("ios", &["apple/iphone-17*"], &["26.*"]))
        );
        let long = format!(
            r#"{{"platform":"ios","models":["{}"],"os":["*"]}}"#,
            "a".repeat(65)
        );
        for bad in [
            "",
            "{}",
            r#"{"platform":"ios","models":[],"os":["*"]}"#,
            r#"{"platform":"ios","models":["*"]}"#,
            r#"{"platform":"tvos","models":["*"],"os":["*"]}"#,
            r#"{"platform":"ios","models":["iPhone 17"],"os":["*"]}"#,
            r#"{"platform":"ios","models":["*","*"],"os":["*"]}"#,
            r#"{"platform":"ios","models":["*"],"os":["26.x"]}"#,
            r#"{"platform":"ios","models":["*"],"os":["*"],"download":true}"#,
            &long,
        ] {
            assert!(Rules::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_mac_offers_only_what_its_operator_allows() {
        let installed = vec![
            offer(phone("iphone-17", "26.0")),
            offer(phone("iphone-17-pro", "26.4")),
            offer(phone("iphone-17-pro", "26.4")),
            offer(phone("iphone-16", "26.4")),
            offer(phone("iphone-17", "18.6")),
            offer(pixel()),
        ];
        let (offers, cut) =
            rules("ios", &["apple/iphone-17*"], &["26.*"]).offers(installed.clone());
        let entries: Vec<_> = offers.into_iter().map(|one| one.entry).collect();
        assert_eq!(
            entries,
            [phone("iphone-17-pro", "26.4"), phone("iphone-17", "26.0")]
        );
        assert!(!cut);
        // A pattern for everything still stays with its platform.
        let (offers, _) = rules("android", &["*"], &["*"]).offers(installed);
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0].entry, pixel());
    }

    #[test]
    fn a_slot_for_either_platform_offers_both_and_says_which_kind_is_full() {
        let either = rules("any", &["*"], &["*"]);
        assert!(either.ios() && either.android());
        let (offers, _) = either.offers(vec![offer(phone("iphone-17", "26.0")), offer(pixel())]);
        let mut kinds: Vec<_> = offers.iter().map(|one| one.entry.kind()).collect();
        kinds.sort_unstable();
        assert_eq!(kinds, [EMULATOR, SIMULATOR]);
        // The models still say what of each.
        let some = rules("any", &["google/*"], &["*"]);
        assert!(some.allow(&pixel()) && !some.allow(&phone("iphone-17", "26.0")));

        let told = |json: &str| serde_json::from_str::<Report>(json).unwrap().bounded();
        let report = told(
            r#"{"entries":[],"capabilities":["apps"],"kinds":{
                "simulator":{"capabilities":["apps","ui_tree"]},
                "emulator":{"capabilities":["apps","logs"],"full":true},
                "robot":{"capabilities":["apps"],"full":true}}}"#,
        );
        assert_eq!(report.kinds.len(), 2);
        assert!(report.is_full(EMULATOR) && !report.is_full(SIMULATOR));
        assert!(report.capabilities_of(EMULATOR).contains("logs"));
        assert!(!report.capabilities_of(SIMULATOR).contains("logs"));
        // A Mac with one kind, or from before this, says it once.
        let report = told(r#"{"entries":[],"capabilities":["apps"]}"#);
        assert!(report.capabilities_of(SIMULATOR).contains("apps") && !report.is_full(SIMULATOR));
        assert!(!serde_json::to_string(&report).unwrap().contains("kinds"));
    }

    #[test]
    fn progress_and_reasons_of_a_later_version_are_read_as_unknown() {
        for reason in Failure::ALL {
            let json = serde_json::to_value(reason).unwrap();
            assert_eq!(json, reason.name());
            assert_eq!(Failure::parse(reason.name()), reason);
        }
        assert_eq!(Failure::parse("tired"), Failure::Unknown);
        for (json, progress) in [
            (r#"{"stage":"creating"}"#, Progress::Creating),
            (r#"{"stage":"resting","for":3}"#, Progress::Unknown),
            (
                r#"{"stage":"failed","reason":"tired"}"#,
                Progress::Failed {
                    reason: Failure::Unknown,
                },
            ),
        ] {
            assert_eq!(serde_json::from_str::<Progress>(json).unwrap(), progress);
        }
    }

    #[test]
    fn an_entry_that_is_not_whole_is_never_kept() {
        assert!(phone("iphone-17", "26.4").valid() && pixel().valid());
        assert_eq!(pixel().image_tag(), Some("google_apis"));
        assert_eq!(phone("iphone-17", "26.4").image_tag(), None);
        let changes: [fn(&mut Entry); 9] = [
            |one| one.platform = "tvOS".into(),
            |one| one.model_key = "Apple/iPhone".into(),
            |one| one.name = String::new(),
            |one| one.name = "Test\u{202e}".into(),
            |one| one.name = "x".repeat(101),
            |one| one.form = Some("robot".into()),
            |one| one.os_version = "26 beta".into(),
            |one| one.abi = Some("arm 64".into()),
            |one| one.image = "/Users/someone/image".into(),
        ];
        for (index, change) in changes.into_iter().enumerate() {
            let mut entry = phone("iphone-17", "26.4");
            change(&mut entry);
            assert!(!entry.valid(), "{index}");
            let report = Report {
                entries: vec![entry, pixel()],
                ..Report::default()
            };
            assert_eq!(report.bounded().entries, [pixel()], "{index}");
        }
    }

    #[test]
    fn a_catalog_over_the_limit_keeps_the_newest_systems_and_says_so() {
        let many = |count: usize| -> Vec<Entry> {
            (0..count)
                .map(|n| phone(&format!("iphone-{n}"), &format!("{}.0", 10 + n % 20)))
                .collect()
        };
        let report = |entries| Report {
            entries,
            ..Report::default()
        };
        let whole = report(many(100)).bounded();
        assert_eq!((whole.entries.len(), whole.cut), (100, false));
        let cut = report(many(2_000)).bounded();
        assert!(cut.cut && cut.entries.len() <= MOST);
        assert!(serde_json::to_vec(&cut.entries).unwrap().len() <= MAX_BYTES + 2);
        assert!(cut.entries.iter().all(|one| one.os_version == "29.0"
            || one.os_version == "28.0"
            || one.os_version == "27.0"));
        // The Mac cuts the same way, so what it takes an order for is what the hub was told.
        let (offers, was_cut) =
            rules("ios", &["*"], &["*"]).offers(many(2_000).into_iter().map(offer).collect());
        assert!(was_cut);
        let offered: Vec<_> = offers.into_iter().map(|one| one.entry).collect();
        assert_eq!(offered, cut.entries);
    }
}

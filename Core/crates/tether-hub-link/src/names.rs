//! A device as a person names it ("iPhone 17 Pro", "Pixel 9", "iPad") and a system version as a
//! person writes it (`27.1`, `27`, `26.2+`, `26-27`, `api35`), read against the models there are.
//!
//! The hub does this, from the devices it lists for a token and from what the Macs could make for
//! it, so that a command, an HTTP request and an MCP call mean the same by the same words. A
//! client only checks that the words can be read ([`Names::read`]).
//!
//! | A name | means |
//! |---|---|
//! | a model's name or key: `iPhone 17`, `apple/iphone-17` | that model and no other |
//! | one word without a number: `iPad`, `Pixel` | any model whose name begins with it |
//! | words that all stand in one model's name: `17 Pro Max` | that model |
//!
//! Words that fit several models are refused with their names. Capital letters and everything but
//! letters and digits are only the space between two words, and a plus is the word "plus".

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::device_filter::{Version, version};
use crate::device_traits::{slug, valid_model_key};
use crate::refusal::Code;

/// The word for the newest system there is for what else was asked for.
pub const NEWEST: &str = "newest";
/// The longest name of a device, in characters.
pub const MAX_DEVICE: usize = 100;
/// How many models or systems a refusal names.
const NEAREST: usize = 3;
const MOST_NAMED: usize = 8;

const DEVICE_RULE: &str =
    "Name a device as people do, such as \"iPhone 17 Pro\", \"Pixel 9\" or \"iPad\".";
const SYSTEM_RULE: &str = "Write os as a version (27.1), any of one number (27), that or newer \
    (26.2+), a range (26-27), an Android API level (api35), or newest.";
/// The command that lists what is possible, which every refusal here names.
const LISTED: &str = "tether-fleet devices catalog lists what can be made, and tether-fleet devices list what is there.";

/// A model with a system: a listed device, or one a Mac could make.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Model<'a> {
    /// The model's key, or its name in the same form for a device that has none.
    pub key: Cow<'a, str>,
    pub name: &'a str,
    pub platform: &'a str,
    pub os: &'a str,
    pub image: Option<&'a str>,
}

impl<'a> Model<'a> {
    /// The model of a device of the hub's list. None when its Mac does not say what it is.
    pub fn of(row: &'a Value) -> Option<Self> {
        let name = row["model"].as_str()?;
        let key = row["traits"]["modelKey"].as_str();
        Some(Self {
            key: key.map_or_else(|| Cow::Owned(slug(name)), Cow::Borrowed),
            name,
            platform: row["platform"].as_str()?,
            os: row["osVersion"].as_str().unwrap_or_default(),
            image: row["workerImage"].as_str(),
        })
    }

    /// The words a person could name it by: the maker, and the words of the key and the name.
    fn words(&self) -> BTreeSet<String> {
        [slug(&self.key), slug(self.name)]
            .iter()
            .flat_map(|text| text.split('-'))
            .map(str::to_owned)
            .collect()
    }

    /// Without its maker, as a name says it.
    fn plain(&self) -> &str {
        self.key.split_once('/').map_or(&self.key, |(_, name)| name)
    }

    /// The versions of iOS and iPadOS are one line, Android's another.
    fn family(&self) -> &'static str {
        family(self.platform)
    }
}

impl<'a> From<&'a crate::creation::Entry> for Model<'a> {
    fn from(entry: &'a crate::creation::Entry) -> Self {
        Self {
            key: Cow::Borrowed(&entry.model_key),
            name: &entry.name,
            platform: &entry.platform,
            os: &entry.os_version,
            image: Some(&entry.image),
        }
    }
}

fn family(platform: &str) -> &'static str {
    if platform.eq_ignore_ascii_case("android") {
        "Android"
    } else {
        "iOS"
    }
}

/// A system version as it was asked for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum System {
    Newest,
    /// From the first version up to and with the second, or without an end.
    Range(Version, Option<Version>),
    /// An Android API level.
    Api(u32),
}

impl System {
    fn read(text: &str) -> Option<Self> {
        if text.eq_ignore_ascii_case(NEWEST) {
            return Some(Self::Newest);
        }
        let digits =
            |text: &str| (1..=3).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit());
        if let Some(level) = text
            .get(..3)
            .filter(|word| word.eq_ignore_ascii_case("api"))
            .map(|_| &text[3..])
        {
            return digits(level).then(|| level.parse().ok().map(Self::Api))?;
        }
        let first = |text: &str| text.split('.').all(digits).then(|| version(text)).flatten();
        // The end of what `text` means: one number means every version that begins with it.
        let last = |text: &str| {
            let mut end = first(text)?;
            if !text.contains('.') {
                end[1] = u32::MAX;
                end[2] = u32::MAX;
            }
            Some(end)
        };
        if let Some(from) = text.strip_suffix('+') {
            return Some(Self::Range(first(from)?, None));
        }
        let (from, to) = text.split_once('-').unwrap_or((text, text));
        let (from, to) = (first(from)?, last(to)?);
        (from <= to).then_some(Self::Range(from, Some(to)))
    }

    /// Whether `model` runs it; anything runs the newest until it is known which that is.
    fn is_of(self, model: &Model) -> bool {
        match self {
            Self::Newest => true,
            Self::Range(from, to) => {
                version(model.os).is_some_and(|has| has >= from && to.is_none_or(|to| has <= to))
            }
            Self::Api(level) => api_level(model) == Some(level),
        }
    }
}

/// The API level of an Android device: its image says it.
fn api_level(model: &Model) -> Option<u32> {
    let image = model.image?.strip_prefix("android-")?;
    image.split('.').next()?.parse().ok()
}

/// What a request names, and what of it was found.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Names {
    device: Option<String>,
    system: Option<System>,
    /// The keys of the models `device` means, once they were found.
    keys: Option<BTreeSet<String>>,
    /// Whether some model had the system asked for.
    installed: bool,
    /// The newest system of each family that fits, which never goes back while a request waits.
    newest: BTreeMap<&'static str, Version>,
}

/// Why nothing can ever be what a request names, as the fleet is now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Unfound {
    /// No Mac knows such a model. The names nearest to it.
    Model(Vec<String>),
    /// The words fit all of these.
    Several(Vec<String>),
    /// No Mac has that system for the model. The systems that are there for it.
    System(Vec<String>),
}

impl Unfound {
    pub fn code(&self) -> Code {
        match self {
            Self::Model(_) => Code::UnknownModel,
            Self::Several(_) => Code::AmbiguousModel,
            Self::System(_) => Code::SystemNotInstalled,
        }
    }

    /// The sentence for whoever asked. It names public model names and versions only.
    pub fn sentence(&self) -> String {
        match self {
            Self::Model(near) if near.is_empty() => {
                format!("No Mac this token may use has a device of that name. {LISTED}")
            }
            Self::Model(near) => format!(
                "No Mac this token may use has a device of that name. The nearest are {}. {LISTED}",
                near.join(", ")
            ),
            Self::Several(names) => format!(
                "That name fits several devices: {}. Give the whole name of one. {LISTED}",
                some(names)
            ),
            Self::System(there) if there.is_empty() => {
                format!(
                    "No Mac this token may use has that system version for the device. {LISTED}"
                )
            }
            Self::System(there) => format!(
                "No Mac this token may use has that system version for the device. Installed for it: {}. {LISTED}",
                some(there)
            ),
        }
    }
}

/// The first of `names`, and how many more there are.
fn some(names: &[String]) -> String {
    let more = names.len().saturating_sub(MOST_NAMED);
    let shown = names[..names.len() - more].join(", ");
    if more == 0 {
        shown
    } else {
        format!("{shown} and {more} more")
    }
}

impl Names {
    /// Reads the two fields. None when the request has neither.
    pub fn read(device: Option<&str>, os: Option<&str>) -> Result<Option<Self>, &'static str> {
        if device.is_none() && os.is_none() {
            return Ok(None);
        }
        if let Some(name) = device
            && !(name.chars().count() <= MAX_DEVICE
                && crate::choice::shows_all_it_says(name)
                && !slug(name).is_empty())
        {
            return Err(DEVICE_RULE);
        }
        let system = match os {
            None => None,
            Some(text) => Some(System::read(text).ok_or(SYSTEM_RULE)?),
        };
        Ok(Some(Self {
            device: device.map(str::to_owned),
            system,
            keys: None,
            installed: false,
            newest: BTreeMap::new(),
        }))
    }

    /// Whether [`Self::find`] found everything the request names.
    pub fn found(&self) -> bool {
        (self.device.is_none() || self.keys.is_some()) && (self.system.is_none() || self.installed)
    }

    /// Finds what the request names among `all` models there are for the token. What was found
    /// stays found: a Mac that leaves while the request waits changes nothing.
    ///
    /// `platform` narrows what a request without a device is told about systems.
    pub fn find(&mut self, all: &[Model<'_>], platform: Option<&str>) -> Result<(), Unfound> {
        if let Some(name) = self.device.as_ref().filter(|_| self.keys.is_none()) {
            self.keys = Some(keys(name, all)?);
        }
        let Some(system) = self.system.filter(|_| !self.installed) else {
            return Ok(());
        };
        let theirs = || {
            all.iter().filter(|model| match &self.keys {
                Some(keys) => keys.contains(&*model.key),
                None => platform.is_none_or(|name| family(name) == model.family()),
            })
        };
        if theirs().any(|model| system.is_of(model)) {
            self.installed = true;
            return Ok(());
        }
        let mut there: Vec<(Version, String)> = theirs()
            .filter_map(|model| {
                let number = version(model.os)?;
                let level = api_level(model).filter(|_| matches!(system, System::Api(_)));
                let level = level.map_or_else(String::new, |level| format!(" (api{level})"));
                Some((number, format!("{} {}{level}", model.family(), model.os)))
            })
            .collect();
        there.sort_by(|a, b| b.cmp(a));
        there.dedup();
        Err(Unfound::System(
            there.into_iter().map(|(_, name)| name).collect(),
        ))
    }

    /// Whether the newest system has to be worked out ([`Self::saw`]) before [`Self::fits`] says
    /// which devices are meant.
    pub fn wants_newest(&self) -> bool {
        self.system == Some(System::Newest)
    }

    /// Something that is all the request asks for runs `model`'s system.
    pub fn saw(&mut self, model: &Model<'_>) {
        if let Some(number) = version(model.os) {
            let newest = self.newest.entry(model.family()).or_insert(number);
            *newest = (*newest).max(number);
        }
    }

    /// Whether `model` is what the request names. Nothing is before [`Self::find`] found it. With
    /// the newest system asked for, one newer than any that was seen fits too: whoever looks
    /// tells [`Self::saw`] of it, and asks again.
    pub fn fits(&self, model: &Model<'_>) -> bool {
        let device = self.device.is_none()
            || (self.keys.as_ref()).is_some_and(|keys| keys.contains(&*model.key));
        device
            && match self.system {
                None => true,
                Some(System::Newest) => match self.newest.get(model.family()) {
                    Some(newest) => version(model.os).is_some_and(|has| has >= *newest),
                    None => true,
                },
                Some(system) => system.is_of(model),
            }
    }

    /// [`Self::fits`] for a device of the hub's list.
    pub fn fits_row(&self, row: &Value) -> bool {
        Model::of(row).is_some_and(|model| self.fits(&model))
    }
}

/// The keys of the models `name` means.
fn keys(name: &str, all: &[Model<'_>]) -> Result<BTreeSet<String>, Unfound> {
    // Only a reported key or a catalog entry has the slash. A label goes through
    // slug, even when it spells the requested key.
    if valid_model_key(name) {
        return all
            .iter()
            .any(|model| model.key == name)
            .then(|| BTreeSet::from([name.to_owned()]))
            .ok_or_else(|| Unfound::Model(nearest(&slug(name), all)));
    }
    let asked = slug(name);
    let one_word = !asked.contains('-');
    let family = one_word && !asked.bytes().any(|b| b.is_ascii_digit());
    if family {
        let theirs: BTreeSet<String> = all
            .iter()
            .filter(|model| model.plain().split('-').next() == Some(asked.as_str()))
            .map(|model| model.key.to_string())
            .collect();
        if !theirs.is_empty() {
            return Ok(theirs);
        }
    }
    let exact: BTreeSet<String> = all
        .iter()
        .filter(|model| {
            // A key is written with its maker, which people say too: "Google Pixel 9".
            [model.plain(), &slug(&model.key), &slug(model.name)].contains(&asked.as_str())
        })
        .map(|model| model.key.to_string())
        .collect();
    let found = if exact.is_empty() {
        let words: Vec<&str> = asked.split('-').collect();
        all.iter()
            .filter(|model| {
                let theirs = model.words();
                words.iter().all(|word| theirs.contains(*word))
            })
            .map(|model| model.key.to_string())
            .collect()
    } else {
        exact
    };
    match found.len() {
        0 => Err(Unfound::Model(nearest(&asked, all))),
        1 => Ok(found),
        _ => {
            let names: BTreeSet<&str> = all
                .iter()
                .filter(|model| found.contains(&*model.key))
                .map(|model| model.name)
                .collect();
            Err(Unfound::Several(
                names.into_iter().map(str::to_owned).collect(),
            ))
        }
    }
}

/// The names of the models nearest to `asked`, the nearest first.
fn nearest(asked: &str, all: &[Model<'_>]) -> Vec<String> {
    let words: BTreeSet<&str> = asked.split('-').collect();
    let names: BTreeMap<&str, &Model<'_>> = all.iter().map(|model| (model.name, model)).collect();
    let mut ranked: Vec<_> = names
        .into_iter()
        .map(|(name, model)| {
            let theirs = model.words();
            let shared = words.iter().filter(|word| theirs.contains(**word)).count();
            (
                std::cmp::Reverse(shared),
                distance(asked, &slug(name)),
                name,
            )
        })
        .collect();
    ranked.sort();
    ranked
        .into_iter()
        .take(NEAREST)
        .map(|(_, _, name)| name.to_owned())
        .collect()
}

/// How many letters have to change to make `b` of `a`.
fn distance(a: &str, b: &str) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, own) in a.bytes().enumerate() {
        let mut before = row[0];
        row[0] = i + 1;
        for (j, other) in b.bytes().enumerate() {
            let change = before + usize::from(own != other);
            before = row[j + 1];
            row[j + 1] = change.min(before + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn model(name: &'static str, os: &'static str) -> Model<'static> {
        let android = name.starts_with("Pixel");
        let maker = if android { "google" } else { "apple" };
        Model {
            key: format!("{maker}/{}", slug(name)).into(),
            name,
            platform: match name {
                _ if android => "android",
                _ if name.starts_with("iPad") => "iPadOS",
                _ => "iOS",
            },
            os,
            image: android.then_some("android-36.google_apis.arm64-v8a"),
        }
    }

    fn fleet() -> Vec<Model<'static>> {
        [
            ("iPhone 17", "27.1"),
            ("iPhone 17 Pro", "27.1"),
            ("iPhone 17 Pro", "26.3.1"),
            ("iPhone 17 Pro Max", "27.1"),
            ("iPhone Air", "27.1"),
            ("iPhone 16e", "26.3.1"),
            ("iPad Pro 13-inch (M5)", "27.1"),
            ("iPad mini (A17 Pro)", "26.3.1"),
            ("Pixel", "16"),
            ("Pixel 9", "16"),
            ("Pixel 9 Pro", "16"),
        ]
        .map(|(name, os)| model(name, os))
        .into()
    }

    /// The names of what fits, or why nothing does.
    fn found(device: Option<&str>, os: Option<&str>) -> Result<Vec<String>, Unfound> {
        let all = fleet();
        let mut names = Names::read(device, os).unwrap().unwrap();
        names.find(&all, None)?;
        if names.wants_newest() {
            let fitting: Vec<_> = all.iter().filter(|one| names.fits(one)).cloned().collect();
            fitting.iter().for_each(|one| names.saw(one));
        }
        Ok(all
            .iter()
            .filter(|one| names.fits(one))
            .map(|one| format!("{} {}", one.name, one.os))
            .collect())
    }

    #[test]
    fn a_device_is_named_as_people_do() {
        for (name, os, devices) in [
            ("iPhone 17 Pro", "27", &["iPhone 17 Pro 27.1"][..]),
            ("iphone 17 pro", "27", &["iPhone 17 Pro 27.1"]),
            ("apple/iphone-17-pro", "27", &["iPhone 17 Pro 27.1"]),
            ("Apple iPhone 17 Pro", "27", &["iPhone 17 Pro 27.1"]),
            // Exactly the name of one, though it stands in others too.
            ("iPhone 17", "27", &["iPhone 17 27.1"]),
            ("Pixel 9", "16", &["Pixel 9 16"]),
            ("google/pixel", "16", &["Pixel 16"]),
            // All of its words stand in one name only.
            ("17 pro max", "27", &["iPhone 17 Pro Max 27.1"]),
            ("iPad mini", "26", &["iPad mini (A17 Pro) 26.3.1"]),
            // A family.
            ("Pixel", "16", &["Pixel 16", "Pixel 9 16", "Pixel 9 Pro 16"]),
            ("ipad", "27", &["iPad Pro 13-inch (M5) 27.1"]),
        ] {
            let found = found(Some(name), Some(os));
            assert_eq!(found.unwrap(), devices, "{name}");
        }
    }

    #[test]
    fn a_name_of_several_devices_is_refused_with_them() {
        let several = found(Some("17 Pro"), None).unwrap_err();
        let names = ["iPad mini (A17 Pro)", "iPhone 17 Pro", "iPhone 17 Pro Max"];
        // "A17" is another word than "17".
        assert_eq!(
            several,
            Unfound::Several(names[1..].iter().map(|name| (*name).to_owned()).collect())
        );
        assert_eq!(several.code(), Code::AmbiguousModel);
        let sentence = several.sentence();
        assert!(sentence.contains("iPhone 17 Pro, iPhone 17 Pro Max"));
        assert!(sentence.contains("tether-fleet devices catalog"));
    }

    #[test]
    fn a_name_nobody_knows_is_refused_with_the_nearest() {
        let unknown = found(Some("iPhone 71 Pro"), Some("27.1")).unwrap_err();
        let Unfound::Model(near) = &unknown else {
            panic!("{unknown:?}")
        };
        assert_eq!(near.len(), 3);
        assert_eq!(near[0], "iPhone 17 Pro");
        assert_eq!(unknown.code(), Code::UnknownModel);
        assert!(unknown.sentence().contains("iPhone 17 Pro"));
        // The words are not repeated: they are whatever somebody typed.
        assert!(!unknown.sentence().contains("71"));
    }

    #[test]
    fn a_system_is_a_version_a_number_a_range_or_the_newest() {
        let phone = |os| found(Some("iPhone 17 Pro"), Some(os));
        let (old, new) = ("iPhone 17 Pro 26.3.1", "iPhone 17 Pro 27.1");
        for (os, devices) in [
            ("27.1", &[new][..]),
            ("27.1.0", &[new]),
            ("27", &[new]),
            ("26", &[old]),
            ("26.3.1", &[old]),
            ("26.2+", &[new, old]),
            ("26.4+", &[new]),
            ("26-27", &[new, old]),
            ("26.0-26.4", &[old]),
            ("newest", &[new]),
        ] {
            assert_eq!(phone(os).unwrap(), devices, "{os}");
        }
        let missing = phone("26.3").unwrap_err();
        assert_eq!(missing.code(), Code::SystemNotInstalled);
        assert!(
            missing
                .sentence()
                .contains("Installed for it: iOS 27.1, iOS 26.3.1.")
        );
        assert!(found(Some("iPhone 16e"), Some("27.1")).is_err());
        // An API level is only that, and never an Android version.
        assert_eq!(
            found(Some("Pixel 9"), Some("api36")).unwrap(),
            ["Pixel 9 16"]
        );
        let level = found(Some("Pixel 9"), Some("api35")).unwrap_err();
        assert_eq!(level, Unfound::System(vec!["Android 16 (api36)".into()]));
        assert!(found(Some("Pixel 9"), Some("36")).is_err());
    }

    #[test]
    fn the_newest_is_one_of_each_family_and_never_goes_back() {
        let newest = found(None, Some("newest")).unwrap();
        assert!(newest.contains(&"Pixel 9 16".into()) && newest.contains(&"iPhone 17 27.1".into()));
        assert!(!newest.iter().any(|one| one.ends_with("26.3.1")));

        let mut names = Names::read(Some("iPhone 17 Pro"), Some(NEWEST))
            .unwrap()
            .unwrap();
        names.find(&fleet(), None).unwrap();
        names.saw(&model("iPhone 17 Pro", "27.1"));
        assert!(names.found());
        // The Mac with the newest one is away for a moment.
        let left = [model("iPhone 17 Pro", "26.3.1")];
        names.find(&left, None).unwrap();
        names.saw(&left[0]);
        assert!(!names.fits(&left[0]));
        names.find(&[], None).unwrap();
        assert!(names.fits(&model("iPhone 17 Pro", "27.1")));
        // A newer one came.
        let newer = model("iPhone 17 Pro", "27.2");
        assert!(names.fits(&newer));
        names.saw(&newer);
        assert!(!names.fits(&model("iPhone 17 Pro", "27.1")));
    }

    #[test]
    fn a_listed_device_without_a_key_goes_by_its_name() {
        let mut names = Names::read(Some("iPhone 17"), None).unwrap().unwrap();
        let row = json!({"model": "iPhone 17", "platform": "iOS", "osVersion": "26.0"});
        assert!(!names.fits_row(&row));
        names.find(&[Model::of(&row).unwrap()], None).unwrap();
        assert!(names.fits_row(&row));
        assert!(!names.fits_row(&json!({"platform": "iOS", "osVersion": "26.0"})));
    }

    #[test]
    fn what_cannot_be_read_is_refused() {
        assert_eq!(Names::read(None, None), Ok(None));
        for device in ["", " ", "()", "iPhone\n17", " iPhone", &"x".repeat(101)] {
            assert_eq!(
                Names::read(Some(device), None),
                Err(DEVICE_RULE),
                "{device}"
            );
        }
        for os in [
            "", "+", "-", "27.", ".1", "27.1.2.3", "27-26", "26-", "-26", "26+-27", "iOS 27",
            "api", "api3.5", "api-35", "27 ", "99999", "new", "２７",
        ] {
            assert_eq!(Names::read(None, Some(os)), Err(SYSTEM_RULE), "{os}");
        }
    }
}

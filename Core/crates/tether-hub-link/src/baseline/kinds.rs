//! Kinds of device that bookings asked a hub for and no worker offered, on their way to the
//! supervisor of a pool that learns from them (`learn_kinds` in its workers file).
//!
//! A kind is a platform, a model, and maybe a system version and a form: never who asked, nor
//! anything else of the booking. The supervisor opens a private folder of the pool ([`FOLDER`])
//! with a random word in it. Each worker's report brings the hub that word
//! ([`super::report::Report::learns`]), by which the hub knows the workers of one pool from those
//! of another and keeps what it counts apart. The hub tells one worker of the pool, which leaves
//! the list in the folder for the supervisor.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::installed::Installed;
use super::{
    Platform, auto, close_folder, nonce, open_folder, private_dir, read_json, write_whole,
};
use crate::choice::Match;
use crate::device_traits::{
    FORMS, ModelSource, RETENTION_DISCARDED, model_key, slug, valid_model_key,
};
use crate::protocol::event_word;

/// The folder in the pool. Tether's own names there begin with `.tether-`.
pub const FOLDER: &str = ".tether-kinds";
/// How many bookings within [`DAY`] make a kind worth a warm device.
pub const ENOUGH: u32 = 3;
/// The most kinds that are counted for one pool, and the most one message or file holds.
pub const MOST: usize = 64;
/// How long a booking counts.
pub const DAY: Duration = Duration::from_secs(24 * 3600);
const WORD: &str = "word";
const ASKED: &str = "asked";
/// [`MOST`] kinds with the longest names there are.
const LIMIT: u64 = 32 << 10;

/// A kind of device, as a booking asks for it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceKind {
    pub platform: Platform,
    /// Such as `apple/iphone-17-pro` ([`crate::device_traits::model_key`]).
    pub model_key: String,
    /// Exactly this system version. Without it the newest that is installed is meant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os_version: Option<String>,
    /// One of [`FORMS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<String>,
}

/// A version without its trailing zeros, so that `27` and `27.0` are one kind.
fn plain(version: &str) -> Option<String> {
    let mut numbers = auto::numbers(version)?;
    while numbers.len() > 1 && numbers.last() == Some(&0) {
        numbers.pop();
    }
    let parts: Vec<_> = numbers.iter().map(u32::to_string).collect();
    Some(parts.join("."))
}

/// The one version a booking's `os` ([`crate::names`]) means, or `Some(None)` for the newest.
/// None for words that several versions answer.
fn one_version(system: &str, platform: Platform) -> Option<Option<String>> {
    if system.eq_ignore_ascii_case(crate::names::NEWEST) {
        return Some(None);
    }
    let level = (system.get(..3).zip(system.get(3..)))
        .filter(|(word, _)| word.eq_ignore_ascii_case("api"))
        .map(|(_, level)| level);
    if let Some(level) = level {
        let (_, release) = (platform == Platform::Android)
            .then(|| RELEASES.iter().find(|(api, _)| *api == level))??;
        return Some(Some((*release).to_owned()));
    }
    // "27" is any iOS that begins with it. Android's releases are counted in whole numbers.
    (platform == Platform::Android || system.contains('.'))
        .then(|| plain(system))?
        .map(Some)
}

impl DeviceKind {
    /// The kind a booking asks for, when a kind is all it asks for: with a model, and without
    /// anything a device of that kind may lack, such as a tag or a capability.
    pub fn asked(criteria: &Match) -> Option<Self> {
        let wanted = criteria.read().ok()?;
        if wanted.real
            || criteria.min_os.is_some()
            || criteria.max_os.is_some()
            || criteria.capabilities.is_some()
            || criteria.image.is_some()
            || criteria.image_tag.is_some()
            || criteria.baseline.is_some()
            || !wanted.requirements.tags.is_empty()
        {
            return None;
        }
        let (mut key, mut form) = (None, None);
        for (name, value) in wanted.requirements.traits {
            match name.as_str() {
                "modelKey" => key = Some(value),
                "form" => form = Some(value),
                // A worker's device is deleted after its hold anyway.
                "retention" if value == RETENTION_DISCARDED => {}
                _ => return None,
            }
        }
        // `device` names one model here, never a family such as "iPad": a pool learns one device.
        let word = |name: &&str| slug(name).bytes().any(|b| b == b'-' || b.is_ascii_digit());
        let model = match criteria.device.as_deref() {
            Some(name) => Some(Some(name).filter(word)?),
            None => criteria.model.as_deref(),
        };
        let given = match (criteria.platform.as_deref(), criteria.kind.as_deref()) {
            (Some("ios"), None | Some("simulator")) | (None, Some("simulator")) => {
                Some(Platform::Ios)
            }
            (Some("android"), None | Some("emulator")) | (None, Some("emulator")) => {
                Some(Platform::Android)
            }
            (None, None) => None,
            _ => return None,
        };
        let read = |platform, model: &str| {
            if valid_model_key(model) {
                return Some(model.to_owned());
            }
            model_key(match platform {
                Platform::Ios => ModelSource::AppleName(model),
                Platform::Android => ModelSource::Android {
                    maker: None,
                    model,
                    form: None,
                },
            })
        };
        let named = match (model, given) {
            (None, _) => None,
            (Some(model), Some(platform)) => Some(read(platform, model)?),
            (Some(model), None) => {
                Some(read(Platform::Ios, model).or_else(|| read(Platform::Android, model))?)
            }
        };
        let model_key = match (named, key) {
            (Some(one), Some(other)) if one != other => return None,
            (one, other) => one.or(other)?,
        };
        let platform = given.unwrap_or(if model_key.starts_with("apple/") {
            Platform::Ios
        } else {
            Platform::Android
        });
        let kind = Self {
            platform,
            model_key,
            os_version: match (criteria.os.as_deref(), criteria.os_version.as_deref()) {
                (Some(system), _) => one_version(system, platform)?,
                (None, Some(version)) => Some(plain(version)?),
                (None, None) => None,
            },
            form,
        };
        kind.valid().then_some(kind)
    }

    pub fn valid(&self) -> bool {
        valid_model_key(&self.model_key)
            && (self.platform == Platform::Ios) == self.model_key.starts_with("apple/")
            && (self.os_version.as_deref())
                .is_none_or(|version| plain(version).as_deref() == Some(version))
            && (self.form.as_deref()).is_none_or(|form| FORMS.contains(&form))
    }

    /// The kind in words for a person: `apple/iphone-17-pro 27.1`.
    pub fn words(&self) -> String {
        [
            Some(&self.model_key),
            self.os_version.as_ref(),
            self.form.as_ref(),
        ]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" ")
    }
}

/// A kind with how often it was asked for within the last [`DAY`].
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AskedKind {
    #[serde(flatten)]
    pub kind: DeviceKind,
    pub times: u32,
    /// Seconds since the booking that made it enough: the [`ENOUGH`]th latest. An age and no
    /// time, because the clocks of the hub and the Mac may differ.
    pub ago: u64,
}

/// An [`AskedKind`] as the pool keeps it, by the Mac's own clock.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Wanted {
    #[serde(flatten)]
    pub kind: DeviceKind,
    pub times: u32,
    /// When it was asked for often enough, in seconds since 1970.
    pub since: i64,
}

fn folder(pool: &Path) -> PathBuf {
    pool.join(FOLDER)
}

/// Lets the pool learn from now on. Only its supervisor calls this, and [`close`].
pub fn open(pool: &Path) -> Result<(), &'static str> {
    if !open_folder(&folder(pool)) {
        return Err("The pool's folder for learned kinds cannot be made, or is not private.");
    }
    if word(pool).is_some()
        || serde_json::to_vec(&nonce()).is_ok_and(|bytes| write_whole(&folder(pool), WORD, &bytes))
    {
        Ok(())
    } else {
        Err("The pool's folder for learned kinds cannot be written.")
    }
}

/// Learns no more, and forgets what the hub said.
pub fn close(pool: &Path) {
    close_folder(&folder(pool));
}

/// The random word that stands for the pool at its hub. None when the pool does not learn.
pub fn word(pool: &Path) -> Option<String> {
    read_json::<String>(&folder(pool), WORD, LIMIT).filter(|word| event_word(word))
}

/// A worker's part: leaves what the hub said for the supervisor, in place of what it said before.
/// False when the pool does not learn, or it could not be written.
pub fn leave(pool: &Path, asked: Vec<AskedKind>) -> bool {
    leave_at(pool, asked, crate::device_events::seconds_since_1970())
}

fn leave_at(pool: &Path, asked: Vec<AskedKind>, now: i64) -> bool {
    if private_dir(rustix::fs::CWD, &folder(pool)).is_err() {
        return false;
    }
    let wanted: Vec<_> = asked
        .into_iter()
        .filter(|one| one.times >= ENOUGH && one.ago <= DAY.as_secs() && one.kind.valid())
        .take(MOST)
        .map(|one| Wanted {
            since: now - one.ago as i64,
            times: one.times,
            kind: one.kind,
        })
        .collect();
    serde_json::to_vec(&wanted).is_ok_and(|bytes| write_whole(&folder(pool), ASKED, &bytes))
}

/// The supervisor's part: the kinds asked for often enough within the last day.
pub fn wanted(pool: &Path) -> Vec<Wanted> {
    wanted_at(pool, crate::device_events::seconds_since_1970())
}

fn wanted_at(pool: &Path, now: i64) -> Vec<Wanted> {
    let mut found = read_json::<Vec<Wanted>>(&folder(pool), ASKED, LIMIT).unwrap_or_default();
    found.truncate(MOST);
    found.retain(|one| {
        one.times >= ENOUGH && one.kind.valid() && one.since.abs_diff(now) <= DAY.as_secs()
    });
    found
}

/// What a kind is on this machine: the words of an automatic recipe ([`auto::recipe`]), and the
/// device that recipe makes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Fit {
    pub model: String,
    pub os: String,
    pub spec: String,
}

/// An Android hardware profile that recipes name, and what its device is.
struct Profile {
    name: &'static str,
    key: &'static str,
    form: &'static str,
    /// The workers of other machines do not make it.
    mac_only: bool,
}

const fn profile(
    name: &'static str,
    key: &'static str,
    form: &'static str,
    mac_only: bool,
) -> Profile {
    Profile {
        name,
        key,
        form,
        mac_only,
    }
}

const PROFILES: [Profile; 5] = [
    profile("phone", "google/pixel-5", "phone", false),
    profile("pixel-9", "google/pixel-9", "phone", false),
    profile("small-phone", "google/pixel", "phone", false),
    profile("tablet", "google/pixel-c", "tablet", false),
    profile(
        "foldable-pixel",
        "google/pixel-9-pro-fold",
        "foldable",
        true,
    ),
];

/// The API levels of Android's releases, the newest first. Android 12L has no version of its own
/// that a booking could ask for.
const RELEASES: [(&str, &str); 16] = [
    ("37", "17"),
    ("36", "16"),
    ("35", "15"),
    ("34", "14"),
    ("33", "13"),
    ("31", "12"),
    ("30", "11"),
    ("29", "10"),
    ("28", "9"),
    ("27", "8.1"),
    ("26", "8"),
    ("25", "7.1"),
    ("24", "7"),
    ("23", "6"),
    ("22", "5.1"),
    ("21", "5"),
];

/// The form a simulator of `key` reports.
fn apple_form(key: &str) -> &'static str {
    if key.starts_with("apple/ipad-") {
        "tablet"
    } else if key.starts_with("apple/iphone-duo") {
        "foldable"
    } else {
        "phone"
    }
}

impl DeviceKind {
    /// What makes a device of this kind here from what is installed, the newest system when the
    /// kind names none. None when nothing installed does. Nothing is downloaded.
    pub fn fit(&self, installed: &Installed) -> Option<Fit> {
        match self.platform {
            Platform::Ios => {
                if (self.form.as_deref()).is_some_and(|form| form != apple_form(&self.model_key)) {
                    return None;
                }
                let (model, os) =
                    installed.simulator_kind(&self.model_key, self.os_version.as_deref())?;
                let spec = installed.simulator_spec(&model, &os)?;
                Some(Fit { model, os, spec })
            }
            Platform::Android => {
                let mac = cfg!(target_os = "macos");
                let profile = (PROFILES.iter())
                    .find(|one| one.key == self.model_key && (mac || !one.mac_only))?;
                // Only the workers of a Mac say which form their emulator has, so elsewhere no
                // device would answer the booking.
                if (self.form.as_deref()).is_some_and(|form| !mac || form != profile.form) {
                    return None;
                }
                (RELEASES.iter())
                    .filter(|(_, release)| {
                        (self.os_version.as_deref()).is_none_or(|asked| asked == *release)
                    })
                    .find_map(|(api, _)| {
                        Some(Fit {
                            model: profile.name.to_owned(),
                            os: (*api).to_owned(),
                            spec: installed.emulator_spec(profile.name, api)?,
                        })
                    })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::os::unix::fs::PermissionsExt;

    const RUNTIMES: &str = r#"{"runtimes":[
        {"identifier":"com.apple.CoreSimulator.SimRuntime.iOS-27-0","isAvailable":true,"version":"27.0",
         "buildversion":"24A1","supportedDeviceTypes":[
            {"name":"iPhone 17 Pro","identifier":"com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro"},
            {"name":"iPad Pro 13-inch (M4)","identifier":"com.apple.CoreSimulator.SimDeviceType.iPad-Pro-13-inch-M4-8GB"}]},
        {"identifier":"com.apple.CoreSimulator.SimRuntime.iOS-26-2","isAvailable":true,"version":"26.2",
         "buildversion":"23C1","supportedDeviceTypes":[
            {"name":"iPhone 17 Pro","identifier":"com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro"}]}]}"#;

    fn a_pool() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        root
    }

    fn asked(criteria: Value) -> Option<DeviceKind> {
        DeviceKind::asked(&serde_json::from_value(criteria).unwrap())
    }

    fn ios(key: &str, os: Option<&str>) -> DeviceKind {
        DeviceKind {
            platform: Platform::Ios,
            model_key: key.into(),
            os_version: os.map(str::to_owned),
            form: None,
        }
    }

    fn often(key: &str, ago: u64) -> AskedKind {
        AskedKind {
            kind: ios(key, None),
            times: ENOUGH,
            ago,
        }
    }

    #[test]
    fn a_booking_that_asks_for_a_kind_alone_names_it() {
        let phone = ios("apple/iphone-17-pro", Some("27"));
        for same in [
            json!({"platform": "ios", "model": "iPhone 17 Pro", "osVersion": "27.0"}),
            json!({"model": "iPhone 17 Pro", "osVersion": "27"}),
            json!({"kind": "simulator", "model": "apple/iphone-17-pro", "osVersion": "27.0.0"}),
            json!({"require": "modelKey=apple/iphone-17-pro,retention=discarded", "osVersion": "27"}),
            json!({"model": "iPhone 17 Pro", "osVersion": "27", "pool": "ci"}),
            json!({"device": "iPhone 17 Pro", "os": "27.0"}),
            json!({"platform": "ios", "device": "iphone 17 pro", "osVersion": "27"}),
        ] {
            assert_eq!(asked(same.clone()).as_ref(), Some(&phone), "{same}");
        }
        let tablet = asked(json!({"model": "Pixel C", "form": "tablet"})).unwrap();
        assert_eq!(tablet.platform, Platform::Android);
        assert_eq!(tablet.words(), "google/pixel-c tablet");
        for (os, version) in [("16", Some("16")), ("api35", Some("15")), ("newest", None)] {
            let named = asked(json!({"platform": "android", "device": "Pixel 9", "os": os}));
            assert_eq!(named.unwrap().os_version.as_deref(), version, "{os}");
        }
    }

    #[test]
    fn a_booking_that_asks_for_more_or_for_no_model_teaches_nothing() {
        for other in [
            json!({}),
            json!({"platform": "ios", "osVersion": "27"}),
            json!({"platform": "android", "form": "tablet"}),
            json!({"model": "iPhone 17 Pro", "minOs": "26"}),
            json!({"model": "iPhone 17 Pro", "capabilities": "logs"}),
            json!({"model": "iPhone 17 Pro", "require": "tag=ci"}),
            json!({"model": "iPhone 17 Pro", "require": "gpu=hardware"}),
            json!({"model": "iPhone 17 Pro", "require": "retention=kept"}),
            json!({"model": "iPhone 17 Pro", "baseline": "shop"}),
            json!({"model": "Pixel 9", "imageTag": "google_apis"}),
            json!({"model": "iPhone 17 Pro", "kind": "device"}),
            json!({"model": "iPhone 17 Pro", "platform": "android"}),
            json!({"model": "iPhone 17 Pro", "kind": "emulator"}),
            json!({"model": "Pixel 9", "platform": "ios"}),
            json!({"platform": "ios", "kind": "emulator", "model": "iPhone 17 Pro"}),
            json!({"model": "iPhone 17 Pro", "require": "modelKey=apple/iphone-17"}),
            json!({"model": "A phone of a friend"}),
            json!({"platform": "ios", "device": "iPad", "os": "newest"}),
            json!({"device": "iPhone 17 Pro", "os": "27"}),
            json!({"device": "iPhone 17 Pro", "os": "26.2+"}),
            json!({"device": "iPhone 17 Pro", "os": "26-27"}),
            json!({"device": "Pixel 9", "platform": "android", "os": "15+"}),
        ] {
            assert_eq!(asked(other.clone()), None, "{other}");
        }
    }

    #[test]
    fn a_kind_is_made_from_what_is_installed_or_not_at_all() {
        let now = Installed::from_parts(Some(RUNTIMES), None);
        let fit = |kind: &DeviceKind| kind.fit(&now).map(|fit| (fit.model, fit.os));
        let pro = |os: &str| Some(("iPhone 17 Pro".to_owned(), os.to_owned()));
        assert_eq!(fit(&ios("apple/iphone-17-pro", None)), pro("27.0"));
        assert_eq!(fit(&ios("apple/iphone-17-pro", Some("27"))), pro("27.0"));
        assert_eq!(fit(&ios("apple/iphone-17-pro", Some("26.2"))), pro("26.2"));
        assert_eq!(fit(&ios("apple/iphone-17-pro", Some("26"))), None);
        assert_eq!(fit(&ios("apple/iphone-16", None)), None);
        let mut pad = ios("apple/ipad-pro-13-inch-m4", None);
        pad.form = Some("tablet".into());
        assert_eq!(fit(&pad).unwrap().0, "iPad Pro 13-inch (M4)");
        pad.form = Some("phone".into());
        assert_eq!(fit(&pad), None);
        assert_eq!(
            ios("apple/iphone-17-pro", None).fit(&Installed::default()),
            None
        );
    }

    #[test]
    fn an_android_kind_takes_the_installed_image_of_its_release() {
        let abi = match std::env::consts::ARCH {
            "aarch64" => "arm64-v8a",
            _ => "x86_64",
        };
        let sdk = tempfile::tempdir().unwrap();
        for api in [34, 36] {
            let image = format!("system-images/android-{api}/google_apis/{abi}");
            let image = sdk.path().join(image);
            std::fs::create_dir_all(&image).unwrap();
            std::fs::write(image.join("source.properties"), "Pkg.Revision=1\n").unwrap();
        }
        let now = Installed::from_parts(None, Some(sdk.path().to_owned()));
        let fit = |criteria: Value| asked(criteria).unwrap().fit(&now).map(|fit| fit.os);
        assert_eq!(fit(json!({"model": "Pixel 9"})).as_deref(), Some("36"));
        let older = json!({"model": "Pixel 9", "osVersion": "14.0"});
        assert_eq!(fit(older).as_deref(), Some("34"));
        assert_eq!(fit(json!({"model": "Pixel 9", "osVersion": "15"})), None);
        assert_eq!(fit(json!({"model": "Pixel 7"})), None);
        let tablet = fit(json!({"model": "Pixel C", "form": "tablet"}));
        assert_eq!(tablet.is_some(), cfg!(target_os = "macos"));
    }

    #[test]
    fn every_profile_and_release_makes_a_valid_recipe() {
        for one in PROFILES {
            assert!(valid_model_key(one.key) && FORMS.contains(&one.form));
            assert!(auto::name(one.name, "36").is_some());
        }
        for (api, release) in RELEASES {
            assert_eq!(plain(release).as_deref(), Some(release), "{api}");
        }
    }

    #[test]
    fn what_the_hub_says_reaches_the_supervisor_of_a_pool_that_learns() {
        let root = a_pool();
        let pool = root.path();
        assert_eq!(word(pool), None);
        assert!(!leave_at(pool, vec![often("apple/iphone-17", 5)], 1_000));
        assert_eq!(std::fs::read_dir(pool).unwrap().count(), 0);

        open(pool).unwrap();
        let own = word(pool).unwrap();
        open(pool).unwrap();
        assert_eq!(word(pool), Some(own.clone()), "a restart keeps the word");
        assert!(leave_at(pool, vec![often("apple/iphone-17", 5)], 1_000_000));
        let found = wanted_at(pool, 1_000_010);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].since, found[0].times), (999_995, ENOUGH));
        // The next list takes the place of the one before it, and a day later nothing counts.
        assert!(leave_at(pool, vec![often("apple/iphone-16", 0)], 1_000_020));
        let found = wanted_at(pool, 1_000_020);
        assert_eq!(found[0].kind.model_key, "apple/iphone-16");
        assert!(wanted_at(pool, 1_000_021 + DAY.as_secs() as i64).is_empty());
        close(pool);
        assert_eq!(word(pool), None);
        open(pool).unwrap();
        assert_ne!(word(pool), Some(own));
        assert!(wanted_at(pool, 1_000_020).is_empty());
    }

    #[test]
    fn what_no_booking_could_ask_for_is_dropped_and_the_list_is_bounded() {
        let root = a_pool();
        let pool = root.path();
        open(pool).unwrap();
        let mut list = vec![
            often("../iphone", 0),
            often("google/pixel-9", 0),
            often("apple/iphone-17", DAY.as_secs() + 1),
            AskedKind {
                times: ENOUGH - 1,
                ..often("apple/iphone-17", 0)
            },
            AskedKind {
                kind: ios("apple/iphone-17", Some("27.0; x")),
                ..often("apple/iphone-17", 0)
            },
        ];
        assert!(leave_at(pool, list.clone(), 1_000_000));
        assert!(wanted_at(pool, 1_000_000).is_empty());
        list.extend(
            (0..MOST + 9).map(|n| often(&format!("apple/iphone-{n}{}", "x".repeat(50)), 0)),
        );
        assert!(leave_at(pool, list, 1_000_000));
        assert_eq!(wanted_at(pool, 1_000_000).len(), MOST);
    }

    #[test]
    fn a_kind_reads_the_same_on_the_wire_and_an_unknown_field_is_no_error() {
        let one = often("apple/iphone-17", 5);
        assert_eq!(
            json!(one),
            json!({"platform": "ios", "modelKey": "apple/iphone-17", "times": 3, "ago": 5})
        );
        let later = json!({"platform": "ios", "modelKey": "apple/iphone-17", "times": 3, "ago": 5, "new": 1});
        assert_eq!(serde_json::from_value::<AskedKind>(later).unwrap(), one);
    }
}

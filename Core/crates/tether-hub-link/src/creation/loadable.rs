//! Models a Mac could make once a system it lacks is installed. The hub reads from them whether a
//! download on that Mac would give a booking its device; the Mac itself offers only what is
//! installed ([`super::Offer`]).

use serde::{Deserialize, Serialize};
use tether_components::{Component, Platform};

use super::{Entry, Rules, image_tag};
use crate::device_filter::older_system;

/// The most models a Mac reports, and the most they take up as JSON.
pub const MOST_MODELS: usize = 160;
const MAX_BYTES: usize = 48 << 10;

/// The Android versions by API level, as a device says them.
const ANDROID: &[(u16, &str)] = &[
    (21, "5.0"),
    (22, "5.1"),
    (23, "6.0"),
    (24, "7.0"),
    (25, "7.1"),
    (26, "8.0"),
    (27, "8.1"),
    (28, "9"),
    (29, "10"),
    (30, "11"),
    (31, "12"),
    (33, "13"),
    (34, "14"),
    (35, "15"),
    (36, "16"),
    (37, "17"),
];

/// The API level of an Android version written as a device says it.
pub fn api_level(version: &str) -> Option<u16> {
    let plain = version.strip_suffix(".0").unwrap_or(version);
    ANDROID
        .iter()
        .find(|(_, name)| *name == version || name.strip_suffix(".0").unwrap_or(name) == plain)
        .map(|(level, _)| *level)
}

/// A model with the systems its maker's tools can run on it.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Loadable {
    /// As in [`Entry`].
    pub platform: String,
    pub model_key: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abi: Option<String>,
    /// The first and the last system it runs, where there is such a limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_os: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_os: Option<String>,
}

impl Loadable {
    pub fn component_platform(&self) -> Platform {
        if self.platform == "android" {
            Platform::Android
        } else {
            Platform::Ios
        }
    }

    /// The device the Mac could make with `component`. None when the model does not run it, or
    /// nobody knows how such a device would describe itself.
    pub fn with(&self, component: &Component) -> Option<Entry> {
        if component.platform() != self.component_platform() {
            return None;
        }
        let version = component.version();
        let (os_version, image) = match component.tag() {
            None => {
                let mut parts = version.split('.');
                let image = format!(
                    "com.apple.CoreSimulator.SimRuntime.iOS-{}-{}",
                    parts.next()?,
                    parts.next()?
                );
                (version, image)
            }
            Some(tag) => {
                let level: u16 = version.parse().ok()?;
                let (_, name) = ANDROID.iter().find(|(known, _)| *known == level)?;
                let abi = self.abi.as_deref()?;
                let image = format!("android-{level}.{}.{abi}", tag.as_str());
                ((*name).to_owned(), image)
            }
        };
        let fits = |limit: &Option<String>, older: fn(&str, &str) -> Option<bool>| {
            (limit.as_deref()).is_none_or(|limit| older(&os_version, limit) == Some(false))
        };
        if !fits(&self.min_os, older_system)
            || !fits(&self.max_os, |own, limit| older_system(limit, own))
        {
            return None;
        }
        Some(Entry {
            platform: self.platform.clone(),
            model_key: self.model_key.clone(),
            name: self.name.clone(),
            form: self.form.clone(),
            os_version,
            abi: self.abi.clone(),
            image,
        })
        .filter(Entry::valid)
    }

    /// Whether a hub may keep it: held to what an [`Entry`] of it would be.
    fn valid(&self) -> bool {
        let limit = |text: &Option<String>| {
            (text.as_deref())
                .is_none_or(|text| text.len() <= 16 && older_system(text, "0").is_some())
        };
        let image = match self.component_platform() {
            Platform::Ios => "com.apple.CoreSimulator.SimRuntime.iOS-1-0".to_owned(),
            Platform::Android => {
                format!(
                    "android-1.default.{}",
                    self.abi.as_deref().unwrap_or_default()
                )
            }
        };
        limit(&self.min_os)
            && limit(&self.max_os)
            && Entry {
                platform: self.platform.clone(),
                model_key: self.model_key.clone(),
                name: self.name.clone(),
                form: self.form.clone(),
                os_version: "1".into(),
                abi: self.abi.clone(),
                image,
            }
            .valid()
    }
}

/// The well-formed ones, each once, as many as a report holds.
pub(super) fn bounded(mut models: Vec<Loadable>) -> Vec<Loadable> {
    models.retain(Loadable::valid);
    models.sort();
    models.dedup();
    let mut bytes = 0;
    let kept = models
        .iter()
        .take(MOST_MODELS)
        .take_while(|model| {
            bytes += serde_json::to_vec(model).map_or(MAX_BYTES, |json| json.len() + 1);
            bytes <= MAX_BYTES
        })
        .count();
    models.truncate(kept);
    models
}

impl Rules {
    /// Which of `models` the operator offers, whatever system they would run.
    pub fn loadable(&self, models: Vec<Loadable>) -> Vec<Loadable> {
        let offered = models
            .into_iter()
            .filter(|model| {
                let served = match model.component_platform() {
                    Platform::Ios => self.ios(),
                    Platform::Android => self.android(),
                };
                served && (self.models.iter()).any(|one| super::fits(one, &model.model_key))
            })
            .collect();
        bounded(offered)
    }
}

/// Whether the operator's patterns for systems allow `entry`.
pub(super) fn offers_system(patterns: &[String], entry: &Entry) -> bool {
    patterns
        .iter()
        .any(|one| super::fits(one, &entry.os_version))
}

/// The system in the words of a request: `os` as a person writes it or `os_version`, and the tag
/// of an Android image. Only one version can be downloaded, so a range, an open end and `newest`
/// are none.
pub fn component(platform: Platform, version: &str, tag: Option<&str>) -> Option<Component> {
    match platform {
        Platform::Ios => tag
            .is_none()
            .then(|| Component::parse(platform, version, None).ok())
            .flatten(),
        Platform::Android => {
            let level = match version
                .get(..3)
                .filter(|word| word.eq_ignore_ascii_case("api"))
            {
                Some(_) => version[3..].to_owned(),
                None => api_level(version)?.to_string(),
            };
            Component::parse(platform, &level, tag).ok()
        }
    }
}

/// The component behind the public name of an image. None for one Tether does not install.
pub fn component_of(image: &str) -> Option<Component> {
    match image_tag(image) {
        Some(tag) => {
            let level = image.strip_prefix("android-")?.split('.').next()?;
            Component::parse(Platform::Android, level, Some(tag)).ok()
        }
        None => {
            let version = image.strip_prefix("com.apple.CoreSimulator.SimRuntime.iOS-")?;
            Component::parse(Platform::Ios, &version.replace('-', "."), None).ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Report;
    use super::*;

    fn phone() -> Loadable {
        Loadable {
            platform: "iOS".into(),
            model_key: "apple/iphone-17".into(),
            name: "iPhone 17".into(),
            form: Some("phone".into()),
            abi: Some("arm64".into()),
            min_os: Some("26.0.0".into()),
            max_os: None,
        }
    }

    fn pixel() -> Loadable {
        Loadable {
            platform: "android".into(),
            model_key: "google/pixel-9".into(),
            name: "Pixel 9".into(),
            form: Some("phone".into()),
            abi: Some("arm64-v8a".into()),
            min_os: None,
            max_os: None,
        }
    }

    #[test]
    fn a_model_says_what_it_would_be_with_a_system_it_runs() {
        let ios = |version| component(Platform::Ios, version, None).unwrap();
        let made = phone().with(&ios("26.4")).unwrap();
        assert_eq!(made.os_version, "26.4");
        assert_eq!(made.image, "com.apple.CoreSimulator.SimRuntime.iOS-26-4");
        assert_eq!(component_of(&made.image), Some(ios("26.4")));
        assert!(phone().with(&ios("26")).is_some());
        assert_eq!(phone().with(&ios("18.6")), None, "older than the model");
        let mut old = phone();
        old.max_os = Some("26.3".into());
        assert_eq!(old.with(&ios("26.4")), None, "newer than its last system");
        assert!(old.with(&ios("26.3")).is_some());

        let android = |version, tag| component(Platform::Android, version, tag).unwrap();
        let made = pixel().with(&android("16", None)).unwrap();
        assert_eq!(made.os_version, "16");
        assert_eq!(made.image, "android-36.google_apis.arm64-v8a");
        assert_eq!(component_of(&made.image), Some(android("api36", None)));
        assert_eq!(pixel().with(&ios("26.4")), None);
        // A level whose version this version does not know is not promised.
        assert_eq!(pixel().with(&android("api99", None)), None);
    }

    #[test]
    fn only_one_exact_version_can_be_downloaded() {
        for (platform, version, tag, key) in [
            (Platform::Ios, "27.1", None, Some("ios-27.1")),
            (Platform::Ios, "27", None, Some("ios-27.0")),
            (Platform::Ios, "26.2+", None, None),
            (Platform::Ios, "26-27", None, None),
            (Platform::Ios, "newest", None, None),
            (Platform::Ios, "27.1;id", None, None),
            (Platform::Ios, "27.1", Some("default"), None),
            (
                Platform::Android,
                "api35",
                None,
                Some("android-35-google_apis"),
            ),
            (
                Platform::Android,
                "8",
                Some("default"),
                Some("android-26-default"),
            ),
            (
                Platform::Android,
                "15.0",
                None,
                Some("android-35-google_apis"),
            ),
            (Platform::Android, "api", None, None),
            (Platform::Android, "api35", Some("--channel=3"), None),
            (Platform::Android, "99", None, None),
        ] {
            let found = component(platform, version, tag).map(|one| one.key());
            assert_eq!(found.as_deref(), key, "{version} {tag:?}");
        }
    }

    #[test]
    fn a_hub_keeps_only_whole_models_and_not_more_than_fit() {
        let rules =
            Rules::parse(r#"{"platform":"ios","models":["apple/iphone-17*"],"os":["26.*"]}"#)
                .unwrap();
        let mut other = phone();
        other.model_key = "apple/iphone-16".into();
        assert_eq!(rules.loadable(vec![phone(), other, pixel()]), [phone()]);

        let changes: [fn(&mut Loadable); 5] = [
            |one| one.platform = "tvOS".into(),
            |one| one.name = "Test\u{202e}".into(),
            |one| one.min_os = Some("26; id".into()),
            |one| one.abi = Some("/Users/someone".into()),
            |one| one.model_key = "Apple/iPhone".into(),
        ];
        for change in changes {
            let mut bad = phone();
            change(&mut bad);
            let report = Report {
                models: vec![bad, pixel()],
                systems: vec!["26.*".into(), "x".repeat(65), "26.*;id".into()],
                ..Report::default()
            }
            .bounded();
            assert_eq!(report.models, [pixel()]);
            assert_eq!(report.systems, ["26.*"]);
        }
        let many = (0..1000).map(|n| Loadable {
            model_key: format!("apple/iphone-{n}"),
            ..phone()
        });
        assert!(bounded(many.collect()).len() <= MOST_MODELS);
    }
}

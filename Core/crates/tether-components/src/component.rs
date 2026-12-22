//! What can be installed, as checked values. Every argument that reaches a vendor's tool from a
//! request is made from one of these.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Reason;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Ios,
    Android,
}

impl Platform {
    pub const ALL: [Self; 2] = [Self::Ios, Self::Android];

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == text)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ios => "ios",
            Self::Android => "android",
        }
    }
}

/// The kinds of Android image Tether installs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tag {
    Default,
    GoogleApis,
    GoogleApisPlaystore,
    AospAtd,
    GoogleAtd,
}

impl Tag {
    pub const ALL: [Self; 5] = [
        Self::Default,
        Self::GoogleApis,
        Self::GoogleApisPlaystore,
        Self::AospAtd,
        Self::GoogleAtd,
    ];

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tag| tag.as_str() == text)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::GoogleApis => "google_apis",
            Self::GoogleApisPlaystore => "google_apis_playstore",
            Self::AospAtd => "aosp_atd",
            Self::GoogleAtd => "google_atd",
        }
    }
}

/// One iOS runtime or Android image. The fields are private: a value exists only when it passed
/// [`Component::parse`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Component(Kind);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Kind {
    Ios { version: String },
    Android { level: u16, tag: Tag },
}

/// A number written the usual way: digits only, no sign, no leading zero.
fn number(text: &str, longest: usize) -> Option<u16> {
    let plain = !text.is_empty()
        && text.len() <= longest
        && text.bytes().all(|b| b.is_ascii_digit())
        && (text.len() == 1 || !text.starts_with('0'));
    plain.then(|| text.parse().ok()).flatten()
}

impl Component {
    /// Reads a component from the words of a request. An iOS version is two or three numbers
    /// with dots ("26" is read as "26.0"); an Android version is an API level. Without a tag,
    /// Android gets `google_apis`. Anything else is `component_unknown`.
    pub fn parse(platform: Platform, version: &str, tag: Option<&str>) -> Result<Self, Reason> {
        let kind = match platform {
            Platform::Ios => {
                let parts: Option<Vec<u16>> = version.split('.').map(|p| number(p, 2)).collect();
                let version = match (parts.as_deref(), tag) {
                    (Some([major]), None) => format!("{major}.0"),
                    (Some([major, minor] | [major, minor, 0]), None) => format!("{major}.{minor}"),
                    (Some([major, minor, patch]), None) => format!("{major}.{minor}.{patch}"),
                    _ => return Err(Reason::ComponentUnknown),
                };
                Kind::Ios { version }
            }
            Platform::Android => Kind::Android {
                level: number(version, 3)
                    .filter(|level| *level > 0)
                    .ok_or(Reason::ComponentUnknown)?,
                tag: match tag {
                    None => Tag::GoogleApis,
                    Some(tag) => Tag::parse(tag).ok_or(Reason::ComponentUnknown)?,
                },
            },
        };
        Ok(Self(kind))
    }

    /// Reads [`Component::key`] back.
    pub fn from_key(key: &str) -> Option<Self> {
        let (platform, rest) = key.split_once('-')?;
        let component = match Platform::parse(platform)? {
            Platform::Ios => Self::parse(Platform::Ios, rest, None),
            Platform::Android => {
                let (level, tag) = rest.split_once('-')?;
                Self::parse(Platform::Android, level, Some(tag))
            }
        }
        .ok()?;
        (component.key() == key).then_some(component)
    }

    pub fn platform(&self) -> Platform {
        match self.0 {
            Kind::Ios { .. } => Platform::Ios,
            Kind::Android { .. } => Platform::Android,
        }
    }

    /// The iOS version or the Android API level.
    pub fn version(&self) -> String {
        match &self.0 {
            Kind::Ios { version } => version.clone(),
            Kind::Android { level, .. } => level.to_string(),
        }
    }

    pub fn tag(&self) -> Option<Tag> {
        match self.0 {
            Kind::Ios { .. } => None,
            Kind::Android { tag, .. } => Some(tag),
        }
    }

    /// One word for records, events and messages: `ios-26.0`, `android-35-google_apis`.
    pub fn key(&self) -> String {
        match &self.0 {
            Kind::Ios { version } => format!("ios-{version}"),
            Kind::Android { level, tag } => format!("android-{level}-{}", tag.as_str()),
        }
    }
}

/// For people: "iOS 26.0", "Android 35 (google_apis)".
impl fmt::Display for Component {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Kind::Ios { version } => write!(f, "iOS {version}"),
            Kind::Android { level, tag } => write!(f, "Android {level} ({})", tag.as_str()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_and_tags_are_read_one_way() {
        let ios = |version| Component::parse(Platform::Ios, version, None).map(|c| c.key());
        assert_eq!(ios("26").unwrap(), "ios-26.0");
        assert_eq!(ios("26.0.0").unwrap(), "ios-26.0");
        assert_eq!(ios("18.3.1").unwrap(), "ios-18.3.1");
        let android = Component::parse(Platform::Android, "35", None).unwrap();
        assert_eq!(android.key(), "android-35-google_apis");
        assert_eq!(android.to_string(), "Android 35 (google_apis)");
        for tag in Tag::ALL {
            let one = Component::parse(Platform::Android, "36", Some(tag.as_str())).unwrap();
            assert_eq!(Component::from_key(&one.key()), Some(one));
        }
    }

    #[test]
    fn hostile_versions_and_tags_are_unknown_components() {
        for version in [
            "",
            " ",
            "26.0 ",
            " 26.0",
            "26;id",
            "26.0;reboot",
            "../26",
            "-1",
            "--help",
            "+26",
            "26.",
            ".26",
            "26..0",
            "026",
            "26.0.0.1",
            "999",
            "26.0\n",
            "２６",
            "$(id)",
            "26-beta",
            "latest",
            "23A343",
        ] {
            assert_eq!(
                Component::parse(Platform::Ios, version, None),
                Err(Reason::ComponentUnknown),
                "{version:?}"
            );
        }
        assert!(Component::parse(Platform::Ios, "26.0", Some("google_apis")).is_err());
        for level in [
            "",
            "0",
            "35;x",
            "35 ",
            "../35",
            "-35",
            "035",
            "35.1",
            "1000",
            "android-35",
        ] {
            assert_eq!(
                Component::parse(Platform::Android, level, None),
                Err(Reason::ComponentUnknown),
                "{level:?}"
            );
        }
        for tag in [
            "",
            "google_apis;x86",
            "google apis",
            "../default",
            "--channel=3",
            "GOOGLE_APIS",
        ] {
            assert_eq!(
                Component::parse(Platform::Android, "35", Some(tag)),
                Err(Reason::ComponentUnknown),
                "{tag:?}"
            );
        }
        for key in [
            "ios-26",
            "android-35",
            "android-35-x",
            "watchos-11.0",
            "ios-26.0-default",
            "",
        ] {
            assert_eq!(Component::from_key(key), None, "{key:?}");
        }
    }
}

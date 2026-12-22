//! Which iOS versions and Android API levels the hub's owner lets administrators install: the
//! settings `component-ios` and `component-android`.

use std::fmt;

use tether_components::{Component, Platform, Tag};

/// The most entries of one list.
const ENTRIES: usize = 16;

/// `any`, `none` or a list. A fixed size, so that the limits in force stay a plain value.
#[allow(clippy::large_enum_variant)] // There is one of each, and a box could not be copied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Allowed {
    #[default]
    Any,
    None,
    Only([Option<Entry>; ENTRIES]),
}

/// `18` (every 18.x), `18.3` (with its 18.3.x), `35` (every kind of image) or `35:google_apis`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    numbers: [Option<u16>; 3],
    tag: Option<Tag>,
}

fn numbers(version: &str) -> [Option<u16>; 3] {
    let mut parts = version.split('.').map(|part| part.parse().ok());
    std::array::from_fn(|_| parts.next().flatten())
}

impl Entry {
    fn parse(platform: Platform, text: &str) -> Option<Self> {
        let (version, tag) = match (platform, text.split_once(':')) {
            (Platform::Android, Some((version, tag))) => (version, Some(tag)),
            _ => (text, None),
        };
        // The same reading as a request's, so nothing is allowed that could not be asked for.
        let component = Component::parse(platform, version, tag).ok()?;
        let whole = platform == Platform::Ios && !version.contains('.');
        let exact = component.version();
        Some(Self {
            numbers: numbers(if whole { version } else { &exact }),
            tag: tag.and(component.tag()),
        })
    }

    fn covers(&self, component: &Component) -> bool {
        let asked = numbers(&component.version());
        let version = self
            .numbers
            .iter()
            .zip(asked)
            .all(|(entry, asked)| entry.is_none() || *entry == asked);
        version && self.tag.is_none_or(|tag| component.tag() == Some(tag))
    }
}

impl fmt::Display for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, number) in self.numbers.iter().flatten().enumerate() {
            write!(f, "{}{number}", if index == 0 { "" } else { "." })?;
        }
        self.tag
            .map_or(Ok(()), |tag| write!(f, ":{}", tag.as_str()))
    }
}

impl Allowed {
    pub fn parse(platform: Platform, text: &str, label: &str) -> Result<Self, String> {
        match text {
            "any" => return Ok(Self::Any),
            "none" => return Ok(Self::None),
            _ => {}
        }
        let mut entries = [None; ENTRIES];
        let mut words = text.split(',').map(str::trim);
        for (slot, word) in entries.iter_mut().zip(words.by_ref()) {
            *slot = Some(Entry::parse(platform, word).ok_or_else(|| {
                let example = match platform {
                    Platform::Ios => "versions such as 18,26.0",
                    Platform::Android => "API levels such as 34,35:google_apis",
                };
                format!("{label} expects any, none or a list of {example}")
            })?);
        }
        if words.next().is_some() {
            return Err(format!("{label} takes at most {ENTRIES} entries"));
        }
        Ok(Self::Only(entries))
    }

    pub fn allows(&self, component: &Component) -> bool {
        match self {
            Self::Any => true,
            Self::None => false,
            Self::Only(entries) => entries.iter().flatten().any(|e| e.covers(component)),
        }
    }
}

/// As the setting takes it.
impl fmt::Display for Allowed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Any => write!(f, "any"),
            Self::None => write!(f, "none"),
            Self::Only(entries) => {
                let entries: Vec<String> =
                    entries.iter().flatten().map(ToString::to_string).collect();
                write!(f, "{}", entries.join(","))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_allows_whole_versions_and_single_ones() {
        let list = |platform, text| Allowed::parse(platform, text, "it").unwrap();
        let ios = |version| Component::parse(Platform::Ios, version, None).unwrap();
        let allowed = list(Platform::Ios, "18, 26.0,17.5.1");
        for version in ["18", "18.3.1", "26", "26.0.1", "17.5.1"] {
            assert!(allowed.allows(&ios(version)), "{version}");
        }
        for version in ["17.5", "26.1", "8.1"] {
            assert!(!allowed.allows(&ios(version)), "{version}");
        }
        assert_eq!(allowed.to_string(), "18,26.0,17.5.1");
        let android = |level, tag| Component::parse(Platform::Android, level, Some(tag)).unwrap();
        let allowed = list(Platform::Android, "34,35:google_apis");
        assert!(allowed.allows(&android("34", "default")));
        assert!(allowed.allows(&android("35", "google_apis")));
        assert!(!allowed.allows(&android("35", "google_apis_playstore")));
        assert_eq!(allowed.to_string(), "34,35:google_apis");
        assert!(list(Platform::Ios, "any").allows(&ios("26")));
        assert!(!list(Platform::Ios, "none").allows(&ios("26")));
    }

    #[test]
    fn anything_else_is_refused_with_a_sentence() {
        for text in ["", "18,", "../18", "18;x", "18:google_apis", "any,18", "*"] {
            let said = Allowed::parse(Platform::Ios, text, "--component-ios").unwrap_err();
            assert!(said.starts_with("--component-ios expects any"), "{said}");
        }
        assert!(Allowed::parse(Platform::Android, "35:other", "it").is_err());
        let many = vec!["18"; 17].join(",");
        assert!(
            Allowed::parse(Platform::Ios, &many, "it")
                .unwrap_err()
                .contains("at most 16")
        );
    }
}

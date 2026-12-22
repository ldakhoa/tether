use std::fmt;

use serde::{Deserialize, Serialize};

/// A released version, `x.y.z`. Nothing else is one: no range, tag, prerelease or address, so
/// text that parsed is safe as a word for a package manager.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Version([u32; 3]);

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let mut numbers = [0; 3];
        let mut parts = text.split('.');
        for number in &mut numbers {
            let part = parts.next()?;
            let digits = (1..=6).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit());
            if !digits || (part.len() > 1 && part.starts_with('0')) {
                return None;
            }
            *number = part.parse().ok()?;
        }
        parts.next().is_none().then_some(Self(numbers))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, patch] = self.0;
        write!(formatter, "{major}.{minor}.{patch}")
    }
}

impl TryFrom<String> for Version {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text).ok_or("a version looks like 1.2.3")
    }
}

impl From<Version> for String {
    fn from(version: Version) -> Self {
        version.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_three_plain_numbers_are_a_version() {
        for text in ["0.0.0", "0.7.0", "1.20.300", "999999.0.1"] {
            assert_eq!(Version::parse(text).unwrap().to_string(), text);
        }
        for text in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "v1.2.3",
            "1.2.3-beta",
            "1.2.3+x",
            "01.2.3",
            "1.2.03",
            "1.2.1000000",
            " 1.2.3",
            "1.2.3 ",
            "1.2.3\n",
            "1..3",
            "^1.2.3",
            "latest",
            "--registry=https://example.com",
            "1.2.3 --registry",
            "1.2.3;id",
            "$(id).1.2",
            "../1.2.3",
            "https://example.com/1.2.3",
            "１.2.3",
        ] {
            assert_eq!(Version::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn versions_compare_as_numbers_and_travel_as_text() {
        let version = |text| Version::parse(text).unwrap();
        assert!(version("0.10.0") > version("0.9.9"));
        let json = serde_json::to_string(&version("0.7.1")).unwrap();
        assert_eq!(json, "\"0.7.1\"");
        assert_eq!(
            serde_json::from_str::<Version>(&json).unwrap(),
            version("0.7.1")
        );
        assert!(serde_json::from_str::<Version>("\"latest\"").is_err());
        assert!(serde_json::from_str::<Version>("[0,7,1]").is_err());
    }
}

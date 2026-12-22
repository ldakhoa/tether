use serde::{Deserialize, Serialize};
use serde_json::Value;

const FEATURES: &[&str] = &[
    "push",
    "storekit",
    "app-store",
    "universal-links",
    "spotlight",
    "siri",
    "icloud",
    "keychain-sync",
    "contacts",
    "calendar",
    "reminders",
    "mail",
    "photos",
    "health",
    "homekit",
    "imessage",
    "widgets",
    "wallet",
    "maps",
    "weather",
    "news",
    "game-center",
    "find-my",
    "screen-time",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ServiceTier {
    name: String,
    keep: Vec<String>,
}

impl ServiceTier {
    pub fn new(name: &str, mut keep: Vec<String>) -> Result<Self, &'static str> {
        if !matches!(name, "stock" | "lean" | "slim") {
            return Err("--service-tier needs stock, lean or slim");
        }
        if name == "stock" && !keep.is_empty() {
            return Err("--keep requires --service-tier lean or slim");
        }
        if keep.len() > FEATURES.len() || keep.iter().any(|key| !FEATURES.contains(&key.as_str())) {
            return Err("--keep needs comma-separated feature names such as push,photos");
        }
        keep.sort_unstable();
        if keep.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err("list each --keep feature only once");
        }
        Ok(Self {
            name: name.into(),
            keep,
        })
    }

    pub fn parse(value: &Value) -> Result<Self, &'static str> {
        if !value.is_object() {
            return Err("expected serviceTier with name and keep");
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            name: String,
            keep: Vec<String>,
        }
        let fields =
            Fields::deserialize(value).map_err(|_| "expected serviceTier with name and keep")?;
        Self::new(&fields.name, fields.keep)
    }

    /// Reads a list of feature names separated by commas, as `--keep` takes it.
    pub fn parse_keep(text: &str, option: &str) -> Result<Vec<String>, String> {
        let mut keep: Vec<String> = Vec::new();
        for name in text.split(',').map(str::trim) {
            if !FEATURES.contains(&name) {
                return Err(format!(
                    "{option} expects feature names separated by commas, such as push,photos: {}",
                    FEATURES.join(", ")
                ));
            }
            if keep.iter().any(|other| other == name) {
                return Err(format!("{option} names {name} twice"));
            }
            keep.push(name.to_owned());
        }
        Ok(keep)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn supported(platform: &str, version: &str) -> bool {
        if !matches!(platform, "iOS" | "iPadOS") {
            return false;
        }
        let mut parts = version.split('.');
        let number = |part: &str| {
            part.bytes()
                .all(|byte| byte.is_ascii_digit())
                .then(|| part.parse::<u64>().ok())
                .flatten()
        };
        let (Some(major), Some(minor)) =
            (parts.next().and_then(number), parts.next().and_then(number))
        else {
            return false;
        };
        (major, minor) >= (18, 5)
            && parts.next().is_none_or(|patch| number(patch).is_some())
            && parts.next().is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_supported_phone_and_tablet_versions() {
        for version in ["18.5", "18.6.3", "18.10", "26.0"] {
            assert!(ServiceTier::supported("iOS", version));
            assert!(ServiceTier::supported("iPadOS", version));
        }
        for version in [
            "18.4.9",
            "",
            "19",
            "19.",
            "19..2",
            "18.5.1.1",
            "18.+6",
            "18.5 beta",
        ] {
            assert!(!ServiceTier::supported("iOS", version));
        }
        for platform in ["android", "visionOS", "tvOS", "watchOS", ""] {
            assert!(!ServiceTier::supported(platform, "26.3"));
        }
    }

    #[test]
    fn wire_profile_is_canonical_and_closed() {
        for feature in FEATURES {
            assert!(ServiceTier::new("slim", vec![feature.to_string()]).is_ok());
        }
        let profile = ServiceTier::parse(&json!({"name":"lean","keep":["push","mail"]})).unwrap();
        assert_eq!(
            json!(profile),
            json!({"name":"lean","keep":["mail","push"]})
        );
        for invalid in [
            json!(null),
            json!({"name":"slim"}),
            json!({"name":"stock","keep":["news"]}),
            json!({"name":"slim","keep":["contacts","contacts"]}),
            json!({"name":"lean","keep":42}),
            json!({"name":"lean","keep":[],"force":true}),
            json!({"name":"slim","keep":["com.apple.triald"]}),
            json!({"name":"other","keep":[]}),
            json!(["lean", []]),
        ] {
            assert!(ServiceTier::parse(&invalid).is_err(), "{invalid}");
        }
    }
}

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
    /// Features turned off beside the ones the tier turns off anyway. Left out when there are
    /// none, because a Mac from before [`crate::protocol::FEATURE_SERVICE_EXCEPT`] refuses it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    except: Vec<String>,
}

/// Sorted, known and each once.
fn features(mut names: Vec<String>) -> Result<Vec<String>, bool> {
    if names.len() > FEATURES.len() || names.iter().any(|key| !FEATURES.contains(&key.as_str())) {
        return Err(false);
    }
    names.sort_unstable();
    if names.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(true);
    }
    Ok(names)
}

impl ServiceTier {
    pub fn new(name: &str, keep: Vec<String>) -> Result<Self, &'static str> {
        if !matches!(name, "stock" | "lean" | "slim") {
            return Err("--service-tier needs stock, lean or slim");
        }
        if name == "stock" && !keep.is_empty() {
            return Err("--keep requires --service-tier lean or slim");
        }
        let keep = features(keep).map_err(|twice| match twice {
            true => "list each --keep feature only once",
            false => "--keep needs comma-separated feature names such as push,photos",
        })?;
        Ok(Self {
            name: name.into(),
            keep,
            except: Vec::new(),
        })
    }

    /// The tier with `except` turned off as well.
    pub fn without(name: &str, except: Vec<String>) -> Result<Self, &'static str> {
        let mut tier = Self::new(name, Vec::new())?;
        if name == "stock" && !except.is_empty() {
            return Err("--except requires --service-tier lean or slim");
        }
        tier.except = features(except).map_err(|twice| match twice {
            true => "list each --except feature only once",
            false => "--except needs comma-separated feature names such as push,photos",
        })?;
        Ok(tier)
    }

    /// What a caller asks a hub for: a name with `keep`, with `except`, or alone.
    pub fn asked(value: &Value) -> Result<Self, &'static str> {
        const SHAPE: &str =
            "serviceTier needs a name (stock, lean or slim) and at most one of keep and except.";
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            name: String,
            keep: Option<Vec<String>>,
            except: Option<Vec<String>>,
        }
        if !value.is_object() {
            return Err(SHAPE);
        }
        let fields = Fields::deserialize(value).map_err(|_| SHAPE)?;
        match (fields.keep, fields.except) {
            (Some(_), Some(_)) => Err(SHAPE),
            (keep, None) => Self::new(&fields.name, keep.unwrap_or_default()),
            (None, Some(except)) => Self::without(&fields.name, except),
        }
        .map_err(|_| SHAPE)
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
            #[serde(default)]
            except: Vec<String>,
        }
        let fields =
            Fields::deserialize(value).map_err(|_| "expected serviceTier with name and keep")?;
        match (fields.keep.is_empty(), fields.except.is_empty()) {
            (_, true) => Self::new(&fields.name, fields.keep),
            (true, false) => Self::without(&fields.name, fields.except),
            (false, false) => Err("serviceTier takes keep or except, not both"),
        }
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

    /// Whether only a Mac that lists [`crate::protocol::FEATURE_SERVICE_EXCEPT`] takes it.
    pub fn has_except(&self) -> bool {
        !self.except.is_empty()
    }

    /// Whether it asks for the tier as it is, without `keep` or `except`.
    pub fn is_plain(&self) -> bool {
        self.keep.is_empty() && self.except.is_empty()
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
        let less = json!({"name":"lean","keep":[],"except":["mail","photos"]});
        assert_eq!(json!(ServiceTier::parse(&less).unwrap()), less);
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
            json!({"name":"lean","keep":["push"],"except":["photos"]}),
            json!({"name":"stock","keep":[],"except":["photos"]}),
        ] {
            assert!(ServiceTier::parse(&invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn a_caller_names_a_tier_alone_or_with_one_list() {
        let asked = |value| ServiceTier::asked(&value).map(|tier| json!(tier));
        assert_eq!(
            asked(json!({"name":"lean"})),
            Ok(json!({"name":"lean","keep":[]}))
        );
        assert_eq!(
            asked(json!({"name":"slim","except":["push","mail"]})),
            Ok(json!({"name":"slim","keep":[],"except":["mail","push"]}))
        );
        for bad in [
            json!("lean"),
            json!(["lean", null, null]),
            json!({"keep":["push"]}),
            json!({"name":"lean","keep":[],"except":[]}),
            json!({"name":"stock","except":["push"]}),
            json!({"name":"lean","except":["unknown"]}),
            json!({"name":"lean","except":["push","push"]}),
            json!({"name":"lean","extra":1}),
        ] {
            assert!(asked(bad.clone()).is_err(), "{bad}");
        }
    }
}

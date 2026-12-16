//! Selection constraints shared by the hub and clients that may talk to older hubs.
//! These narrow a discovery snapshot. A match never authorizes a device action.
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The six policy and protocol flags come only from the authenticated host
/// handshake. Device rows cannot opt into a dedicated pool or elevated access.
pub const HOST_CAPABILITIES: &[(&str, &str)] = &[
    ("agents_only", "agents_only"),
    ("single_use", "single_use"),
    ("manages_devices", "manage_devices"),
    ("ends_sessions", "end_session"),
    ("transfers_sessions", "transfer_session"),
    ("disconnect_grace", "disconnect_grace"),
];

/// Report only features the provider knows before claiming this exact device.
/// This describes support, never permission or the success of a future call.
pub const DEVICE_CAPABILITIES: &[&str] = &[
    "display",
    "touch",
    "keyboard",
    "hardware_buttons",
    "ui_tree",
    "apps",
    "open_url",
    "multi_touch",
    "system_actions",
    "app_data",
    "diagnostic_reports",
    "logs",
    "rotation",
    "settings",
    "location",
    "foldable",
    "digital_crown",
    "action_button",
    "emulator_events",
];

/// A stable, bounded set even when a newer adapter announces unknown values.
/// Neither unrecognized strings nor host flags reach the inventory.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Vec<String>")]
pub struct DeviceCapabilities(BTreeSet<String>);

impl From<Vec<String>> for DeviceCapabilities {
    fn from(names: Vec<String>) -> Self {
        Self(
            names
                .into_iter()
                .filter(|name| DEVICE_CAPABILITIES.contains(&name.as_str()))
                .collect(),
        )
    }
}

impl DeviceCapabilities {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn contains(&self, name: &str) -> bool {
        self.0.contains(name)
    }
}

type Version = [u32; 3];

fn version(text: &str) -> Option<Version> {
    let mut numbers = [0; 3];
    for (i, part) in text.split('.').enumerate() {
        if !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *numbers.get_mut(i)? = part.parse().ok()?;
    }
    Some(numbers)
}

#[derive(Default)]
pub struct DeviceFilter {
    platform: Option<String>,
    kind: Option<String>,
    model: Option<String>,
    min: Option<Version>,
    max: Option<Version>,
    capabilities: Vec<String>,
}

impl DeviceFilter {
    pub fn parse(fields: &Map<String, Value>) -> Result<Self, &'static str> {
        let mut filter = Self::default();
        for (key, value) in fields {
            let text = value.as_str().ok_or("Device filters must be strings.")?;
            if text.is_empty()
                || text.len() > 512
                || text.trim() != text
                || text.chars().any(char::is_control)
            {
                return Err("Invalid device filter value.");
            }
            match key.as_str() {
                "platform" if matches!(text, "ios" | "android") => {
                    filter.platform = Some(text.to_owned())
                }
                "kind" if matches!(text, "simulator" | "emulator") => {
                    filter.kind = Some(text.to_owned())
                }
                "model" => filter.model = Some(text.to_owned()),
                "minOs" => filter.min = Some(version(text).ok_or("Invalid minimum OS version.")?),
                "maxOs" => filter.max = Some(version(text).ok_or("Invalid maximum OS version.")?),
                "capabilities" => {
                    for name in text.split(',') {
                        if !(DEVICE_CAPABILITIES.contains(&name)
                            || HOST_CAPABILITIES.iter().any(|&(_, known)| known == name))
                            || filter.capabilities.iter().any(|value| value == name)
                        {
                            return Err("Unknown or repeated device capability.");
                        }
                        filter.capabilities.push(name.to_owned());
                    }
                }
                _ => return Err("Invalid device filter."),
            }
        }
        if matches!((filter.min, filter.max), (Some(low), Some(high)) if low > high) {
            return Err("Minimum OS version exceeds maximum.");
        }
        Ok(filter)
    }

    pub fn requires_worker_revision(&self) -> bool {
        self.capabilities
            .iter()
            .any(|c| matches!(c.as_str(), "agents_only" | "single_use"))
    }

    pub fn requires_revision(&self) -> bool {
        self.requires_worker_revision()
            || self
                .capabilities
                .iter()
                .any(|name| DEVICE_CAPABILITIES.contains(&name.as_str()))
    }

    pub fn matches(&self, item: &Value) -> bool {
        if self.requires_revision() && item["revision"].as_str().is_none_or(str::is_empty) {
            return false;
        }
        self.matches_metadata(
            item["platform"].as_str(),
            item["kind"].as_str(),
            item["model"].as_str(),
            item["osVersion"].as_str(),
            item["capabilities"].as_array().map_or(&[], Vec::as_slice),
        )
    }

    pub fn matches_metadata(
        &self,
        platform: Option<&str>,
        kind: Option<&str>,
        model: Option<&str>,
        os: Option<&str>,
        capabilities: &[Value],
    ) -> bool {
        if let Some(required) = self.platform.as_deref() {
            let family = match platform {
                Some("iOS" | "iPadOS") => "ios",
                Some("Android" | "android") => "android",
                _ => return false,
            };
            if family != required {
                return false;
            }
        }
        if self
            .kind
            .as_deref()
            .is_some_and(|required| kind != Some(required))
            || self
                .model
                .as_deref()
                .is_some_and(|required| model != Some(required))
        {
            return false;
        }
        if self.min.is_some() || self.max.is_some() {
            let Some(os) = os.and_then(version) else {
                return false;
            };
            if self.min.is_some_and(|low| os < low) || self.max.is_some_and(|high| os > high) {
                return false;
            }
        }
        self.capabilities
            .iter()
            .all(|required| capabilities.iter().any(|name| name == required.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn inventory_capabilities_are_canonical_and_cannot_set_mac_policy() {
        let raw = json!([
            "foldable",
            "logs",
            "logs",
            "single_use",
            "x-private",
            "LOGS"
        ]);
        let known: DeviceCapabilities = serde_json::from_value(raw).unwrap();
        assert!(known.contains("logs"));
        assert!(!known.contains("single_use"));
        assert_eq!(
            serde_json::to_value(known).unwrap(),
            json!(["foldable", "logs"])
        );
        assert!(serde_json::from_value::<DeviceCapabilities>(json!(["apps", 7])).is_err());
        let all = DEVICE_CAPABILITIES.join(",");
        let filter =
            DeviceFilter::parse(json!({"capabilities": all}).as_object().unwrap()).unwrap();
        let mut item = json!({"capabilities":DEVICE_CAPABILITIES});
        assert!(!filter.matches(&item));
        item["revision"] = json!("current");
        assert!(filter.matches(&item));
        for &name in DEVICE_CAPABILITIES {
            let remaining: Vec<_> = DEVICE_CAPABILITIES
                .iter()
                .copied()
                .filter(|&c| c != name)
                .collect();
            item["capabilities"] = json!(remaining);
            assert!(!filter.matches(&item), "missing {name}");
        }
        for (field, known) in HOST_CAPABILITIES {
            assert!(!DEVICE_CAPABILITIES.contains(field));
            assert!(!DEVICE_CAPABILITIES.contains(known));
        }
        for bad in ["apps,apps", "logs,private", "Touch", "touch, logs"] {
            assert!(
                DeviceFilter::parse(json!({"capabilities": bad}).as_object().unwrap()).is_err()
            );
        }
    }

    #[test]
    fn worker_filters_require_a_current_host_and_all_requested_features() {
        let fields = json!({"capabilities":"agents_only,single_use"});
        let filter = DeviceFilter::parse(fields.as_object().unwrap()).unwrap();
        let mut item = json!({"capabilities":["agents_only","single_use"]});
        assert!(!filter.matches(&item));
        item["revision"] = json!("R".repeat(43));
        assert!(filter.matches(&item));
        item["capabilities"] = json!(["agents_only"]);
        assert!(!filter.matches(&item));
        item["capabilities"] = json!([]);
        assert!(!filter.matches(&item));
    }

    #[test]
    fn requirements_intersect_and_missing_information_never_matches() {
        let fields = json!({"platform":"ios","kind":"simulator","model":"Tablet","minOs":"18.9",
            "maxOs":"18.10.0","capabilities":"end_session,transfer_session"});
        let filter = DeviceFilter::parse(fields.as_object().unwrap()).unwrap();
        let item = json!({"platform":"iPadOS","kind":"simulator","model":"Tablet","osVersion":"18.10",
            "capabilities":["transfer_session","end_session","other"]});
        assert!(filter.matches(&item));
        for key in item.as_object().unwrap().keys() {
            let mut missing = item.clone();
            missing.as_object_mut().unwrap().remove(key);
            assert!(!filter.matches(&missing));
        }
        let mut changed = item.clone();
        changed["capabilities"] = json!(["end_session"]);
        assert!(!filter.matches(&changed));
        for os in ["18.8.99", "18.10.1", "18.9 beta", "18..9", "18.10.0.0"] {
            let mut changed = item.clone();
            changed["osVersion"] = json!(os);
            assert!(!filter.matches(&changed));
        }
    }

    #[test]
    fn malformed_constraints_fail_closed() {
        for invalid in [
            json!({"minOs":"19","maxOs":"18.9"}),
            json!({"minOs":"+12"}),
            json!({"maxOs":"4294967296"}),
            json!({"model":" "}),
            json!({"model":"A\nB"}),
            json!({"platform":"windows"}),
            json!({"kind":"physical"}),
            json!({"minOS":"12"}),
            json!({"capabilities":"end_session,end_session"}),
            json!({"capabilities":"unknown"}),
            json!({"capabilities":true}),
        ] {
            assert!(DeviceFilter::parse(invalid.as_object().unwrap()).is_err());
        }
    }
}

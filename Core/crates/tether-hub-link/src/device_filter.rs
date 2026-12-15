//! Selection constraints shared by the hub and clients that may talk to older hubs.
//! These narrow a discovery snapshot. A match never authorizes a device action.
use serde_json::{Map, Value};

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
                        if !matches!(
                            name,
                            "agents_only"
                                | "single_use"
                                | "manage_devices"
                                | "end_session"
                                | "transfer_session"
                                | "disconnect_grace"
                        ) || filter.capabilities.iter().any(|value| value == name)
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

    pub fn matches(&self, item: &Value) -> bool {
        if self.requires_worker_revision() && item["revision"].as_str().is_none_or(str::is_empty) {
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

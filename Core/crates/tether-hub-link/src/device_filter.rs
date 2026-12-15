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
pub struct DeviceFilter<'a> {
    platform: Option<&'a str>,
    kind: Option<&'a str>,
    model: Option<&'a str>,
    min: Option<Version>,
    max: Option<Version>,
    capabilities: Vec<&'a str>,
}

impl<'a> DeviceFilter<'a> {
    pub fn parse(fields: &'a Map<String, Value>) -> Result<Self, &'static str> {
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
                "platform" if matches!(text, "ios" | "android") => filter.platform = Some(text),
                "kind" if matches!(text, "simulator" | "emulator") => filter.kind = Some(text),
                "model" => filter.model = Some(text),
                "minOs" => filter.min = Some(version(text).ok_or("Invalid minimum OS version.")?),
                "maxOs" => filter.max = Some(version(text).ok_or("Invalid maximum OS version.")?),
                "capabilities" => {
                    for name in text.split(',') {
                        if !matches!(
                            name,
                            "manage_devices"
                                | "end_session"
                                | "transfer_session"
                                | "disconnect_grace"
                        ) || filter.capabilities.contains(&name)
                        {
                            return Err("Unknown or repeated device capability.");
                        }
                        filter.capabilities.push(name);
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

    pub fn matches(&self, item: &Value) -> bool {
        if let Some(platform) = self.platform {
            let family = match item["platform"].as_str() {
                Some("iOS" | "iPadOS") => "ios",
                Some("Android" | "android") => "android",
                _ => return false,
            };
            if family != platform {
                return false;
            }
        }
        if self.kind.is_some_and(|kind| item["kind"] != kind)
            || self.model.is_some_and(|model| item["model"] != model)
        {
            return false;
        }
        if self.min.is_some() || self.max.is_some() {
            let Some(os) = item["osVersion"].as_str().and_then(version) else {
                return false;
            };
            if self.min.is_some_and(|low| os < low) || self.max.is_some_and(|high| os > high) {
                return false;
            }
        }
        self.capabilities.iter().all(|&required| {
            item["capabilities"]
                .as_array()
                .is_some_and(|reported| reported.iter().any(|name| name == required))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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

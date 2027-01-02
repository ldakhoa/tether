//! A selector suggestion may only replace the target of a failed touch.
//! Keep the same rules in the hub and the offline copy checker.

use serde::de::{Error, MapAccess, Visitor};
use serde_json::Value;

/// Read the selector before repeated fields can overwrite each other.
/// Compare decoded keys so a JSON escape cannot hide a second spelling.
/// A pair of numbers is the only compound value allowed in a selector.
pub fn deserialize_value<'de, D: serde::Deserializer<'de>>(reader: D) -> Result<Value, D::Error> {
    struct Selector;
    impl<'de> Visitor<'de> for Selector {
        type Value = Value;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a selector object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
            let mut fields = serde_json::Map::new();
            while let Some(key) = map.next_key::<String>()? {
                if fields.contains_key(&key) {
                    return Err(A::Error::custom("duplicate selector field"));
                }
                fields.insert(key, map.next_value()?);
            }
            Ok(Value::Object(fields))
        }
    }
    reader.deserialize_map(Selector)
}

/// The action reported by the runner for each supported YAML spelling.
pub fn touch(name: &str) -> Option<&'static str> {
    match name {
        "tap" | "tapOn" => Some("tap"),
        "double_tap" | "doubleTapOn" => Some("double_tap"),
        "long_press" | "longPressOn" => Some("long_press"),
        "pinch" => Some("pinch"),
        _ => None,
    }
}

/// A name as a flow can hold it: short, visible and without a variable.
pub fn plain(text: &str) -> bool {
    !text.trim().is_empty()
        && text.len() <= 128
        && !text.chars().any(char::is_control)
        && !text.contains("${")
        && !text.contains(['\u{2028}', '\u{2029}', '\u{fffe}', '\u{ffff}'])
}

/// The hub can check the pointer and value. Only the reader with the file
/// can confirm the original spelling, wait and position.
pub fn valid(action: &str, index: usize, path: &str, value: &Value, versioned: bool) -> bool {
    let Some(tail) = path.strip_prefix(&format!("/steps/{index}/")) else {
        return false;
    };
    let (name, nested) = match tail.split_once('/') {
        Some((name, field @ ("target" | "on"))) => (name, Some(field)),
        None if action != "pinch" => (tail, None),
        _ => return false,
    };
    let Some(fields) = value.as_object() else {
        return false;
    };
    if touch(name) != Some(action)
        || (fields.contains_key("timeout") && fields.contains_key("within"))
        || (!versioned
            && (name != action
                || nested == Some("on")
                || fields.contains_key("at")
                || fields.contains_key("timeout")))
    {
        return false;
    }
    matches!(
        (
            fields.contains_key("id"),
            fields.contains_key("label"),
            fields.get("exact")
        ),
        (true, false, None) | (false, true, Some(Value::Bool(true)))
    ) && fields.iter().all(|(key, field)| match key.as_str() {
        "id" | "label" | "role" => field.as_str().is_some_and(plain),
        "exact" => true,
        "within" | "timeout" => field
            .as_f64()
            .is_some_and(|seconds| (1.0..=600_000.0).contains(&(seconds * 1000.0).round())),
        "at" => {
            action != "pinch"
                && field.as_array().is_some_and(|point| {
                    point.len() == 2
                        && point
                            .iter()
                            .all(|axis| axis.as_f64().is_some_and(|n| (0.0..=1.0).contains(&n)))
                })
        }
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn aliases_and_additional_touch_options_require_a_revision() {
        let selector = json!({"id":"save","within":2});
        assert!(valid("tap", 1, "/steps/1/tap", &selector, false));
        assert!(valid("pinch", 1, "/steps/1/pinch/target", &selector, false));
        for (action, tail, value) in [
            ("tap", "tapOn", selector.clone()),
            ("double_tap", "doubleTapOn/target", selector.clone()),
            ("long_press", "longPressOn", selector.clone()),
            ("pinch", "pinch/on", selector),
            ("tap", "tap", json!({"id":"save","at":[0,1]})),
            (
                "long_press",
                "long_press/target",
                json!({"id":"save","timeout":2}),
            ),
        ] {
            let path = format!("/steps/1/{tail}");
            assert!(valid(action, 1, &path, &value, true), "{path}");
            assert!(!valid(action, 1, &path, &value, false), "{path}");
        }
    }
}

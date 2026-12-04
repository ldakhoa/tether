//! An app's saved preferences (`UserDefaults`), for reading and changing while the app is
//! installed on a device.
//!
//! Mirrors `TetherCore`'s `UserDefaultsEditing.swift`. A preference value keeps the type a
//! property list gives it, and crosses the boundary and the tool interface as JSON in which two
//! kinds are tagged objects, because JSON has neither: a date is `{"$date": "2024-05-06T07:08:09Z"}`
//! and data is `{"$data": "<base64>"}`. A whole number is an integer and a number with a fraction
//! is a real, so `2` and `2.0` are different values. The Swift side checks the dates and the
//! base64; this side checks the shape, so a mistake is one sentence before the device is asked.

use serde_json::{Map, Value, json};

/// The key that marks a date in JSON.
pub const DATE_TAG: &str = "$date";
/// The key that marks data in JSON.
pub const DATA_TAG: &str = "$data";

/// Where a set of preferences lives for an app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DomainKind {
    /// The app's own preferences, named by its bundle identifier.
    App,
    /// Preferences shared with the app's extensions and the developer's other apps, named by an
    /// app group identifier.
    AppGroup,
}

impl DomainKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::AppGroup => "app-group",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "app" => Some(Self::App),
            "app-group" => Some(Self::AppGroup),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultsDomain {
    /// The bundle identifier or the app group identifier.
    pub name: String,
    pub kind: DomainKind,
}

/// Everything saved in one domain.
#[derive(Debug, Clone, PartialEq)]
pub struct DomainContents {
    pub domain: DefaultsDomain,
    /// Key to value, in JSON as described in the module notes. Sorted by key.
    pub entries: Map<String, Value>,
}

impl DomainContents {
    /// The same contents with only `key`, or with nothing when the domain does not have it.
    pub fn only(&self, key: &str) -> Self {
        let mut entries = Map::new();
        if let Some(value) = self.entries.get(key) {
            entries.insert(key.to_owned(), value.clone());
        }
        Self {
            domain: self.domain.clone(),
            entries,
        }
    }
}

/// The kinds of value, in the words the tools use.
pub const KIND_NAMES: [&str; 8] = [
    "string",
    "integer",
    "real",
    "bool",
    "date",
    "data",
    "array",
    "dictionary",
];

/// The kind of a value in the JSON described in the module notes.
pub fn kind_of(value: &Value) -> &'static str {
    match value {
        Value::String(_) => "string",
        Value::Bool(_) => "bool",
        Value::Number(number) if number.is_f64() => "real",
        Value::Number(_) => "integer",
        Value::Array(_) => "array",
        Value::Object(map) if is_tag(map, DATE_TAG) => "date",
        Value::Object(map) if is_tag(map, DATA_TAG) => "data",
        Value::Object(_) => "dictionary",
        // Not a preference; `check_value` refuses it.
        Value::Null => "null",
    }
}

fn is_tag(map: &Map<String, Value>, tag: &str) -> bool {
    map.len() == 1 && map.get(tag).is_some_and(Value::is_string)
}

/// Why `value` cannot be saved, or `Ok` when its shape is one a property list holds. Says where in
/// the value the problem is, as a path like `list[2].name`.
pub fn check_value(value: &Value) -> Result<(), String> {
    check_at(value, "")
}

fn check_at(value: &Value, path: &str) -> Result<(), String> {
    let here = || {
        if path.is_empty() {
            "the value".to_owned()
        } else {
            format!("\"{path}\"")
        }
    };
    match value {
        Value::Null => Err(format!(
            "{} is null. A property list cannot hold null: leave the key out, or delete it.",
            here()
        )),
        Value::Number(number) if number.is_u64() && !number.is_i64() => Err(format!(
            "{} is larger than the biggest whole number a preference holds (9223372036854775807).",
            here()
        )),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .try_for_each(|(index, item)| check_at(item, &format!("{path}[{index}]"))),
        Value::Object(map) if map.len() == 1 && map.contains_key(DATE_TAG) => {
            match map[DATE_TAG].as_str() {
                Some(text) if looks_like_date(text) => Ok(()),
                _ => Err(format!(
                    "{} needs an ISO 8601 date such as \"2024-05-06T07:08:09Z\" under \"{DATE_TAG}\".",
                    here()
                )),
            }
        }
        Value::Object(map) if map.len() == 1 && map.contains_key(DATA_TAG) => {
            match map[DATA_TAG].as_str() {
                Some(text) if looks_like_base64(text) => Ok(()),
                _ => Err(format!(
                    "{} needs base64 text under \"{DATA_TAG}\".",
                    here()
                )),
            }
        }
        Value::Object(map) => map.iter().try_for_each(|(key, item)| {
            let child = if path.is_empty() {
                key.clone()
            } else {
                format!("{path}.{key}")
            };
            check_at(item, &child)
        }),
        _ => Ok(()),
    }
}

/// `YYYY-MM-DDThh:mm:ss` and what follows. The device checks the rest.
fn looks_like_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 19
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && (bytes[10] == b'T' || bytes[10] == b' ')
        && bytes[13] == b':'
        && bytes[16] == b':'
}

fn looks_like_base64(text: &str) -> bool {
    text.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=') || c.is_whitespace())
}

/// `value` as the kind the caller says it is, for the cases where JSON is ambiguous: a string
/// becomes a date or data, and a whole number becomes a real. Any other pairing is a sentence.
pub fn coerce(value: Value, kind: &str) -> Result<Value, String> {
    let found = kind_of(&value);
    if found == kind {
        return Ok(value);
    }
    match (kind, value) {
        ("date", Value::String(text)) => Ok(json!({ DATE_TAG: text })),
        ("data", Value::String(text)) => Ok(json!({ DATA_TAG: text })),
        ("real", Value::Number(number)) => number
            .as_f64()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .ok_or_else(|| "that number is not a real".to_owned()),
        ("integer", Value::Number(number)) => match number.as_f64() {
            Some(real) if real.fract() == 0.0 && real.abs() < 9.2e18 => {
                Ok(Value::Number((real as i64).into()))
            }
            _ => Err(format!("{number} is not a whole number")),
        },
        (kind, _) => Err(format!(
            "the value is {} {found}, not {} {kind}",
            article(found),
            article(kind)
        )),
    }
}

fn article(word: &str) -> &'static str {
    if word.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    }
}

/// A value as short text for a sentence: its JSON, cut to `limit` characters.
pub fn brief(value: &Value, limit: usize) -> String {
    let text = value.to_string();
    if text.chars().count() <= limit {
        text
    } else {
        let cut: String = text.chars().take(limit).collect();
        format!("{cut}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_follow_the_json_and_its_two_tags() {
        assert_eq!(kind_of(&json!("a")), "string");
        assert_eq!(kind_of(&json!(2)), "integer");
        assert_eq!(kind_of(&json!(2.0)), "real");
        assert_eq!(kind_of(&json!(true)), "bool");
        assert_eq!(kind_of(&json!([1])), "array");
        assert_eq!(kind_of(&json!({"a": 1})), "dictionary");
        assert_eq!(kind_of(&json!({"$date": "2024-05-06T07:08:09Z"})), "date");
        assert_eq!(kind_of(&json!({"$data": "SGk="})), "data");
        // A tag next to another key is a dictionary like any other.
        assert_eq!(kind_of(&json!({"$date": "x", "other": 1})), "dictionary");
    }

    #[test]
    fn a_whole_real_stays_a_real_through_the_text() {
        let text = json!({"n": 2.0, "m": 2}).to_string();
        assert!(text.contains("\"n\":2.0"));
        let back: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(kind_of(&back["n"]), "real");
        assert_eq!(kind_of(&back["m"]), "integer");
    }

    #[test]
    fn null_is_refused_wherever_it_is() {
        assert!(check_value(&json!(null)).unwrap_err().contains("null"));
        let nested = check_value(&json!({"list": [1, {"name": null}]})).unwrap_err();
        assert!(nested.contains("\"list[1].name\""), "{nested}");
    }

    #[test]
    fn tags_need_the_right_content() {
        assert!(check_value(&json!({"$date": "2024-05-06T07:08:09Z"})).is_ok());
        assert!(check_value(&json!({"$date": "2024-05-06T07:08:09.5+02:00"})).is_ok());
        assert!(check_value(&json!({"$date": "yesterday"})).is_err());
        assert!(check_value(&json!({"$date": 5})).is_err());
        assert!(check_value(&json!({"$data": "SGVsbG8="})).is_ok());
        assert!(check_value(&json!({"$data": "not base64!"})).is_err());
        assert!(check_value(&json!({"when": {"$date": "soon"}})).is_err());
    }

    #[test]
    fn a_number_too_big_for_a_preference_is_refused() {
        assert!(check_value(&json!(9_223_372_036_854_775_807_i64)).is_ok());
        assert!(
            check_value(&json!(18_446_744_073_709_551_615_u64))
                .unwrap_err()
                .contains("larger")
        );
    }

    #[test]
    fn a_kind_turns_an_ambiguous_value_into_the_one_meant() {
        assert_eq!(
            coerce(json!("2024-05-06T07:08:09Z"), "date").unwrap(),
            json!({"$date": "2024-05-06T07:08:09Z"})
        );
        assert_eq!(
            coerce(json!("SGk="), "data").unwrap(),
            json!({"$data": "SGk="})
        );
        assert_eq!(kind_of(&coerce(json!(2), "real").unwrap()), "real");
        assert_eq!(coerce(json!(2.0), "integer").unwrap(), json!(2));
        assert!(coerce(json!(2.5), "integer").unwrap_err().contains("whole"));
        assert!(
            coerce(json!(true), "integer")
                .unwrap_err()
                .contains("a bool, not an integer")
        );
        assert_eq!(coerce(json!("x"), "string").unwrap(), json!("x"));
    }

    #[test]
    fn contents_can_be_cut_down_to_one_key() {
        let mut entries = Map::new();
        entries.insert("a".into(), json!(1));
        entries.insert("b".into(), json!(2));
        let contents = DomainContents {
            domain: DefaultsDomain {
                name: "x".into(),
                kind: DomainKind::App,
            },
            entries,
        };
        assert_eq!(contents.only("b").entries.len(), 1);
        assert!(contents.only("zzz").entries.is_empty());
        assert_eq!(
            DomainKind::from_name("app-group"),
            Some(DomainKind::AppGroup)
        );
        assert_eq!(DomainKind::AppGroup.as_str(), "app-group");
    }

    #[test]
    fn a_long_value_is_cut_for_a_sentence() {
        assert_eq!(brief(&json!("abc"), 10), "\"abc\"");
        assert_eq!(brief(&json!("abcdefghij"), 5), "\"abcd…");
    }
}

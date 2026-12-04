//! An app's preferences as they cross the boundary.
//!
//! A domain's entries travel as one JSON object in text, in the form `tether_core::user_defaults`
//! describes (dates and data as tagged objects), so the Swift side keeps the types of a property
//! list without a record for every kind of value.

use serde_json::{Map, Value};
use tether_core::user_defaults::{DefaultsDomain, DomainContents, DomainKind};

/// `TetherCore.DefaultsDomainContents` as text.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDefaultsDomainContents {
    /// The bundle identifier or the app group identifier.
    pub name: String,
    /// "app" or "app-group".
    pub kind: String,
    /// A JSON object from key to value.
    pub entries_json: String,
}

impl From<&DomainContents> for FfiDefaultsDomainContents {
    fn from(value: &DomainContents) -> Self {
        Self {
            name: value.domain.name.clone(),
            kind: value.domain.kind.as_str().to_owned(),
            entries_json: Value::Object(value.entries.clone()).to_string(),
        }
    }
}

impl TryFrom<FfiDefaultsDomainContents> for DomainContents {
    type Error = String;

    /// Fails with a sentence when the kind is not one the core knows or the entries are not a
    /// JSON object.
    fn try_from(value: FfiDefaultsDomainContents) -> Result<Self, String> {
        let kind = DomainKind::from_name(&value.kind)
            .ok_or_else(|| format!("{} is not a kind of preferences domain", value.kind))?;
        let entries: Map<String, Value> =
            serde_json::from_str(&value.entries_json).map_err(|error| {
                format!(
                    "The preferences of {} are not a JSON object: {error}",
                    value.name
                )
            })?;
        Ok(Self {
            domain: DefaultsDomain {
                name: value.name,
                kind,
            },
            entries,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> DomainContents {
        let Value::Object(entries) = json!({
            "volume": 2.0,
            "launches": 12,
            "when": {"$date": "2024-05-06T07:08:09Z"},
            "blob": {"$data": "SGk="},
            "tags": ["a", {"b": true}],
        }) else {
            unreachable!()
        };
        DomainContents {
            domain: DefaultsDomain {
                name: "group.com.example".into(),
                kind: DomainKind::AppGroup,
            },
            entries,
        }
    }

    #[test]
    fn a_domain_survives_the_crossing_with_its_types() {
        let crossed = FfiDefaultsDomainContents::from(&sample());
        assert_eq!(crossed.kind, "app-group");
        // A whole real stays a real in the text, so Swift reads a real and not an integer.
        assert!(
            crossed.entries_json.contains("\"volume\":2.0"),
            "{}",
            crossed.entries_json
        );
        assert_eq!(DomainContents::try_from(crossed).unwrap(), sample());
    }

    #[test]
    fn a_bad_kind_or_entries_text_is_a_sentence() {
        let good = FfiDefaultsDomainContents::from(&sample());
        let kind = FfiDefaultsDomainContents {
            kind: "elsewhere".into(),
            ..good.clone()
        };
        assert!(
            DomainContents::try_from(kind)
                .unwrap_err()
                .contains("elsewhere")
        );
        let entries = FfiDefaultsDomainContents {
            entries_json: "[1]".into(),
            ..good
        };
        assert!(
            DomainContents::try_from(entries)
                .unwrap_err()
                .contains("not a JSON object")
        );
    }
}

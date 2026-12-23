//! What a caller may tell the hub's admission program about a claim: up to 16 `key=value` pairs.
//!
//! A booking carries them in its JSON. A direct connection has no body, so it carries them as a
//! JSON object in the [`HEADER`] header, escaped to ASCII. A hub answers with the same header:
//! [`USED`] when it has an admission program, [`IGNORED`] when it has none; a hub from before
//! this answers without it.

use serde_json::{Map, Value};
use std::time::Duration;

/// The pairs of a direct connection, and the hub's word on them in its answer.
pub const HEADER: &str = "tether-metadata";
/// `1` on a connection that a flow run opens for itself.
pub const FLOW_HEADER: &str = "tether-flow";
pub const USED: &str = "used";
pub const IGNORED: &str = "ignored";

pub const MAX_PAIRS: usize = 16;
pub const MAX_KEY: usize = 64;
pub const MAX_VALUE: usize = 256;
/// The longest header a hub reads: every pair at its longest, with each character escaped.
pub const MAX_HEADER: usize = 56 * 1024;

/// The longest a hub's admission program can keep a claim: its turn, and the longest time an
/// operator can give it. A client waits this much longer for the answer to a new claim.
pub const LONGEST_DECISION: Duration = Duration::from_secs(90);

/// What a client says when the hub had no use for the pairs.
pub const IGNORED_NOTE: &str = "This hub has no admission program, so it ignored the metadata.";

pub const RULE: &str = "Metadata is at most 16 pairs, with keys of 1 to 64 characters from a-z, 0-9, _, . and -, and values of at most 256 characters.";

pub fn valid_key(key: &str) -> bool {
    (1..=MAX_KEY).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b))
}

pub fn valid_value(value: &str) -> bool {
    value.chars().count() <= MAX_VALUE
}

/// Checks an object of pairs.
pub fn check(value: &Value) -> Result<Map<String, Value>, &'static str> {
    value
        .as_object()
        .filter(|pairs| {
            pairs.len() <= MAX_PAIRS
                && pairs
                    .iter()
                    .all(|(key, value)| valid_key(key) && value.as_str().is_some_and(valid_value))
        })
        .cloned()
        .ok_or(RULE)
}

/// Reads `key=value` options. The first `=` ends the key; a key given twice is refused.
pub fn pairs<'a>(
    options: impl IntoIterator<Item = &'a str>,
) -> Result<Map<String, Value>, &'static str> {
    let mut pairs = Map::new();
    for option in options {
        let (key, value) = option.split_once('=').ok_or("Give --meta as key=value.")?;
        if pairs.insert(key.to_owned(), value.into()).is_some() {
            return Err("Give each --meta key once.");
        }
    }
    check(&Value::Object(pairs))
}

/// The pairs as the text of [`HEADER`].
pub fn header(pairs: &Map<String, Value>) -> String {
    ascii(&Value::Object(pairs.clone()).to_string())
}

/// JSON text with every character a header may not hold written as a JSON escape.
pub(crate) fn ascii(json: &str) -> String {
    let mut text = String::new();
    for c in json.chars() {
        if c.is_ascii() && !c.is_ascii_control() {
            text.push(c);
        } else {
            let mut units = [0; 2];
            for unit in c.encode_utf16(&mut units) {
                text.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    text
}

/// Reads [`HEADER`].
pub fn from_header(text: &[u8]) -> Result<Map<String, Value>, &'static str> {
    if text.len() > MAX_HEADER {
        return Err(RULE);
    }
    check(&serde_json::from_slice(text).map_err(|_| RULE)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_are_bounded_and_survive_the_header() {
        let read = pairs([
            "branch=release/1.2",
            "note=a=b",
            "name=Zoë 🎈\u{7f}",
            "empty=",
        ])
        .unwrap();
        assert_eq!(read["note"], "a=b");
        assert_eq!(read["empty"], "");
        let text = header(&read);
        assert!(text.bytes().all(|b| (b' '..0x7f).contains(&b)), "{text}");
        assert_eq!(from_header(text.as_bytes()).unwrap(), read);

        let many = |n: usize| (0..n).map(|i| format!("k{i}=v")).collect::<Vec<_>>();
        assert!(pairs(many(16).iter().map(String::as_str)).is_ok());
        assert!(pairs(many(17).iter().map(String::as_str)).is_err());
        let long = |key: usize, value: usize| {
            pairs([format!("{}={}", "k".repeat(key), "🎈".repeat(value)).as_str()])
        };
        assert!(long(64, 256).is_ok());
        assert!(long(65, 1).is_err());
        assert!(long(1, 257).is_err());
        for bad in ["novalue", "=x", "Upper=x", "a b=x"] {
            assert!(pairs([bad]).is_err(), "{bad}");
        }
        assert!(pairs(["a=1", "a=2"]).is_err());
        assert!(check(&serde_json::json!({"a": 1})).is_err());
        assert!(check(&serde_json::json!(["a"])).is_err());
        assert!(from_header(b"{").is_err());
    }

    #[test]
    fn the_longest_pairs_fit_the_header() {
        let options: Vec<String> = (0..16)
            .map(|i| format!("{:k<64}={}", i, "🎈".repeat(256)))
            .collect();
        let read = pairs(options.iter().map(String::as_str)).unwrap();
        assert!(header(&read).len() <= MAX_HEADER);
    }
}

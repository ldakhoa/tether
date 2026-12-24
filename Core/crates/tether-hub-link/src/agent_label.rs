//! The name a coding agent or script gives itself, so that two of one person can be told apart.
//!
//! A booking and a direct connection carry it in the [`HEADER`] header, as a JSON string escaped
//! to ASCII. A hub shows it to whoever holds the booking or lease and to administrators. It grants
//! nothing, and a hub from before this ignores the header.

use crate::choice::{MAX_LABEL, valid_label};
use std::sync::{Arc, OnceLock};

pub const HEADER: &str = "tether-agent-label";
/// The longest header a hub reads: every character at its longest escape, and the two quotes.
pub const MAX_HEADER: usize = MAX_LABEL * 12 + 2;
pub const RULE: &str = "An agent label is 1 to 80 printable characters.";

/// A label that may be given after the connection that sends it was made, and then stays. The MCP
/// server learns its client's name only when the client says hello.
pub type AgentLabel = Arc<OnceLock<String>>;

/// `text` as a label that is already known.
pub fn fixed(text: &str) -> Result<AgentLabel, &'static str> {
    if !valid_label(text) {
        return Err(RULE);
    }
    Ok(Arc::new(OnceLock::from(text.to_owned())))
}

/// `name` and `suffix` as one label: what a label may not hold is left out of the name, which is
/// cut so that the suffix always fits.
pub fn with_suffix(name: &str, suffix: &str) -> String {
    let room = MAX_LABEL.saturating_sub(suffix.chars().count() + 1);
    let kept: String = name
        .chars()
        .filter(|c| valid_label(&format!("a{c}a")))
        .take(room)
        .collect();
    let kept = match kept.trim() {
        "" => "agent",
        kept => kept,
    };
    format!("{kept} {suffix}")
}

/// The label as the text of [`HEADER`].
pub fn header(label: &str) -> String {
    crate::metadata::ascii(&serde_json::Value::from(label).to_string())
}

/// The label of a [`HEADER`] header, or nothing when it is no label.
pub fn from_header(bytes: &[u8]) -> Option<String> {
    if bytes.len() > MAX_HEADER {
        return None;
    }
    serde_json::from_slice::<String>(bytes)
        .ok()
        .filter(|label| valid_label(label))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_reads_back_from_its_header_in_any_language() {
        for label in ["codex 3f9a", "agent \"two\"", "Đội kiểm thử 測試 🤖"] {
            let header = header(label);
            assert!(header.is_ascii() && !header.chars().any(char::is_control));
            assert_eq!(from_header(header.as_bytes()).as_deref(), Some(label));
        }
        let longest = "🤖".repeat(MAX_LABEL);
        assert_eq!(header(&longest).len(), MAX_HEADER);
        assert_eq!(from_header(header(&longest).as_bytes()), Some(longest));
    }

    #[test]
    fn what_is_no_label_is_not_taken() {
        let long = header(&"a".repeat(MAX_LABEL + 1));
        for bytes in [
            long.as_bytes(),
            br#""""#.as_slice(),
            br#"" padded ""#,
            br#""two\nlines""#,
            br#""\u202eturned""#,
            br#"{"label":"x"}"#,
            b"bare",
        ] {
            assert_eq!(from_header(bytes), None);
        }
        assert_eq!(from_header(&vec![b' '; MAX_HEADER + 1]), None);
        assert_eq!(fixed("").err(), Some(RULE));
    }

    #[test]
    fn a_client_name_becomes_a_label_that_keeps_its_suffix() {
        assert_eq!(with_suffix("claude-code", "3f9a"), "claude-code 3f9a");
        assert_eq!(with_suffix("  a\nb\u{202e}c ", "3f9a"), "abc 3f9a");
        assert_eq!(with_suffix("\n\t", "3f9a"), "agent 3f9a");
        let cut = with_suffix(&"n".repeat(200), "3f9a");
        assert_eq!(cut.chars().count(), MAX_LABEL);
        assert!(cut.ends_with(" 3f9a") && valid_label(&cut));
    }
}

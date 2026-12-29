//! Lab phones on the hub link: the real iPhones, iPads and Android phones a Mac's operator
//! enrolled for fleet agents (docs/fleet-lab-phones.md).
//!
//! The rules the two sides keep:
//!
//! - A Mac lists [`FEATURE_LAB_DEVICES`] in its hello only with `--lab-devices`, which needs
//!   `--fleet-agent-access` and `--fleet-agents-only`. A hub lists it in its welcome only when it
//!   understands lab rows. Only when both list it does the Mac send them: an older hub never sees
//!   a real phone, and an older Mac never sends one.
//! - A lab row's `id` and `name` are the phone's alias ([`valid_alias`]), its `kind` is
//!   `physical`, and its [`LabSummary`] carries tags and the lab state. The row never holds the
//!   phone's serial, UDID, name or address.
//! - A device-control client gets a lab phone only when its request carries
//!   [`REAL_DEVICES_HEADER`], and then gets only lab phones: real and virtual devices are never
//!   offered in one answer. The hub mints a claim revision for a lab row only when the token's
//!   device pool names the phone or one of its tags.

use serde::{Deserialize, Serialize};

/// The feature a Mac and a hub list when they offer and understand lab phones.
pub const FEATURE_LAB_DEVICES: &str = "lab_devices_v1";

/// The feature of a Mac whose lab phones take builds from the hub's library: it checks what a
/// build is for ([`crate::agent::build::Target`]) and knows
/// [`crate::agent::UNINSTALL_APP`]. Listed only beside [`FEATURE_LAB_DEVICES`]. Without it the hub
/// sends neither to the Mac.
pub const FEATURE_LAB_BUILDS: &str = "lab_builds_v1";

/// The request header a device-control client sends to be offered real devices instead of
/// virtual ones (`tether fleet devices --physical`). Its only accepted value is `1`.
pub const REAL_DEVICES_HEADER: &str = "x-tether-real-devices";

/// What a lab row adds to [`crate::protocol::DeviceSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabSummary {
    /// The operator's tags, which device pools can name as `tag:<tag>`.
    #[serde(default)]
    pub tags: Vec<String>,
    /// `ready`, `held`, `cleaning`, `absent` or `blocked`. A string, so that a hub shows a state
    /// it does not know yet.
    pub state: String,
    /// Why the phone is absent: `unplugged`, `locked`, `untrusted`, `different_phone`,
    /// `unsupported_os`, `developer_mode_off` or `state_unknown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// `phone` or `tablet`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<String>,
}

/// Lab states a hub may grant: only a ready phone.
pub const LAB_READY: &str = "ready";
/// The lab state of a phone that waits for its cleanup.
pub const LAB_CLEANING: &str = "cleaning";
/// Why a lab phone takes no hold while an install of the last one may still go on.
pub const LAB_UNFINISHED: &str = "An operation of the last hold may still be running on this phone. It stays closed until that is over and the phone is cleaned.";

/// Whether `id` has the shape of a lab alias: `lab-ios-` or `lab-android-` and eight lowercase
/// hex digits. A row that claims to be a lab phone under any other ID is dropped.
pub fn valid_alias(id: &str) -> bool {
    let Some(rest) = id
        .strip_prefix("lab-ios-")
        .or_else(|| id.strip_prefix("lab-android-"))
    else {
        return false;
    };
    rest.len() == 8
        && rest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Whether a lab row is well formed: its ID is an alias, its kind is `physical` and its
/// platform is one a lab holds. A ready row must report a supported system, including on a Mac
/// that only checked the version at enrollment. Keep absent and cleanup reports visible.
pub fn valid_row(row: &crate::protocol::DeviceSummary, lab: &LabSummary) -> bool {
    // The hub builds without tether-core. The FFI tests check both sides of this boundary.
    let minimum = match row.platform.as_str() {
        "iOS" | "iPadOS" => 17,
        "android" => 10,
        _ => return false,
    };
    if lab.state == LAB_READY {
        let major = row
            .os_version
            .as_deref()
            .and_then(|version| version.split('.').next())
            .and_then(|major| major.trim().parse::<u32>().ok());
        if major.is_none_or(|major| major < minimum) {
            return false;
        }
    }
    valid_alias(&row.id)
        && row.name == row.id
        && row.kind == "physical"
        && lab.tags.len() <= 16
        && lab.tags.iter().all(|tag| valid_tag(tag))
}

/// A tag as `tether lab enroll --tags` takes it: 1–32 lowercase letters, digits, `-` or `_`.
pub fn valid_tag(tag: &str) -> bool {
    (1..=32).contains(&tag.len())
        && tag.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_alias_shaped_ids_are_lab_phones() {
        assert!(valid_alias("lab-ios-0123abcd"));
        assert!(valid_alias("lab-android-ffffffff"));
        for id in [
            "lab-ios-0123ABCD",
            "lab-ios-0123abc",
            "lab-watch-0123abcd",
            "00000000-0000-0000-0000-00000000A001",
            "lab-ios-0123abcd ",
            "",
        ] {
            assert!(!valid_alias(id), "{id}");
        }
    }

    #[test]
    fn an_older_peer_reads_a_lab_row_and_ignores_the_rest() {
        let summary = LabSummary {
            tags: vec!["ci".into()],
            state: "absent".into(),
            reason: Some("locked".into()),
            form: Some("phone".into()),
        };
        let text = serde_json::to_string(&summary).unwrap();
        let back: LabSummary = serde_json::from_str(&text).unwrap();
        assert_eq!(back, summary);
        let newer: LabSummary = serde_json::from_str(r#"{"state":"ready","battery":80}"#).unwrap();
        assert_eq!(newer.state, "ready");
        assert!(newer.tags.is_empty());
    }
}

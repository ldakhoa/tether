//! Snapshots of an Android emulator: its whole state (memory and disks) saved under a name, which
//! the emulator can be put back into later. Loading one discards the state the emulator was in,
//! and deleting one loses it, so those two erase data; listing and saving do not.
//!
//! The emulator files each snapshot under an id that is also a folder name on this Mac. The Mac
//! side picks a plain id from the name and keeps the name itself beside it, so a name may hold
//! spaces and the other characters [`check_snapshot_name`] allows.

use serde::Serialize;

/// The longest snapshot name, in characters.
pub const MAX_SNAPSHOT_NAME: usize = 64;
/// The emulator's own Quick Boot snapshot, which it saves when it stops and starts from. It is
/// not listed, and nothing may be saved, loaded or deleted under that name.
pub const QUICK_BOOT_SNAPSHOT: &str = "default_boot";

/// Whether the running emulator can load a snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotStatus {
    Compatible,
    /// Saved by another emulator build or setup; it cannot be loaded.
    Incompatible,
    /// The emulator started from it or last loaded it.
    Loaded,
}

impl SnapshotStatus {
    pub fn parse(text: &str) -> Self {
        match text {
            "incompatible" => Self::Incompatible,
            "loaded" => Self::Loaded,
            _ => Self::Compatible,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Compatible => "compatible",
            Self::Incompatible => "incompatible",
            Self::Loaded => "loaded",
        }
    }
}

/// One snapshot of an emulator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EmulatorSnapshot {
    /// The emulator's id, also its folder's name.
    pub id: String,
    /// The name it was saved under; the id when it has no other.
    pub name: String,
    /// When it was saved, in seconds since 1970, when the emulator says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    /// The space it takes on the Mac, in bytes, when the emulator says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    pub status: SnapshotStatus,
}

/// Checks a snapshot name, after trimming it: 1 to [`MAX_SNAPSHOT_NAME`] characters of letters,
/// digits, single spaces and `- _ . , ( ) ' ’ +` (the characters a simulator made from the
/// browser may have), not starting with a dot and not [`QUICK_BOOT_SNAPSHOT`]. The Mac side checks
/// the same rule again. Returns the trimmed name.
pub fn check_snapshot_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("A snapshot needs a name.".into());
    }
    if name.chars().count() > MAX_SNAPSHOT_NAME {
        return Err(format!(
            "A snapshot name can be at most {MAX_SNAPSHOT_NAME} characters long."
        ));
    }
    if name.contains("  ") {
        return Err("A snapshot name cannot have two spaces in a row.".into());
    }
    if name.starts_with('.') {
        return Err("A snapshot name cannot start with a dot.".into());
    }
    if name == QUICK_BOOT_SNAPSHOT {
        return Err(format!(
            "{QUICK_BOOT_SNAPSHOT} is the emulator's own Quick Boot snapshot; choose another name."
        ));
    }
    if let Some(bad) = name.chars().find(|c| {
        !(c.is_alphanumeric()
            || matches!(
                c,
                ' ' | '-' | '_' | '.' | ',' | '(' | ')' | '\'' | '’' | '+'
            ))
    }) {
        let shown = if bad.is_ascii_graphic() {
            format!("\"{bad}\"")
        } else {
            format!("U+{:04X}", bad as u32)
        };
        return Err(format!(
            "A snapshot name can hold letters, digits, spaces and - _ . , ( ) ' + only, not {shown}."
        ));
    }
    Ok(name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_short_plain_and_never_the_quick_boot_snapshot() {
        assert_eq!(check_snapshot_name("  Logged in ").unwrap(), "Logged in");
        assert_eq!(
            check_snapshot_name("Café (2) it’s+ok").unwrap(),
            "Café (2) it’s+ok"
        );
        for bad in [
            "",
            "   ",
            "a  b",
            ".hidden",
            "default_boot",
            "../x",
            "a/b",
            "tab\there",
            "rtl\u{202E}",
        ] {
            assert!(check_snapshot_name(bad).is_err(), "{bad:?}");
        }
        assert!(check_snapshot_name(&"x".repeat(64)).is_ok());
        assert!(check_snapshot_name(&"x".repeat(65)).is_err());
        assert_eq!(
            check_snapshot_name("a/b").unwrap_err(),
            "A snapshot name can hold letters, digits, spaces and - _ . , ( ) ' + only, not \"/\"."
        );
    }
}

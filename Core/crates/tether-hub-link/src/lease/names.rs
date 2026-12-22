//! Names of the entries a lease keeps.
//!
//! An entry's name is flat: no folder, no path. It holds 1 to 128 bytes of letters, digits,
//! spaces and `. _ + @ -`, and does not start with `.` (which would hide it, and is where the
//! store keeps its own work) or `-` (which a command could take for an option).

/// The longest name.
pub const MAX_NAME: usize = 128;

/// Whether `name` is a valid entry name.
pub fn valid(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_NAME
        && !matches!(bytes[0], b'.' | b'-')
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._+@ -".contains(byte))
        // A name of only dots and spaces cannot start with a dot, but "  " still names nothing
        // a person can read.
        && !bytes.iter().all(|byte| *byte == b' ')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_plain_names() {
        for name in [
            "a",
            "photo.jpg",
            "Lakeside 2.app",
            "build_1+arm64@x.apk",
            "a-b",
            &"x".repeat(128),
        ] {
            assert!(valid(name), "{name}");
        }
    }

    #[test]
    fn refuses_names_that_hide_or_climb() {
        for name in [
            "",
            ".hidden",
            "..",
            ".",
            "-rf",
            "a/b",
            "/abs",
            "a\\b",
            "a\0b",
            "a\nb",
            "é",
            " ",
            "a:b",
            "*",
            &"x".repeat(129),
        ] {
            assert!(!valid(name), "{name:?}");
        }
    }
}

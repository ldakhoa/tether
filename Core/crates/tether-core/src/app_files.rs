//! Files inside an app's storage on a device, for `list_app_files`, `read_app_file` and
//! `write_app_file`.
//!
//! Mirrors `TetherCore`'s `AppFiles.swift`. A path is always relative to the app's data container
//! (or to one of its app group containers) and is checked twice: here, by its spelling (no `..`,
//! nothing absolute), and by the backend, which resolves symlinks and refuses a path that leaves
//! the container. Nothing the agent sends can name a file outside the app.

use std::path::{Path, PathBuf};

/// Which of an app's containers a path is in.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AppContainer {
    /// The app's own data container (`Documents`, `Library`, `tmp`).
    Data,
    /// A container shared by the apps of one developer, named by its app group identifier.
    Group(String),
}

impl AppContainer {
    pub fn from_group(group: Option<&str>) -> Self {
        match group {
            Some(group) => Self::Group(group.to_owned()),
            None => Self::Data,
        }
    }

    /// How it reads in a sentence.
    pub fn phrase(&self) -> String {
        match self {
            Self::Data => "the data container".into(),
            Self::Group(group) => format!("the app group container {group}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    File,
    Folder,
    /// A link; its target is not followed.
    Link,
    /// A socket, a device node or anything else that is neither.
    Other,
}

impl FileKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Folder => "folder",
            Self::Link => "link",
            Self::Other => "other",
        }
    }

    pub fn from_name(name: &str) -> Self {
        match name {
            "file" => Self::File,
            "folder" => Self::Folder,
            "link" => Self::Link,
            _ => Self::Other,
        }
    }
}

/// One file or folder in a container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppFileEntry {
    pub name: String,
    pub kind: FileKind,
    /// Bytes; 0 for a folder.
    pub size: u64,
    /// Seconds since 1970; `None` when the device does not say.
    pub modified: Option<i64>,
}

/// The longest path an agent may name.
pub const MAX_PATH_BYTES: usize = 1024;

/// `text` as a path relative to a container: `.` and empty segments are dropped and a trailing
/// `/` is ignored. `""` and `.` are the container itself (an empty result). Refuses `..`, an
/// absolute path, a home-relative one, a NUL and an over-long path, with one sentence.
pub fn normalize_path(text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.len() > MAX_PATH_BYTES {
        return Err(format!("The path is longer than {MAX_PATH_BYTES} bytes."));
    }
    if text.contains('\0') {
        return Err("The path contains a NUL character.".into());
    }
    if text.starts_with('/') || text.starts_with("~/") || text == "~" {
        return Err(format!(
            "\"{text}\" is not inside the app: give a path relative to the container, such as \"Documents/notes.txt\"."
        ));
    }
    let mut parts = Vec::new();
    for part in text.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                return Err(format!(
                    "\"{text}\" goes up out of the folder with \"..\". A path must stay inside the container."
                ));
            }
            part => parts.push(part),
        }
    }
    Ok(parts.join("/"))
}

/// Like [`normalize_path`], for a path that names a file: it cannot be the container itself.
pub fn normalize_file_path(text: &str) -> Result<String, String> {
    let path = normalize_path(text)?;
    if path.is_empty() {
        return Err("Name a file inside the container, such as \"Documents/notes.txt\".".into());
    }
    Ok(path)
}

/// The last component of a normalized path.
pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Whether the first bytes of a file read as text: valid UTF-8 without NUL characters and without
/// many other control characters. `cut` says `bytes` ends mid-file, so a character cut in half at
/// the end is not a fault.
pub fn is_text(bytes: &[u8], cut: bool) -> bool {
    if bytes.is_empty() {
        return true;
    }
    if bytes.contains(&0) {
        return false;
    }
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) if cut && error.error_len().is_none() => {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).expect("valid up to")
        }
        Err(_) => return false,
    };
    let controls = text
        .chars()
        .filter(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t' | '\u{c}'))
        .count();
    controls * 50 <= text.chars().count()
}

/// The image type of a file by its first bytes, as an MCP image content type.
pub fn image_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else {
        None
    }
}

/// `1.2 KB`, `15 bytes`, `3.4 MB`.
pub fn size_text(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let value = bytes as f64;
    if bytes == 1 {
        "1 byte".into()
    } else if bytes < 1024 {
        format!("{bytes} bytes")
    } else if value < KB * KB {
        format!("{:.1} KB", value / KB)
    } else if value < KB * KB * KB {
        format!("{:.1} MB", value / (KB * KB))
    } else {
        format!("{:.1} GB", value / (KB * KB * KB))
    }
}

/// A folder name that is safe on this Mac for something the agent named (a device id, a bundle
/// id, an app group): everything but letters, digits and `. - _ @` becomes `_`, and a name made
/// only of dots is changed so it cannot climb.
pub fn safe_component(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | '@') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned.chars().all(|c| c == '.') {
        "_".into()
    } else {
        cleaned
    }
}

/// Where `path` of `container` goes below a Tether-owned folder, so two containers never mix:
/// the data container's paths as they are, an app group's below `@group-<id>`.
pub fn mirrored_path(base: &Path, container: &AppContainer, path: &str) -> PathBuf {
    let mut result = base.to_path_buf();
    if let AppContainer::Group(group) = container {
        result.push(format!("@group-{}", safe_component(group)));
    }
    for part in path.split('/').filter(|part| !part.is_empty()) {
        result.push(part);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_the_container() {
        assert_eq!(
            normalize_path("Documents/notes.txt").as_deref(),
            Ok("Documents/notes.txt")
        );
        assert_eq!(
            normalize_path("./Documents//a/./b/").as_deref(),
            Ok("Documents/a/b")
        );
        assert_eq!(normalize_path("").as_deref(), Ok(""));
        assert_eq!(normalize_path(".").as_deref(), Ok(""));
        assert_eq!(normalize_path("  Library ").as_deref(), Ok("Library"));
        for bad in [
            "..",
            "../x",
            "Documents/../../x",
            "a/b/..",
            "/etc/passwd",
            "~/Documents",
            "~",
            "a\0b",
        ] {
            assert!(normalize_path(bad).is_err(), "{bad:?} should be refused");
        }
        assert!(normalize_path(&"a/".repeat(600)).is_err());
        // A name that merely contains dots is fine.
        assert_eq!(normalize_path("a..b/..c").as_deref(), Ok("a..b/..c"));
    }

    #[test]
    fn a_file_path_names_a_file() {
        assert!(normalize_file_path("").is_err());
        assert!(normalize_file_path("/").is_err());
        assert_eq!(
            normalize_file_path("tmp/x.json").as_deref(),
            Ok("tmp/x.json")
        );
        assert_eq!(file_name("Documents/notes.txt"), "notes.txt");
        assert_eq!(file_name("notes.txt"), "notes.txt");
    }

    #[test]
    fn text_is_told_from_binary() {
        assert!(is_text(b"hello\nworld\n", false));
        assert!(is_text("héllo".as_bytes(), false));
        assert!(!is_text(&[0x89, b'P', b'N', b'G', 0, 1], false));
        assert!(!is_text(&[0xff, 0xfe, 0x41], false));
        // A character cut in half at the end of a probe is not a fault, unless nothing cut it.
        let cut = &"é".as_bytes()[..1];
        assert!(is_text(&[b'a', cut[0]], true));
        assert!(!is_text(&[b'a', cut[0]], false));
        assert!(is_text(b"", false));
        let noisy: Vec<u8> = (1..40).collect();
        assert!(!is_text(&noisy, false));
    }

    #[test]
    fn images_are_told_by_their_first_bytes() {
        assert_eq!(
            image_type(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0]),
            Some("image/png")
        );
        assert_eq!(image_type(&[0xff, 0xd8, 0xff, 0xe0]), Some("image/jpeg"));
        assert_eq!(image_type(b"GIF89a"), None);
    }

    #[test]
    fn sizes_read_for_people() {
        assert_eq!(size_text(0), "0 bytes");
        assert_eq!(size_text(1), "1 byte");
        assert_eq!(size_text(1023), "1023 bytes");
        assert_eq!(size_text(1536), "1.5 KB");
        assert_eq!(size_text(3 * 1024 * 1024), "3.0 MB");
    }

    #[test]
    fn names_from_outside_become_safe_folders() {
        assert_eq!(safe_component("com.example.app"), "com.example.app");
        assert_eq!(safe_component("../x/y"), ".._x_y");
        assert_eq!(safe_component(".."), "_");
        assert_eq!(safe_component(""), "_");
        assert_eq!(safe_component("group.com.x"), "group.com.x");
    }

    #[test]
    fn mirrored_paths_keep_containers_apart() {
        let base = Path::new("/c/Replaced");
        assert_eq!(
            mirrored_path(base, &AppContainer::Data, "Documents/a.txt"),
            Path::new("/c/Replaced/Documents/a.txt")
        );
        assert_eq!(
            mirrored_path(base, &AppContainer::Group("group.x".into()), "a.txt"),
            Path::new("/c/Replaced/@group-group.x/a.txt")
        );
    }
}

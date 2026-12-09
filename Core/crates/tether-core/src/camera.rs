//! The simulator camera: what a simulator's camera shows apps launched with it.
//!
//! A simulator has no camera. Tether gives an app it launches one whose picture comes from this
//! Mac: a still image, a video played in a loop, or one of the Mac's cameras. The source can
//! change while the app runs. Only apps launched with the camera see it, typically the
//! developer's own builds; system apps such as Camera never do.

use std::path::{Path, PathBuf};

/// Where a simulator's camera gets its picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CameraSource {
    /// A still image file, shown until the source changes.
    Image(PathBuf),
    /// A video file, played in a loop without its sound.
    Video(PathBuf),
    /// One of this Mac's cameras, by name or unique id; `None` is the first one macOS lists.
    MacCamera(Option<String>),
    Placeholder,
}

/// The file extensions an image source may have, as the Swift side reads them.
pub const IMAGE_EXTENSIONS: [&str; 10] = [
    "png", "jpg", "jpeg", "heic", "heif", "tif", "tiff", "gif", "bmp", "webp",
];
/// The file extensions a video source may have.
pub const VIDEO_EXTENSIONS: [&str; 3] = ["mov", "mp4", "m4v"];

/// The kind of file at `path` by its extension, ignoring case.
pub fn file_kind(path: &Path) -> Option<CameraFileKind> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    if IMAGE_EXTENSIONS.contains(&extension.as_str()) {
        Some(CameraFileKind::Image)
    } else if VIDEO_EXTENSIONS.contains(&extension.as_str()) {
        Some(CameraFileKind::Video)
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraFileKind {
    Image,
    Video,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MacCamera {
    pub id: String,
    pub name: String,
}

/// What the camera shows after a change.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CameraFeedReport {
    /// The size of the frames apps receive, in pixels, portrait.
    pub width: u32,
    pub height: u32,
    /// The Mac camera's name, for a Mac camera source.
    pub mac_camera_name: Option<String>,
    pub source: String,
    pub is_placeholder: bool,
    pub mirror: String,
}

impl Default for CameraFeedReport {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            mac_camera_name: None,
            source: "off".into(),
            is_placeholder: false,
            mirror: "auto".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_told_apart_by_their_extension() {
        assert_eq!(
            file_kind(Path::new("/a/Photo.HEIC")),
            Some(CameraFileKind::Image)
        );
        assert_eq!(
            file_kind(Path::new("/a/clip.mp4")),
            Some(CameraFileKind::Video)
        );
        assert_eq!(file_kind(Path::new("/a/notes.txt")), None);
        assert_eq!(file_kind(Path::new("/a/no-extension")), None);
    }
}

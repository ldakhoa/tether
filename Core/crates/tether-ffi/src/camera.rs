//! The simulator camera as it crosses the boundary: a source as a kind and its detail, and what
//! the camera shows after a change.

use std::path::PathBuf;

use tether_core::camera::{CameraFeedReport, CameraSource};

/// `TetherCore.CameraFeedSource`. `kind` is "image", "video" or "mac_camera"; `path` goes with
/// an image or a video, `mac_camera` (a name or a unique id, or nothing for the first camera)
/// with a Mac camera.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCameraSource {
    pub kind: String,
    pub path: Option<String>,
    pub mac_camera: Option<String>,
}

impl From<&CameraSource> for FfiCameraSource {
    fn from(source: &CameraSource) -> Self {
        let path = |path: &PathBuf| Some(path.to_string_lossy().into_owned());
        match source {
            CameraSource::Image(file) => Self {
                kind: "image".into(),
                path: path(file),
                mac_camera: None,
            },
            CameraSource::Video(file) => Self {
                kind: "video".into(),
                path: path(file),
                mac_camera: None,
            },
            CameraSource::Placeholder => Self {
                kind: "placeholder".into(),
                path: None,
                mac_camera: None,
            },
            CameraSource::MacCamera(camera) => Self {
                kind: "mac_camera".into(),
                path: None,
                mac_camera: camera.clone(),
            },
        }
    }
}

/// What the camera shows after a change.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiCameraFeedReport {
    pub width: u32,
    pub height: u32,
    pub mac_camera_name: Option<String>,
    pub source: String,
    pub is_placeholder: bool,
    pub mirror: String,
}

impl From<FfiCameraFeedReport> for CameraFeedReport {
    fn from(report: FfiCameraFeedReport) -> Self {
        Self {
            width: report.width,
            height: report.height,
            mac_camera_name: report.mac_camera_name,
            source: report.source,
            is_placeholder: report.is_placeholder,
            mirror: report.mirror,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMacCamera {
    pub id: String,
    pub name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_cross_as_a_kind_and_its_detail() {
        assert_eq!(
            FfiCameraSource::from(&CameraSource::Image("/a/red.png".into())),
            FfiCameraSource {
                kind: "image".into(),
                path: Some("/a/red.png".into()),
                mac_camera: None
            }
        );
        assert_eq!(
            FfiCameraSource::from(&CameraSource::MacCamera(None)),
            FfiCameraSource {
                kind: "mac_camera".into(),
                path: None,
                mac_camera: None
            }
        );
        assert_eq!(
            FfiCameraSource::from(&CameraSource::Video("/a/clip.mov".into())).kind,
            "video"
        );
    }
}

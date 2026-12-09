//! `set_camera_feed`: what the camera of an iPhone or iPad simulator shows, and launching an app
//! with it.
//!
//! The simulator has no camera; Tether gives one to apps it launches with the camera on (see
//! [`crate::camera`]). Choosing one of this Mac's cameras asks the user first, because the agent
//! would then see the room the Mac is in.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::args::{Args, expand_tilde};
use super::{ToolFailure, ToolOutput};
use crate::camera::{
    CameraFeedReport, CameraFileKind, CameraSource, IMAGE_EXTENSIONS, VIDEO_EXTENSIONS, file_kind,
};
use crate::device::DeviceSession;
use crate::model::{AppLaunchOptions, DeviceDescriptor, DeviceError};

#[derive(Debug, Clone, PartialEq)]
pub struct CameraCall {
    /// `None` turns the camera off.
    pub source: Option<CameraSource>,
    pub changes_source: bool,
    pub mirror: Option<String>,
    /// Launch (or relaunch) this app with the camera afterwards.
    pub bundle_id: Option<String>,
}

pub const NAME: &str = "set_camera_feed";
pub const TITLE: &str = "Set camera feed";
pub const DESCRIPTION: &str = "Give apps on an iPhone or iPad simulator a camera, fed from this Mac: a still image, a video played in a loop, an animated placeholder, or one of this Mac's cameras (which asks the user first). The simulator has no camera of its own, and only apps launched with the camera see this one: pass bundle_id to launch the app with it, quitting a running copy; system apps such as Camera never see it. Changing the source afterwards reaches the running app at once; \"off\" makes it see black. The app gets a back and a front camera that both show the source, filled and centred in portrait frames (1080×1920 on iPhone, 1440×1920 on iPad); photos it takes are of the same frame.";

const SOURCES: [&str; 5] = ["image", "video", "mac_camera", "placeholder", "off"];

pub fn input_schema() -> Map<String, Value> {
    let mut properties = Map::new();
    properties.insert(
        "device".into(),
        json!({"type": "string", "description": "Device id or name from list_devices. Optional when exactly one device is booted."}),
    );
    properties.insert(
        "source".into(),
        json!({"type": "string", "description": "\"image\" or \"video\" shows the file at path, \"mac_camera\" one of this Mac's cameras, \"off\" black.", "enum": SOURCES}),
    );
    properties.insert(
        "path".into(),
        json!({"type": "string", "description": format!("Absolute path on this Mac of the image ({}) or video ({}).", IMAGE_EXTENSIONS.join(", "), VIDEO_EXTENSIONS.join(", "))}),
    );
    properties.insert(
        "mac_camera".into(),
        json!({"type": "string", "description": "With source mac_camera: the camera's name, such as \"FaceTime HD Camera\", or its id. Default the first camera macOS lists."}),
    );
    properties.insert(
        "bundle_id".into(),
        json!({"type": "string", "description": "Bundle identifier of an installed app to launch with the camera after setting the source; a running copy is quit first. Leave it out to change the source of an app already launched with the camera."}),
    );
    let mut schema = Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), Value::Object(properties));
    schema.get_mut("properties").unwrap()["mirror"] = json!({"type": "string", "enum": ["auto", "on", "off"], "description": "Preview mirroring. Can be changed without supplying a source."});
    schema
}

// MARK: Parsing

impl CameraCall {
    pub fn parse(args: &Args, home: &Path) -> Result<Self, ToolFailure> {
        let mirror = args
            .choice("mirror", &["auto", "on", "off"])?
            .map(str::to_owned);
        let source = args.choice("source", &SOURCES)?;
        if source.is_none() && mirror.is_none() {
            return Err(args.required_error("source"));
        }
        let changes_source = source.is_some();
        let source = source.unwrap_or("off");
        let path = match args.non_empty("path")? {
            None => None,
            Some(text) => {
                let expanded = expand_tilde(text.trim(), home);
                if !expanded.starts_with('/') {
                    return Err(args.invalid("path", "an absolute path on this Mac"));
                }
                Some(PathBuf::from(expanded))
            }
        };
        let mac_camera = args
            .non_empty("mac_camera")?
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty());
        let bundle_id = args
            .non_empty("bundle_id")?
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty());
        let tool = args.tool;
        let source = match source {
            "image" | "video" => {
                let path = path.ok_or_else(|| {
                    ToolFailure::Invalid(format!(
                        "{tool}: give \"path\", the absolute path of the {source} to show."
                    ))
                })?;
                let wanted = if source == "image" {
                    CameraFileKind::Image
                } else {
                    CameraFileKind::Video
                };
                match file_kind(&path) {
                    Some(kind) if kind == wanted => {}
                    Some(_) => {
                        let other = if source == "image" { "video" } else { "image" };
                        return Err(ToolFailure::Invalid(format!(
                            "{tool}: {} is a {other}; use source \"{other}\".",
                            display_name(&path)
                        )));
                    }
                    None => {
                        let allowed = if source == "image" {
                            IMAGE_EXTENSIONS.join(", ")
                        } else {
                            VIDEO_EXTENSIONS.join(", ")
                        };
                        return Err(ToolFailure::Invalid(format!(
                            "{tool}: \"path\" must be a {source} file ({allowed})."
                        )));
                    }
                }
                Some(if source == "image" {
                    CameraSource::Image(path)
                } else {
                    CameraSource::Video(path)
                })
            }
            "mac_camera" => Some(CameraSource::MacCamera(mac_camera)),
            "placeholder" => Some(CameraSource::Placeholder),
            _ => None,
        };
        Ok(Self {
            source,
            changes_source,
            mirror,
            bundle_id,
        })
    }

    /// The line shown in the activity feed while the call runs.
    pub fn summary(&self) -> String {
        let what = match &self.source {
            None if !self.changes_source => "Change simulator camera mirroring".to_owned(),
            None => "Turn the simulator camera off".to_owned(),
            Some(CameraSource::Placeholder) => "Show the simulator camera test pattern".to_owned(),
            Some(CameraSource::Image(path)) | Some(CameraSource::Video(path)) => {
                format!("Show {} on the simulator camera", display_name(path))
            }
            Some(CameraSource::MacCamera(name)) => format!(
                "Show {} on the simulator camera",
                name.as_deref().unwrap_or("this Mac's camera")
            ),
        };
        match &self.bundle_id {
            Some(bundle_id) => format!("{what} and launch {bundle_id}"),
            None => what,
        }
    }

    /// A Mac camera shows the agent whatever is in front of this Mac, so it asks first: the
    /// question (title, detail) and what is being allowed.
    pub fn approval(&self, client: &str, device: &str) -> Option<(String, String, String)> {
        let Some(CameraSource::MacCamera(name)) = &self.source else {
            return None;
        };
        let camera = name.as_deref().unwrap_or("this Mac's camera");
        Some((
            format!("Show {camera} to apps on {device}?"),
            format!(
                "{client} wants to feed the simulator camera from {camera}. Apps launched with it, and {client} through screenshots, would see what is in front of this Mac."
            ),
            "use this Mac's camera".into(),
        ))
    }
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

// MARK: Running

fn device_failure(error: DeviceError, device: &DeviceDescriptor) -> ToolFailure {
    match error {
        DeviceError::Unsupported(_) => ToolFailure::Failed(format!(
            "The simulator camera works on iPhone and iPad simulators only, and {} does not support it.",
            device.name
        )),
        other => ToolFailure::from(other),
    }
}

pub async fn run(
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    call: &CameraCall,
) -> Result<ToolOutput, ToolFailure> {
    let fail = |error| device_failure(error, device);
    let name = &device.name;
    if let Some(CameraSource::Image(path) | CameraSource::Video(path)) = &call.source
        && !path.is_file()
    {
        return Err(ToolFailure::Failed(format!(
            "There is no file at {}.",
            path.display()
        )));
    }
    let report = if call.changes_source {
        session
            .set_camera_feed(call.source.as_ref())
            .await
            .map_err(fail)?
    } else {
        CameraFeedReport::default()
    };
    if let Some(mirror) = &call.mirror {
        session.set_camera_mirror(mirror).await.map_err(fail)?;
    }
    let shown = match &call.source {
        None if !call.changes_source => format!(
            "Set camera mirroring on {name} to {}.",
            call.mirror.as_deref().unwrap_or("auto")
        ),
        Some(CameraSource::Placeholder) => {
            format!("The camera of {name} shows the animated test pattern.")
        }
        None => format!("Turned the camera of {name} off; apps launched with it see black."),
        Some(CameraSource::Image(path)) => format!(
            "The camera of {name} shows {}, {}×{} portrait.",
            display_name(path),
            report.width,
            report.height
        ),
        Some(CameraSource::Video(path)) => format!(
            "The camera of {name} plays {} in a loop, {}×{} portrait.",
            display_name(path),
            report.width,
            report.height
        ),
        Some(CameraSource::MacCamera(_)) => format!(
            "The camera of {name} shows {}, {}×{} portrait.",
            report
                .mac_camera_name
                .as_deref()
                .unwrap_or("this Mac's camera"),
            report.width,
            report.height
        ),
    };
    let Some(bundle_id) = &call.bundle_id else {
        return Ok(ToolOutput::text(format!(
            "{shown} Apps already launched with the camera see the change at once; launch an app with bundle_id to give it the camera."
        )));
    };
    let options = AppLaunchOptions {
        terminate_running: true,
        ..AppLaunchOptions::default()
    };
    let pid = session
        .launch_app_with_camera(bundle_id, &options)
        .await
        .map_err(fail)?;
    let process = pid
        .map(|pid| format!(" (process {pid})"))
        .unwrap_or_default();
    Ok(ToolOutput::text(format!(
        "{shown} Launched {bundle_id}{process} with the camera."
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(values: Value) -> Result<CameraCall, ToolFailure> {
        let Value::Object(map) = values else {
            unreachable!()
        };
        CameraCall::parse(&Args::new(NAME, &map), Path::new("/Users/someone"))
    }

    #[test]
    fn an_image_needs_an_absolute_path_to_an_image() {
        assert_eq!(
            parse(json!({"source": "image", "path": "~/Pictures/red.PNG"})).unwrap(),
            CameraCall {
                source: Some(CameraSource::Image(PathBuf::from(
                    "/Users/someone/Pictures/red.PNG"
                ))),
                bundle_id: None,
                changes_source: true,
                mirror: None,
            }
        );
        for (values, needle) in [
            (json!({"source": "image"}), "give \"path\""),
            (
                json!({"source": "image", "path": "red.png"}),
                "absolute path",
            ),
            (
                json!({"source": "image", "path": "/a/clip.mov"}),
                "clip.mov is a video",
            ),
            (
                json!({"source": "video", "path": "/a/notes.txt"}),
                "mov, mp4, m4v",
            ),
            (json!({"source": "sideways"}), "one of"),
            (json!({}), "source"),
        ] {
            let Err(ToolFailure::Invalid(message)) = parse(values.clone()) else {
                panic!("{values} was accepted");
            };
            assert!(message.contains(needle), "{message}");
        }
    }

    #[test]
    fn a_mac_camera_and_off_need_no_path() {
        let call = parse(json!({"source": "mac_camera", "mac_camera": " Studio Display ", "bundle_id": "com.example.app"})).unwrap();
        assert_eq!(
            call.source,
            Some(CameraSource::MacCamera(Some("Studio Display".into())))
        );
        assert_eq!(call.bundle_id.as_deref(), Some("com.example.app"));
        assert_eq!(
            parse(json!({"source": "mac_camera"})).unwrap().source,
            Some(CameraSource::MacCamera(None))
        );
        assert_eq!(parse(json!({"source": "OFF"})).unwrap().source, None);
    }

    #[test]
    fn only_a_mac_camera_asks_first() {
        let camera = parse(json!({"source": "mac_camera"})).unwrap();
        let (title, detail, what) = camera.approval("Claude", "iPhone 17").unwrap();
        assert_eq!(title, "Show this Mac's camera to apps on iPhone 17?");
        assert!(detail.contains("in front of this Mac"));
        assert_eq!(what, "use this Mac's camera");
        let image = parse(json!({"source": "image", "path": "/a/b.png"})).unwrap();
        assert!(image.approval("Claude", "iPhone 17").is_none());
        assert_eq!(
            image.summary(),
            "Show b.png on the simulator camera".to_owned()
        );
        let off = parse(json!({"source": "off", "bundle_id": "com.example.app"})).unwrap();
        assert_eq!(
            off.summary(),
            "Turn the simulator camera off and launch com.example.app"
        );
    }
}

use std::path::Path;

use serde_json::{Map, Value, json};

use super::args::{Args, expand_tilde};
use super::{Tool, ToolFailure, ToolOutput};
use crate::device::DeviceSession;

const CA_OPTIONS: [&str; 5] = [
    "color_blended",
    "color_copies",
    "color_misaligned",
    "color_offscreen",
    "slow_animations",
];

fn metadata(tool: Tool) -> (&'static str, &'static str, &'static str) {
    match tool {
        Tool::ListAppPermissions => (
            "list_app_permissions",
            "List app permissions",
            "Read the recorded permission decisions of one app, or of all apps on a simulator. An Android device needs the app's bundle_id.",
        ),
        Tool::SetCaDebug => (
            "set_ca_debug",
            "Set Core Animation debugging",
            "Enable or disable a Core Animation debug overlay or slow animations on a simulator.",
        ),
        Tool::SimulateMemoryWarning => (
            "simulate_memory_warning",
            "Simulate a memory warning",
            "Send a memory warning: on a simulator to its apps, on an Android device to the app in the foreground (onTrimMemory with TRIM_MEMORY_RUNNING_CRITICAL).",
        ),
        Tool::AddMedia => (
            "add_media",
            "Import media",
            "Import local image or video files into the photo library of a simulator, or into the shared Pictures and Movies folders of an Android device, where its gallery app finds them. Unavailable in the simulator sandbox.",
        ),
        Tool::PasteText => (
            "paste_text",
            "Paste Unicode text",
            "With user approval, write UTF-8 text to the device's pasteboard or clipboard and optionally paste it (Cmd+V on a simulator or a real iPhone or iPad, the Paste key on Android). Xcode pasteboard sync may copy a simulator's text to the Mac clipboard; the headless Android emulators Tether starts do not share their clipboard with the Mac.",
        ),
        Tool::GetPasteboard => (
            "get_pasteboard",
            "Read pasteboard text",
            "Read the text on the device's pasteboard or clipboard, for example to check what a Copy button put there. Returns {\"text\": ...}, with null when it holds no text. Asks the user the first time: on a real device it may hold something the person copied, such as a password.",
        ),
        Tool::GetCameraFeed => (
            "get_camera_feed",
            "Read camera feed status",
            "Read the simulator camera source, placeholder state and preview mirroring.",
        ),
        Tool::ListCameras => (
            "list_cameras",
            "List Mac cameras",
            "List host Mac cameras by id and name for the simulator camera feed.",
        ),
        _ => unreachable!(),
    }
}

pub fn name(tool: Tool) -> &'static str {
    metadata(tool).0
}

pub fn title(tool: Tool) -> &'static str {
    metadata(tool).1
}

pub fn description(tool: Tool) -> &'static str {
    metadata(tool).2
}

pub fn input_schema(tool: Tool) -> Map<String, Value> {
    let mut properties = json!({"device": {"type": "string", "description": "Device id or name from list_devices. Optional when exactly one device is booted."}});
    let required: &[&str] = match tool {
        Tool::ListAppPermissions => {
            properties["bundle_id"] =
                json!({"type": "string", "description": "Filter by bundle identifier."});
            &[]
        }
        Tool::SetCaDebug => {
            properties["option"] = json!({"type": "string", "enum": CA_OPTIONS});
            properties["enabled"] = json!({"type": "boolean"});
            &["option", "enabled"]
        }
        Tool::AddMedia => {
            properties["paths"] =
                json!({"type": "array", "items": {"type": "string"}, "minItems": 1});
            &["paths"]
        }
        Tool::PasteText => {
            properties["text"] = json!({"type": "string"});
            properties["insert"] = json!({"type": "boolean", "default": true});
            &["text"]
        }
        _ => &[],
    };
    let mut schema = Map::from_iter([
        ("type".into(), json!("object")),
        ("properties".into(), properties),
    ]);
    if !required.is_empty() {
        schema.insert("required".into(), json!(required));
    }
    schema
}

#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    Permissions(Option<String>),
    Debug { option: String, enabled: bool },
    MemoryWarning,
    Media(Vec<String>),
    Paste { text: String, insert: bool },
    ReadPasteboard,
    CameraStatus,
    Cameras,
}

impl Call {
    pub fn parse(tool: Tool, args: &Args, home: &Path) -> Result<Self, ToolFailure> {
        Ok(match tool {
            Tool::ListAppPermissions => Self::Permissions(args.non_empty("bundle_id")?),
            Tool::SetCaDebug => Self::Debug {
                option: args
                    .choice("option", &CA_OPTIONS)?
                    .ok_or_else(|| args.required_error("option"))?
                    .into(),
                enabled: args
                    .bool("enabled")?
                    .ok_or_else(|| args.required_error("enabled"))?,
            },
            Tool::SimulateMemoryWarning => Self::MemoryWarning,
            Tool::AddMedia => {
                let paths = args
                    .string_array("paths")?
                    .ok_or_else(|| args.required_error("paths"))?;
                if paths.is_empty() || paths.iter().any(|path| path.trim().is_empty()) {
                    return Err(args.invalid("paths", "a non-empty array of non-empty file paths"));
                }
                let paths: Vec<_> = paths.iter().map(|path| expand_tilde(path, home)).collect();
                if paths.iter().any(|path| !Path::new(path).is_absolute()) {
                    return Err(args.invalid("paths", "absolute file paths on this Mac"));
                }
                Self::Media(paths)
            }
            Tool::PasteText => {
                let text = args
                    .string("text")?
                    .ok_or_else(|| args.required_error("text"))?;
                if text.len() > 256 * 1024 {
                    return Err(args.invalid("text", "at most 256 KiB of UTF-8"));
                }
                Self::Paste {
                    text,
                    insert: args.bool("insert")?.unwrap_or(true),
                }
            }
            Tool::GetPasteboard => Self::ReadPasteboard,
            Tool::GetCameraFeed => Self::CameraStatus,
            Tool::ListCameras => Self::Cameras,
            _ => unreachable!(),
        })
    }

    pub fn summary(&self) -> &'static str {
        title(match self {
            Self::Permissions(_) => Tool::ListAppPermissions,
            Self::Debug { .. } => Tool::SetCaDebug,
            Self::MemoryWarning => Tool::SimulateMemoryWarning,
            Self::Media(_) => Tool::AddMedia,
            Self::Paste { .. } => Tool::PasteText,
            Self::ReadPasteboard => Tool::GetPasteboard,
            Self::CameraStatus => Tool::GetCameraFeed,
            Self::Cameras => Tool::ListCameras,
        })
    }

    pub async fn run(&self, session: &dyn DeviceSession) -> Result<ToolOutput, ToolFailure> {
        let text = match self {
            Self::Permissions(bundle_id) => session
                .list_app_permissions(bundle_id.as_deref())
                .await?
                .to_string(),
            Self::Debug { option, enabled } => {
                session.set_ca_debug(option, *enabled).await?;
                format!("Turned {option} {}.", if *enabled { "on" } else { "off" })
            }
            Self::MemoryWarning => {
                session.simulate_memory_warning().await?;
                "Sent a memory warning.".into()
            }
            Self::Media(paths) => {
                if session
                    .capabilities()
                    .contains(crate::model::Capabilities::SANDBOXED)
                {
                    return Err(ToolFailure::Failed(
                        super::lease_operation::SANDBOX_MEDIA.into(),
                    ));
                }
                session.add_media(paths).await?;
                format!("Imported {} media files.", paths.len())
            }
            Self::Paste { text, insert } => {
                session.paste_text(text, *insert).await?;
                if *insert {
                    "Copied the text to the device's pasteboard and pasted it."
                } else {
                    "Copied the text to the device's pasteboard."
                }
                .into()
            }
            Self::ReadPasteboard => json!({"text": session.pasteboard_text().await?}).to_string(),
            Self::CameraStatus => json!(session.get_camera_feed().await?).to_string(),
            Self::Cameras => json!({"cameras": session.list_cameras().await?}).to_string(),
        };
        Ok(ToolOutput::text(text))
    }
}

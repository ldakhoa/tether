//! The device's clipboard: copying what is selected, reading it and setting it.
//!
//! `get_clipboard` asks the person, since a simulator's clipboard can hold what was copied on
//! this Mac. `copy_selection` does not: it returns only what the Copy or Cut it pressed put there.

use serde_json::{Map, Value, json};

use super::args::Args;
use super::{Tool, ToolFailure, ToolOutput};
use crate::device::DeviceSession;
use crate::model::{DeviceDescriptor, DeviceKind, DevicePlatform};

/// The most text these tools carry either way, in bytes of UTF-8.
pub const MAX_TEXT_BYTES: usize = 1024 * 1024;

/// What `copy_selection` says when nothing new reached the clipboard.
pub const NOTHING_COPIED: &str = "Nothing was copied. Is something selected on the device?";

/// What `get_clipboard` says of a clipboard with no text on it.
pub const EMPTY_CLIPBOARD: &str = "The device's clipboard holds no text.";

/// Added to it for an emulator, which gives no sign of a selection it could not hand over.
pub const EMULATOR_LIMIT: &str = "An emulator hands over 32 KiB of text at most.";

const TOO_LARGE: &str =
    "The copied text is larger than 1 MB, too large to send. It is on the device's clipboard.";

fn metadata(tool: Tool) -> (&'static str, &'static str, &'static str) {
    match tool {
        Tool::CopySelection => (
            "copy_selection",
            "Copy the selection",
            "Press Copy (or Cut, with cut) on the device and return the text that put on its clipboard. What was on the clipboard before is never returned: when nothing new arrives within about 3 seconds, the call says that nothing was copied. On Android emulators, which hand over 32 KiB at most, and on iOS and iPadOS simulators.",
        ),
        Tool::GetClipboard => (
            "get_clipboard",
            "Read the clipboard",
            "With user approval, return the text on the device's clipboard as it is. A simulator's clipboard can hold what was copied on this Mac, through Simulator's Automatically Sync Pasteboard. On Android emulators and on iOS and iPadOS simulators.",
        ),
        Tool::SetClipboard => (
            "set_clipboard",
            "Set the clipboard",
            "Put text on the device's clipboard without pasting it; an empty text empties it. On Android emulators, which take 32 KiB at most, and on iOS and iPadOS simulators only while Simulator's Automatically Sync Pasteboard is off, since with it on the text would replace this Mac's clipboard. To enter text into a field, use type_text.",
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
        Tool::CopySelection => {
            properties["cut"] = json!({"type": "boolean", "default": false, "description": "Cut the selection rather than copying it."});
            properties["format"] = json!({"type": "string", "enum": ["text", "json"], "description": "text (default): the copied text. json: {\"copied\": true, \"text\": …}, or {\"copied\": false, \"pressed\": …, \"reason\": …}."});
            &[]
        }
        Tool::SetClipboard => {
            properties["text"] = json!({"type": "string"});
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

/// Why a device has no clipboard here, for those whose kind alone says so: asking the person to
/// let an agent read it would be asking about something that cannot happen.
pub fn refusal(device: &DeviceDescriptor) -> Option<&'static str> {
    match (device.platform, device.kind) {
        (DevicePlatform::Android, DeviceKind::Physical) => Some(
            "The clipboard needs an emulator that Tether controls over gRPC. Pasting still types the text.",
        ),
        (_, DeviceKind::Physical) => Some(
            "The clipboard of a real iPhone or iPad cannot be reached from here. Pasting still types the text.",
        ),
        (DevicePlatform::WatchOs, _) => {
            Some("Tether cannot reach the clipboard of a watchOS simulator.")
        }
        (DevicePlatform::VisionOs, _) => {
            Some("Tether cannot reach the clipboard of a visionOS simulator.")
        }
        (DevicePlatform::TvOs, _) => Some("Tether cannot reach this simulator's clipboard."),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    Copy { cut: bool, json: bool },
    Get,
    Set { text: String },
}

impl Call {
    pub fn parse(tool: Tool, args: &Args) -> Result<Self, ToolFailure> {
        Ok(match tool {
            Tool::CopySelection => Self::Copy {
                cut: args.bool("cut")?.unwrap_or(false),
                json: args.choice("format", &["text", "json"])? == Some("json"),
            },
            Tool::GetClipboard => Self::Get,
            Tool::SetClipboard => {
                let text = args
                    .string("text")?
                    .ok_or_else(|| args.required_error("text"))?;
                if text.len() > MAX_TEXT_BYTES {
                    return Err(args.invalid("text", "at most 1 MB of UTF-8"));
                }
                Self::Set { text }
            }
            _ => unreachable!(),
        })
    }

    pub fn summary(&self) -> &'static str {
        match self {
            Self::Copy { cut: false, .. } => title(Tool::CopySelection),
            Self::Copy { cut: true, .. } => "Cut the selection",
            Self::Get => title(Tool::GetClipboard),
            Self::Set { .. } => title(Tool::SetClipboard),
        }
    }

    pub async fn run(&self, session: &dyn DeviceSession) -> Result<ToolOutput, ToolFailure> {
        match self {
            Self::Copy { cut, json } => copy(session, *cut, *json).await,
            Self::Get => {
                let text = session.clipboard_text().await?;
                if text.len() > MAX_TEXT_BYTES {
                    return Err(ToolFailure::Failed(
                        "The clipboard holds more than 1 MB of text.".into(),
                    ));
                }
                Ok(ToolOutput::text(if text.is_empty() {
                    EMPTY_CLIPBOARD.into()
                } else {
                    text
                }))
            }
            Self::Set { text } => {
                session.set_clipboard_text(text).await?;
                Ok(ToolOutput::text(if text.is_empty() {
                    "Emptied the device's clipboard."
                } else {
                    "Put the text on the device's clipboard."
                }))
            }
        }
    }
}

/// `copy_selection`. As JSON, a copy that did not happen says whether the key was pressed, so
/// that the browser page knows whether it still has to send it.
async fn copy(
    session: &dyn DeviceSession,
    cut: bool,
    json: bool,
) -> Result<ToolOutput, ToolFailure> {
    let not_copied = |pressed: bool, reason: String| {
        if json {
            let answer = json!({"copied": false, "pressed": pressed, "reason": reason});
            Ok(ToolOutput::text(answer.to_string()).with_summary("Nothing was copied"))
        } else {
            Err(ToolFailure::Failed(reason))
        }
    };
    if let Some(reason) = session.clipboard_unavailable() {
        return not_copied(false, reason);
    }
    let Some(text) = session.copy_selection(cut).await? else {
        let reason = match session.device().kind {
            DeviceKind::Emulator => format!("{NOTHING_COPIED} {EMULATOR_LIMIT}"),
            _ => NOTHING_COPIED.into(),
        };
        return not_copied(true, reason);
    };
    let answer = if json {
        json!({"copied": true, "text": text}).to_string()
    } else {
        text
    };
    // The whole reply, escapes included: a longer one would be cut on its way to the page.
    if answer.len() > MAX_TEXT_BYTES {
        return not_copied(true, TOO_LARGE.into());
    }
    Ok(ToolOutput::text(answer))
}

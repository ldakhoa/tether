//! Typed operations that need device-specific services. File and destructive operations
//! have distinct tool names so approval for one cannot enable another.
use super::args::{Args, expand_tilde};
use super::{Tool, ToolFailure, ToolOutput};
use crate::device::DeviceSession;
use crate::model::{DeviceDescriptor, DevicePlatform, DeviceUtility};
use serde_json::{Map, Value, json};
use std::path::Path;

const SENSORS: &[&str] = &["face_id", "touch_id"];
const SCANS: &[&str] = &["enroll", "unenroll", "match", "nonmatch"];
const RADIOS: &[&str] = &["wifi", "bluetooth", "airplane", "mobile_data"];
const WINDOWS: &[&str] = &[
    "status",
    "left",
    "right",
    "swap",
    "full_left",
    "full_right",
    "home_left",
    "home_right",
    "pin",
    "unpin",
];

pub fn metadata(tool: Tool) -> (&'static str, &'static str, &'static str) {
    match tool {
        Tool::SimulateBiometric => (
            "simulate_biometric",
            "Simulate biometrics",
            "Enroll, unenroll or simulate a successful or unsuccessful Face ID or Touch ID scan on an iPhone or iPad simulator. Never authenticates a real device.",
        ),
        Tool::SetRadio => (
            "set_radio",
            "Change connectivity",
            "Turn Wi-Fi, Bluetooth, mobile data or airplane mode on or off on Android. Changing connectivity may disconnect a wireless device.",
        ),
        Tool::SetTimeZone => (
            "set_time_zone",
            "Set time zone",
            "Set an IANA time zone such as Asia/Singapore, or reset it, on an iOS simulator or Android. Relaunch simulator apps to pick up the new zone.",
        ),
        Tool::ListContacts => (
            "list_contacts",
            "List contacts",
            "Read the contacts stored on an iOS simulator.",
        ),
        Tool::ImportContacts => (
            "import_contacts",
            "Import contacts",
            "Import contacts from a file on the Mac running Tether into an iOS simulator.",
        ),
        Tool::ClearContacts => (
            "clear_contacts",
            "Clear contacts",
            "Erase all contacts from an iOS simulator. This always needs confirmation.",
        ),
        Tool::ClearPhotos => (
            "clear_photos",
            "Clear photo library",
            "Erase the photos and videos on an iOS simulator. This always needs confirmation.",
        ),
        Tool::ListNotifications => (
            "list_notifications",
            "List delivered notifications",
            "Read notifications still held for one app on an iOS simulator.",
        ),
        Tool::ClearNotifications => (
            "clear_notifications",
            "Clear delivered notifications",
            "Remove all delivered notifications for one app on an iOS simulator.",
        ),
        Tool::SimulateMedia => (
            "simulate_media",
            "Simulate camera and microphone",
            "Feed an iOS simulator app a WAV microphone recording or separate back and front camera files on this Mac. Set stop to end the simulation.",
        ),
        Tool::SplitView => (
            "split_view",
            "Control Split View",
            "Inspect or arrange two apps side by side on a supported iPad or iPhone Duo. Use status to check the layout.",
        ),
        _ => unreachable!(),
    }
}

pub fn schema(tool: Tool) -> Map<String, Value> {
    let mut props = json!({"device":{"type":"string","description":"Device id or name."}});
    let required: &[&str] = match tool {
        Tool::SimulateBiometric => {
            props["sensor"] = json!({"type":"string","enum":SENSORS});
            props["action"] = json!({"type":"string","enum":SCANS});
            &["sensor", "action"]
        }
        Tool::SetRadio => {
            props["radio"] = json!({"type":"string","enum":RADIOS});
            props["enabled"] = json!({"type":"boolean"});
            &["radio", "enabled"]
        }
        Tool::SetTimeZone => {
            props["zone"] = json!({"type":"string","description":"IANA zone or reset."});
            &["zone"]
        }
        Tool::ListNotifications | Tool::ClearNotifications => {
            props["bundle_id"] = json!({"type":"string"});
            &["bundle_id"]
        }
        Tool::ImportContacts => {
            props["path"] = json!({"type":"string","description":"Absolute path on the host."});
            &["path"]
        }
        Tool::ListContacts | Tool::ClearContacts | Tool::ClearPhotos => &[],
        Tool::SimulateMedia => {
            for key in ["back", "front", "audio"] {
                props[key] =
                    json!({"type":"string","description":"Absolute file path on the host."});
            }
            props["bundle_id"] =
                json!({"type":"string","description":"App to launch with the feed."});
            props["stop"] = json!({"type":"boolean"});
            &[]
        }
        Tool::SplitView => {
            props["action"] = json!({"type":"string","enum":WINDOWS});
            &["action"]
        }
        _ => unreachable!(),
    };
    Map::from_iter([
        ("type".into(), json!("object")),
        ("properties".into(), props),
        ("required".into(), json!(required)),
        ("additionalProperties".into(), json!(false)),
    ])
}

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub tool: Tool,
    pub request: DeviceUtility,
}

impl Call {
    pub fn parse(tool: Tool, args: &Args, home: &Path) -> Result<Self, ToolFailure> {
        args.require_known_fields(&schema(tool)["properties"])?;
        let choice = |key: &str, choices: &[&'static str]| {
            args.choice(key, choices)?
                .ok_or_else(|| args.required_error(key))
        };
        let path = |key: &str| -> Result<Option<String>, ToolFailure> {
            if !args.has(key) {
                return Ok(None);
            }
            let text = expand_tilde(&args.required_string(key)?, home);
            if !Path::new(&text).is_absolute() || text.chars().any(char::is_control) {
                return Err(args.invalid(key, "an absolute file path on the host"));
            }
            Ok(Some(text))
        };
        let bundle = || {
            let id = args.required_string("bundle_id")?;
            if id.len() > 255
                || id.split('.').any(|part| {
                    part.is_empty()
                        || !part
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                })
                || id.starts_with('-')
            {
                return Err(args.invalid("bundle_id", "a bundle identifier or package name"));
            }
            Ok(id)
        };
        let request = match tool {
            Tool::SimulateMedia => {
                let (back, front, audio) = (path("back")?, path("front")?, path("audio")?);
                let bundle_id = args.has("bundle_id").then(bundle).transpose()?;
                let stop = args.bool("stop")?.unwrap_or(false);
                if [stop, back.is_some() || front.is_some(), audio.is_some()]
                    .into_iter()
                    .filter(|b| *b)
                    .count()
                    != 1
                    || (stop && bundle_id.is_some())
                {
                    return Err(ToolFailure::Invalid(
                        "simulate_media: give back and/or front, audio, or stop alone.".into(),
                    ));
                }
                DeviceUtility::Media {
                    back,
                    front,
                    audio,
                    bundle_id,
                    stop,
                }
            }
            Tool::SplitView => DeviceUtility::SplitView {
                action: choice("action", WINDOWS)?.into(),
            },
            _ => {
                let mut bundle_id = None;
                let (action, value) = match tool {
                    Tool::SimulateBiometric => (
                        choice("sensor", SENSORS)?,
                        Some(choice("action", SCANS)?.to_owned()),
                    ),
                    Tool::SetRadio => (
                        choice("radio", RADIOS)?,
                        Some(
                            if args
                                .bool("enabled")?
                                .ok_or_else(|| args.required_error("enabled"))?
                            {
                                "on"
                            } else {
                                "off"
                            }
                            .into(),
                        ),
                    ),
                    Tool::SetTimeZone => {
                        let zone = args.required_string("zone")?;
                        if zone.len() > 128
                            || zone.split('/').any(|part| {
                                part.is_empty()
                                    || !part.bytes().all(|b| {
                                        b.is_ascii_alphanumeric() || matches!(b, b'-' | b'+' | b'_')
                                    })
                            })
                        {
                            return Err(args.invalid("zone", "an IANA time zone or reset"));
                        }
                        ("timezone", Some(zone))
                    }
                    Tool::ImportContacts => (
                        "contacts_import",
                        Some(path("path")?.ok_or_else(|| args.required_error("path"))?),
                    ),
                    Tool::ListContacts => ("contacts_list", None),
                    Tool::ClearContacts => ("contacts_clear", None),
                    Tool::ClearPhotos => ("photos_clear", None),
                    Tool::ListNotifications | Tool::ClearNotifications => {
                        bundle_id = Some(bundle()?);
                        (
                            match tool {
                                Tool::ListNotifications => "notifications_list",
                                _ => "notifications_clear",
                            },
                            None,
                        )
                    }
                    _ => unreachable!(),
                };
                DeviceUtility::Setting {
                    action: action.into(),
                    value,
                    bundle_id,
                }
            }
        };
        Ok(Self { tool, request })
    }

    pub fn summary(&self) -> String {
        let name = self.tool.title();
        match &self.request {
            DeviceUtility::Setting {
                action,
                value,
                bundle_id,
            } => {
                let detail = bundle_id
                    .as_ref()
                    .or(value.as_ref())
                    .map_or("", String::as_str);
                if matches!(self.tool, Tool::SetRadio | Tool::SimulateBiometric) {
                    format!("{name} {action} {detail}")
                } else {
                    format!("{name} {detail}").trim_end().to_string()
                }
            }
            DeviceUtility::Media {
                back,
                front,
                audio,
                bundle_id,
                stop,
            } => {
                if *stop {
                    return "Stop camera and microphone simulation".into();
                }
                let list = [
                    ("back", back),
                    ("front", front),
                    ("audio", audio),
                    ("app", bundle_id),
                ]
                .into_iter()
                .filter_map(|(label, p)| p.as_ref().map(|p| format!("{label} {p}")))
                .collect::<Vec<_>>();
                format!("{name} ({})", list.join(", "))
            }
            DeviceUtility::SplitView { action } => format!("{name} {action}"),
        }
    }

    pub fn check(&self, device: &DeviceDescriptor) -> Result<(), ToolFailure> {
        let android = device.platform == DevicePlatform::Android;
        let simulator = super::settings::is_ios_simulator(device);
        let supported = match self.tool {
            Tool::SetRadio => android,
            Tool::SetTimeZone => simulator || android,
            Tool::SplitView => matches!(
                device.platform,
                DevicePlatform::Ios | DevicePlatform::IpadOs
            ),
            _ => simulator,
        };
        if supported {
            Ok(())
        } else {
            Err(ToolFailure::Failed(format!(
                "{} is unavailable on {}. {}",
                self.tool.name(),
                device.name,
                self.tool.description()
            )))
        }
    }

    pub async fn run(
        &self,
        session: &dyn DeviceSession,
        device: &DeviceDescriptor,
    ) -> Result<ToolOutput, ToolFailure> {
        self.check(device)?;
        Ok(ToolOutput::text(
            session.device_utility(&self.request).await?,
        ))
    }
}

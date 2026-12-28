//! The tools that let Tether control a real iPhone or iPad: `set_up_device_control` and
//! `remove_device_control`.
//!
//! A real iPhone or iPad mirrors without anything installed on it. Controlling it takes the
//! person's consent: touches, keys and buttons then go to the device's own input service, which
//! installs nothing and needs no team. Live accessibility supplies the screen's elements when
//! available. Fallback screen reads, foreground app detection and arbitrary text entry need
//! a small test runner Tether builds, signs with the person's developer team and
//! installs on that one device: in the background after set-up when a team is known, and for all
//! input when the input service cannot be reached. These tools are how the standalone host (`tether-daemon`, behind `tether control on`
//! and `tether control off`) does that; the app does it from its window (Set Up Control…), so it
//! does not offer them.
//!
//! Setting up lets an agent drive the person's phone and may install signed code on it, so it is
//! asked every time, naming the device and the team, and only the device the call names is
//! touched. Removing it asks like any
//! other uninstall. A device that is not a real, paired iPhone or iPad is refused before anyone
//! is asked.

use serde_json::{Map, Value, json};

use super::args::Args;
use super::catalog::Tool;
use super::{ToolFailure, ToolHost, ToolOutput};
use crate::app_host::AppHost;
use crate::model::{DeviceDescriptor, DeviceKind, DevicePlatform};

pub const SET_UP: &str = "set_up_device_control";
pub const REMOVE: &str = "remove_device_control";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlCall {
    SetUp {
        /// The developer team to sign with; `None`: the one remembered, else
        /// `TETHER_DEVELOPMENT_TEAM`.
        team: Option<String>,
        /// The start of the test runner's bundle identifier; `None`: the one remembered, else
        /// Tether's own.
        bundle_prefix: Option<String>,
    },
    Remove,
}

// MARK: Catalog entries

impl Tool {
    /// The tools an app host that sets up control offers (`AppHost::offers_device_control`).
    pub fn is_device_control(self) -> bool {
        matches!(self, Self::SetUpDeviceControl | Self::RemoveDeviceControl)
    }
}

pub fn name(tool: Tool) -> &'static str {
    match tool {
        Tool::SetUpDeviceControl => SET_UP,
        Tool::RemoveDeviceControl => REMOVE,
        other => unreachable!("{other:?} is not a device control tool"),
    }
}

pub fn title(tool: Tool) -> &'static str {
    match tool {
        Tool::SetUpDeviceControl => "Set up control of a real device",
        Tool::RemoveDeviceControl => "Remove control of a real device",
        other => unreachable!("{other:?} is not a device control tool"),
    }
}

pub fn description(tool: Tool) -> &'static str {
    match tool {
        Tool::SetUpDeviceControl => {
            "Let Tether control a real iPhone or iPad (touches, typing, buttons and, on supported devices, live accessibility), not only mirror it, after the user approves, every time. Touches, keys and buttons then go to the device live over its own input service, which installs nothing and needs no team. With a team, Tether also builds its small test runner, signs it with the person's Apple developer team and installs it on this one device in the background, for the foreground app, arbitrary text input and a fallback when the device cannot provide describe_ui through live accessibility. Where the input service cannot be reached, the runner carries all input and a team is required (the first build takes a few minutes). The device must be connected, unlocked and in Developer Mode. team is the developer team ID (default: the one used last, else TETHER_DEVELOPMENT_TEAM). Use it only when the user asks; tools that need control say so when it is not set up."
        }
        Tool::RemoveDeviceControl => {
            "Stop Tether controlling a real iPhone or iPad: forgets the choice and uninstalls Tether's test runner from the device if it is there, after the user approves. The mirror keeps working; set_up_device_control turns control on again."
        }
        other => unreachable!("{other:?} is not a device control tool"),
    }
}

pub fn input_schema(tool: Tool) -> Map<String, Value> {
    let mut properties = Map::new();
    properties.insert(
        "device".into(),
        json!({"type": "string", "description": "The real iPhone or iPad, by id or name from list_devices."}),
    );
    if tool == Tool::SetUpDeviceControl {
        properties.insert(
            "team".into(),
            json!({"type": "string", "description": "The Apple developer team ID to sign the test runner with, such as the ten characters Xcode shows under Signing & Capabilities. Optional on a device that takes live input, where the runner adds fallback accessibility, foreground app detection and typing any text. Default: the team used last, else TETHER_DEVELOPMENT_TEAM."}),
        );
        properties.insert(
            "bundle_prefix".into(),
            json!({"type": "string", "description": "The start of the test runner's bundle identifier, for a team that cannot use Tether's own (such as com.example). Default: the one used last, else Tether's."}),
        );
    }
    let mut schema = Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), Value::Object(properties));
    schema.insert("required".into(), json!(["device"]));
    schema
}

// MARK: Parsing

impl ControlCall {
    pub fn parse(tool: Tool, args: &Args) -> Result<Self, ToolFailure> {
        // Only the device the call names is ever touched: never whichever one is booted.
        args.required_string("device")?;
        match tool {
            Tool::SetUpDeviceControl => {
                let team = args.non_empty("team")?.map(|t| t.trim().to_owned());
                if let Some(team) = &team
                    && !team.chars().all(|c| c.is_ascii_alphanumeric())
                {
                    return Err(ToolFailure::Invalid(format!(
                        "{SET_UP}: \"team\" is a developer team ID, letters and digits only, such as the one Xcode shows under Signing & Capabilities; \"{team}\" is not one."
                    )));
                }
                let bundle_prefix = args
                    .non_empty("bundle_prefix")?
                    .map(|p| p.trim().to_owned());
                if let Some(prefix) = &bundle_prefix
                    && !prefix
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
                {
                    return Err(ToolFailure::Invalid(format!(
                        "{SET_UP}: \"bundle_prefix\" is the start of a bundle identifier, such as com.example; \"{prefix}\" is not one."
                    )));
                }
                Ok(Self::SetUp {
                    team,
                    bundle_prefix,
                })
            }
            Tool::RemoveDeviceControl => Ok(Self::Remove),
            other => unreachable!("{other:?} is not a device control tool"),
        }
    }

    /// The line shown in the activity feed while the call runs.
    pub fn summary(&self) -> String {
        match self {
            Self::SetUp { .. } => "Set up control".into(),
            Self::Remove => "Remove control".into(),
        }
    }

    /// The question before the call: title, detail and what completes "The user declined to …".
    pub fn approval(&self, client: &str, device: &str) -> (String, String, String) {
        match self {
            Self::SetUp {
                team,
                bundle_prefix,
            } => {
                let signed = match team {
                    Some(team) => format!("signed with the developer team {team}"),
                    None => "signed with your developer team".to_owned(),
                };
                let prefix = bundle_prefix
                    .as_ref()
                    .map(|value| format!(" with bundle ID prefix {value}"))
                    .unwrap_or_default();
                let remember = if team.is_some() || bundle_prefix.is_some() {
                    " Tether remembers these signing choices for future setups on this host."
                } else {
                    ""
                };
                (
                    format!("Let Tether control {device}?"),
                    format!(
                        "{client} wants Tether to control {device}. Live input sends touches, keys and button presses without installing anything. With a team, Tether also installs its test runner{prefix}, {signed}, to read the screen and type any text. Devices without live input require the runner.{remember} Only this device is changed. Use Remove Control or `tether control off` to stop control and remove the runner."
                    ),
                    format!("let Tether control {device}"),
                )
            }
            Self::Remove => (
                format!("Stop Tether controlling {device}?"),
                format!(
                    "{client} wants Tether to stop controlling {device} and to uninstall Tether's test runner from it if it is there. Tether keeps mirroring it."
                ),
                format!("stop Tether controlling {device}"),
            ),
        }
    }
}

// MARK: Running

/// Why control cannot be set up or removed on `device`, before anyone is asked.
pub fn refusal(device: &DeviceDescriptor) -> Option<String> {
    let name = &device.name;
    if device.kind != DeviceKind::Physical {
        return Some(format!(
            "{name} is a simulator or emulator, which Tether controls without setting anything up; only a real iPhone or iPad needs set_up_device_control."
        ));
    }
    if !matches!(
        device.platform,
        DevicePlatform::Ios | DevicePlatform::IpadOs
    ) {
        return Some(format!(
            "{name} is not an iPhone or iPad; Tether controls only those among real devices."
        ));
    }
    if device.is_not_paired() {
        return Some(format!(
            "{name} is not paired with this Mac: connect it with a cable, unlock it and tap Trust, then try again."
        ));
    }
    None
}

fn app_host(host: &ToolHost) -> Result<&std::sync::Arc<dyn AppHost>, ToolFailure> {
    host.app
        .as_ref()
        .filter(|app| app.offers_device_control())
        .ok_or_else(|| {
            ToolFailure::Failed(
                "This Tether sets up control from its window: select the device and choose Set Up Control….".into(),
            )
        })
}

pub async fn run(
    host: &ToolHost,
    device: &DeviceDescriptor,
    call: &ControlCall,
    browser: bool,
) -> Result<ToolOutput, ToolFailure> {
    let app = app_host(host)?;
    if let Some(message) = refusal(device) {
        return Err(ToolFailure::Failed(message));
    }
    // Xcode and CoreDevice failures can include signing identities and paths on the host.
    let failure = |message: String| {
        ToolFailure::Failed(if browser {
            match call {
                ControlCall::SetUp { .. } => "Couldn’t set up control. Check that the device is connected and unlocked. For the test runner, check signing and Enable UI Automation.".into(),
                ControlCall::Remove => "Couldn’t remove control. Reconnect the device, unlock it and try again.".into(),
            }
        } else {
            message
        })
    };
    match call {
        ControlCall::SetUp {
            team,
            bundle_prefix,
        } => {
            let setup =
                app.set_up_device_control(&device.id, team.as_deref(), bundle_prefix.as_deref());
            // Dropping the host future cancels the Swift setup task, including a runner build.
            let text = super::session::unless_cancelled(setup)
                .await?
                .map_err(failure)?;
            Ok(ToolOutput::text(text).with_summary(format!("Set up control of {}", device.name)))
        }
        ControlCall::Remove => {
            // Consent is already gone even when uninstalling the runner failed. Keep the
            // underlying CoreDevice diagnostic for the CLI and agents only.
            let warning = app
                .remove_device_control(&device.id)
                .await
                .map_err(failure)?;
            let name = &device.name;
            let text = match warning {
                Some(reason) => {
                    let detail = if browser {
                        ".".to_owned()
                    } else {
                        format!(" from it: {reason}")
                    };
                    format!(
                        "Tether won't control {name} any more, but could not remove the test runner{detail} Delete the app named TetherDriverUITests-Runner on the device."
                    )
                }
                None => format!(
                    "Tether no longer controls {name}, and its test runner is off the device; the mirror keeps working."
                ),
            };
            Ok(ToolOutput::text(text).with_summary(format!("Removed control of {}", device.name)))
        }
    }
}

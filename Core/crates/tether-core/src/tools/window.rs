//! The tools that change what Tether's window shows: `select_device`, `start_mirroring`,
//! `stop_mirroring`, `reconnect_mirroring` and `remove_device_from_list`.
//!
//! They act on the app, not on the device, so they ask no one and take no turn on the device.
//! Agents rarely need them: every other tool reads and drives a device whether or not a window
//! shows it. They are for when the person asks to see a device, for a mirror that froze, and for
//! tidying the list.
//!
//! What can be checked here is checked before the app is asked: a mirror needs a running device,
//! and a real device cannot be removed from the list (it comes and goes with its cable). The app
//! answers with a sentence, which says so when no window shows the device.

use serde_json::{Map, Value, json};

use super::args::Args;
use super::catalog::Tool;
use super::{ToolFailure, ToolHost, ToolOutput};
use crate::model::{DeviceDescriptor, DeviceKind};
use crate::window::WindowAction;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowCall {
    pub action: WindowAction,
}

// MARK: Catalog entries

impl Tool {
    /// The tools a window host serves.
    pub fn is_window(self) -> bool {
        matches!(
            self,
            Self::SelectDevice
                | Self::StartMirroring
                | Self::StopMirroring
                | Self::ReconnectMirroring
                | Self::RemoveDeviceFromList
        )
    }
}

pub fn action(tool: Tool) -> WindowAction {
    match tool {
        Tool::SelectDevice => WindowAction::SelectDevice,
        Tool::StartMirroring => WindowAction::StartMirroring,
        Tool::StopMirroring => WindowAction::StopMirroring,
        Tool::ReconnectMirroring => WindowAction::ReconnectMirroring,
        Tool::RemoveDeviceFromList => WindowAction::RemoveFromList,
        other => unreachable!("{other:?} is not a window tool"),
    }
}

pub fn name(tool: Tool) -> &'static str {
    match tool {
        Tool::SelectDevice => "select_device",
        Tool::StartMirroring => "start_mirroring",
        Tool::StopMirroring => "stop_mirroring",
        Tool::ReconnectMirroring => "reconnect_mirroring",
        Tool::RemoveDeviceFromList => "remove_device_from_list",
        other => unreachable!("{other:?} is not a window tool"),
    }
}

pub fn title(tool: Tool) -> &'static str {
    match tool {
        Tool::SelectDevice => "Select device in Tether",
        Tool::StartMirroring => "Start mirroring",
        Tool::StopMirroring => "Stop mirroring",
        Tool::ReconnectMirroring => "Reconnect mirroring",
        Tool::RemoveDeviceFromList => "Remove device from list",
        other => unreachable!("{other:?} is not a window tool"),
    }
}

pub fn description(tool: Tool) -> &'static str {
    match tool {
        Tool::SelectDevice => {
            "Show a device in Tether's window by selecting it in the sidebar, as clicking it does. Rarely needed: every other tool works on a device whether or not the window shows it. Use it when the user asks to see a device, or to put the device you are working on in front of them. It changes only what Tether shows, not the device. The result says so when Tether's window is closed."
        }
        Tool::StartMirroring => {
            "Start the live mirror of a booted device in Tether's window, as Start Mirroring does. Rarely needed: the mirror is for the person watching, and agents never need it (screenshot and describe_ui read the device directly). Use it when the user asks, or to undo stop_mirroring. The result says so when no window shows the device."
        }
        Tool::StopMirroring => {
            "Stop the live mirror of a booted device in Tether's window, as Stop Mirroring does. The device keeps running and every tool still works on it. Use it only when the user asks, for example to spare the Mac while an agent works; start_mirroring starts it again."
        }
        Tool::ReconnectMirroring => {
            "Drop the connection behind a booted device's mirror and open a fresh one, as Reconnect in Tether's toolbar does. Use it when the user says the mirror is frozen, black or stopped updating; it does not restart the device or its apps. Not needed for the tools to work."
        }
        Tool::RemoveDeviceFromList => {
            "Remove a simulator or an Android emulator from Tether's device list, as Remove from List does. It is not deleted: list_devices still shows it, the list shows it again while it runs, and the user can put it back in Settings ▸ Simulators ▸ Removed Devices. Real devices cannot be removed; they come and go with their cable. Use it only when the user asks to tidy the list; delete_simulator deletes a simulator for good."
        }
        other => unreachable!("{other:?} is not a window tool"),
    }
}

pub fn input_schema(tool: Tool) -> Map<String, Value> {
    let mut properties = Map::new();
    let mut required: Vec<&str> = Vec::new();
    match tool {
        Tool::SelectDevice
        | Tool::StartMirroring
        | Tool::StopMirroring
        | Tool::ReconnectMirroring => {
            properties.insert(
                "device".into(),
                json!({"type": "string", "description": "Device id or name from list_devices. Optional when exactly one device is booted."}),
            );
        }
        Tool::RemoveDeviceFromList => {
            required.push("device");
            properties.insert(
                "device".into(),
                json!({"type": "string", "description": "Id or name of the simulator or emulator to remove from the list, from list_devices. Required."}),
            );
        }
        other => unreachable!("{other:?} is not a window tool"),
    }
    let mut schema = Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), Value::Object(properties));
    schema.insert("required".into(), json!(required));
    schema
}

// MARK: Parsing

impl WindowCall {
    pub fn parse(tool: Tool, args: &Args) -> Result<Self, ToolFailure> {
        if tool == Tool::RemoveDeviceFromList {
            // `device` is read by the caller; here it only has to be there, so a call can never
            // remove whichever device happens to be booted.
            args.required_string("device")?;
        }
        Ok(Self {
            action: action(tool),
        })
    }

    /// The line shown in the activity feed while the call runs.
    pub fn summary(&self) -> String {
        match self.action {
            WindowAction::SelectDevice => "Select device in Tether",
            WindowAction::StartMirroring => "Start mirroring",
            WindowAction::StopMirroring => "Stop mirroring",
            WindowAction::ReconnectMirroring => "Reconnect mirroring",
            WindowAction::RemoveFromList => "Remove device from list",
        }
        .into()
    }
}

// MARK: Running

/// Why the window cannot do `action` for `device`, before the app is asked.
fn refusal(action: WindowAction, device: &DeviceDescriptor) -> Option<String> {
    let name = &device.name;
    match action {
        WindowAction::StartMirroring
        | WindowAction::StopMirroring
        | WindowAction::ReconnectMirroring
            if !device.is_booted() =>
        {
            Some(format!(
                "{name} is not running, so it has no mirror; boot_device starts it."
            ))
        }
        WindowAction::RemoveFromList if device.kind == DeviceKind::Physical => Some(format!(
            "{name} is a real device, and only simulators and emulators can be removed from Tether's list; a real device leaves the list when it is unplugged."
        )),
        _ => None,
    }
}

pub async fn run(
    host: &ToolHost,
    device: &DeviceDescriptor,
    call: &WindowCall,
) -> Result<ToolOutput, ToolFailure> {
    let window = host.window.as_ref().ok_or_else(|| {
        ToolFailure::Failed("This Tether has no window to show devices in.".into())
    })?;
    if let Some(message) = refusal(call.action, device) {
        return Err(ToolFailure::Failed(message));
    }
    let text = window
        .perform(call.action, &device.id)
        .await
        .map_err(ToolFailure::Failed)?;
    let summary = match call.action {
        WindowAction::SelectDevice => format!("Select {} in Tether", device.name),
        WindowAction::StartMirroring => format!("Start mirroring {}", device.name),
        WindowAction::StopMirroring => format!("Stop mirroring {}", device.name),
        WindowAction::ReconnectMirroring => format!("Reconnect mirroring {}", device.name),
        WindowAction::RemoveFromList => format!("Remove {} from the list", device.name),
    };
    Ok(ToolOutput::text(text).with_summary(summary))
}

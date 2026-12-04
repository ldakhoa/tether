//! `create_simulator` and `delete_simulator`: make a simulator, and remove one with everything
//! on it.
//!
//! Creating costs nothing and is undone by deleting, so it asks no one; the new simulator is
//! left shut down, because booting it is `boot_device`'s job and takes minutes of a Mac's memory.
//! Deleting erases every app and all data on the simulator for good, so the user is asked
//! first, by name, and the answer is never remembered for the session: allowing one deletion
//! must not allow the next.
//!
//! Only simulators can be created or deleted. A real device or an emulator is refused with a
//! sentence saying so, before anyone is asked.
//!
//! A simulator made with `temporary` belongs to the connection that made it: Tether deletes it
//! when that connection closes, without asking, because it was made for that session and holds
//! nothing of the person's. That same connection may delete it early without being asked too;
//! any other simulator, or another connection, still asks.

use serde_json::{Map, Value, json};

use super::args::Args;
use super::catalog::Tool;
use super::{ToolFailure, ToolHost, ToolOutput};
use crate::model::{DeviceDescriptor, DeviceError, DeviceKind, DevicePlatform, DeviceState};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimulatorsCall {
    Create {
        name: String,
        /// A device type name such as "iPhone 17 Pro", or its identifier.
        model: String,
        /// A runtime version such as "26.3"; `None` is the newest that fits the model.
        os_version: Option<String>,
        /// Made for this connection's session: deleted with the connection.
        temporary: bool,
    },
    Delete,
}

// MARK: Catalog entries

impl Tool {
    pub fn is_simulators(self) -> bool {
        matches!(self, Self::CreateSimulator | Self::DeleteSimulator)
    }
}

pub fn name(tool: Tool) -> &'static str {
    match tool {
        Tool::CreateSimulator => "create_simulator",
        Tool::DeleteSimulator => "delete_simulator",
        other => unreachable!("{other:?} is not a simulator-management tool"),
    }
}

pub fn title(tool: Tool) -> &'static str {
    match tool {
        Tool::CreateSimulator => "Create simulator",
        Tool::DeleteSimulator => "Delete simulator",
        other => unreachable!("{other:?} is not a simulator-management tool"),
    }
}

pub fn description(tool: Tool) -> &'static str {
    match tool {
        Tool::CreateSimulator => {
            "Create a new simulator without starting it; boot_device starts it. model is a device type name such as \"iPhone 17 Pro\" or \"iPad (A16)\", or its identifier; os_version picks the runtime, for example \"26.3\", and defaults to the newest runtime that supports the model. A name or version that matches nothing fails with the choices there are. Returns the new simulator's id and name; pass either as device to the other tools. It stays on this Mac until delete_simulator removes it, unless temporary is true: then Tether deletes it, without asking, when this connection closes or Tether quits, and this connection may delete it early without being asked."
        }
        Tool::DeleteSimulator => {
            "Delete a simulator and everything in it, apps and data, after the user approves; this cannot be undone. A booted simulator is shut down first, and the result says so. Only simulators can be deleted: a real device or an Android emulator is refused. device is required, so a call can never delete whichever simulator happens to be booted."
        }
        other => unreachable!("{other:?} is not a simulator-management tool"),
    }
}

pub fn input_schema(tool: Tool) -> Map<String, Value> {
    let mut properties = Map::new();
    let mut required: Vec<&str> = Vec::new();
    match tool {
        Tool::CreateSimulator => {
            required.extend(["name", "model"]);
            properties.insert(
                "name".into(),
                json!({"type": "string", "description": "The new simulator's name, as list_devices will show it."}),
            );
            properties.insert(
                "model".into(),
                json!({"type": "string", "description": "Device type: a name such as \"iPhone 17 Pro\" (case does not matter) or an identifier such as com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro."}),
            );
            properties.insert(
                "os_version".into(),
                json!({"type": "string", "description": "Runtime version such as \"26.3\" or \"18.6\". Default: the newest installed runtime that supports the model."}),
            );
            properties.insert(
                "temporary".into(),
                json!({"type": "boolean", "description": "Make the simulator for this session only: Tether deletes it, without asking, when this connection closes or Tether quits. Default: false."}),
            );
        }
        Tool::DeleteSimulator => {
            required.push("device");
            properties.insert(
                "device".into(),
                json!({"type": "string", "description": "Id or name of the simulator to delete, from list_devices. Required."}),
            );
        }
        other => unreachable!("{other:?} is not a simulator-management tool"),
    }
    let mut schema = Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), Value::Object(properties));
    schema.insert("required".into(), json!(required));
    schema
}

// MARK: Parsing

impl SimulatorsCall {
    pub fn parse(tool: Tool, args: &Args) -> Result<Self, ToolFailure> {
        let text = |key: &str| -> Result<String, ToolFailure> {
            let value = args.required_string(key)?;
            let value = value.trim();
            if value.is_empty() {
                return Err(args.required_error(key));
            }
            Ok(value.to_owned())
        };
        Ok(match tool {
            Tool::CreateSimulator => {
                let name = text("name")?;
                if name.chars().any(char::is_control) {
                    return Err(args.invalid("name", "a name without control characters"));
                }
                Self::Create {
                    name,
                    model: text("model")?,
                    os_version: args
                        .string("os_version")?
                        .map(|version| version.trim().to_owned())
                        .filter(|version| !version.is_empty()),
                    temporary: args.bool("temporary")?.unwrap_or(false),
                }
            }
            Tool::DeleteSimulator => {
                // `device` is read by the caller; here it only has to be there.
                args.required_string("device")?;
                Self::Delete
            }
            other => unreachable!("{other:?} is not a simulator-management tool"),
        })
    }

    /// The line shown in the activity feed while the call runs.
    pub fn summary(&self) -> String {
        match self {
            Self::Create { name, .. } => format!("Create simulator {name}"),
            Self::Delete => "Delete simulator".into(),
        }
    }

    /// For the call that asks first: the question (title, detail) and what is being allowed. A
    /// device that is not a simulator is refused here, so nobody is asked about something that
    /// cannot happen.
    pub fn approval(
        &self,
        client: &str,
        device: &DeviceDescriptor,
    ) -> Result<Option<(String, String, String)>, ToolFailure> {
        let Self::Delete = self else {
            return Ok(None);
        };
        refuse_unless_simulator(device)?;
        let name = &device.name;
        let id = &device.id;
        let booted = if is_running(device) {
            " It is running, so it is shut down first."
        } else {
            ""
        };
        Ok(Some((
            format!("Delete the simulator {name}?"),
            format!(
                "{client} wants to delete the simulator {name} ({id}). Every app and all the data on it are erased, and it cannot be undone.{booted}"
            ),
            format!("delete the simulator {name}"),
        )))
    }
}

fn is_running(device: &DeviceDescriptor) -> bool {
    matches!(device.state, DeviceState::Booted | DeviceState::Booting)
}

fn refuse_unless_simulator(device: &DeviceDescriptor) -> Result<(), ToolFailure> {
    let what = match (device.kind, device.platform) {
        (DeviceKind::Simulator, _) => return Ok(()),
        (DeviceKind::Emulator, _) | (_, DevicePlatform::Android) => "an Android emulator",
        (DeviceKind::Physical, _) => "a real device",
    };
    Err(ToolFailure::Failed(format!(
        "delete_simulator deletes simulators only, and {} is {what}. Nothing was deleted.",
        device.name
    )))
}

// MARK: Running

/// What the result of `create_simulator` says of a temporary simulator.
pub const TEMPORARY_NOTE: &str = "It is temporary: Tether deletes it, without asking, when this connection closes or Tether quits.";

/// `owner` is the connection making the call, who owns a simulator made as temporary.
pub async fn run(
    host: &ToolHost,
    owner: crate::temporary::Owner,
    device: Option<&DeviceDescriptor>,
    call: &SimulatorsCall,
) -> Result<ToolOutput, ToolFailure> {
    match call {
        SimulatorsCall::Create {
            name,
            model,
            os_version,
            temporary,
        } => {
            let created = host
                .registry
                .create_simulator(name, model, os_version.as_deref(), *temporary)
                .await
                .map_err(|error| match error {
                    DeviceError::Unsupported(_) => ToolFailure::Failed(
                        "Simulators cannot be created here: this Mac has none.".into(),
                    ),
                    other => ToolFailure::from(other),
                })?;
            let temporary_note = if *temporary {
                host.temporary.track(owner, &created.id);
                format!(" {TEMPORARY_NOTE}")
            } else {
                String::new()
            };
            Ok(ToolOutput::text(format!(
                "Created the simulator \"{}\" ({} on {} {}), id {}. It is shut down; boot_device starts it.{temporary_note}",
                created.name,
                created.model_name,
                created.platform.as_str(),
                created.os_version,
                created.id
            ))
            .with_summary(format!("Create simulator {}", created.name)))
        }
        SimulatorsCall::Delete => {
            let device = device.ok_or_else(|| {
                ToolFailure::Invalid("delete_simulator: \"device\" is required.".into())
            })?;
            refuse_unless_simulator(device)?;
            let mut shut_down = false;
            if is_running(device) {
                host.registry.shutdown(&device.id).await?;
                shut_down = true;
            }
            host.registry.delete_device(&device.id).await?;
            host.temporary.forget(&device.id);
            let note = if shut_down {
                " It was running, so it was shut down first."
            } else {
                ""
            };
            Ok(ToolOutput::text(format!(
                "Deleted the simulator \"{}\" ({}) with every app and all the data on it.{note}",
                device.name, device.id
            ))
            .with_summary(format!("Delete simulator {}", device.name)))
        }
    }
}

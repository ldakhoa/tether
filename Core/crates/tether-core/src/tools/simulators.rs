//! `create_simulator` and `delete_simulator`: make a simulator, and remove one with everything
//! on it; and `list_simulator_models`, which reads what `create_simulator` can make.
//!
//! Creating costs nothing and is undone by deleting, so it asks no one; the new simulator is
//! left shut down, because booting it is `boot_device`'s job and takes minutes of a Mac's memory.
//! Deleting erases every app and all data on the simulator for good, so the user is asked
//! first, by name, and the answer is never remembered for the session: allowing one deletion
//! must not allow the next.
//!
//! `create_simulator` also makes Android emulators when the Mac has an Android SDK: the catalog
//! lists Tether's Android device profiles and the installed system images, and a profile passed
//! as `model` makes an AVD the way Tether's New Android Emulator sheet does. Only simulators can
//! be deleted: a real device or an emulator is refused with a sentence saying so, before anyone is
//! asked.
//!
//! `wipe_emulator_data` erases a stopped Android emulator's apps and data so it starts as new,
//! keeping the emulator and its settings. It erases data for good, so it asks the person the same
//! way `delete_simulator` does, every time; it is refused, before anyone is asked, for anything
//! but an emulator and for an emulator that is running.
//!
//! A simulator made with `temporary` belongs to the connection that made it: Tether deletes it
//! when that connection closes, without asking, because it was made for that session and holds
//! nothing of the person's. That same connection may delete it early without being asked too;
//! any other simulator, or another connection, still asks.

use serde_json::{Map, Value, json};

use super::args::Args;
use super::catalog::Tool;
use super::{ToolFailure, ToolHost, ToolOutput};
use crate::model::{
    DeviceDescriptor, DeviceError, DeviceKind, DevicePlatform, DeviceState, SimulatorCatalog,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimulatorsCall {
    Create {
        name: String,
        /// A device type name such as "iPhone 17 Pro" or an Android profile such as "Pixel 9",
        /// or its identifier.
        model: String,
        /// A runtime version such as "26.3", or a system image's id; `None` is the newest that
        /// fits the model.
        os_version: Option<String>,
        /// Made for this connection's session: deleted with the connection.
        temporary: bool,
    },
    Delete,
    /// Erase an Android emulator's apps and data.
    WipeData,
    /// The device types and the runtimes that run each.
    ListModels {
        json: bool,
    },
}

// MARK: Catalog entries

impl Tool {
    pub fn is_simulators(self) -> bool {
        matches!(
            self,
            Self::CreateSimulator
                | Self::DeleteSimulator
                | Self::ListSimulatorModels
                | Self::WipeEmulatorData
        )
    }
}

pub fn name(tool: Tool) -> &'static str {
    match tool {
        Tool::CreateSimulator => "create_simulator",
        Tool::DeleteSimulator => "delete_simulator",
        Tool::ListSimulatorModels => "list_simulator_models",
        Tool::WipeEmulatorData => "wipe_emulator_data",
        other => unreachable!("{other:?} is not a simulator-management tool"),
    }
}

pub fn title(tool: Tool) -> &'static str {
    match tool {
        Tool::CreateSimulator => "Create simulator",
        Tool::DeleteSimulator => "Delete simulator",
        Tool::ListSimulatorModels => "List simulator models",
        Tool::WipeEmulatorData => "Wipe emulator data",
        other => unreachable!("{other:?} is not a simulator-management tool"),
    }
}

pub fn description(tool: Tool) -> &'static str {
    match tool {
        Tool::CreateSimulator => {
            "Create a new simulator, or an Android emulator, without starting it; boot_device starts it. model is a device type name such as \"iPhone 17 Pro\" or \"iPad (A16)\", an Android device profile such as \"Pixel 9\", or its identifier; os_version picks the runtime, for example \"26.3\" or an Android system image's id, and defaults to the newest runtime that supports the model. list_simulator_models lists the device types and the runtimes that run each; a name or version that matches nothing fails with the choices there are. An Android emulator's AVD ID is made from its name (letters, digits, . - _, other characters become _), so the name needs a letter or digit, and a name whose AVD ID is taken is refused. Returns the new device's id and name; pass either as device to the other tools. It stays on this Mac until delete_simulator removes it, unless temporary is true: then Tether deletes it, without asking, when this connection closes or Tether quits, and this connection may delete it early without being asked."
        }
        Tool::DeleteSimulator => {
            "Delete a simulator and everything in it, apps and data, after the user approves; this cannot be undone. A booted simulator is shut down first, and the result says so. Only simulators can be deleted: a real device or an Android emulator is refused. device is required, so a call can never delete whichever simulator happens to be booted."
        }
        Tool::WipeEmulatorData => {
            "Erase a stopped Android emulator's apps and data, after the user approves, so it starts as new on its next boot; this cannot be undone. The emulator, its name, its hardware and its system image stay. It must be shut down: a running emulator is refused, so shutdown_device it first. Only Android emulators can be wiped; a simulator or a real device is refused. device is required, so a call can never wipe whichever emulator happens to be booted."
        }
        Tool::ListSimulatorModels => {
            "List the simulator device types create_simulator can make on this Mac, grouped by platform (iOS for iPhones, iPadOS, watchOS, tvOS, visionOS, and android for Android emulators when the Mac has an Android SDK), each with the installed OS versions or Android system images that can run it, newest first. A device type no installed runtime runs is left out, and so is a runtime for a type it cannot run. Takes no device. format json returns {\"models\": [{\"id\", \"name\", \"platform\", \"hardware\" (Android profiles only), \"runtimes\": [runtime ids, newest first]}], \"runtimes\": [{\"id\", \"name\", \"platform\", \"version\"}], \"unavailable\": [{\"platform\", \"reason\"}]}; either id can be passed to create_simulator as model or os_version, and unavailable says why a platform cannot be made now (Android with no system image installed)."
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
                json!({"type": "string", "description": "Device type: a name such as \"iPhone 17 Pro\" or the Android profile \"Pixel 9\" (case does not matter), or an identifier such as com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro."}),
            );
            properties.insert(
                "os_version".into(),
                json!({"type": "string", "description": "Runtime version such as \"26.3\" or \"18.6\", or for Android a system image id from list_simulator_models. Default: the newest installed runtime that supports the model."}),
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
        Tool::WipeEmulatorData => {
            required.push("device");
            properties.insert(
                "device".into(),
                json!({"type": "string", "description": "Id or name of the stopped Android emulator to wipe, from list_devices. Required."}),
            );
        }
        Tool::ListSimulatorModels => {
            properties.insert(
                "format".into(),
                json!({"type": "string", "enum": ["text", "json"], "description": "text (default) or json."}),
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
            Tool::WipeEmulatorData => {
                args.required_string("device")?;
                Self::WipeData
            }
            Tool::ListSimulatorModels => Self::ListModels {
                json: args.choice("format", &["text", "json"])? == Some("json"),
            },
            other => unreachable!("{other:?} is not a simulator-management tool"),
        })
    }

    /// The line shown in the activity feed while the call runs.
    pub fn summary(&self) -> String {
        match self {
            Self::Create { name, .. } => format!("Create simulator {name}"),
            Self::Delete => "Delete simulator".into(),
            Self::WipeData => "Wipe emulator data".into(),
            Self::ListModels { .. } => "List simulator models".into(),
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
        if let Self::WipeData = self {
            refuse_unless_stopped_emulator(device)?;
            let name = &device.name;
            let id = &device.id;
            return Ok(Some((
                format!("Wipe the data of the emulator {name}?"),
                format!(
                    "{client} wants to wipe the Android emulator {name} ({id}). Every app and all the data on it are erased, and it cannot be undone. The emulator and its settings stay, and it starts as new on its next boot."
                ),
                format!("wipe the emulator {name}"),
            )));
        }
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

/// Only a stopped Android emulator can be wiped. Checked before anyone is asked, and again
/// before it runs.
fn refuse_unless_stopped_emulator(device: &DeviceDescriptor) -> Result<(), ToolFailure> {
    let name = &device.name;
    if device.kind != DeviceKind::Emulator {
        let what = match device.kind {
            DeviceKind::Simulator => "a simulator",
            _ => "a real device",
        };
        return Err(ToolFailure::Failed(format!(
            "wipe_emulator_data wipes Android emulators only, and {name} is {what}. Nothing was erased."
        )));
    }
    if device.state != DeviceState::Shutdown {
        return Err(ToolFailure::Failed(format!(
            "{name} is not shut down, so its data cannot be wiped; shutdown_device it first. Nothing was erased."
        )));
    }
    Ok(())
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
            let what = if created.platform == DevicePlatform::Android {
                "Android emulator"
            } else {
                "simulator"
            };
            Ok(ToolOutput::text(format!(
                "Created the {what} \"{}\" ({} on {} {}), id {}. It is shut down; boot_device starts it.{temporary_note}",
                created.name,
                created.model_name,
                platform_name(created.platform),
                created.os_version,
                created.id
            ))
            .with_summary(format!("Create {what} {}", created.name)))
        }
        SimulatorsCall::ListModels { json } => {
            let catalog = host
                .registry
                .simulator_catalog()
                .await
                .map_err(|error| match error {
                    DeviceError::Unsupported(_) => ToolFailure::Failed(
                        "Simulators cannot be created here: this Mac has none.".into(),
                    ),
                    other => ToolFailure::from(other),
                })?;
            let text = if *json {
                catalog_json(&catalog).to_string()
            } else {
                catalog_text(&catalog)
            };
            Ok(ToolOutput::text(text).with_summary("List simulator models".to_owned()))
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
        SimulatorsCall::WipeData => {
            let device = device.ok_or_else(|| {
                ToolFailure::Invalid("wipe_emulator_data: \"device\" is required.".into())
            })?;
            refuse_unless_stopped_emulator(device)?;
            host.registry.wipe_device_data(&device.id).await?;
            Ok(ToolOutput::text(format!(
                "Wiped the Android emulator \"{}\" ({}): every app and all the data on it are gone, and it starts as new on its next boot. boot_device starts it.",
                device.name, device.id
            ))
            .with_summary(format!("Wipe emulator {}", device.name)))
        }
    }
}

/// The new simulator's id in `create_simulator`'s answer ("…, id <id>. It is shut down…"). The
/// last ", id " is the one: the name may hold the same words.
pub fn created_simulator_id(answer: &str) -> Option<&str> {
    let after = &answer[answer.rfind(", id ")? + ", id ".len()..];
    let id = after.split_whitespace().next()?.trim_end_matches('.');
    (!id.is_empty()).then_some(id)
}

/// A platform as a heading or in a sentence: "iOS", "Android".
fn platform_name(platform: DevicePlatform) -> &'static str {
    match platform {
        DevicePlatform::Android => "Android",
        other => other.as_str(),
    }
}

/// `list_simulator_models` with `format` json.
pub fn catalog_json(catalog: &SimulatorCatalog) -> Value {
    json!({
        "models": catalog.models.iter().map(|model| {
            let mut entry = json!({
                "id": model.id,
                "name": model.name,
                "platform": model.platform.as_str(),
                "runtimes": model.runtime_ids,
            });
            if let Some(hardware) = &model.hardware {
                entry["hardware"] = json!(hardware);
            }
            entry
        }).collect::<Vec<_>>(),
        "runtimes": catalog.runtimes.iter().map(|runtime| json!({
            "id": runtime.id,
            "name": runtime.name,
            "platform": runtime.platform.as_str(),
            "version": runtime.version,
        })).collect::<Vec<_>>(),
        "unavailable": catalog.unavailable.iter().map(|entry| json!({
            "platform": entry.platform.as_str(),
            "reason": entry.reason,
        })).collect::<Vec<_>>(),
    })
}

/// `list_simulator_models` as text: one block per platform, a line per device type with the
/// versions that run it.
pub fn catalog_text(catalog: &SimulatorCatalog) -> String {
    let unavailable: String = catalog
        .unavailable
        .iter()
        .map(|entry| format!("\n\n{}: {}", platform_name(entry.platform), entry.reason))
        .collect();
    if catalog.models.is_empty() {
        return format!(
            "No simulator can be created here: no installed simulator runtime runs any device type. Install one in Xcode > Settings > Components.{unavailable}"
        );
    }
    let version = |id: &String| {
        catalog
            .runtimes
            .iter()
            .find(|runtime| &runtime.id == id)
            .map_or_else(|| id.clone(), |runtime| runtime.version.clone())
    };
    let mut platforms: Vec<DevicePlatform> = Vec::new();
    for model in &catalog.models {
        if !platforms.contains(&model.platform) {
            platforms.push(model.platform);
        }
    }
    let mut text = String::from(
        "Simulator device types that can be created here, each with the OS versions that run it, newest first. Pass a name as model and a version as os_version to create_simulator.",
    );
    for platform in platforms {
        text.push_str(&format!("\n\n{}", platform_name(platform)));
        if platform == DevicePlatform::Android {
            // Several images share a version (Google APIs, Google Play), so they are listed by id.
            text.push_str(
                "\nAndroid emulators: pass a profile as model and a system image id as os_version.",
            );
            for model in catalog.models.iter().filter(|m| m.platform == platform) {
                let hardware = model
                    .hardware
                    .as_ref()
                    .map_or_else(String::new, |hardware| format!(" ({hardware})"));
                text.push_str(&format!("\n- {}{hardware}", model.name));
            }
            let images = catalog
                .runtimes
                .iter()
                .filter(|runtime| runtime.platform == platform);
            for image in images {
                text.push_str(&format!("\n- system image {}: {}", image.id, image.name));
            }
            continue;
        }
        for model in catalog.models.iter().filter(|m| m.platform == platform) {
            let versions: Vec<String> = model.runtime_ids.iter().map(version).collect();
            text.push_str(&format!("\n- {}: {}", model.name, versions.join(", ")));
        }
    }
    text.push_str(&unavailable);
    text
}

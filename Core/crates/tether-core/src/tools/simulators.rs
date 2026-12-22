//! Managing Apple simulators and Android emulators.
//!
//! Creating costs nothing and is undone by deleting, so it asks no one; the new simulator is
//! left shut down, because booting it is `boot_device`'s job and takes minutes of a Mac's memory.
//! Deleting erases every app and all data on the simulator or emulator for good, so the user is
//! asked first, by name, and the answer is never remembered for the session: allowing one
//! deletion must not allow the next.
//!
//! `clone_simulator` copies a shut-down Apple simulator into the same device set. The copy
//! gets a new id and stays until deleted. `erase_simulator` resets the original's contents
//! and settings while keeping its id. It always asks, even for a temporary simulator.
//!
//! `create_simulator` also makes Android emulators when the Mac has an Android SDK: the catalog
//! lists Tether's Android device profiles and the installed system images, and a profile passed
//! as `model` makes an AVD the way Tether's New Android Emulator sheet does. `delete_simulator`
//! deletes an Android emulator too (its AVD, with its apps and data), as Delete… in Tether's own
//! menu does; a real device is refused with a sentence saying so, before anyone is asked.
//!
//! `rename_simulator` changes the name a simulator or an Android emulator is listed under, as the
//! Mac app's Rename… does. Its identifier stays (a simulator's UDID, an emulator's AVD ID), so
//! whatever starts it by id keeps working; it works whether the device is running or not, and
//! erases nothing, so it asks no one. A real device is refused: its name is set on the device.
//!
//! `wipe_emulator_data` erases a stopped Android emulator's apps and data so it starts as new,
//! keeping the emulator and its settings. It erases data for good, so it asks the person the same
//! way `delete_simulator` does, every time; it is refused, before anyone is asked, for anything
//! but an emulator and for an emulator that is running.
//!
//! `edit_emulator` reads a stopped Android emulator's settings (name, memory, processor cores,
//! internal storage, boot option) and changes any of them but the storage for its next start;
//! `duplicate_emulator` copies a stopped emulator, apps and data, under a new name and AVD ID.
//! Neither erases or overwrites anything (a taken AVD ID is refused, and the backend copies into a
//! folder of its own before the copy appears), so like `create_simulator` they ask no one. Both are
//! refused, before they run, for anything but an Android emulator and for an emulator that is
//! running. Memory and cores are bounded here ([`EMULATOR_MEMORY_MB`], [`EMULATOR_CORES`]) as well as
//! by the backend, which also holds cores to this Mac's.
//!
//! `list_simulator_runtimes` lists the installed simulator runtimes and whether each has a shared
//! cache on this Mac; `describe_simulator` tells how one simulator runs (slim or full, its runtime
//! and that runtime's cache). `build_shared_cache` builds a runtime's cache, which takes minutes
//! and about 4 GB of disk, so it asks the person first; nothing is erased.
//!
//! A simulator made with `temporary` belongs to the connection that made it: Tether deletes it
//! when that connection closes, without asking, because it was made for that session and holds
//! nothing of the person's. That same connection may delete it early without being asked too;
//! any other simulator, or another connection, still asks.

use serde_json::{Map, Value, json};

use super::args::Args;
use super::call::ToolCall;
use super::catalog::Tool;
use super::{ToolFailure, ToolHost, ToolOutput};
use crate::model::{
    DeviceDescriptor, DeviceError, DeviceKind, DevicePlatform, DeviceState, EmulatorBootOption,
    EmulatorConfiguration, SharedCacheStatus, SimulatorCatalog, SimulatorRuntimeCache,
};

/// The memory `edit_emulator` accepts, in MB.
pub const EMULATOR_MEMORY_MB: std::ops::RangeInclusive<u32> = 512..=65_536;
/// The processor cores `edit_emulator` accepts; the backend also holds them to this Mac's.
pub const EMULATOR_CORES: std::ops::RangeInclusive<u32> = 1..=64;
/// The longest name for a renamed or copied simulator or emulator, in characters.
pub const MAX_EMULATOR_NAME: usize = 128;

/// What `edit_emulator` changes; `None` keeps the current value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmulatorChanges {
    pub name: Option<String>,
    pub memory_mb: Option<u32>,
    pub cores: Option<u32>,
    pub boot: Option<EmulatorBootOption>,
}

impl EmulatorChanges {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    /// `current` with these changes made.
    pub fn applied_to(&self, current: &EmulatorConfiguration) -> EmulatorConfiguration {
        EmulatorConfiguration {
            name: self.name.clone().unwrap_or_else(|| current.name.clone()),
            memory_mb: self.memory_mb.unwrap_or(current.memory_mb),
            cores: self.cores.unwrap_or(current.cores),
            storage_mb: current.storage_mb,
            boot: self.boot.unwrap_or(current.boot),
        }
    }
}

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
    /// Change the name a simulator or an Android emulator is listed under.
    Rename {
        name: String,
    },
    /// Copy a shut-down Apple simulator, including its apps and data.
    Clone {
        name: String,
    },
    /// Reset a shut-down Apple simulator's contents and settings.
    Erase,
    Delete,
    /// Erase an Android emulator's apps and data.
    WipeData,
    /// The device types and the runtimes that run each.
    ListModels {
        json: bool,
    },
    /// Read a stopped Android emulator's settings, and change those given.
    Edit {
        changes: EmulatorChanges,
        json: bool,
    },
    /// Copy a stopped Android emulator under a new name.
    Duplicate {
        name: String,
    },
    /// The installed simulator runtimes and their shared caches.
    ListRuntimes {
        json: bool,
    },
    /// How one simulator runs: slim or full, its runtime and that runtime's cache.
    Describe {
        json: bool,
    },
    /// Build a runtime's shared cache: the runtime named, or the device's when `None`.
    BuildSharedCache {
        runtime: Option<String>,
    },
}

// MARK: Catalog entries

impl Tool {
    pub fn is_simulators(self) -> bool {
        matches!(
            self,
            Self::CreateSimulator
                | Self::RenameSimulator
                | Self::CloneSimulator
                | Self::EraseSimulator
                | Self::DeleteSimulator
                | Self::ListSimulatorModels
                | Self::WipeEmulatorData
                | Self::EditEmulator
                | Self::DuplicateEmulator
                | Self::ListSimulatorRuntimes
                | Self::DescribeSimulator
                | Self::BuildSharedCache
        )
    }
}

pub fn name(tool: Tool) -> &'static str {
    match tool {
        Tool::CreateSimulator => "create_simulator",
        Tool::RenameSimulator => "rename_simulator",
        Tool::CloneSimulator => "clone_simulator",
        Tool::EraseSimulator => "erase_simulator",
        Tool::DeleteSimulator => "delete_simulator",
        Tool::ListSimulatorModels => "list_simulator_models",
        Tool::WipeEmulatorData => "wipe_emulator_data",
        Tool::EditEmulator => "edit_emulator",
        Tool::DuplicateEmulator => "duplicate_emulator",
        Tool::ListSimulatorRuntimes => "list_simulator_runtimes",
        Tool::DescribeSimulator => "describe_simulator",
        Tool::BuildSharedCache => "build_shared_cache",
        other => unreachable!("{other:?} is not a simulator-management tool"),
    }
}

pub fn title(tool: Tool) -> &'static str {
    match tool {
        Tool::CreateSimulator => "Create simulator",
        Tool::RenameSimulator => "Rename simulator",
        Tool::CloneSimulator => "Clone simulator",
        Tool::EraseSimulator => "Erase simulator",
        Tool::DeleteSimulator => "Delete simulator",
        Tool::ListSimulatorModels => "List simulator models",
        Tool::WipeEmulatorData => "Wipe emulator data",
        Tool::EditEmulator => "Edit emulator",
        Tool::DuplicateEmulator => "Duplicate emulator",
        Tool::ListSimulatorRuntimes => "List simulator runtimes",
        Tool::DescribeSimulator => "Describe simulator",
        Tool::BuildSharedCache => "Build shared cache",
        other => unreachable!("{other:?} is not a simulator-management tool"),
    }
}

pub fn description(tool: Tool) -> &'static str {
    match tool {
        Tool::CreateSimulator => {
            "Create a new simulator, or an Android emulator, without starting it; boot_device starts it. model is a device type name such as \"iPhone 17 Pro\" or \"iPad (A16)\", an Android device profile such as \"Pixel 9\", or its identifier; os_version picks the runtime, for example \"26.3\" or an Android system image's id, and defaults to the newest runtime that supports the model. list_simulator_models lists the device types and the runtimes that run each; a name or version that matches nothing fails with the choices there are. An Android emulator's AVD ID is made from its name (letters, digits, . - _, other characters become _), so the name needs a letter or digit, and a name whose AVD ID is taken is refused. Returns the new device's id and name; pass either as device to the other tools. It stays on this Mac until delete_simulator removes it, unless temporary is true: then Tether deletes it, without asking, when this connection closes or Tether quits, and this connection may delete it early without being asked."
        }
        Tool::RenameSimulator => {
            "Change the name a simulator or an Android emulator is listed under, as Rename… in Tether does. Its id stays (a simulator's UDID, an emulator's AVD ID), so boot_device and every other tool still find it by id, and nothing on it changes. It may be running or shut down. name is trimmed, must not be empty and is at most 128 characters on one line; two devices may share a name. A real device is refused: its name is set on the device itself."
        }
        Tool::CloneSimulator => {
            "Copy a shut-down Apple simulator with its apps, data and settings under a new name in the same device set. Returns the copy's name and new id. The copy stays shut down until boot_device starts it and stays on this Mac until deleted. Use shutdown_device first if the original is running. For Android emulators use duplicate_emulator."
        }
        Tool::EraseSimulator => {
            "Erase all content and settings on a shut-down Apple simulator after the user approves. This removes installed apps and their data and cannot be undone. The simulator keeps its name and id and starts as new on its next boot. Use shutdown_device first if it is running. For Android emulators use wipe_emulator_data."
        }
        Tool::DeleteSimulator => {
            "Delete a simulator or an Android emulator and everything in it, apps and data, after the user approves; this cannot be undone. A running one is shut down first, and the result says so. A real device is refused. device is required, so a call can never delete whichever simulator happens to be booted."
        }
        Tool::WipeEmulatorData => {
            "Erase a stopped Android emulator's apps and data, after the user approves, so it starts as new on its next boot; this cannot be undone. The emulator, its name, its hardware and its system image stay. It must be shut down: a running emulator is refused, so shutdown_device it first. Only Android emulators can be wiped; a simulator or a real device is refused. device is required, so a call can never wipe whichever emulator happens to be booted."
        }
        Tool::EditEmulator => {
            "Read a shut-down Android emulator's settings and change any of them for its next start: name, memory_mb (512 to 65536, and at most what this Mac can give), cores (1 to this Mac's processor cores) and boot (quick resumes the state it saved when it last stopped, cold starts Android from the beginning every time). Called with only device it changes nothing and reports the settings; format json returns {\"name\", \"memory_mb\", \"cores\", \"storage_mb\", \"boot\"} as they are after the call, with \"host_cores\", this Mac's processor cores. The internal storage (storage_mb) is reported but cannot be changed: growing it loses the emulator's recent data. Nothing is erased; the emulator's apps and data stay. It must be shut down: a running emulator is refused, so shutdown_device it first. Only Android emulators can be edited."
        }
        Tool::DuplicateEmulator => {
            "Copy a shut-down Android emulator, with its apps, data and settings, under a new name; its AVD ID is made from the name (letters, digits, . - _, other characters become _), and a name whose AVD ID is taken is refused, so nothing is overwritten. Saved states are not copied, so the copy's first boot is a cold boot. Returns the copy's id and name; it is shut down, and boot_device starts it. It stays on this Mac until it is deleted in Tether. The original must be shut down: a running emulator is refused, so shutdown_device it first. Only Android emulators can be duplicated."
        }
        Tool::ListSimulatorModels => {
            "List the simulator device types create_simulator can make on this Mac, grouped by platform (iOS for iPhones, iPadOS, watchOS, tvOS, visionOS, and android for Android emulators when the Mac has an Android SDK), each with the installed OS versions or Android system images that can run it, newest first. A device type no installed runtime runs is left out, and so is a runtime for a type it cannot run. Takes no device. format json returns {\"models\": [{\"id\", \"name\", \"platform\", \"hardware\" (Android profiles only), \"runtimes\": [runtime ids, newest first]}], \"runtimes\": [{\"id\", \"name\", \"platform\", \"version\"}], \"unavailable\": [{\"platform\", \"reason\"}]}; either id can be passed to create_simulator as model or os_version, and unavailable says why a platform cannot be made now (Android with no system image installed)."
        }
        Tool::ListSimulatorRuntimes => {
            "List the simulator runtimes installed on this Mac and whether each has a shared cache. A shared cache holds the runtime's system libraries prepared once; without it every process in a simulator loads its own copy, so the simulator uses several times the memory and starts more slowly. status is present, missing (build_shared_cache builds it) or left out when it cannot be told; building is true while a build runs. Each runtime id is listed once, with the image CoreSimulator uses for it. Takes no device. format json returns {\"runtimes\": [{\"id\", \"name\", \"platform\", \"version\", \"build\", \"status\", \"building\"}]}."
        }
        Tool::DescribeSimulator => {
            "Tell how an Apple simulator runs: its runtime, whether it runs slim (without the background services testing rarely needs) and whether a slim start is offered for it, the fleet service tier it was started with and the features it kept on, and its runtime's shared cache: present, missing (build_shared_cache builds it) or restart_needed (built after this simulator started; restart_device makes it use the cache), and whether a build of it is running. format json returns {\"id\", \"name\", \"runtime\", \"slim\", \"slim_offered\", \"service_tier\", \"kept_features\", \"shared_cache\", \"building\"}, leaving out what is not known and building when false. A real device or an Android emulator is refused."
        }
        Tool::BuildSharedCache => {
            "Build the shared cache of a simulator runtime, after the user approves: pass runtime (an id from list_simulator_runtimes) or device (a simulator, whose runtime is built). It takes a few minutes and about 4 GB of disk, once per runtime for this macOS version; nothing is erased. Only one build of a runtime runs at a time: a second call waits for the first and reports its result. A runtime that already has a cache is left as it is. Simulators that were running during the build use the cache only after restart_device. Give the call a timeout of at least 15 minutes."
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
        Tool::RenameSimulator => {
            required.extend(["device", "name"]);
            properties.insert(
                "device".into(),
                json!({"type": "string", "description": "Id or name of the simulator or Android emulator to rename, from list_devices. Required."}),
            );
            properties.insert(
                "name".into(),
                json!({"type": "string", "description": "The new name, as list_devices will show it. Required."}),
            );
        }
        Tool::CloneSimulator | Tool::EraseSimulator => {
            required.push("device");
            properties.insert(
                "device".into(),
                json!({"type": "string", "description": "Id or name of a shut-down Apple simulator from list_devices. Required."}),
            );
            if tool == Tool::CloneSimulator {
                required.push("name");
                properties.insert(
                    "name".into(),
                    json!({"type": "string", "maxLength": MAX_EMULATOR_NAME, "description": "The copy's name, on one line. Required."}),
                );
            }
        }
        Tool::DeleteSimulator => {
            required.push("device");
            properties.insert(
                "device".into(),
                json!({"type": "string", "description": "Id or name of the simulator or Android emulator to delete, from list_devices. Required."}),
            );
        }
        Tool::WipeEmulatorData => {
            required.push("device");
            properties.insert(
                "device".into(),
                json!({"type": "string", "description": "Id or name of the stopped Android emulator to wipe, from list_devices. Required."}),
            );
        }
        Tool::EditEmulator => {
            required.push("device");
            properties.insert(
                "device".into(),
                json!({"type": "string", "description": "Id or name of the shut-down Android emulator, from list_devices. Required."}),
            );
            properties.insert(
                "name".into(),
                json!({"type": "string", "description": "A new name, as list_devices will show it. The AVD ID stays."}),
            );
            properties.insert(
                "memory_mb".into(),
                json!({"type": "integer", "minimum": 512, "maximum": 65536, "description": "Memory in MB, such as 2048 or 4096."}),
            );
            properties.insert(
                "cores".into(),
                json!({"type": "integer", "minimum": 1, "maximum": 64, "description": "Processor cores, at most this Mac's."}),
            );
            properties.insert(
                "boot".into(),
                json!({"type": "string", "enum": ["quick", "cold"], "description": "quick resumes the state saved when it last stopped; cold starts from the beginning every time."}),
            );
            properties.insert(
                "format".into(),
                json!({"type": "string", "enum": ["text", "json"], "description": "text (default) or json."}),
            );
        }
        Tool::DuplicateEmulator => {
            required.extend(["device", "name"]);
            properties.insert(
                "device".into(),
                json!({"type": "string", "description": "Id or name of the shut-down Android emulator to copy, from list_devices. Required."}),
            );
            properties.insert(
                "name".into(),
                json!({"type": "string", "description": "The copy's name; its AVD ID is made from it. Required."}),
            );
        }
        Tool::ListSimulatorModels | Tool::ListSimulatorRuntimes => {
            properties.insert(
                "format".into(),
                json!({"type": "string", "enum": ["text", "json"], "description": "text (default) or json."}),
            );
        }
        Tool::DescribeSimulator => {
            properties.insert(
                "device".into(),
                json!({"type": "string", "description": "Id or name of an Apple simulator from list_devices."}),
            );
            properties.insert(
                "format".into(),
                json!({"type": "string", "enum": ["text", "json"], "description": "text (default) or json."}),
            );
        }
        Tool::BuildSharedCache => {
            properties.insert(
                "runtime".into(),
                json!({"type": "string", "description": "A runtime id from list_simulator_runtimes, such as com.apple.CoreSimulator.SimRuntime.iOS-26-3. Give this or device."}),
            );
            properties.insert(
                "device".into(),
                json!({"type": "string", "description": "Id or name of an Apple simulator from list_devices: its runtime is built. Give this or runtime."}),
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
            Tool::RenameSimulator => {
                args.required_string("device")?;
                Self::Rename {
                    name: emulator_name(args, "name", &text("name")?)?,
                }
            }
            Tool::CloneSimulator => {
                text("device")?;
                Self::Clone {
                    name: emulator_name(args, "name", &text("name")?)?,
                }
            }
            Tool::EraseSimulator => {
                text("device")?;
                Self::Erase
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
            Tool::EditEmulator => {
                args.required_string("device")?;
                if args.has("storage_mb") {
                    return Err(ToolFailure::Invalid(
                        "edit_emulator: storage_mb cannot be changed: growing an emulator's internal storage loses its recent data. Nothing was changed.".into(),
                    ));
                }
                let name = match args.string("name")? {
                    Some(name) => Some(emulator_name(args, "name", &name)?),
                    None => None,
                };
                let bounded = |key: &str, range: std::ops::RangeInclusive<u32>| {
                    Ok::<_, ToolFailure>(
                        args.int(key, i64::from(*range.start()), i64::from(*range.end()))?
                            .and_then(|value| u32::try_from(value).ok()),
                    )
                };
                Self::Edit {
                    changes: EmulatorChanges {
                        name,
                        memory_mb: bounded("memory_mb", EMULATOR_MEMORY_MB)?,
                        cores: bounded("cores", EMULATOR_CORES)?,
                        boot: match args.choice("boot", &["quick", "cold"])? {
                            Some("quick") => Some(EmulatorBootOption::Quick),
                            Some(_) => Some(EmulatorBootOption::Cold),
                            None => None,
                        },
                    },
                    json: args.choice("format", &["text", "json"])? == Some("json"),
                }
            }
            Tool::DuplicateEmulator => {
                args.required_string("device")?;
                Self::Duplicate {
                    name: emulator_name(args, "name", &text("name")?)?,
                }
            }
            Tool::ListSimulatorRuntimes => Self::ListRuntimes {
                json: args.choice("format", &["text", "json"])? == Some("json"),
            },
            Tool::DescribeSimulator => Self::Describe {
                json: args.choice("format", &["text", "json"])? == Some("json"),
            },
            Tool::BuildSharedCache => {
                let runtime = args
                    .string("runtime")?
                    .map(|runtime| runtime.trim().to_owned())
                    .filter(|runtime| !runtime.is_empty());
                if runtime.is_some() && args.has("device") {
                    return Err(ToolFailure::Invalid(
                        "build_shared_cache: give runtime or device, not both. Nothing was built."
                            .into(),
                    ));
                }
                // Never the only running simulator by default: a build changes the Mac, so it is
                // for a runtime or simulator the caller named.
                if runtime.is_none() && !args.has("device") {
                    return Err(ToolFailure::Invalid(
                        "build_shared_cache: give runtime (from list_simulator_runtimes) or device. Nothing was built."
                            .into(),
                    ));
                }
                Self::BuildSharedCache { runtime }
            }
            other => unreachable!("{other:?} is not a simulator-management tool"),
        })
    }

    /// The line shown in the activity feed while the call runs.
    pub fn summary(&self) -> String {
        match self {
            Self::Create { name, .. } => format!("Create simulator {name}"),
            Self::Rename { name } => format!("Rename as {name}"),
            Self::Clone { name } => format!("Clone simulator as {name}"),
            Self::Erase => "Erase simulator".into(),
            Self::Delete => "Delete simulator".into(),
            Self::WipeData => "Wipe emulator data".into(),
            Self::ListModels { .. } => "List simulator models".into(),
            Self::Edit { changes, .. } if changes.is_empty() => "Read emulator settings".into(),
            Self::Edit { .. } => "Edit emulator".into(),
            Self::Duplicate { name } => format!("Duplicate emulator as {name}"),
            Self::ListRuntimes { .. } => "List simulator runtimes".into(),
            Self::Describe { .. } => "Describe simulator".into(),
            Self::BuildSharedCache {
                runtime: Some(runtime),
            } => {
                format!("Build the shared cache of {runtime}")
            }
            Self::BuildSharedCache { runtime: None } => "Build shared cache".into(),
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
        if let Self::Erase = self {
            require_stopped_simulator(Tool::EraseSimulator, device)?;
            let name = &device.name;
            let id = &device.id;
            return Ok(Some((
                format!("Erase all content and settings on the simulator {name}?"),
                format!(
                    "{client} wants to erase the simulator {name} ({id}). This removes every installed app, all data and settings, and cannot be undone. The simulator keeps its name and id."
                ),
                format!("erase the simulator {name}"),
            )));
        }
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
        refuse_unless_deletable(device)?;
        let name = &device.name;
        let id = &device.id;
        let what = what_kind(device);
        let booted = if is_running(device) {
            " It is running, so it is shut down first."
        } else {
            ""
        };
        Ok(Some((
            format!("Delete the {what} {name}?"),
            format!(
                "{client} wants to delete the {what} {name} ({id}). Every app and all the data on it are erased, and it cannot be undone.{booted}"
            ),
            format!("delete the {what} {name}"),
        )))
    }
}

/// The question before building a runtime's shared cache: (title, detail, what is allowed).
pub fn build_approval(client: &str, runtime: &str) -> (String, String, String) {
    let name = runtime_display(runtime);
    (
        format!("Build the shared cache of {name}?"),
        format!(
            "{client} wants to build the shared cache of the simulator runtime {runtime}. It takes a few minutes and about 4 GB of disk, and nothing is erased. Simulators on it use less memory and start faster once they restart."
        ),
        format!("build the shared cache of {name}"),
    )
}

/// The question before `build_shared_cache`, asked about the installed runtime the call names
/// (or the device runs): `None` when its cache is already built, so the call answers that
/// nothing was built without asking, and an error when no installed runtime matches.
pub(crate) async fn build_question(
    host: &ToolHost,
    client: &str,
    call: &ToolCall,
    device: Option<&DeviceDescriptor>,
) -> Result<Option<(String, String, String)>, ToolFailure> {
    let ToolCall::Simulators(SimulatorsCall::BuildSharedCache { runtime }) = call else {
        return Ok(None);
    };
    let wanted = match (runtime, device) {
        (Some(runtime), _) => runtime.clone(),
        (None, Some(device)) => device_runtime(device)?.to_owned(),
        (None, None) => {
            return Err(ToolFailure::Invalid(
                "Name a runtime or a simulator whose shared cache to build.".into(),
            ));
        }
    };
    let runtimes = installed_runtimes(host).await?;
    let id = resolve_runtime(&runtimes, &wanted)?;
    let built = runtimes
        .iter()
        .any(|image| image.id == id && image.status == Some(SharedCacheStatus::Present));
    Ok((!built).then(|| build_approval(client, &id)))
}

/// "iOS 26.3" for `com.apple.CoreSimulator.SimRuntime.iOS-26-3`, or the id as it is.
pub fn runtime_display(runtime: &str) -> String {
    let Some(last) = runtime.strip_prefix("com.apple.CoreSimulator.SimRuntime.") else {
        return runtime.to_owned();
    };
    match last.split_once('-') {
        Some((platform, version)) => format!("{platform} {}", version.replace('-', ".")),
        None => last.to_owned(),
    }
}

/// The runtime of an Apple simulator, for the tools that act on it. Anything else is refused.
fn device_runtime(device: &DeviceDescriptor) -> Result<&str, ToolFailure> {
    require_apple_simulator(Tool::BuildSharedCache, device)?;
    device.simulator.runtime.as_deref().ok_or_else(|| {
        ToolFailure::Failed(format!(
            "Tether cannot tell which runtime {} runs, so it cannot build its shared cache; pass runtime from list_simulator_runtimes instead. Nothing was built.",
            device.name
        ))
    })
}

fn require_apple_simulator(tool: Tool, device: &DeviceDescriptor) -> Result<(), ToolFailure> {
    if device.kind == DeviceKind::Simulator && device.platform != DevicePlatform::Android {
        return Ok(());
    }
    let what = if device.kind == DeviceKind::Physical {
        "a real device"
    } else {
        "an Android emulator"
    };
    Err(ToolFailure::Failed(format!(
        "{} works on Apple simulators only, and {} is {what}. Nothing was changed.",
        tool.name(),
        device.name
    )))
}

/// A name for a simulator or an emulator: trimmed, not empty, on one line and not too long.
fn emulator_name(args: &Args, key: &str, name: &str) -> Result<String, ToolFailure> {
    let name = name.trim();
    if name.is_empty() {
        return Err(args.required_error(key));
    }
    if name.chars().any(char::is_control) || name.chars().count() > MAX_EMULATOR_NAME {
        return Err(args.invalid(
            key,
            &format!("a name on one line of at most {MAX_EMULATOR_NAME} characters"),
        ));
    }
    Ok(name.to_owned())
}

/// "simulator" or "Android emulator", for a sentence.
fn what_kind(device: &DeviceDescriptor) -> &'static str {
    if device.kind == DeviceKind::Emulator || device.platform == DevicePlatform::Android {
        "Android emulator"
    } else {
        "simulator"
    }
}

fn is_running(device: &DeviceDescriptor) -> bool {
    matches!(device.state, DeviceState::Booted | DeviceState::Booting)
}

/// Only a simulator or an Android emulator, the devices Tether makes, can be renamed. Checked
/// before the call runs; the backend checks the name again.
fn refuse_unless_made_by_tether(device: &DeviceDescriptor) -> Result<(), ToolFailure> {
    if device.kind == DeviceKind::Physical {
        return Err(ToolFailure::Failed(format!(
            "rename_simulator renames simulators and Android emulators only, and {} is a real device: its name is set on the device itself. Nothing was changed.",
            device.name
        )));
    }
    Ok(())
}

/// Only a simulator or an Android emulator can be deleted, as in Tether's own menu. Checked
/// before anyone is asked, and again before it runs.
fn refuse_unless_deletable(device: &DeviceDescriptor) -> Result<(), ToolFailure> {
    if device.kind == DeviceKind::Physical {
        return Err(ToolFailure::Failed(format!(
            "delete_simulator deletes simulators and Android emulators only, and {} is a real device. Nothing was deleted.",
            device.name
        )));
    }
    Ok(())
}

/// Check before asking to erase, and before either operation runs.
fn require_stopped_simulator(tool: Tool, device: &DeviceDescriptor) -> Result<(), ToolFailure> {
    let name = &device.name;
    let tool = tool.name();
    if device.kind != DeviceKind::Simulator || device.platform == DevicePlatform::Android {
        let what = if device.kind == DeviceKind::Physical {
            "a real device"
        } else {
            "an Android emulator"
        };
        return Err(ToolFailure::Failed(format!(
            "{tool} requires an Apple simulator and {name} is {what}. Nothing was changed."
        )));
    }
    if device.state != DeviceState::Shutdown {
        return Err(ToolFailure::Failed(format!(
            "{tool} requires a shut-down simulator. {name} is not shut down. Use shutdown_device first."
        )));
    }
    Ok(())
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

/// Only a shut-down Android emulator can be edited or duplicated (`action` is "edited" or
/// "duplicated"). Checked before the call runs; the backend checks again.
fn refuse_unless_stopped_emulator_for(
    tool: &str,
    action: &str,
    device: &DeviceDescriptor,
) -> Result<(), ToolFailure> {
    let name = &device.name;
    if device.kind != DeviceKind::Emulator || device.platform != DevicePlatform::Android {
        let what = match device.kind {
            DeviceKind::Simulator => "a simulator",
            DeviceKind::Emulator => "not an Android emulator",
            DeviceKind::Physical => "a real device",
        };
        return Err(ToolFailure::Failed(format!(
            "{tool}: only Android emulators can be {action}, and {name} is {what}. Nothing was changed."
        )));
    }
    if device.state != DeviceState::Shutdown {
        return Err(ToolFailure::Failed(format!(
            "{name} is not shut down, so it cannot be {action}; shutdown_device it first. Nothing was changed."
        )));
    }
    Ok(())
}

/// `edit_emulator`'s answer: the settings as they are now.
pub fn configuration_json(configuration: &EmulatorConfiguration) -> Value {
    json!({
        "name": configuration.name,
        "memory_mb": configuration.memory_mb,
        "cores": configuration.cores,
        "storage_mb": configuration.storage_mb,
        "boot": configuration.boot.as_str(),
        // The most cores the emulator can use, so a form can offer that many.
        "host_cores": std::thread::available_parallelism().map_or(1, |cores| cores.get()),
    })
}

fn configuration_text(configuration: &EmulatorConfiguration) -> String {
    format!(
        "name {}, memory {} MB, {} cores, internal storage {} MB (fixed), {} boot",
        configuration.name,
        configuration.memory_mb,
        configuration.cores,
        configuration.storage_mb,
        configuration.boot.as_str()
    )
}

// MARK: Running

/// What the result of `create_simulator` says of a temporary simulator.
pub const TEMPORARY_NOTE: &str = "It is temporary: Tether deletes it, without asking, when this connection closes or Tether quits.";

pub async fn run(
    executor: &super::exec::Executor<'_>,
    device: Option<&DeviceDescriptor>,
    call: &SimulatorsCall,
    parsed: &super::call::ParsedCall,
) -> Result<ToolOutput, ToolFailure> {
    let host = executor.host;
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
                host.temporary.track(executor.owner, &created.id);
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
        SimulatorsCall::Rename { name } => {
            let device = device.ok_or_else(|| {
                ToolFailure::Invalid("rename_simulator: \"device\" is required.".into())
            })?;
            refuse_unless_made_by_tether(device)?;
            let what = what_kind(device);
            if &device.name == name {
                return Ok(ToolOutput::text(format!(
                    "The {what} {} ({}) is already called \"{name}\". Nothing was changed.",
                    device.name, device.id
                ))
                .with_summary(format!("Rename {what} {}", device.name)));
            }
            host.registry.rename_device(&device.id, name).await?;
            executor.report.sent_once("Sent the rename request.".into());
            Ok(ToolOutput::text(format!(
                "Renamed the {what} \"{}\" ({}) to \"{name}\". Its id stays the same.",
                device.name, device.id
            ))
            .with_summary(format!("Rename {what} {} as {name}", device.name)))
        }
        SimulatorsCall::Clone { name } => {
            let device = device.ok_or_else(|| {
                ToolFailure::Invalid("clone_simulator: \"device\" is required.".into())
            })?;
            require_stopped_simulator(Tool::CloneSimulator, device)?;
            let copy = host.registry.clone_simulator(&device.id, name).await?;
            Ok(ToolOutput::text(format!(
                "Cloned the simulator \"{}\" as \"{}\", id {}. It is shut down. Use boot_device to start it.",
                device.name, copy.name, copy.id
            ))
            .with_summary(format!("Clone simulator {} as {}", device.name, copy.name)))
        }
        SimulatorsCall::Erase => {
            let device = device.ok_or_else(|| {
                ToolFailure::Invalid("erase_simulator: \"device\" is required.".into())
            })?;
            require_stopped_simulator(Tool::EraseSimulator, device)?;
            host.registry.erase_simulator(&device.id).await?;
            Ok(ToolOutput::text(format!(
                "Erased all content and settings on the simulator \"{}\" ({}). It starts as new on its next boot.",
                device.name, device.id
            ))
            .with_summary(format!("Erase simulator {}", device.name)))
        }
        SimulatorsCall::Delete => {
            let device = device.ok_or_else(|| {
                ToolFailure::Invalid("delete_simulator: \"device\" is required.".into())
            })?;
            refuse_unless_deletable(device)?;
            let what = what_kind(device);
            let mut shut_down = false;
            if is_running(device) {
                host.registry.shutdown(&device.id).await?;
                executor
                    .report
                    .sent_once("Sent the shutdown request.".into());
                if let Some(output) = executor.before_more_input(&device.id, parsed).await? {
                    return Ok(output);
                }
                shut_down = true;
            }
            host.registry.delete_device(&device.id).await?;
            executor
                .report
                .sent_so_far("Sent the delete_simulator request.".into());
            host.ax_refs.retire(&device.id);
            host.temporary.forget(&device.id);
            let note = if shut_down {
                " It was running, so it was shut down first."
            } else {
                ""
            };
            Ok(ToolOutput::text(format!(
                "Deleted the {what} \"{}\" ({}) with every app and all the data on it.{note}",
                device.name, device.id
            ))
            .with_summary(format!("Delete {what} {}", device.name)))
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
        SimulatorsCall::Edit { changes, json } => {
            let device = device.ok_or_else(|| {
                ToolFailure::Invalid("edit_emulator: \"device\" is required.".into())
            })?;
            refuse_unless_stopped_emulator_for("edit_emulator", "edited", device)?;
            let current = host.registry.emulator_configuration(&device.id).await?;
            let wanted = changes.applied_to(&current);
            let changed = wanted != current;
            if changed {
                executor.before_input(&device.id).await?;
                host.registry
                    .configure_emulator(&device.id, &wanted)
                    .await?;
                executor
                    .report
                    .sent_once("Sent the emulator settings.".into());
            }
            let text = if *json {
                configuration_json(&wanted).to_string()
            } else if changed {
                format!(
                    "Saved the settings of the Android emulator {} ({}) for its next start: {}.",
                    device.name,
                    device.id,
                    configuration_text(&wanted)
                )
            } else {
                format!(
                    "The Android emulator {} ({}): {}. Nothing was changed.",
                    device.name,
                    device.id,
                    configuration_text(&wanted)
                )
            };
            let summary = if changed {
                format!("Edit emulator {}", device.name)
            } else {
                format!("Read emulator settings of {}", device.name)
            };
            Ok(ToolOutput::text(text).with_summary(summary))
        }
        SimulatorsCall::ListRuntimes { json } => {
            let runtimes = installed_runtimes(host).await?;
            let text = if *json {
                runtimes_json(&runtimes).to_string()
            } else {
                runtimes_text(&runtimes)
            };
            Ok(ToolOutput::text(text).with_summary("List simulator runtimes".to_owned()))
        }
        SimulatorsCall::Describe { json } => {
            let device = device.ok_or_else(|| {
                ToolFailure::Invalid("describe_simulator: \"device\" is required.".into())
            })?;
            require_apple_simulator(Tool::DescribeSimulator, device)?;
            let text = if *json {
                simulator_json(device).to_string()
            } else {
                simulator_text(device)
            };
            Ok(ToolOutput::text(text).with_summary(format!("Describe {}", device.name)))
        }
        SimulatorsCall::BuildSharedCache { runtime } => {
            let runtime = match (runtime, device) {
                (Some(runtime), _) => runtime.clone(),
                (None, Some(device)) => device_runtime(device)?.to_owned(),
                (None, None) => {
                    return Err(ToolFailure::Invalid(
                        "build_shared_cache: give runtime (from list_simulator_runtimes) or device. Nothing was built.".into(),
                    ));
                }
            };
            build_shared_cache(host, &runtime).await
        }
        SimulatorsCall::Duplicate { name } => {
            let device = device.ok_or_else(|| {
                ToolFailure::Invalid("duplicate_emulator: \"device\" is required.".into())
            })?;
            refuse_unless_stopped_emulator_for("duplicate_emulator", "duplicated", device)?;
            let copy = host.registry.duplicate_emulator(&device.id, name).await?;
            // ", id <id>." is what `created_simulator_id` reads, as for `create_simulator`.
            Ok(ToolOutput::text(format!(
                "Duplicated the Android emulator \"{}\" as \"{}\", id {}. It is shut down; boot_device starts it, with a cold boot the first time.",
                device.name, copy.name, copy.id
            ))
            .with_summary(format!("Duplicate emulator {} as {}", device.name, copy.name)))
        }
    }
}

/// The installed runtimes, one per runtime id: the image CoreSimulator uses for it, which the
/// backend lists first. Its status is the one a simulator on that runtime shows, and the image a
/// build writes the cache for, so the status, the build and its wait all agree.
async fn installed_runtimes(host: &ToolHost) -> Result<Vec<SimulatorRuntimeCache>, ToolFailure> {
    let images = host
        .registry
        .simulator_runtimes()
        .await
        .map_err(|error| match error {
            DeviceError::Unsupported(_) => {
                ToolFailure::Failed("This Mac has no simulator runtimes Tether can read.".into())
            }
            other => ToolFailure::from(other),
        })?;
    Ok(images_in_use(images))
}

/// The first image of each runtime id, in the order given.
pub fn images_in_use(images: Vec<SimulatorRuntimeCache>) -> Vec<SimulatorRuntimeCache> {
    let mut seen = std::collections::HashSet::new();
    images
        .into_iter()
        .filter(|image| seen.insert(image.id.clone()))
        .collect()
}

async fn build_shared_cache(host: &ToolHost, runtime: &str) -> Result<ToolOutput, ToolFailure> {
    let runtimes = installed_runtimes(host).await?;
    let runtime = resolve_runtime(&runtimes, runtime)?;
    let runtime = runtime.as_str();
    let Some(image) = runtimes.iter().find(|image| image.id == runtime) else {
        return Err(ToolFailure::Failed(format!(
            "No installed simulator runtime is called {runtime}; list_simulator_runtimes lists them. Nothing was built."
        )));
    };
    let name = image.name.clone();
    if image.status == Some(SharedCacheStatus::Present) {
        return Ok(ToolOutput::text(format!(
            "{name} ({runtime}) already has a shared cache. Nothing was built."
        ))
        .with_summary(format!("Build the shared cache of {name}")));
    }
    let started = std::time::Instant::now();
    let built = host.registry.build_shared_cache(runtime).await?;
    let took = took_text(started.elapsed());
    let text = match built.status {
        Some(SharedCacheStatus::Present) => {
            let running: Vec<String> = host
                .registry
                .devices(true)
                .await
                .into_iter()
                .filter(|device| {
                    is_running(device) && device.simulator.runtime.as_deref() == Some(runtime)
                })
                .map(|device| device.name)
                .collect();
            let restart = if running.is_empty() {
                String::new()
            } else {
                format!(
                    " Running on it: {}. Each uses the cache after restart_device.",
                    running.join(", ")
                )
            };
            format!(
                "Built the shared cache of {name} ({runtime}, build {}) in {took}. Simulators on it now start faster and use less memory.{restart}",
                built.build
            )
        }
        _ => format!(
            "The build of {name}'s shared cache ({runtime}) ended after {took}, but Tether cannot find the cache yet. list_simulator_runtimes shows when it appears; if it does not, build it in Terminal with: xcrun simctl runtime dyld_shared_cache update {runtime}"
        ),
    };
    Ok(ToolOutput::text(text).with_summary(format!("Build the shared cache of {name}")))
}

/// "3 min 12 s" or "48 s".
fn took_text(elapsed: std::time::Duration) -> String {
    let seconds = elapsed.as_secs();
    if seconds < 60 {
        format!("{seconds} s")
    } else {
        format!("{} min {} s", seconds / 60, seconds % 60)
    }
}

/// The runtime id `wanted` names: an id, a name such as "iOS 26.3" or a version such as "26.3"
/// (with "26.3" also matching an image whose version is "26.3.1"), case ignored.
pub fn resolve_runtime(
    runtimes: &[SimulatorRuntimeCache],
    wanted: &str,
) -> Result<String, ToolFailure> {
    let wanted = wanted.trim();
    if let Some(runtime) = runtimes.iter().find(|r| r.id == wanted) {
        return Ok(runtime.id.clone());
    }
    let short = |version: &str| version.split('.').take(2).collect::<Vec<_>>().join(".");
    let mut ids: Vec<&str> = runtimes
        .iter()
        .filter(|r| {
            r.name.eq_ignore_ascii_case(wanted)
                || r.version == wanted
                || (wanted.matches('.').count() == 1 && short(&r.version) == wanted)
        })
        .map(|r| r.id.as_str())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    match ids.as_slice() {
        [id] => Ok((*id).to_owned()),
        [] => {
            let names: Vec<String> = runtimes
                .iter()
                .map(|r| r.name.clone())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect();
            Err(ToolFailure::Failed(format!(
                "No installed simulator runtime is called {wanted}. Installed: {}. Nothing was built.",
                if names.is_empty() {
                    "none".to_owned()
                } else {
                    names.join(", ")
                }
            )))
        }
        several => Err(ToolFailure::Failed(format!(
            "{wanted} names more than one runtime ({}); pass its id. Nothing was built.",
            several.join(", ")
        ))),
    }
}

/// `list_simulator_runtimes` with `format` json.
pub fn runtimes_json(runtimes: &[SimulatorRuntimeCache]) -> Value {
    json!({
        "runtimes": runtimes.iter().map(|runtime| {
            let mut entry = json!({
                "id": runtime.id,
                "name": runtime.name,
                "platform": runtime.platform.as_str(),
                "version": runtime.version,
                "build": runtime.build,
                "building": runtime.building,
            });
            if let Some(status) = runtime.status {
                entry["status"] = json!(status.as_str());
            }
            entry
        }).collect::<Vec<_>>(),
    })
}

/// `list_simulator_runtimes` as text: a line per runtime image.
pub fn runtimes_text(runtimes: &[SimulatorRuntimeCache]) -> String {
    if runtimes.is_empty() {
        return "No simulator runtime is installed. Install one in Xcode > Settings > Components."
            .into();
    }
    let mut text = String::from("Simulator runtimes and their shared caches:");
    let mut missing = false;
    for runtime in runtimes {
        let status = if runtime.building {
            "building the shared cache".to_owned()
        } else {
            match runtime.status {
                Some(SharedCacheStatus::Present) => "shared cache present".to_owned(),
                Some(SharedCacheStatus::Missing) => {
                    missing = true;
                    "shared cache MISSING".to_owned()
                }
                // A runtime never reports restart_needed; that is said of a running simulator.
                Some(SharedCacheStatus::RestartNeeded) | None => "shared cache unknown".to_owned(),
            }
        };
        text.push_str(&format!(
            "\n- {} ({}), {}: {status}",
            runtime.name, runtime.build, runtime.id
        ));
    }
    if missing {
        text.push_str(
            "\n\nWithout a shared cache every process in a simulator loads its own copy of the system libraries, so it uses several times the memory and starts more slowly. build_shared_cache builds it, once per runtime: a few minutes and about 4 GB.",
        );
    }
    text
}

/// `describe_simulator` with `format` json, leaving out what is not known.
pub fn simulator_json(device: &DeviceDescriptor) -> Value {
    let details = &device.simulator;
    let mut entry = json!({
        "id": device.id,
        "name": device.name,
        "slim": details.is_slim,
        "slim_offered": details.can_start_slim,
    });
    if let Some(runtime) = &details.runtime {
        entry["runtime"] = json!(runtime);
    }
    if let Some(tier) = &details.service_tier {
        entry["service_tier"] = json!(tier);
        if !details.kept_features.is_empty() {
            entry["kept_features"] = json!(details.kept_features);
        }
    }
    if let Some(status) = details.shared_cache {
        entry["shared_cache"] = json!(status.as_str());
    }
    if details.building {
        entry["building"] = json!(true);
    }
    entry
}

/// `describe_simulator` as text.
pub fn simulator_text(device: &DeviceDescriptor) -> String {
    let details = &device.simulator;
    let mut lines = vec![format!("{} ({})", device.name, device.id)];
    if let Some(runtime) = &details.runtime {
        lines.push(format!("Runtime: {runtime}"));
    }
    let runs = match (&details.service_tier, details.is_slim) {
        (Some(tier), _) if details.kept_features.is_empty() => {
            format!("Runs with the {tier} service tier")
        }
        (Some(tier), _) => format!(
            "Runs with the {tier} service tier, keeping {}",
            details.kept_features.join(", ")
        ),
        (None, true) => "Runs slim".to_owned(),
        (None, false) => "Runs full".to_owned(),
    };
    let offered = if details.can_start_slim {
        "; a slim start is offered (restart_device with slim)"
    } else {
        "; a slim start is not offered for its runtime"
    };
    lines.push(format!("{runs}{offered}."));
    lines.push(match details.shared_cache {
        Some(SharedCacheStatus::Present) => "Shared cache: present.".to_owned(),
        Some(SharedCacheStatus::Missing) => "Shared cache: missing. build_shared_cache builds it; until then every process loads its own copy of the system libraries.".to_owned(),
        Some(SharedCacheStatus::RestartNeeded) => "Shared cache: built after this simulator started; restart_device makes it use the cache.".to_owned(),
        None => "Shared cache: not known.".to_owned(),
    });
    if details.building {
        lines.push("A build of its runtime's shared cache is running on this Mac.".to_owned());
    }
    lines.join("\n")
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

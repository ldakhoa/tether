//! `list_emulator_snapshots`, `save_emulator_snapshot`, `load_emulator_snapshot` and
//! `delete_emulator_snapshot`: the named snapshots of a running Android emulator.
//!
//! Listing reads and saving adds, so neither asks anyone; a name that is taken is refused rather
//! than replaced. Loading discards the state the emulator is in, and deleting loses a snapshot for
//! good, so both ask the person every time, naming the snapshot and the emulator, like
//! `delete_simulator` and `wipe_emulator_data` (`Tool::erases_data`), and neither can run inside a
//! batch. Anything but a running Android emulator is refused before anyone is asked.
//!
//! The browser page may list and save (`remote.rs`, with a bound on how many it makes), never load
//! or delete.

use serde_json::{Map, Value, json};

use super::args::Args;
use super::catalog::Tool;
use super::{ToolFailure, ToolOutput};
use crate::device::DeviceSession;
use crate::model::{DeviceDescriptor, DeviceError, DeviceKind, DeviceState};
use crate::snapshot::{EmulatorSnapshot, check_snapshot_name};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotsCall {
    List { json: bool },
    Save { name: String },
    Load { name: String },
    Delete { name: String },
}

// MARK: Catalog entries

impl Tool {
    pub fn is_snapshots(self) -> bool {
        matches!(
            self,
            Self::ListEmulatorSnapshots
                | Self::SaveEmulatorSnapshot
                | Self::LoadEmulatorSnapshot
                | Self::DeleteEmulatorSnapshot
        )
    }
}

pub fn name(tool: Tool) -> &'static str {
    match tool {
        Tool::ListEmulatorSnapshots => "list_emulator_snapshots",
        Tool::SaveEmulatorSnapshot => "save_emulator_snapshot",
        Tool::LoadEmulatorSnapshot => "load_emulator_snapshot",
        Tool::DeleteEmulatorSnapshot => "delete_emulator_snapshot",
        other => unreachable!("{other:?} is not a snapshot tool"),
    }
}

pub fn title(tool: Tool) -> &'static str {
    match tool {
        Tool::ListEmulatorSnapshots => "List emulator snapshots",
        Tool::SaveEmulatorSnapshot => "Save emulator snapshot",
        Tool::LoadEmulatorSnapshot => "Load emulator snapshot",
        Tool::DeleteEmulatorSnapshot => "Delete emulator snapshot",
        other => unreachable!("{other:?} is not a snapshot tool"),
    }
}

pub fn description(tool: Tool) -> &'static str {
    match tool {
        Tool::ListEmulatorSnapshots => {
            "List the snapshots of a running Android emulator, newest first: each one's name, when it was saved, its size on this Mac and whether it can be loaded (loaded is the one the emulator last started from or loaded; incompatible ones were saved by another emulator setup and cannot be). The emulator's own Quick Boot state is not listed. format json returns {\"snapshots\": [{\"id\", \"name\", \"created_at\" (seconds since 1970), \"size_bytes\", \"status\"}]}."
        }
        Tool::SaveEmulatorSnapshot => {
            "Save the whole state of a running Android emulator (its memory, apps and data) as a snapshot under a name, to come back to with load_emulator_snapshot. name is 1 to 64 letters, digits, single spaces and - _ . , ( ) ' +, compared without regard to case; a name that is taken is refused, never replaced. A snapshot takes about as much space on this Mac as the emulator has memory, and saving takes a few seconds."
        }
        Tool::LoadEmulatorSnapshot => {
            "Put a running Android emulator back in the state of one of its snapshots, after the user approves; the state it is in now is discarded, unless it was saved first with save_emulator_snapshot. name is a snapshot's name or id from list_emulator_snapshots. Take a screenshot afterwards to see where the emulator is."
        }
        Tool::DeleteEmulatorSnapshot => {
            "Delete one of a running Android emulator's snapshots, after the user approves; this cannot be undone. name is a snapshot's name or id from list_emulator_snapshots. The emulator's state now is not changed."
        }
        other => unreachable!("{other:?} is not a snapshot tool"),
    }
}

pub fn input_schema(tool: Tool) -> Map<String, Value> {
    let mut properties = Map::new();
    let mut required: Vec<&str> = Vec::new();
    match tool {
        Tool::ListEmulatorSnapshots => {
            properties.insert(
                "format".into(),
                json!({"type": "string", "enum": ["text", "json"], "description": "text (default) or json."}),
            );
        }
        Tool::SaveEmulatorSnapshot => {
            required.push("name");
            properties.insert(
                "name".into(),
                json!({"type": "string", "description": "The new snapshot's name: 1 to 64 letters, digits, single spaces and - _ . , ( ) ' +."}),
            );
        }
        Tool::LoadEmulatorSnapshot | Tool::DeleteEmulatorSnapshot => {
            required.push("name");
            properties.insert(
                "name".into(),
                json!({"type": "string", "description": "The snapshot's name or id, from list_emulator_snapshots."}),
            );
        }
        other => unreachable!("{other:?} is not a snapshot tool"),
    }
    properties.insert(
        "device".into(),
        json!({"type": "string", "description": "Id or name of the running Android emulator, from list_devices. Optional when exactly one device is booted."}),
    );
    let mut schema = Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), Value::Object(properties));
    schema.insert("required".into(), json!(required));
    schema
}

// MARK: Parsing

impl SnapshotsCall {
    pub fn parse(tool: Tool, args: &Args) -> Result<Self, ToolFailure> {
        let name = || -> Result<String, ToolFailure> {
            let text = args.required_string("name")?;
            check_snapshot_name(&text)
                .map_err(|problem| ToolFailure::Invalid(format!("{}: {problem}", args.tool)))
        };
        Ok(match tool {
            Tool::ListEmulatorSnapshots => Self::List {
                json: args.choice("format", &["text", "json"])? == Some("json"),
            },
            Tool::SaveEmulatorSnapshot => Self::Save { name: name()? },
            Tool::LoadEmulatorSnapshot => Self::Load { name: name()? },
            Tool::DeleteEmulatorSnapshot => Self::Delete { name: name()? },
            other => unreachable!("{other:?} is not a snapshot tool"),
        })
    }

    /// The line shown in the activity feed while the call runs.
    pub fn summary(&self) -> String {
        match self {
            Self::List { .. } => "List emulator snapshots".into(),
            Self::Save { name } => format!("Save snapshot {name}"),
            Self::Load { name } => format!("Load snapshot {name}"),
            Self::Delete { name } => format!("Delete snapshot {name}"),
        }
    }

    /// For the calls that ask first, loading and deleting: the question (title, detail) and what
    /// is being allowed. A device that is not a running emulator is refused here, so nobody is
    /// asked about something that cannot happen.
    pub fn approval(
        &self,
        client: &str,
        device: &DeviceDescriptor,
    ) -> Result<Option<(String, String, String)>, ToolFailure> {
        let device_name = &device.name;
        match self {
            Self::List { .. } | Self::Save { .. } => Ok(None),
            Self::Load { name } => {
                refuse_unless_running_emulator(device)?;
                Ok(Some((
                    format!("Load the snapshot “{name}” on {device_name}?"),
                    format!(
                        "{client} wants to put the Android emulator {device_name} back in the state of its snapshot “{name}”. The state it is in now, with any app data changed since, is discarded unless it was saved as a snapshot first."
                    ),
                    format!("load the snapshot “{name}” on {device_name}"),
                )))
            }
            Self::Delete { name } => {
                refuse_unless_running_emulator(device)?;
                Ok(Some((
                    format!("Delete the snapshot “{name}” of {device_name}?"),
                    format!(
                        "{client} wants to delete the snapshot “{name}” of the Android emulator {device_name}. It cannot be undone. The emulator's state now does not change."
                    ),
                    format!("delete the snapshot “{name}” of {device_name}"),
                )))
            }
        }
    }
}

/// Snapshots belong to a running Android emulator. Checked before anyone is asked, and again
/// before a call runs.
pub fn refuse_unless_running_emulator(device: &DeviceDescriptor) -> Result<(), ToolFailure> {
    let name = &device.name;
    if device.kind != DeviceKind::Emulator {
        let what = match device.kind {
            DeviceKind::Simulator => "a simulator",
            _ => "a real device",
        };
        return Err(ToolFailure::Failed(format!(
            "Only Android emulators have snapshots, and {name} is {what}."
        )));
    }
    if device.state != DeviceState::Booted {
        return Err(ToolFailure::Failed(format!(
            "{name} is not running, and snapshots are saved, loaded and deleted while it runs; boot_device it first."
        )));
    }
    Ok(())
}

// MARK: Running

pub async fn run(
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    call: &SnapshotsCall,
) -> Result<ToolOutput, ToolFailure> {
    refuse_unless_running_emulator(device)?;
    let failure = |error: DeviceError| match error {
        DeviceError::Unsupported(_) => ToolFailure::Failed(format!(
            "{} cannot keep snapshots: Tether reaches its snapshots through the emulator's own control service, which it cannot reach.",
            device.name
        )),
        other => ToolFailure::from(other),
    };
    let device_name = &device.name;
    match call {
        SnapshotsCall::List { json } => {
            let snapshots = session.list_emulator_snapshots().await.map_err(failure)?;
            let text = if *json {
                json!({ "snapshots": snapshots }).to_string()
            } else {
                list_text(device_name, &snapshots)
            };
            Ok(ToolOutput::text(text).with_summary(format!("List snapshots of {device_name}")))
        }
        SnapshotsCall::Save { name } => {
            let saved = session
                .save_emulator_snapshot(name)
                .await
                .map_err(failure)?;
            let size = saved
                .size_bytes
                .map(|bytes| format!(", {}", format_size(bytes)))
                .unwrap_or_default();
            Ok(ToolOutput::text(format!(
                "Saved the state of {device_name} as the snapshot “{}” (id {}{size}). load_emulator_snapshot puts it back.",
                saved.name, saved.id
            ))
            .with_summary(format!("Save snapshot {}", saved.name)))
        }
        SnapshotsCall::Load { name } => {
            session
                .load_emulator_snapshot(name)
                .await
                .map_err(failure)?;
            Ok(ToolOutput::text(format!(
                "Loaded the snapshot “{name}” on {device_name}; the state it was in before is gone. Take a screenshot to see where it is now."
            ))
            .with_summary(format!("Load snapshot {name}")))
        }
        SnapshotsCall::Delete { name } => {
            session
                .delete_emulator_snapshot(name)
                .await
                .map_err(failure)?;
            Ok(
                ToolOutput::text(format!("Deleted the snapshot “{name}” of {device_name}."))
                    .with_summary(format!("Delete snapshot {name}")),
            )
        }
    }
}

/// The id in `save_emulator_snapshot`'s answer ("… as the snapshot “name” (id <id>, …").
pub fn saved_snapshot_id(text: &str) -> Option<&str> {
    let start = text.rfind("” (id ")? + "” (id ".len();
    let rest = &text[start..];
    let end = rest.find([',', ')'])?;
    Some(&rest[..end]).filter(|id| !id.is_empty())
}

fn list_text(device_name: &str, snapshots: &[EmulatorSnapshot]) -> String {
    if snapshots.is_empty() {
        return format!(
            "{device_name} has no snapshots. save_emulator_snapshot saves its state under a name."
        );
    }
    let mut lines = vec![format!(
        "{device_name} has {} snapshot{}, newest first:",
        snapshots.len(),
        if snapshots.len() == 1 { "" } else { "s" }
    )];
    for snapshot in snapshots {
        let mut parts = Vec::new();
        if let Some(saved) = snapshot
            .created_at
            .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
        {
            parts.push(format!("saved {}", saved.format("%Y-%m-%d %H:%M UTC")));
        }
        if let Some(bytes) = snapshot.size_bytes {
            parts.push(format_size(bytes));
        }
        parts.push(snapshot.status.as_str().to_owned());
        let id = if snapshot.id == snapshot.name {
            String::new()
        } else {
            format!(" (id {})", snapshot.id)
        };
        lines.push(format!("- {}{id}: {}", snapshot.name, parts.join(", ")));
    }
    lines.join("\n")
}

fn format_size(bytes: u64) -> String {
    const GB: f64 = 1_000_000_000.0;
    const MB: f64 = 1_000_000.0;
    let bytes = bytes as f64;
    if bytes >= GB {
        format!("{:.1} GB", bytes / GB)
    } else {
        format!("{:.0} MB", (bytes / MB).max(1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::SnapshotStatus;

    #[test]
    fn the_list_names_each_snapshot_with_its_date_size_and_status() {
        let snapshots = [
            EmulatorSnapshot {
                id: "Logged_in".into(),
                name: "Logged in".into(),
                created_at: Some(1_765_000_000),
                size_bytes: Some(2_090_000_000),
                status: SnapshotStatus::Loaded,
            },
            EmulatorSnapshot {
                id: "plain".into(),
                name: "plain".into(),
                created_at: None,
                size_bytes: Some(512_000),
                status: SnapshotStatus::Incompatible,
            },
        ];
        assert_eq!(
            list_text("Pixel", &snapshots),
            "Pixel has 2 snapshots, newest first:\n- Logged in (id Logged_in): saved 2025-12-06 05:46 UTC, 2.1 GB, loaded\n- plain: 1 MB, incompatible"
        );
        assert!(list_text("Pixel", &[]).starts_with("Pixel has no snapshots."));
    }

    #[test]
    fn the_saved_id_is_read_back_from_the_answer() {
        assert_eq!(
            saved_snapshot_id(
                "Saved the state of A “b” as the snapshot “It’s (2)” (id It_s__2_, 2.0 GB). load…"
            ),
            Some("It_s__2_")
        );
        assert_eq!(
            saved_snapshot_id("Saved the state of A as the snapshot “x” (id x). load…"),
            Some("x")
        );
        assert_eq!(saved_snapshot_id("Nothing here"), None);
    }
}

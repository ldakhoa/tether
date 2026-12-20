//! What `list_devices` says beyond its table: the JSON form, and a note under the table for each
//! simulator whose runtime has no shared cache or that needs a restart to use a new one.
//!
//! The notes come after the table and hold no " | ", so whatever reads the table's rows (the
//! command-line tool, the fleet client) passes over them.

use serde_json::{Value, json};

use crate::model::{DeviceDescriptor, SharedCacheStatus};
use crate::tools::simulators::runtime_display;

/// `list_devices` with `format` json: `{"devices": [...]}`. A simulator's `slim`,
/// `slim_offered`, `service_tier`, `runtime` and `shared_cache` are there only when they say
/// something: `shared_cache` is left out when it is not known, and all are left out for a real
/// device or an Android emulator.
pub fn devices_json(devices: &[&DeviceDescriptor]) -> Value {
    json!({
        "devices": devices.iter().map(|device| device_json(device)).collect::<Vec<_>>(),
    })
}

fn device_json(device: &DeviceDescriptor) -> Value {
    let mut entry = json!({
        "id": device.id,
        "name": device.name,
        "kind": device.kind.as_str(),
        "platform": device.platform.as_str(),
        "os": device.os_version,
        "model": device.model_name,
        "state": device.state.as_str(),
    });
    if let Some(reason) = &device.unavailability_reason {
        entry["unavailable_reason"] = json!(reason);
    }
    let details = &device.simulator;
    if details.is_slim {
        entry["slim"] = json!(true);
    }
    if details.can_start_slim {
        entry["slim_offered"] = json!(true);
    }
    if let Some(tier) = &details.service_tier {
        entry["service_tier"] = json!(tier);
    }
    if let Some(runtime) = &details.runtime {
        entry["runtime"] = json!(runtime);
    }
    if let Some(status) = details.shared_cache {
        entry["shared_cache"] = json!(status.as_str());
    }
    entry
}

/// A name as a note shows it: never with the table's " | ", so no reader takes the note for a row.
fn note_name(name: &str) -> String {
    name.replace(" | ", " / ")
}

/// How many simulators a note names before it says "and N more".
const NAMED_IN_A_NOTE: usize = 5;

/// "A, B, C and 2 more": running simulators first, as they are the ones that cost memory now.
fn named(devices: &[&DeviceDescriptor]) -> String {
    let mut ordered: Vec<&&DeviceDescriptor> = devices.iter().filter(|d| d.is_booted()).collect();
    ordered.extend(devices.iter().filter(|d| !d.is_booted()));
    let names: Vec<String> = ordered
        .iter()
        .take(NAMED_IN_A_NOTE)
        .map(|d| note_name(&d.name))
        .collect();
    let names = names.join(", ");
    match ordered.len().checked_sub(NAMED_IN_A_NOTE) {
        Some(more) if more > 0 => format!("{names} and {more} more"),
        _ => names,
    }
}

/// The lines under the table: one per runtime without a shared cache, naming its simulators,
/// and one naming the simulators that need a restart to use a cache built while they ran.
pub fn shared_cache_notes(devices: &[&DeviceDescriptor]) -> Vec<String> {
    // Runtimes in the order the table first shows them.
    let mut missing: Vec<(Option<&str>, Vec<&DeviceDescriptor>)> = Vec::new();
    let mut restart: Vec<&DeviceDescriptor> = Vec::new();
    for device in devices {
        match device.simulator.shared_cache {
            Some(SharedCacheStatus::Missing) => {
                let runtime = device.simulator.runtime.as_deref();
                match missing.iter_mut().find(|(r, _)| *r == runtime) {
                    Some((_, list)) => list.push(device),
                    None => missing.push((runtime, vec![device])),
                }
            }
            Some(SharedCacheStatus::RestartNeeded) => restart.push(device),
            _ => {}
        }
    }
    let mut notes = Vec::new();
    for (runtime, list) in &missing {
        let runtime = runtime.map_or_else(|| "Their runtime".to_owned(), runtime_display);
        let simulators = if list.len() == 1 {
            "its simulator uses several times the memory and starts".to_owned()
        } else {
            format!(
                "its {} simulators use several times the memory and start",
                list.len()
            )
        };
        notes.push(format!(
            "{runtime} has no shared cache, so {simulators} more slowly: {}. build_shared_cache builds it.",
            named(list)
        ));
    }
    if !restart.is_empty() {
        notes.push(format!(
            "Restart to use the newly built shared cache: {}.",
            named(&restart)
        ));
    }
    if !notes.is_empty() {
        notes.insert(0, String::new());
    }
    notes
}

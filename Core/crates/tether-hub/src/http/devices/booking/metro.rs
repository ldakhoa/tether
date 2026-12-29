//! The hub knows the permissions of a hold. Only the attached client can test its local server.
use super::{Platform, Value, json};
use tether_hub_link::protocol::METRO_PORT;

pub(in crate::http::devices) fn supported(row: &Value) -> bool {
    row["kind"]
        .as_str()
        .zip(row["platform"].as_str())
        .and_then(|(kind, platform)| Platform::for_device(kind, platform))
        .is_some()
}

/// A declared Metro trait alone says nothing about the private port of this offer.
pub(in crate::http::devices) fn offer(row: &Value, allowed: bool) -> Value {
    if !allowed || !supported(row) {
        return unavailable();
    }
    json!({
        "mechanism": "reverse", "devicePort": METRO_PORT, "preparation": "unprepared",
        "prerequisites": ["Booted simulator or emulator", "Private hold with --allow-ports", "Local Metro"],
        "next": "Start Metro locally. Connect the device and call device_ports with action metro before launching the app.",
    })
}

pub(in crate::http::devices) fn unavailable() -> Value {
    json!({
        "mechanism": null, "devicePort": METRO_PORT, "preparation": "unavailable",
        "prerequisites": ["Private reverse port 8081"],
        "next": "Choose a simulator or emulator whose hold allows reverse port 8081.",
    })
}

/// Keep the route of the granted device on recovery. Never infer readiness from attachment.
pub(super) fn update(route: &mut Value, status: &str, finished: bool) {
    if route["mechanism"] != "reverse" {
        return;
    }
    if finished || status == "cancelling" {
        route["preparation"] = "ended".into();
        route["next"] =
            "This booking no longer offers a route. Check any new hold separately.".into();
    } else if matches!(status, "attaching" | "attached") {
        route["preparation"] = "check_client".into();
        route["next"] = "Check Metro with device_ports action metro on the attached client.".into();
    }
}

//! `GET /api/v1/catalog`: the devices that do not exist yet and that the Macs a token may use
//! could make for a booking.
//!
//! An entry is described with the code that describes a listed device ([`super::describe`]), so a
//! filter or a requirement means the same for both.

use std::collections::BTreeMap;
use std::time::Duration;

use tether_hub_link::creation::Entry;

use super::{
    Body, DeviceFilter, Response, Shared, StatusCode, Value, describe, error, explain, json,
    json_response,
};
use crate::fleet::Catalog;

/// The most rows of one answer.
const MOST: usize = 1024;
/// In place of the id and the revision of a device that does not exist yet. Neither is one a
/// client could send.
const NOT_MADE: &str = "not made";

/// A Mac that could make devices for the token, with what it could make.
pub(super) struct Maker {
    pub id: String,
    pub catalog: Catalog,
    /// The Mac's row of the token's listing.
    host: Value,
}

impl Maker {
    /// The device `entry` as the list would show it once it is there, and the longest hold the
    /// Mac's pool allows.
    pub fn describe(&self, shared: &Shared, entry: &Entry) -> Option<(Value, Option<Duration>)> {
        let traits = entry.traits();
        let mut capabilities = self.catalog.report.capabilities.clone();
        if entry.kind() == "emulator"
            && let Some(name) = traits.abi_capability()
        {
            capabilities.insert(name);
        }
        let device = json!({
            "id": NOT_MADE, "name": entry.name, "model": entry.name,
            "platform": entry.platform, "os_version": entry.os_version, "kind": entry.kind(),
            "state": "shutdown", "worker_image": entry.image, "capabilities": capabilities,
            "traits": traits,
        });
        describe(shared, &self.id, &self.host, &device, NOT_MADE, false)
    }
}

/// The Macs that could make devices for the token `hash`. None when it may not control devices.
pub(super) fn makers(shared: &Shared, hash: &str) -> Option<Vec<Maker>> {
    let fleet = shared.fleet();
    fleet.team.device_key(hash)?;
    let mut catalogs = shared.catalogs();
    if catalogs.is_empty() {
        return Some(Vec::new());
    }
    // A Mac the token's device pool does not name has no `device_agent` here.
    let makers = shared
        .agent_listing(hash)
        .into_iter()
        .filter(|host| host["device_agent"] == true && host["agents_excluded"] != true)
        .filter_map(|mut host| {
            let id = host["id"].as_str()?.to_owned();
            let catalog = catalogs.remove(&id)?;
            // The listing says it of a Mac that has its one device.
            host["single_use"] = true.into();
            Some(Maker { id, catalog, host })
        })
        .collect();
    Some(makers)
}

/// How many Macs' workers could make an entry, and how many of them now.
#[derive(Default)]
struct Count {
    workers: u32,
    open: u32,
}

/// One row for each different device, which never says whose it would be.
fn row(entry: &Entry, count: &Count) -> Value {
    let mut row = json!(entry);
    row["kind"] = entry.kind().into();
    if let Some(tag) = entry.image_tag() {
        row["imageTag"] = tag.into();
    }
    row["workers"] = count.workers.into();
    row["open"] = count.open.into();
    row
}

pub(super) fn list(shared: &Shared, hash: &str, uri: &http::Uri) -> Response<Body> {
    let Some(fields) = explain::fields(uri) else {
        return error(shared, StatusCode::BAD_REQUEST, "Repeated device filter.");
    };
    let filter = match DeviceFilter::parse(&fields) {
        Ok(filter) => filter,
        Err(message) => return error(shared, StatusCode::BAD_REQUEST, message),
    };
    let Some(makers) = makers(shared, hash) else {
        return error(
            shared,
            StatusCode::FORBIDDEN,
            "Device control is not allowed.",
        );
    };
    let mut found: BTreeMap<&Entry, Count> = BTreeMap::new();
    for maker in &makers {
        for entry in &maker.catalog.report.entries {
            let fits = fields.is_empty()
                || (maker.describe(shared, entry)).is_some_and(|(row, _)| filter.matches(&row));
            if fits {
                let count = found.entry(entry).or_default();
                count.workers += 1;
                count.open += u32::from(maker.catalog.open);
            }
        }
    }
    let cut = found.len() > MOST || makers.iter().any(|maker| maker.catalog.report.cut);
    let items: Vec<_> = found
        .iter()
        .take(MOST)
        .map(|(entry, count)| row(entry, count))
        .collect();
    let mut answer = json!({"items": items});
    if cut {
        answer["cut"] = true.into();
    }
    json_response(shared, StatusCode::OK, answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_names_the_device_and_never_a_mac() {
        let entry: Entry = serde_json::from_value(json!({
            "platform": "android", "modelKey": "google/pixel-9", "name": "Pixel 9",
            "form": "phone", "osVersion": "16", "abi": "arm64-v8a",
            "image": "android-36.google_apis.arm64-v8a",
        }))
        .unwrap();
        let count = Count {
            workers: 3,
            open: 1,
        };
        assert_eq!(
            row(&entry, &count),
            json!({
                "platform": "android", "kind": "emulator", "modelKey": "google/pixel-9",
                "name": "Pixel 9", "form": "phone", "osVersion": "16", "abi": "arm64-v8a",
                "image": "android-36.google_apis.arm64-v8a", "imageTag": "google_apis",
                "workers": 3, "open": 1,
            })
        );
    }
}

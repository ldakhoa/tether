//! The tags of the fleet's devices: list them, and give a device tags from the hub beside those
//! of its Mac.
//!
//! A device may be off or away while its tags are typed, so it is named by what does not change:
//! its session id, or `<mac>/<device>`. A bare id or name is taken while only one device has it.
//! A device the hub has never seen is taken as `<mac>/<device id>` alone, and the answer says so,
//! because nothing else can tell a new device from a slip.

use std::io::{self, Write};
use std::sync::Arc;

use http::StatusCode;
use serde_json::{Value, json};
use tether_hub_link::mac::named_tags;
use tether_hub_link::protocol::agent_device_id;

use super::{Answer, By, not_saved, ok, only_fields, refusal, unreadable};
use crate::device_tags::{HubTags, MAX_TAGGED};
use crate::fleet::{Known, Shared, unseen};
use crate::journal::{Detail, Event, More};
use crate::status::{plain, write_rows};

const UNKNOWN: &str = "The hub knows no such device. Name one as device list shows it; a device the hub has not seen yet is named <mac>/<device id>.";
const SINGLE_USE: &str =
    "This device is made for one use and gone after it. Give it tags in the settings of its Mac.";

/// Why a request did nothing.
enum Refused {
    Forbidden,
    Gone,
    Full,
    Store(io::Error),
}

impl From<io::Error> for Refused {
    fn from(error: io::Error) -> Self {
        Self::Store(error)
    }
}

/// The device `wanted` names, or why none can be told.
fn find(shared: &Shared, wanted: &str) -> Result<Known, Answer> {
    let wanted = wanted.trim();
    let devices = shared.known_devices();
    if let Some(device) = devices.iter().find(|device| device.session == wanted) {
        return Ok(device.clone());
    }
    // What stands before the first slash names a Mac when there is one of that name. It is asked
    // first, so that no device can take the place of another Mac's by the name it has.
    let mac = (wanted.split_once('/'))
        .and_then(|(mac, device)| Some((super::hosts::find(shared, mac)?, device)));
    let (among, wanted): (Vec<&Known>, &str) = match &mac {
        Some((mac, device)) => (
            (devices.iter())
                .filter(|known| known.host == mac.id)
                .collect(),
            *device,
        ),
        None => (devices.iter().collect(), wanted),
    };
    // By its id before its name, as a Mac is found.
    let matching = |fits: &dyn Fn(&Known) -> bool| -> Vec<&Known> {
        among.iter().copied().filter(|known| fits(known)).collect()
    };
    let mut found = matching(&|known| known.device == wanted);
    if found.is_empty() {
        found = matching(&|known| known.name.as_deref() == Some(wanted));
    }
    match (found.as_slice(), &mac) {
        ([device], _) => Ok((*device).clone()),
        ([], Some((mac, id))) if new_id(id) => Ok(unseen(mac, id, &HubTags::default())),
        ([], _) => Err(refusal(StatusCode::NOT_FOUND, UNKNOWN)),
        (several, _) => Err(ambiguous(several)),
    }
}

/// Whether `id` can be the id of a device nobody has seen. Names have spaces, ids have none.
fn new_id(id: &str) -> bool {
    !id.is_empty() && agent_device_id(id) && !id.contains(char::is_whitespace)
}

fn ambiguous(devices: &[&Known]) -> Answer {
    let named: Vec<String> = (devices.iter().take(super::NAMED))
        .map(|device| {
            let name = device.name.as_deref().unwrap_or("?");
            format!("{}/{}  {name}", device.host, device.device)
        })
        .collect();
    (
        StatusCode::CONFLICT,
        json!({
            "error": "Several devices have this name. Nothing was done; name one of them.",
            "matches": named, "more": devices.len().saturating_sub(super::NAMED),
        }),
    )
}

pub(super) fn list(shared: &Shared) -> Value {
    shared.refresh();
    json!({"devices": shared.known_devices()})
}

/// Tags as one cell or the end of a line.
fn words(tags: &Value) -> String {
    let tags: Vec<&str> = (tags.as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .collect();
    if tags.is_empty() {
        "-".to_owned()
    } else {
        tags.join(",")
    }
}

pub(super) fn write_list(list: &Value, out: &mut Vec<u8>) -> io::Result<()> {
    let devices = (list["devices"].as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if devices.is_empty() {
        return writeln!(out, "No devices.");
    }
    let text = |value: &Value| value.as_str().unwrap_or("-").to_owned();
    let mut rows = vec![
        [
            "DEVICE",
            "NAME",
            "STATE",
            "TAGS OF ITS MAC",
            "TAGS OF THE HUB",
        ]
        .map(str::to_owned),
    ];
    for device in devices {
        let mut given = words(&device["hub_tags"]);
        if device["applies"] == false {
            given.push_str(" (for another device)");
        }
        rows.push([
            format!("{}/{}", text(&device["host"]), text(&device["device"])),
            text(&device["name"]),
            text(&device["state"]),
            words(&device["mac_tags"]),
            given,
        ]);
    }
    write_rows(&rows, "", out)
}

/// The tags of the device `wanted` names.
pub(super) fn read(shared: &Shared, wanted: &str, text: bool) -> Answer {
    shared.refresh();
    match find(shared, wanted) {
        Ok(device) if device.state == "unseen" && device.hub_tags.is_empty() => {
            refusal(StatusCode::NOT_FOUND, UNKNOWN)
        }
        Ok(device) => ok(json!(device), text, write_device),
        Err(refused) => refused,
    }
}

fn write_device(device: &Value, out: &mut Vec<u8>) -> io::Result<()> {
    let text = |name: &str| device[name].as_str().map(plain);
    let id = text("device").unwrap_or_default();
    writeln!(
        out,
        "{} on {} ({}/{id})",
        text("name").unwrap_or_else(|| id.clone()),
        text("host_name").unwrap_or_default(),
        text("host").unwrap_or_default(),
    )?;
    writeln!(
        out,
        "  from its Mac  {}",
        plain(&words(&device["mac_tags"]))
    )?;
    writeln!(
        out,
        "  from the hub  {}",
        plain(&words(&device["hub_tags"]))
    )?;
    let given = (device["hub_tags"].as_array()).is_some_and(|tags| !tags.is_empty());
    if device["applies"] == false {
        writeln!(
            out,
            "Another device has this id now, so the hub's tags do not count. Set them again for this one, or clear them."
        )
    } else if device["state"] == "unseen" && given {
        writeln!(
            out,
            "The hub has not seen this device since it started. The tags count once its Mac lists it."
        )
    } else if device["state"] == "away" {
        writeln!(out, "Its Mac does not list it now.")
    } else {
        Ok(())
    }
}

/// Gives the device `wanted` names exactly the tags in `body`; an empty list takes them off.
/// Holds go on, and requests that wait are decided by the new tags from here on.
pub(super) async fn tag(
    shared: &Arc<Shared>,
    by: &By,
    wanted: &str,
    body: &Value,
    text: bool,
) -> Answer {
    if let Err(refused) = only_fields(body, &["tags"]) {
        return refused;
    }
    let names: Option<Vec<&str>> =
        (body["tags"].as_array()).and_then(|tags| tags.iter().map(Value::as_str).collect());
    let Some(names) = names else {
        return unreadable();
    };
    let tags = match named_tags(&names, "The list") {
        Ok(tags) => tags,
        Err(sentence) => return refusal(StatusCode::BAD_REQUEST, &format!("{sentence}.")),
    };
    let device = match find(shared, wanted) {
        Ok(device) => device,
        Err(refused) => return refused,
    };
    if device.single_use && !tags.is_empty() {
        return refusal(StatusCode::CONFLICT, SINGLE_USE);
    }
    if tags.is_empty() && device.state == "unseen" && device.hub_tags.is_empty() {
        return refusal(StatusCode::NOT_FOUND, UNKNOWN);
    }
    let (writer, asker, wanted) = (shared.clone(), by.clone(), device.clone());
    let done = tokio::task::spawn_blocking(move || {
        let count = tags.len();
        let mut changes = More::default();
        writer.state.update(|fleet| {
            // Asked once more of the accounts as they are now: the wait for the file can be long.
            if !asker.stands(&writer, &fleet.team) {
                return Err(Refused::Forbidden);
            }
            let record = (fleet.hosts.iter_mut())
                .find(|record| record.id == wanted.host)
                .ok_or(Refused::Gone)?;
            // What the device had from the hub before, to say what this changes.
            let had = (record.device_tags.get(&wanted.device))
                .filter(|had| wanted.row.as_ref().is_none_or(|row| had.fits(row)))
                .map(HubTags::tags)
                .unwrap_or_default();
            let gone = had.iter().filter(|tag| !tags.contains(tag)).cloned();
            let new = tags.iter().filter(|tag| !had.contains(tag)).cloned();
            changes = More::tags(new.collect(), gone.collect());
            if tags.is_empty() {
                record.device_tags.remove(&wanted.device);
                return Ok(());
            }
            let known = record.device_tags.contains_key(&wanted.device);
            if !known && record.device_tags.len() >= MAX_TAGGED {
                return Err(Refused::Full);
            }
            let given = HubTags::new(tags, wanted.row.as_ref());
            record.device_tags.insert(wanted.device.clone(), given);
            Ok(())
        })?;
        let mut detail = Detail::mac(&wanted.host, Some(&wanted.host_name))
            .device(&wanted.device)
            .actor(asker.actor())
            .number(count as i64);
        detail.more = changes;
        writer
            .notices
            .events
            .record_detail(Event::AdminDeviceTagged, None, detail);
        // Whoever waits hears of it now, not at the next request.
        writer.refresh();
        Ok::<_, Refused>(())
    })
    .await;
    match done {
        Ok(Ok(())) => {}
        Ok(Err(Refused::Forbidden)) => return refusal(StatusCode::FORBIDDEN, super::REFUSED),
        Ok(Err(Refused::Gone)) => {
            return refusal(StatusCode::NOT_FOUND, super::hosts::UNKNOWN);
        }
        Ok(Err(Refused::Full)) => {
            return refusal(
                StatusCode::CONFLICT,
                &format!(
                    "This Mac has {MAX_TAGGED} devices with tags from the hub, the most there can be. Clear the tags of one first."
                ),
            );
        }
        Ok(Err(Refused::Store(error))) => return not_saved(&error),
        Err(error) => return not_saved(&error),
    }
    let now = (shared.known_devices().into_iter()).find(|now| now.session == device.session);
    // Nothing is left to say of a device nobody lists once its tags are gone.
    let now = now.unwrap_or(Known {
        hub_tags: Vec::new(),
        applies: true,
        ..device
    });
    ok(json!(now), text, write_device)
}

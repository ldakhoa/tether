//! The devices the hub knows with the tags of each: what their Macs give them and what an
//! administrator gave them here (see [`crate::device_tags`]).
use super::{Shared, lock, now};
use crate::device_tags::{HubTags, mac_tags};
use crate::store::{Fleet, HostRecord};
use serde::Serialize;
use tether_hub_link::DeviceSummary;

/// A device an administrator can give tags.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Known {
    pub host: String,
    pub host_name: String,
    /// The id its Mac uses for it.
    pub device: String,
    /// The id the device API uses for it.
    pub session: String,
    pub name: Option<String>,
    pub kind: Option<String>,
    pub platform: Option<String>,
    /// `listed` by its Mac now, `away` with it or gone from its list within a day, or `unseen`:
    /// known only by the tags it was given.
    pub state: &'static str,
    /// None while the hub has not seen the device since it started.
    pub mac_tags: Option<Vec<String>>,
    pub hub_tags: Vec<String>,
    /// Whether the hub's tags count for the device that has the id. False when it is not the kind
    /// of device they were given to.
    pub applies: bool,
    /// The machine is made for one use, and so is the device.
    #[serde(skip)]
    pub single_use: bool,
    #[serde(skip)]
    pub row: Option<DeviceSummary>,
}

fn known(record: &HostRecord, row: &DeviceSummary, state: &'static str) -> Known {
    let given = record.device_tags.get(&row.id);
    Known {
        host: record.id.clone(),
        host_name: record.name.clone(),
        device: row.id.clone(),
        session: session(&record.id, &row.id),
        name: Some(row.name.clone()),
        kind: Some(row.kind.clone()),
        platform: Some(row.platform.clone()),
        state,
        mac_tags: Some(mac_tags(row)),
        hub_tags: given.map(HubTags::tags).unwrap_or_default(),
        applies: given.is_none_or(|given| given.fits(row)),
        single_use: false,
        row: Some(row.clone()),
    }
}

/// A device of `record` nobody lists, with the tags it was `given`.
pub(crate) fn unseen(record: &HostRecord, device: &str, given: &HubTags) -> Known {
    Known {
        host: record.id.clone(),
        host_name: record.name.clone(),
        device: device.to_owned(),
        session: session(&record.id, device),
        name: given.name.clone(),
        kind: given.kind.clone(),
        platform: given.platform.clone(),
        state: "unseen",
        mac_tags: None,
        hub_tags: given.tags(),
        applies: true,
        single_use: false,
        row: None,
    }
}

fn session(host: &str, device: &str) -> String {
    crate::secrets::hash(&format!("fleet-device:{host}/{device}"))
}

/// Whether a device has other tags from the hub in `new` than in `old`.
pub(super) fn differ(old: &Fleet, new: &Fleet) -> bool {
    new.hosts.iter().any(|record| {
        let before = (old.hosts.iter())
            .find(|before| before.id == record.id && before.token_hash == record.token_hash);
        before.map_or(!record.device_tags.is_empty(), |before| {
            before.device_tags != record.device_tags
        })
    })
}

impl Shared {
    /// Every device the hub knows, Mac by Mac: those listed now, those away, and those known only
    /// by their tags.
    pub(crate) fn known_devices(&self) -> Vec<Known> {
        let fleet = self.fleet();
        let hosts = lock(&self.hosts);
        let mut away = lock(&self.away);
        let mut devices: Vec<Known> = Vec::new();
        for record in &fleet.hosts {
            let first = devices.len();
            let live = hosts
                .get(&record.id)
                .filter(|host| host.token_hash == record.token_hash);
            if let Some(host) = live {
                devices.extend(host.devices.iter().map(|row| Known {
                    single_use: host.single_use,
                    ..known(record, row, "listed")
                }));
            }
            let mut lost: Vec<_> = away.lost(&record.id, &record.token_hash, now()).collect();
            lost.sort_unstable_by(|a, b| a.id.cmp(&b.id));
            for row in lost {
                if !devices[first..].iter().any(|seen| seen.device == row.id) {
                    devices.push(known(record, row, "away"));
                }
            }
            for (device, given) in &record.device_tags {
                if !devices[first..].iter().any(|seen| seen.device == *device) {
                    devices.push(unseen(record, device, given));
                }
            }
        }
        devices
    }

    /// The tags device `device` of Mac `id` has now from both sides; None while it is not listed.
    pub(crate) fn tags_of(&self, id: &str, device: &str) -> Option<Vec<String>> {
        let given = {
            let registry = lock(&self.registry);
            let record = registry.fleet.hosts.iter().find(|record| record.id == id)?;
            record.device_tags.get(device).cloned()
        };
        let hosts = lock(&self.hosts);
        let row = (hosts.get(id)?.devices.iter()).find(|row| row.id == device)?;
        Some(
            given
                .and_then(|given| given.joined(row))
                .map_or_else(|| row.tags.clone(), |joined| joined.tags),
        )
    }

    /// Hears of every change of the tags administrators give devices. What waits for a device
    /// because of its tags asks again then.
    pub(crate) fn tags_changed(&self) -> tokio::sync::watch::Receiver<u64> {
        self.tags_changed.subscribe()
    }
}

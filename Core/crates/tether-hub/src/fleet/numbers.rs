//! What the fleet page counts and lists beside the devices themselves: how many are free, held or
//! out of use, how loaded the Macs are, the devices that left a Mac lately, and the prepared
//! devices of a disposable worker. All of it comes from memory.

use std::collections::{BTreeMap, VecDeque};

use serde_json::{Value, json};
use tether_hub_link::protocol::{HOLDER_LOCAL, HostEvent, HostEventKind};

use super::*;

/// How long a device that left its Mac is still named, in seconds.
/// How many of them the hub names for each Mac; the oldest go first.
pub(crate) const REMOVED_EACH: usize = 64;

/// A device its Mac listed and no longer does.
struct Removed {
    id: String,
    name: String,
    model: Option<String>,
    platform: String,
    at: i64,
    reason: &'static str,
    /// The person who held it last while the Mac was connected, by the id Macs know them by.
    member: Option<String>,
}

/// What the hub remembers of Macs beyond their connection. A leaf lock: taken while holding the
/// hosts, and nothing is taken under it.
#[derive(Default)]
pub(super) struct Remembered(Mutex<Memory>);

#[derive(Default)]
struct Memory {
    /// How many devices each Mac listed when it went away.
    offline: HashMap<String, usize>,
    /// The mark of the computer each Mac was on when it went away.
    computers: HashMap<String, String>,
    removed: HashMap<String, VecDeque<Removed>>,
    /// Whether each Mac had no free device left when it last sent its list. Kept while the Mac
    /// is away, so that connecting again is no news.
    empty: HashMap<String, bool>,
}

impl Remembered {
    /// Mac `id` went away. A disposable worker is not missed: its device went with it.
    pub(super) fn away(&self, id: &str, host: &LiveHost) {
        let mut memory = lock(&self.0);
        match host.computer() {
            Some(mark) => memory.computers.insert(id.to_owned(), mark.to_owned()),
            None => memory.computers.remove(id),
        };
        if !host.single_use {
            memory.offline.insert(id.to_owned(), host.devices.len());
        }
    }

    /// The mark of the computer Mac `id` was on when it went away.
    pub(super) fn computer(&self, id: &str) -> Option<String> {
        lock(&self.0).computers.get(id).cloned()
    }

    /// The event for Mac `id`, now listing `devices`, when its last free device went (with how
    /// many devices it has) or when one is free again (with how many are). A disposable worker has
    /// one device for one hold, an older Mac does not say who holds a device, and a Mac without
    /// devices never had any to give: none of them is told about.
    pub(super) fn capacity(
        &self,
        id: &str,
        host: &LiveHost,
        devices: &[DeviceSummary],
    ) -> Option<(Event, i64)> {
        if host.single_use || !host.sessions || devices.is_empty() {
            return None;
        }
        let free = i64::from(free_devices(devices, true));
        let before = lock(&self.0).empty.insert(id.to_owned(), free == 0);
        match (before, free) {
            (None | Some(false), 0) => {
                let devices = i64::try_from(devices.len()).unwrap_or(i64::MAX);
                Some((Event::CapacityEmpty, devices))
            }
            (Some(true), 1..) => Some((Event::CapacityBack, free)),
            _ => None,
        }
    }

    /// Mac `id` now lists `devices` instead of `host.devices`. A device that left stays listed
    /// for `kept` seconds (the `removed-devices` setting); with `None` none is remembered.
    pub(super) fn changed(
        &self,
        id: &str,
        host: &LiveHost,
        devices: &[DeviceSummary],
        at: i64,
        kept: Option<u64>,
    ) {
        let listed: HashSet<&str> = devices.iter().map(|row| row.id.as_str()).collect();
        let mut memory = lock(&self.0);
        let Some(kept) = kept else {
            memory.removed.clear();
            return;
        };
        for removed in memory.removed.values_mut() {
            removed.retain(|gone| at - gone.at < kept as i64);
        }
        if let Some(removed) = memory.removed.get_mut(id) {
            removed.retain(|gone| !listed.contains(gone.id.as_str()));
        }
        memory.removed.retain(|_, removed| !removed.is_empty());
        for gone in &host.devices {
            if listed.contains(gone.id.as_str()) {
                continue;
            }
            let removed = memory.removed.entry(id.to_owned()).or_default();
            removed.retain(|earlier| earlier.id != gone.id);
            if removed.len() >= REMOVED_EACH {
                removed.pop_front();
            }
            removed.push_back(Removed {
                id: gone.id.clone(),
                name: gone.name.clone(),
                model: gone.model.clone(),
                platform: gone.platform.clone(),
                at,
                reason: if host.single_use { "retired" } else { "gone" },
                member: host.last_members.get(&gone.id).cloned(),
            });
        }
    }
}

/// The member who holds `device`, if one does.
fn member_of(device: &DeviceSummary) -> Option<&str> {
    let session = device.session.as_ref()?;
    (session.holder == HOLDER_MEMBER)
        .then_some(session.member.as_ref()?)
        .map(|member| member.id.as_str())
}

/// A device that cannot be used now.
pub(crate) struct OutOfUse {
    pub mac: String,
    pub device: String,
    pub name: String,
    /// None when the Mac does not say why.
    pub reason: Option<String>,
    /// When the Mac first said so on this connection.
    pub since: i64,
}

/// What the attention list needs of the Macs connected now.
#[derive(Default)]
pub(crate) struct Inventory {
    pub out_of_use: Vec<OutOfUse>,
    /// Every device listed, by Mac and device.
    pub listed: HashSet<(String, String)>,
}

fn out_of_use(device: &DeviceSummary) -> bool {
    device.state == "unavailable" || device.unavailable_reason.is_some()
}

impl LiveHost {
    /// Remembers what a new list of devices says about them, before it replaces the old one: who
    /// held each last, and since when each is out of use. Both hold listed devices only.
    pub(super) fn follow(&mut self, devices: &[DeviceSummary], at: i64) {
        let mut members = HashMap::new();
        let mut unavailable = HashMap::new();
        for device in devices {
            let last = member_of(device)
                .map(str::to_owned)
                .or_else(|| self.last_members.remove(&device.id));
            if let Some(member) = last {
                members.insert(device.id.clone(), member);
            }
            if out_of_use(device) {
                let since = self.unavailable.get(&device.id).copied().unwrap_or(at);
                unavailable.insert(device.id.clone(), since);
            }
        }
        self.last_members = members;
        self.unavailable = unavailable;
    }

    /// What `device` counts as. One device counts once, by the first that fits.
    fn counts_as(&self, device: &DeviceSummary) -> &'static str {
        if let Some(session) = &device.session {
            return match session.holder.as_str() {
                HOLDER_MEMBER | HOLDER_LOCAL => "person",
                HOLDER_AGENT => "agent",
                _ => "unknown",
            };
        }
        // One made for a booking is never free for another.
        if self.creates
            || self.agent_leases.contains_key(&device.id)
            || self.queue.pending(&device.id)
        {
            "reserved"
        } else if out_of_use(device) {
            "unavailable"
        } else if device.start.is_some() || device.state == "booting" {
            "starting"
        } else if self.sessions || free_devices(std::slice::from_ref(device), false) == 1 {
            "free"
        } else {
            // The Mac is too old to say who holds a running device.
            "unknown"
        }
    }

    /// The figures `capacity.changed` carries: the limits the Mac reports, how many of its
    /// devices are reserved for a claim and how many are started and free. None for a disposable
    /// worker, whose one device has events of its own, for a Mac too old to say who holds a
    /// device, and before a Mac has listed any.
    pub(super) fn figures(&self) -> Option<BTreeMap<String, u32>> {
        if self.single_use || !self.sessions || self.devices.is_empty() {
            return None;
        }
        let mut figures = BTreeMap::new();
        if let Some(capacity) = &self.capacity {
            let agents = capacity.agents.as_ref();
            let limits = [
                ("limit", capacity.limit),
                ("ios_limit", capacity.ios.limit),
                ("android_limit", capacity.android.limit),
                // Devices weigh differently, so this one need not be whole.
                (
                    "agent_limit",
                    agents.map(|agents| agents.limit.round() as u32),
                ),
            ];
            for (name, limit) in limits {
                if let Some(limit) = limit {
                    figures.insert(name.to_owned(), limit);
                }
            }
        }
        let how_many = |wanted: fn(&str, &str) -> bool| {
            let rows = (self.devices.iter())
                .filter(|device| wanted(self.counts_as(device), &device.state));
            u32::try_from(rows.count()).unwrap_or(u32::MAX)
        };
        figures.insert(
            "reserved".to_owned(),
            how_many(|counted, _| counted == "reserved"),
        );
        figures.insert(
            "warm".to_owned(),
            how_many(|counted, state| counted == "free" && state == "booted"),
        );
        Some(figures)
    }

    /// The prepared devices of a disposable worker, by kind. None for any other Mac, and for one
    /// that is too old to report that it prepares its device.
    fn pool(&self) -> Option<Value> {
        if !self.single_use || !self.reports_events {
            return None;
        }
        let kinds: Vec<_> = self
            .devices
            .iter()
            .map(|device| {
                let kept_ready = self.warmed.as_ref() == Some(&device.id);
                let idle = self.counts_as(device);
                let ready = idle == "free" && device.state == "booted";
                let preparing = !ready && (idle == "starting" || (kept_ready && idle == "free"));
                json!({
                    "platform": device.platform, "model": device.model,
                    "ready": u8::from(ready), "preparing": u8::from(preparing),
                    "target": u8::from(kept_ready || ready || preparing),
                })
            })
            .collect();
        Some(json!(kinds))
    }
}

impl Shared {
    /// Notes the device a disposable worker says it keeps started.
    pub(crate) fn note_warmed(&self, id: &str, connection: u64, events: &[HostEvent]) {
        let warmed = events
            .iter()
            .rev()
            .find(|event| event.event == HostEventKind::Warmed)
            .and_then(|event| event.device.clone());
        if let Some(device) = warmed
            && let Some(host) = lock(&self.hosts).get_mut(id)
            && host.connection == connection
            && tether_hub_link::protocol::agent_device_id(&device)
        {
            host.warmed = Some(device);
        }
    }

    /// The devices by what they are doing, the Macs and their load now.
    pub(crate) fn tally(&self) -> Value {
        let known: Vec<String> = {
            let registry = lock(&self.registry);
            let hosts = registry.fleet.hosts.iter();
            hosts.map(|record| record.id.clone()).collect()
        };
        let hosts = lock(&self.hosts);
        let mut counts: HashMap<&str, usize> = HashMap::new();
        // Several connections of one computer report the same load: it counts once, by the latest.
        let mut loads: HashMap<&str, LiveLoad> = HashMap::new();
        let mut connected = 0;
        for (id, host) in known.iter().filter_map(|id| Some((id, hosts.get(id)?))) {
            connected += 1;
            for device in &host.devices {
                *counts.entry(host.counts_as(device)).or_default() += 1;
            }
            if let Some(load) = host.load
                && load.received.elapsed() <= LOAD_STALE_AFTER
            {
                let kept = loads.entry(host.computer().unwrap_or(id)).or_insert(load);
                if load.received > kept.received {
                    *kept = load;
                }
            }
        }
        let loads: Vec<LoadReport> = loads.into_values().map(|load| load.report).collect();
        let offline: usize = {
            let mut memory = lock(&self.remembered.0);
            memory.offline.retain(|id, _| known.contains(id));
            memory.computers.retain(|id, _| known.contains(id));
            memory.empty.retain(|id, _| known.contains(id));
            let away = memory
                .offline
                .iter()
                .filter(|(id, _)| !hosts.contains_key(*id));
            away.map(|(_, devices)| devices).sum()
        };
        drop(hosts);
        let count = |name: &str| counts.get(name).copied().unwrap_or(0);
        let mean = |value: fn(&LoadReport) -> f64| {
            (!loads.is_empty())
                .then(|| round1(loads.iter().map(value).sum::<f64>() / loads.len() as f64))
        };
        let worst = loads
            .iter()
            .max_by(|a, b| {
                let highest = |load: &LoadReport| load.cpu_percent.max(load.memory_percent);
                highest(a).total_cmp(&highest(b))
            })
            .copied();
        json!({
            "devices": {
                "total": counts.values().sum::<usize>() + offline,
                "free": count("free"), "person": count("person"), "agent": count("agent"),
                "reserved": count("reserved"), "starting": count("starting"),
                "unavailable": count("unavailable"), "offline": offline,
                "unknown": count("unknown"),
            },
            "macs": { "connected": connected, "total": known.len() },
            "load": {
                "cpu": mean(|load| load.cpu_percent),
                "memory": mean(|load| load.memory_percent),
                "level": level(worst), "macs": loads.len(),
            },
        })
    }

    /// Adds `recently_removed` to each Mac that a device left within the time the
    /// `removed-devices` setting gives: everything for an administrator, and for member `own`
    /// what they held last.
    pub(crate) fn attach_removed(&self, listing: &mut [Value], own: Option<&str>) {
        let Some(kept) = self.limits().removed_devices else {
            return;
        };
        let at = now();
        let memory = lock(&self.remembered.0);
        for row in listing {
            let Some(removed) = row["id"].as_str().and_then(|id| memory.removed.get(id)) else {
                continue;
            };
            let shown: Vec<_> = removed
                .iter()
                .rev()
                .filter(|gone| at - gone.at < kept as i64)
                .filter(|gone| own.is_none_or(|own| gone.member.as_deref() == Some(own)))
                .map(|gone| {
                    json!({
                        "id": gone.id, "name": gone.name, "model": gone.model,
                        "platform": gone.platform, "removed_at": gone.at, "reason": gone.reason,
                    })
                })
                .collect();
            if !shown.is_empty() {
                row["recently_removed"] = json!(shown);
            }
        }
    }

    /// Adds what only administrators are shown of each Mac: where its events are, the prepared
    /// devices of a disposable worker, and which entries are one computer.
    pub(crate) fn attach_operations(&self, listing: &mut [Value]) {
        let hosts = lock(&self.hosts);
        computers::attach(&hosts, &self.remembered, listing);
        for row in listing {
            let Some(id) = row["id"].as_str().map(str::to_owned) else {
                continue;
            };
            let query: String = form_urlencoded::byte_serialize(id.as_bytes()).collect();
            row["events_url"] = json!(format!("/api/operations/events?host={query}"));
            if let Some(pool) = hosts.get(&id).and_then(LiveHost::pool) {
                row["pool"] = pool;
            }
        }
    }

    /// The pool of every Mac of the fleet: a Mac has one. The requests that wait for its devices,
    /// with a direct one for any of several Macs counted at each of them; the devices it keeps
    /// ready against how many it should; and whether it takes agents now.
    pub(crate) fn pool_rows(&self) -> Vec<Value> {
        // Reads the live bookings, so it comes before the registry and the hosts.
        let mut away: HashMap<String, Vec<i64>> = HashMap::new();
        for (host, seconds) in self.bookings.waits() {
            away.entry(host).or_default().push(seconds);
        }
        let fleet = self.fleet();
        let hosts = lock(&self.hosts);
        let clock = tokio::time::Instant::now();
        (fleet.hosts.iter())
            .map(|record| {
                let live = hosts.get(&record.id);
                let (waiting, oldest) = match live {
                    Some(host) => {
                        let (waiting, since) = host.queue.length();
                        let oldest = since.map(|since| {
                            let waited = clock.saturating_duration_since(since).as_secs();
                            i64::try_from(waited).unwrap_or(i64::MAX)
                        });
                        (waiting, oldest)
                    }
                    None => {
                        let waits = away.get(&record.id);
                        (
                            waits.map_or(0, Vec::len),
                            waits.and_then(|waits| waits.iter().max().copied()),
                        )
                    }
                };
                let mut row = json!({
                    "host": record.id, "host_name": record.name,
                    "connected": live.is_some(),
                    "draining": live.map_or(record.drain_agents, |host| host.drain_agents),
                    "queue": {"waiting": waiting, "oldest_seconds": oldest},
                });
                if let Some(host) = live {
                    row["mode"] = json!(host.pool_mode());
                    row["agents"] = json!(host.device_agent);
                    row["free"] = json!(free_devices(&host.devices, host.sessions));
                    row["total"] = json!(host.devices.len());
                    // Only a disposable worker keeps devices ready; a part that is off is absent.
                    if let Some(kinds) = host.pool() {
                        let sum = |name: &str| -> u64 {
                            (kinds.as_array().into_iter().flatten())
                                .filter_map(|kind| kind[name].as_u64())
                                .sum()
                        };
                        row["warm"] = json!({
                            "ready": sum("ready"), "preparing": sum("preparing"),
                            "target": sum("target"),
                        });
                    }
                }
                row
            })
            .collect()
    }

    pub(crate) fn inventory(&self) -> Inventory {
        let mut inventory = Inventory::default();
        for (id, host) in lock(&self.hosts).iter() {
            for device in &host.devices {
                inventory.listed.insert((id.clone(), device.id.clone()));
                if out_of_use(device) {
                    inventory.out_of_use.push(OutOfUse {
                        mac: id.clone(),
                        device: device.id.clone(),
                        name: device.name.clone(),
                        reason: device.unavailable_reason.clone(),
                        since: host.unavailable.get(&device.id).copied().unwrap_or(0),
                    });
                }
            }
        }
        inventory
    }
}

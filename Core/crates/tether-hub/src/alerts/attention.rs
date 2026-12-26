//! `GET /api/operations/attention`: what an administrator should look at now, worst first.
//!
//! The list is built when it is asked for, from the same conditions the alerts are decided by
//! ([`Watch::conditions`]) and four that raise no alert: a Mac paused for maintenance, a device
//! out of use, something a Mac refuses to use, a simulator that was not in its sandbox and alerts
//! that were given up. An alert can be about a single event; [`Standing`] keeps those here until
//! their cause is over, or a day.

use super::*;
use crate::fleet::Inventory;

/// The most items an answer holds; `total` counts all of them.
pub(crate) const LIMIT: usize = 200;
/// How long a single event is listed when nothing shows that it is over.
const STANDS_FOR: i64 = 24 * 60 * 60;
/// How long a device lost during a hold is listed.
const LOST_FOR: i64 = 60 * 60;

/// An event that stays on the list until it is over.
#[derive(Clone)]
struct Noticed {
    label: Option<String>,
    /// When it happened first, and last.
    at: i64,
    last: i64,
    reason: Option<String>,
}

/// The same for something in a worker pool. The Mac is the worker that brought it.
struct InPool {
    sort: Sort,
    mac: String,
    subject: Subject,
    count: Option<i64>,
    event: Noticed,
}

/// What an event about a pool is told apart by: the pool, and the slot, the device in it or the
/// baseline. None for an event that is about no pool.
fn in_pool(event: Event, detail: &Detail) -> Option<(String, String)> {
    let more = &detail.more;
    let pool = more.pool.clone()?;
    let slot = more.slot.unwrap_or_default();
    let device = detail.device.as_deref().unwrap_or_default();
    let what = match event {
        Event::TargetMissed | Event::TargetMet => {
            format!("target/{}", more.baseline.as_deref().unwrap_or_default())
        }
        Event::SimulatorProblem | Event::SimulatorRecovered => {
            format!("sandbox/{}", more.baseline.as_deref().unwrap_or_default())
        }
        Event::DeviceForeign | Event::DeviceForeignState | Event::DeviceForeignEnded => {
            format!("foreign/{slot}/{device}")
        }
        _ => format!("slot/{slot}"),
    };
    Some((pool, what))
}

/// Since when each condition holds, and the single events that are not over. Every map is bounded
/// by [`WATCH_LIMIT`].
#[derive(Default)]
pub(super) struct Standing {
    refused: HashMap<String, Noticed>,
    cleanup: HashMap<(String, String), Noticed>,
    lost: HashMap<(String, String), Noticed>,
    /// Macs that said themselves that a simulator was not in its sandbox.
    unsandboxed: HashMap<String, Noticed>,
    pools: HashMap<(String, String), InPool>,
    /// The pool each worker brought an event of last. Only a worker of a pool knows its word.
    members: HashMap<String, String>,
    /// What a Mac or a pool's worker does not trust, by which of them and the reason.
    untrusted: HashMap<(String, String), (Subject, Noticed)>,
    /// Alerts given up, by destination.
    failed: HashMap<String, Noticed>,
    /// When a destination took an alert last, since the hub started.
    delivered: HashMap<String, i64>,
    draining: HashMap<String, i64>,
    /// Macs low on disk: the first and the last report.
    disk: HashMap<String, (i64, i64)>,
    settings: HashMap<String, i64>,
    history: Option<i64>,
    /// Macs that ended a single-use connection normally: nobody misses them.
    pub(super) resting: HashSet<String>,
}

fn keep<K: std::hash::Hash + Eq, V>(map: &mut HashMap<K, V>, key: K, value: V) {
    if map.len() < WATCH_LIMIT || map.contains_key(&key) {
        map.insert(key, value);
    }
}

impl Standing {
    pub(super) fn rest(&mut self, mac: &str, resting: bool) {
        if !resting {
            self.resting.remove(mac);
        } else if self.resting.len() < WATCH_LIMIT {
            self.resting.insert(mac.to_owned());
        }
    }

    fn forget(&mut self, mac: &str) {
        self.refused.remove(mac);
        self.cleanup.retain(|(id, _), _| id != mac);
        self.lost.retain(|(id, _), _| id != mac);
        self.unsandboxed.remove(mac);
        self.pools.retain(|_, told| told.mac != mac);
        self.members.remove(mac);
        (self.untrusted).retain(|_, (subject, _)| subject.mac.as_deref() != Some(mac));
        self.draining.remove(mac);
        self.disk.remove(mac);
    }

    /// Takes in one event, as [`Watch::event`] does.
    pub(super) fn event(&mut self, event: Event, at: i64, detail: &Detail) {
        let reason = detail.reason.as_deref();
        let stands = || Noticed {
            label: detail.label.clone(),
            at,
            last: at,
            reason: detail.reason.clone(),
        };
        match event {
            Event::HistoryFailed | Event::EventsFailed => {
                self.history.get_or_insert(at);
            }
            Event::ReloadFailed => {
                let file = settings_file(reason);
                let since = self.settings.get(&file).copied().unwrap_or(at);
                keep(&mut self.settings, file, since);
            }
            Event::Reloaded => {
                let file = settings_file(reason);
                if file == CONFIG {
                    self.failed.clear();
                }
                self.settings.remove(&file);
            }
            Event::AlertFailed => {
                if let Some(name) = detail.label.clone() {
                    keep(&mut self.failed, name, stands());
                }
            }
            _ => {}
        }
        let Some(mac) = detail.mac.clone() else {
            return;
        };
        if let Some(pool) = &detail.more.pool {
            keep(&mut self.members, mac.clone(), pool.clone());
        }
        if matches!(event, Event::HostRefused | Event::HostRefusalEnded) {
            let subject = Subject::of(detail);
            let key = (subject.key(), reason.unwrap_or_default().to_owned());
            if event == Event::HostRefused {
                keep(&mut self.untrusted, key, (subject, stands()));
            } else if (self.untrusted.get(&key)).is_some_and(|(_, told)| told.last <= at) {
                self.untrusted.remove(&key);
            }
            return;
        }
        if let Some(key) = in_pool(event, detail) {
            self.pool_event(event, key, &mac, detail, stands());
            return;
        }
        let device = || {
            let device = detail.device.as_deref().unwrap_or("unknown");
            (mac.clone(), device.to_owned())
        };
        match event {
            Event::Connected => {
                self.refused.remove(&mac);
                // The worker's slot runs again, so what the last one left was dealt with.
                if reason == Some("single-use") {
                    self.cleanup.retain(|(id, _), _| *id != mac);
                }
            }
            Event::Removed | Event::HostRetired => self.forget(&mac),
            Event::Refused if reason == Some("token-expired") => {
                let since = self.refused.get(&mac).map_or(at, |first| first.at);
                keep(
                    &mut self.refused,
                    mac,
                    Noticed {
                        at: since,
                        ..stands()
                    },
                );
            }
            Event::DeviceQuarantined
            | Event::CleanupAbandoned
            | Event::PurgeFailed
            | Event::RecoveryFailed => {
                keep(&mut self.cleanup, device(), stands());
            }
            Event::DeviceDeleted
            | Event::DevicePurged
            | Event::DeviceRecovered
            | Event::CleanupRecovered => {
                self.cleanup.remove(&device());
            }
            Event::DeviceAbsent => keep(&mut self.lost, device(), stands()),
            Event::SimulatorProblem if about_sandbox(reason) => {
                keep(&mut self.unsandboxed, mac, stands());
            }
            Event::SimulatorRecovered if reason == Some("sandbox") => {
                if self
                    .unsandboxed
                    .get(&mac)
                    .is_some_and(|told| told.last <= at)
                {
                    self.unsandboxed.remove(&mac);
                }
            }
            Event::Draining => keep(&mut self.draining, mac, at),
            Event::Resumed => {
                self.draining.remove(&mac);
            }
            Event::DiskPressure => {
                let first = match self.disk.get(&mac) {
                    Some((first, last)) if at - last <= DISK_STALE => *first,
                    _ => at,
                };
                keep(&mut self.disk, mac, (first, at));
            }
            _ => {}
        }
    }

    /// Takes in one event about a worker pool, whichever of its workers brought it.
    fn pool_event(
        &mut self,
        event: Event,
        key: (String, String),
        mac: &str,
        detail: &Detail,
        noticed: Noticed,
    ) {
        let (sort, part) = match event {
            Event::PurgeFailed | Event::RecoveryFailed => (
                Sort::Alert(Kind::CleanupUnconfirmed),
                detail.device.as_deref(),
            ),
            Event::TargetMissed => (
                Sort::Alert(Kind::PoolBelowTarget),
                detail.more.baseline.as_deref(),
            ),
            Event::SimulatorProblem if about_sandbox(detail.reason.as_deref()) => {
                (Sort::SimulatorSandbox, detail.more.baseline.as_deref())
            }
            Event::SimulatorRecovered if detail.reason.as_deref() != Some("sandbox") => return,
            Event::DeviceForeign | Event::DeviceForeignState => {
                (Sort::Alert(Kind::DeviceForeign), detail.device.as_deref())
            }
            Event::DevicePurged
            | Event::DeviceRecovered
            | Event::DeviceDeleted
            | Event::TargetMet
            | Event::SimulatorRecovered
            | Event::DeviceForeignEnded => {
                // The worker that made the device may have reported it under its own name. Any
                // worker of the pool brings the end of it, and no Mac outside the pool does.
                if event != Event::TargetMet
                    && event != Event::SimulatorRecovered
                    && event != Event::DeviceForeignEnded
                    && let Some(gone) = &detail.device
                {
                    let members = &self.members;
                    self.cleanup.retain(|(worker, device), told| {
                        device != gone
                            || told.last > noticed.at
                            || (worker != mac && members.get(worker) != Some(&key.0))
                    });
                }
                // A file is read in order, but the end of one thing never ends a later one.
                if self
                    .pools
                    .get(&key)
                    .is_some_and(|told| told.event.last <= noticed.at)
                {
                    self.pools.remove(&key);
                }
                return;
            }
            _ => return,
        };
        let mut subject = Subject::of(detail);
        subject.part = part.map(str::to_owned);
        let told = InPool {
            sort,
            mac: mac.to_owned(),
            subject,
            count: (detail.number).filter(|_| sort == Sort::Alert(Kind::PoolBelowTarget)),
            event: noticed,
        };
        keep(&mut self.pools, key, told);
    }

    pub(super) fn history_over(&mut self, still_failing: bool) {
        if !still_failing {
            self.history = None;
        }
    }

    /// Alerts reach destination `name` again.
    pub(super) fn delivered(&mut self, name: &str, at: i64) {
        self.failed.remove(name);
        keep(&mut self.delivered, name.to_owned(), at);
    }

    /// When destination `name` took an alert last, and when and why one was given up since.
    pub(super) fn destination(&self, name: &str) -> (Option<i64>, Option<(i64, Option<&str>)>) {
        let failed = self.failed.get(name);
        (
            self.delivered.get(name).copied(),
            failed.map(|event| (event.last, event.reason.as_deref())),
        )
    }

    /// Forgets what is over at `now`, and what is about Macs that left the fleet.
    fn settle(&mut self, now: i64, facts: &Facts) {
        let known = |mac: &str| facts.fleet.contains_key(mac);
        self.refused
            .retain(|mac, event| known(mac) && now - event.last < STANDS_FOR);
        self.cleanup
            .retain(|(mac, _), event| known(mac) && now - event.at < STANDS_FOR);
        self.lost.retain(|key, event| {
            known(&key.0) && now - event.at < LOST_FOR && !facts.inventory.listed.contains(key)
        });
        self.unsandboxed
            .retain(|mac, event| known(mac) && now - event.at < STANDS_FOR);
        // The supervisor says when a target is met or a device is gone, so those stay until then.
        self.pools.retain(|_, told| {
            let ends = matches!(
                told.sort,
                Sort::Alert(Kind::CleanupUnconfirmed) | Sort::SimulatorSandbox
            );
            known(&told.mac) && (!ends || now - told.event.at < STANDS_FOR)
        });
        self.members.retain(|mac, _| known(mac));
        self.untrusted.retain(|_, (subject, event)| {
            subject.mac.as_deref().is_some_and(known) && now - event.at < STANDS_FOR
        });
        self.failed.retain(|_, event| now - event.at < STANDS_FOR);
        self.draining.retain(|mac, _| facts.paused.contains(mac));
        self.resting.retain(|mac| known(mac));
    }
}

/// Whether a problem of a simulator is that it was not in its sandbox (`"sandbox"` in a workers
/// file), so that it was not offered.
fn about_sandbox(reason: Option<&str>) -> bool {
    reason.is_some_and(|reason| reason.starts_with("sandbox_"))
}

/// What the list needs beside [`Live`].
#[derive(Default)]
pub(crate) struct Facts {
    /// Every Mac of the fleet, also one whose token ended, with its name.
    pub fleet: HashMap<String, String>,
    /// Those paused for maintenance.
    pub paused: HashSet<String>,
    pub inventory: Inventory,
}

/// What an item is about, in the order items of one severity are listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Sort {
    Alert(Kind),
    HostRefused,
    AlertFailed,
    SimulatorSandbox,
    DeviceUnavailable,
    MacDrained,
}

impl Sort {
    fn name(self) -> &'static str {
        match self {
            Sort::Alert(kind) => kind.name(),
            Sort::HostRefused => "host.refused",
            Sort::AlertFailed => "alert.failed",
            Sort::SimulatorSandbox => "simulator.sandbox-failed",
            Sort::DeviceUnavailable => "device.unavailable",
            Sort::MacDrained => "mac.drained",
        }
    }

    /// Whether something does not work now, rather than may soon.
    fn problem(self, count: Option<i64>) -> bool {
        match self {
            Sort::Alert(Kind::Certificate) => count.is_some_and(|days| days <= 0),
            Sort::Alert(kind) => !matches!(
                kind,
                Kind::MemoryPressure
                    | Kind::DeviceLost
                    | Kind::PoolBelowTarget
                    | Kind::DeviceForeign
                    | Kind::BookingWaiting
                    | Kind::Test
            ),
            Sort::SimulatorSandbox => true,
            Sort::HostRefused => true,
            _ => false,
        }
    }

    /// The part of the guides that says what to do. None where the page itself can do it.
    fn guide(self) -> Option<&'static str> {
        Some(match self {
            Sort::MacDrained => return None,
            Sort::Alert(kind) => match kind {
                Kind::MacOffline | Kind::BookingWaiting => {
                    "fleet-troubleshooting.md#a-mac-does-not-appear-is-not-connected-is-full-or-is-on-a-different-version"
                }
                Kind::MacRefused => "fleet-macs.md#adding-macs",
                Kind::CleanupUnconfirmed => "fleet-operations.md#a-parked-worker-slot",
                Kind::MemoryPressure => "fleet-macs.md#watching-the-macs-load",
                Kind::DeviceLost => "fleet-macs.md#devices-started-or-quit-outside-tether",
                Kind::PoolBelowTarget => {
                    "fleet-disposable-workers.md#when-a-pool-stays-below-its-target"
                }
                Kind::DeviceForeign => {
                    "fleet-disposable-workers.md#devices-the-supervisor-did-not-start"
                }
                Kind::Certificate => "fleet-operations.md#https",
                Kind::SettingsRefused => "fleet-hub.md#settings",
                Kind::HistoryFailing => "fleet-hub.md#when-the-hub-cannot-write-its-state-folder",
                Kind::LowDisk | Kind::Test => "fleet-alerts.md#alerts",
            },
            Sort::HostRefused => "fleet-troubleshooting.md#what-a-host-refuses-to-trust",
            Sort::AlertFailed => "fleet-alerts.md#delivery",
            Sort::SimulatorSandbox => "fleet-disposable-workers.md#simulators-in-a-sandbox",
            Sort::DeviceUnavailable => {
                "fleet-troubleshooting.md#a-device-does-not-open-shows-no-picture-is-busy-or-the-session-ended"
            }
        })
    }
}

struct Item {
    sort: Sort,
    subject: Subject,
    /// The device's name on its Mac, where it is known.
    name: Option<String>,
    count: Option<i64>,
    reason: Option<String>,
    since: Option<i64>,
}

/// Every guide an item can point to.
#[cfg(test)]
pub(super) fn guides() -> Vec<&'static str> {
    let alerts = Kind::ALL.into_iter().map(Sort::Alert);
    let others = [
        Sort::HostRefused,
        Sort::AlertFailed,
        Sort::SimulatorSandbox,
        Sort::DeviceUnavailable,
        Sort::MacDrained,
    ];
    alerts.chain(others).filter_map(Sort::guide).collect()
}

impl Item {
    fn json(&self) -> Value {
        let action = match self.sort.guide() {
            Some(anchor) => json!({ "kind": "guide", "anchor": anchor }),
            None => json!({ "kind": "resume" }),
        };
        let about_file = self.sort == Sort::Alert(Kind::SettingsRefused);
        // A single worker says it about its device, a supervisor about the baseline.
        let about_baseline = self.sort == Sort::Alert(Kind::PoolBelowTarget)
            || self.sort == Sort::SimulatorSandbox && self.subject.pool.is_some();
        let pool = self.subject.pool.as_ref();
        let part = self.subject.part.as_deref();
        json!({
            "kind": self.sort.name(),
            "severity": if self.sort.problem(self.count) { "problem" } else { "warning" },
            "host_id": self.subject.mac,
            "label": self.subject.label,
            "device_id": part.filter(|_| !about_file && !about_baseline),
            "device": self.name,
            "file": part.filter(|_| about_file),
            "pool": pool.map(|(pool, _)| pool),
            "slot": pool.and_then(|(_, slot)| *slot),
            "baseline": part.filter(|_| about_baseline),
            "count": self.count,
            "reason": self.reason,
            "since": self.since,
            "action": action,
        })
    }
}

impl Watch {
    /// Everything that needs a person at `now`, worst first.
    pub(crate) fn attention(&mut self, now: i64, live: &Live, facts: &Facts) -> Value {
        self.standing.settle(now, facts);
        let label = |mac: &str, then: Option<&String>| facts.fleet.get(mac).or(then).cloned();
        let mut items = Vec::new();
        for (kind, mut subject, count) in self.conditions(now, live) {
            let mac = subject.mac.clone().unwrap_or_default();
            if kind == Kind::MacOffline && self.standing.resting.contains(&mac) {
                continue;
            }
            subject.label = label(&mac, subject.label.as_ref());
            let waits: Vec<i64> = (live.waiting.iter())
                .filter(|(id, _, seconds)| *id == mac && *seconds >= WAITING_FOR)
                .map(|(_, _, seconds)| *seconds)
                .collect();
            let since = match kind {
                Kind::MacOffline => live.last_seen.get(&mac).copied(),
                Kind::MemoryPressure => self.pressure.get(&mac).map(|(_, since)| *since),
                Kind::LowDisk => self.standing.disk.get(&mac).map(|(first, _)| *first),
                Kind::BookingWaiting => waits.iter().max().map(|seconds| now - seconds),
                Kind::SettingsRefused => {
                    let file = subject.part.as_deref().unwrap_or_default();
                    self.standing.settings.get(file).copied()
                }
                _ => None,
            };
            items.push(Item {
                count: match kind {
                    Kind::BookingWaiting => i64::try_from(waits.len()).ok(),
                    _ => count,
                },
                sort: Sort::Alert(kind),
                subject,
                name: None,
                reason: None,
                since,
            });
        }
        if self.history_failing() {
            items.push(Item {
                sort: Sort::Alert(Kind::HistoryFailing),
                subject: Subject::hub(),
                name: None,
                count: None,
                reason: None,
                since: self.standing.history,
            });
        }
        let of_mac = |sort, mac: &str, device: Option<&str>, event: &Noticed| {
            let name = label(mac, event.label.as_ref());
            let mut subject = Subject::mac(mac, name.as_deref());
            subject.part = device.map(str::to_owned);
            Item {
                sort,
                subject,
                name: None,
                count: None,
                reason: event.reason.clone(),
                since: Some(event.at),
            }
        };
        for (mac, event) in &self.standing.refused {
            items.push(of_mac(Sort::Alert(Kind::MacRefused), mac, None, event));
        }
        for (kind, events) in [
            (Kind::CleanupUnconfirmed, &self.standing.cleanup),
            (Kind::DeviceLost, &self.standing.lost),
        ] {
            for ((mac, device), event) in events {
                items.push(of_mac(Sort::Alert(kind), mac, Some(device), event));
            }
        }
        for (mac, event) in &self.standing.unsandboxed {
            items.push(of_mac(Sort::SimulatorSandbox, mac, None, event));
        }
        for told in self.standing.pools.values() {
            let mut subject = told.subject.clone();
            subject.label = label(&told.mac, told.event.label.as_ref());
            items.push(Item {
                sort: told.sort,
                subject,
                name: None,
                count: told.count,
                reason: told.event.reason.clone(),
                since: Some(told.event.at),
            });
        }
        for (subject, event) in self.standing.untrusted.values() {
            let mut subject = subject.clone();
            let mac = subject.mac.clone().unwrap_or_default();
            subject.label = label(&mac, event.label.as_ref());
            items.push(Item {
                sort: Sort::HostRefused,
                subject,
                name: None,
                count: None,
                reason: event.reason.clone(),
                since: Some(event.at),
            });
        }
        for (name, event) in &self.standing.failed {
            items.push(Item {
                sort: Sort::AlertFailed,
                subject: Subject {
                    label: Some(name.clone()),
                    ..Subject::hub()
                },
                name: None,
                count: None,
                reason: event.reason.clone(),
                since: Some(event.at),
            });
        }
        for device in &facts.inventory.out_of_use {
            let name = label(&device.mac, None);
            items.push(Item {
                sort: Sort::DeviceUnavailable,
                subject: Subject::mac(&device.mac, name.as_deref()).part(&device.device),
                name: Some(device.name.clone()),
                count: None,
                reason: device.reason.clone(),
                since: Some(device.since),
            });
        }
        for mac in &facts.paused {
            let waiting = live.waiting.iter().filter(|(id, _, _)| id == mac).count();
            let name = label(mac, None);
            items.push(Item {
                sort: Sort::MacDrained,
                subject: Subject::mac(mac, name.as_deref()),
                name: None,
                count: i64::try_from(waiting).ok(),
                reason: None,
                since: self.standing.draining.get(mac).copied(),
            });
        }
        items.sort_by_cached_key(|item| {
            (
                !item.sort.problem(item.count),
                item.sort,
                item.since.unwrap_or(i64::MAX),
                item.subject.key(),
            )
        });
        let total = items.len();
        items.truncate(LIMIT);
        let items: Vec<_> = items.iter().map(Item::json).collect();
        json!({ "total": total, "items": items, "now": now })
    }
}

/// The attention list now.
pub(crate) fn list(shared: &Shared) -> Value {
    shared.refresh();
    let (started, certificate) = {
        let mut watch = shared.watch();
        watch.read(shared);
        (watch.started, watch.certificate)
    };
    let live = live(shared, started, certificate);
    let fleet = shared.fleet();
    let paused = fleet.hosts.iter().filter(|record| record.drain_agents);
    let facts = Facts {
        paused: paused.map(|record| record.id.clone()).collect(),
        fleet: (fleet.hosts.iter())
            .map(|record| (record.id.clone(), record.name.clone()))
            .collect(),
        inventory: shared.inventory(),
    };
    shared.watch().attention(crate::fleet::now(), &live, &facts)
}

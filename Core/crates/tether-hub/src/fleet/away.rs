//! What the hub remembers of Macs that left and of devices they no longer list, so that it can say
//! "the Mac is away" rather than "no such device".
//!
//! Kept in memory for a day: a hub that restarts starts over, and knows of a Mac that is away
//! only when it was last seen.
use super::viewer::Viewer;
use super::{LiveHost, Shared, lock, now, pools};
use crate::journal::{Detail, Event};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use tether_hub_link::DeviceSummary;
use tether_hub_link::refusal::Code;

/// How long a Mac that left, and a device it no longer lists, are remembered.
pub(crate) const KEPT_SECONDS: i64 = 24 * 60 * 60;
/// Devices remembered for one Mac, the latest to go first.
const LOST_KEPT: usize = 256;
/// When a client that did not ask to wait should look again for a Mac or a platform that is away.
pub(crate) const RETRY_SECONDS: u64 = 30;

#[derive(Default)]
pub(super) struct Away(HashMap<String, Memory>);

struct Memory {
    /// A Mac given a new token starts over: the old one's devices are not its own.
    token_hash: String,
    mode: pools::Mode,
    /// When the Mac's connection ended, or None while it is connected.
    left: Option<i64>,
    lost: HashMap<String, Lost>,
    platforms: BTreeMap<&'static str, Platform>,
}

struct Lost {
    row: DeviceSummary,
    revision: String,
    at: i64,
}

#[derive(Clone, Copy)]
struct Platform {
    /// None when the Mac does not say.
    available: Option<bool>,
    since: i64,
    /// Whether it was available the last time the Mac did say.
    last: Option<bool>,
}

/// A device a client listed earlier whose Mac, or whose platform on that Mac, is away.
pub(crate) struct AwayDevice {
    pub host: String,
    /// The token the Mac had. With another one it starts over.
    token_hash: String,
    /// The Mac's name in the fleet.
    pub label: String,
    pub revision: String,
    pub row: DeviceSummary,
    /// Why it cannot be had now: its Mac or its platform is away, or the hub gives agents no
    /// device of that Mac.
    pub code: Code,
}

/// The hub cannot say.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Unknown;

/// An agent's hold on a device, as its Mac lists it after the hub let the hold go.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ListedHold {
    Free,
    /// Its id, from a Mac that names one.
    Held(Option<String>),
    /// The hub gave the device to the next one, which it does only while the Mac lists it free.
    Given,
}

/// Whether a device that was away is back.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Return {
    NotYet,
    /// The revision of the very row whose identity was checked.
    Back(String),
    /// Another device has its id now.
    Changed,
}

/// A device as its Mac reports it at this moment. One that starts neither runs nor is stopped.
pub(crate) struct DeviceNow {
    pub runs: bool,
    pub stopped: bool,
    pub service_tier: Option<String>,
}

/// The platform of a simulator or emulator, as the filters name it.
fn platform_of(row: &DeviceSummary) -> Option<&'static str> {
    match (row.kind.as_str(), row.platform.as_str()) {
        ("simulator", _) => Some("ios"),
        ("emulator", _) => Some("android"),
        _ => None,
    }
}

/// The system and the version of a runtime as a Mac names it: `iOS 27.0`, `Android 16 (API 36)`.
fn runtime(name: &str) -> Option<(&str, &str)> {
    let (system, rest) = name.trim().split_once(' ')?;
    Some((system, rest.split_whitespace().next()?))
}

/// The platform `runtime` belongs to, as [`platform_of`] names it.
fn family(name: &str) -> Option<&'static str> {
    match runtime(name)?.0 {
        "iOS" | "iPadOS" | "tvOS" | "watchOS" | "visionOS" => Some("ios"),
        "Android" => Some("android"),
        _ => None,
    }
}

impl Away {
    /// Forgets what is older than a day.
    fn prune(&mut self, at: i64) {
        self.0.retain(|_, memory| {
            memory.lost.retain(|_, lost| lost.at > at - KEPT_SECONDS);
            memory.left.is_none_or(|left| left > at - KEPT_SECONDS)
        });
    }

    /// The devices of Mac `id`, while it has the token with this hash, that are away.
    pub(super) fn lost(
        &mut self,
        id: &str,
        token_hash: &str,
        at: i64,
    ) -> impl Iterator<Item = &DeviceSummary> {
        self.prune(at);
        (self.0.get(id))
            .filter(|memory| memory.token_hash == token_hash)
            .into_iter()
            .flat_map(|memory| memory.lost.values().map(|lost| &lost.row))
    }

    /// How Mac `id` ran when it was last connected, while it has the token with this hash.
    pub(super) fn mode(&mut self, id: &str, token_hash: &str) -> Option<pools::Mode> {
        self.prune(now());
        (self.0.get(id))
            .filter(|memory| memory.token_hash == token_hash)
            .map(|memory| memory.mode)
    }

    fn of(&mut self, id: &str, host: &LiveHost) -> Option<&mut Memory> {
        if !host.device_agent {
            return None;
        }
        let memory = self.0.entry(id.to_owned()).or_insert_with(|| Memory {
            token_hash: host.token_hash.clone(),
            mode: host.pool_mode(),
            left: None,
            lost: HashMap::new(),
            platforms: BTreeMap::new(),
        });
        if memory.token_hash != host.token_hash {
            memory.token_hash = host.token_hash.clone();
            memory.lost.clear();
            memory.platforms.clear();
        }
        memory.mode = host.pool_mode();
        Some(memory)
    }

    /// The Mac connected.
    pub(super) fn connected(&mut self, id: &str, host: &LiveHost) {
        self.prune(now());
        match self.of(id, host) {
            Some(memory) => memory.left = None,
            // It serves no agents any more.
            None => {
                self.0.remove(id);
            }
        }
    }

    /// The Mac's connection `host` ended: every device it offered is away.
    pub(super) fn left(&mut self, id: &str, host: &LiveHost) {
        let at = now();
        self.prune(at);
        if let Some(memory) = self.of(id, host) {
            memory.left = Some(at);
            memory.lose(host, |_| true, at);
        }
    }

    /// The Mac is about to list `devices` in place of the ones `host` has.
    pub(super) fn listed(&mut self, id: &str, host: &LiveHost, devices: &[DeviceSummary]) {
        let at = now();
        if let Some(memory) = self.of(id, host) {
            let listed: HashSet<&str> = devices.iter().map(|row| row.id.as_str()).collect();
            memory.lose(host, |row| !listed.contains(row.id.as_str()), at);
            memory.lost.retain(|id, _| !listed.contains(id.as_str()));
        }
    }

    /// Works out again which platforms the Mac can run, after a report of its devices or
    /// runtimes, and returns those it can run again or no longer. The first word about a
    /// platform changes nothing, and a report that cannot say takes nothing back.
    fn platforms(&mut self, id: &str, host: &LiveHost) -> Vec<(&'static str, bool)> {
        let at = now();
        let mut changed = Vec::new();
        let Some(memory) = self.of(id, host) else {
            return changed;
        };
        for platform in ["ios", "android"] {
            let (available, named) = host.runs(platform);
            // A platform the Mac never offered and does not call missing is not worth a word.
            if available != Some(true) && !named && !memory.platforms.contains_key(platform) {
                continue;
            }
            let entry = memory.platforms.entry(platform).or_insert(Platform {
                available,
                since: at,
                last: available,
            });
            if entry.available != available {
                entry.available = available;
                entry.since = at;
            }
            if let Some(now) = available
                && entry.last.replace(now).is_some_and(|before| before != now)
            {
                changed.push((platform, now));
            }
        }
        changed
    }
}

impl Shared {
    /// Keeps which platforms the Mac of this connection can run, and records what changed.
    pub(super) fn note_platforms(&self, id: &str, connection: u64, host: &LiveHost) {
        let changed = lock(&self.away).platforms(id, host);
        for (platform, available) in changed {
            let event = if available {
                Event::PlatformAvailable
            } else {
                Event::PlatformUnavailable
            };
            self.notices.events.record_detail(
                event,
                Some(connection),
                Detail::mac(id, Some(&host.label)).reason(platform),
            );
        }
    }
}

impl Memory {
    fn lose(&mut self, host: &LiveHost, gone: impl Fn(&DeviceSummary) -> bool, at: i64) {
        // A disposable device never comes back, so it is gone and not away.
        if host.single_use {
            return;
        }
        for row in host.devices.iter().filter(|row| gone(row)) {
            if platform_of(row).is_some()
                && let Some(revision) = host.agent_revisions.get(&row.id)
            {
                let mut row = row.clone();
                // Who held it and what was starting has no place in what is kept.
                row.session = None;
                row.start = None;
                row.unavailable_reason = None;
                self.lost.insert(
                    row.id.clone(),
                    Lost {
                        row,
                        revision: revision.clone(),
                        at,
                    },
                );
            }
        }
        self.trim();
    }

    fn trim(&mut self) {
        if self.lost.len() > LOST_KEPT {
            let mut old: Vec<_> = self
                .lost
                .iter()
                .map(|(id, lost)| (lost.at, id.clone()))
                .collect();
            old.sort_unstable();
            for (_, id) in old.into_iter().take(self.lost.len() - LOST_KEPT) {
                self.lost.remove(&id);
            }
        }
    }
}

impl LiveHost {
    pub(super) fn pool_mode(&self) -> pools::Mode {
        if self.single_use {
            pools::Mode::SingleUse
        } else if self.agents_only {
            pools::Mode::AgentsOnly
        } else {
            pools::Mode::Shared
        }
    }

    /// Whether the Mac can run `platform` now, None when it does not say, and whether it names
    /// the platform as missing.
    fn runs(&self, platform: &str) -> (Option<bool>, bool) {
        let offers = |names: &[String]| names.iter().any(|name| family(name) == Some(platform));
        let named = (self.runtimes.as_ref()).is_some_and(|report| offers(&report.missing));
        let device = self.devices.iter().any(|row| {
            platform_of(row) == Some(platform)
                && row.unavailable_reason.is_none()
                && self.agent_revisions.contains_key(&row.id)
        });
        let available = if device {
            Some(true)
        } else {
            self.runtimes
                .as_ref()
                .map(|report| offers(&report.available))
        };
        (available, named)
    }

    /// Whether the Mac has room for one more hold: `free` when a device can be taken now, `busy`
    /// when every device is taken, `full` when the Mac itself takes no more, and `unknown` when
    /// it has not said enough to tell.
    fn capacity(&self, limit: Option<u32>) -> &'static str {
        let mut rows = self
            .devices
            .iter()
            .filter(|row| platform_of(row).is_some() && self.agent_revisions.contains_key(&row.id))
            .peekable();
        if rows.peek().is_none() {
            return "unknown";
        }
        if self.pending_circuits >= super::MAX_PENDING_CIRCUITS
            || self.overloaded_until(limit).is_some()
        {
            return "full";
        }
        let free = rows.any(|row| {
            self.agent_cold(&row.id).is_some()
                && !self.creates
                && !self.agent_leases.contains_key(&row.id)
                && !self.queue.pending(&row.id)
        });
        let load_known = !self.admission
            || limit.is_none()
            || (self.load)
                .and_then(|load| load.admission_report(std::time::Instant::now()))
                .is_some();
        match (free, load_known) {
            (false, _) => "busy",
            (true, true) => "free",
            (true, false) => "unknown",
        }
    }
}

impl Shared {
    /// The device `session` at `revision` that token `hash` listed earlier, when its Mac left or
    /// no longer runs its platform. None for a device the token could not have listed, and for
    /// one that is gone for another reason.
    pub(crate) fn away_device<'a>(
        &self,
        viewer: impl Into<Viewer<'a>>,
        session: &str,
        revision: Option<&str>,
    ) -> Option<AwayDevice> {
        let fleet = self.fleet();
        let seeing = viewer.into().seeing(&fleet.team)?;
        let macs: HashMap<_, _> = fleet.pool_macs().collect();
        let rules = self.pools();
        let hosts = lock(&self.hosts);
        let mut away = lock(&self.away);
        away.prune(now());
        for record in &fleet.hosts {
            let Some(memory) = (away.0.get(&record.id)).filter(|memory| {
                memory.token_hash == record.token_hash
                    && seeing.any(|token| {
                        let mac = macs.get(record.token_hash.as_str()).copied();
                        rules.allows(mac, token, memory.mode)
                    })
            }) else {
                continue;
            };
            let found = memory.lost.values().find(|lost| {
                revision.is_none_or(|wanted| lost.revision == wanted)
                    && crate::secrets::hash(&format!("fleet-device:{}/{}", record.id, lost.row.id))
                        == session
            });
            let Some(lost) = found else { continue };
            let code = if !self.routes_agents_to(memory.mode) {
                Code::MacNotForAgents
            } else if !hosts.contains_key(&record.id) {
                Code::HostOffline
            } else {
                platform_of(&lost.row)
                    .and_then(|platform| memory.platforms.get(platform))
                    .filter(|platform| platform.available == Some(false))
                    .map(|_| Code::PlatformUnavailable)?
            };
            return Some(AwayDevice {
                host: record.id.clone(),
                token_hash: record.token_hash.clone(),
                label: record.name.clone(),
                revision: lost.revision.clone(),
                row: lost.row.clone(),
                code,
            });
        }
        None
    }

    /// Whether the device `away` is listed again by its Mac.
    pub(crate) fn returned(&self, away: &AwayDevice) -> Return {
        let hosts = lock(&self.hosts);
        let Some(host) = hosts.get(&away.host) else {
            return Return::NotYet;
        };
        if host.token_hash != away.token_hash {
            return Return::Changed;
        }
        let Some(revision) = host.agent_revisions.get(&away.row.id) else {
            return Return::NotYet;
        };
        match host.devices.iter().find(|new| new.id == away.row.id) {
            Some(new) if away.row.same_device(new) => Return::Back(revision.clone()),
            Some(_) => Return::Changed,
            None => Return::NotYet,
        }
    }

    /// What a booking that waits for an away device of Mac `id` waits for now.
    pub(crate) fn away_code(&self, id: &str) -> Code {
        if lock(&self.hosts).contains_key(id) {
            Code::PlatformUnavailable
        } else {
            Code::HostOffline
        }
    }

    /// The Macs whose devices token `hash` may use, also those that left within a day.
    pub(crate) fn agent_hosts<'a>(&self, viewer: impl Into<Viewer<'a>>) -> Vec<Value> {
        let fleet = self.fleet();
        let Some(seeing) = viewer.into().seeing(&fleet.team) else {
            return Vec::new();
        };
        let macs: HashMap<_, _> = fleet.pool_macs().collect();
        let rules = self.pools();
        let last_seen = self.history.last_seen();
        let at = now();
        let hosts = lock(&self.hosts);
        let mut away = lock(&self.away);
        away.prune(at);
        let mut listed = Vec::new();
        for record in &fleet.hosts {
            let mac = macs.get(record.token_hash.as_str()).copied();
            let memory =
                (away.0.get(&record.id)).filter(|memory| memory.token_hash == record.token_hash);
            let live = hosts.get(&record.id);
            let allowed = match (live, memory) {
                (Some(host), _) => {
                    host.device_agent
                        && seeing.any(|token| rules.allows(mac, token, host.pool_mode()))
                }
                (None, Some(memory)) => seeing.any(|token| rules.allows(mac, token, memory.mode)),
                // Left before this hub started. Only a pool still says that it served agents.
                (None, None) => {
                    seeing.any(|token| rules.mode_for(mac, token).is_some())
                        && (last_seen.get(&record.id)).is_some_and(|seen| *seen > at - KEPT_SECONDS)
                }
            };
            let mode = match (live, memory) {
                (Some(host), _) => Some(host.pool_mode()),
                (None, Some(memory)) => Some(memory.mode),
                (None, None) => seeing.find(|token| rules.mode_for(mac, token)),
            };
            if !allowed || !mode.is_some_and(|mode| self.routes_agents_to(mode)) {
                continue;
            }
            let paused = live.map_or(record.drain_agents, super::LiveHost::takes_no_grants);
            let platforms: Vec<Value> = memory
                .into_iter()
                .flat_map(|memory| &memory.platforms)
                .map(|(name, platform)| {
                    let available = if live.is_some() {
                        platform.available
                    } else {
                        Some(false)
                    };
                    let since = match memory.and_then(|memory| memory.left) {
                        Some(left) if platform.available != Some(false) => left,
                        _ => platform.since,
                    };
                    let reason = match (live, available) {
                        (None, _) => Some(Code::HostOffline),
                        (_, Some(false)) => Some(Code::PlatformUnavailable),
                        _ => None,
                    };
                    json!({
                        "platform": name, "available": available,
                        "reason": reason.map(Code::word), "since": since,
                    })
                })
                .collect();
            let mut row = json!({
                "host": record.name,
                "state": match live {
                    None => "offline",
                    Some(_) if paused => "paused",
                    Some(_) => "online",
                },
                "seenAt": match live {
                    Some(_) => Some(at),
                    None => memory
                        .and_then(|memory| memory.left)
                        .or_else(|| last_seen.get(&record.id).copied()),
                },
                "capacity": live.map_or("unknown", |host| host.capacity(self.load_limit)),
                "platforms": platforms,
            });
            if let Some(system) = live.and_then(|host| host.system.word()) {
                row["system"] = system.into();
            }
            listed.push(row);
        }
        listed
    }

    /// Whether no Mac `viewer` may use has a runtime that `fits`: None when one of them does
    /// not say which it has, or when there is none to ask.
    pub(crate) fn missing_runtime<'a>(
        &self,
        viewer: impl Into<Viewer<'a>>,
        fits: impl Fn(&str, &str) -> bool,
    ) -> Option<bool> {
        let fleet = self.fleet();
        let seeing = viewer.into().seeing(&fleet.team)?;
        let macs: HashMap<_, _> = fleet.pool_macs().collect();
        let rules = self.pools();
        let hosts = lock(&self.hosts);
        let mut asked = 0;
        let mut silent = false;
        for record in &fleet.hosts {
            let mac = macs.get(record.token_hash.as_str()).copied();
            let Some(host) = hosts.get(&record.id).filter(|host| {
                host.device_agent && seeing.any(|token| rules.allows(mac, token, host.pool_mode()))
            }) else {
                continue;
            };
            asked += 1;
            let Some(report) = &host.runtimes else {
                silent = true;
                continue;
            };
            let found = (report.available.iter())
                .filter_map(|name| runtime(name))
                .any(|(system, version)| fits(system, version));
            if found {
                return Some(false);
            }
        }
        (asked > 0 && !silent).then_some(true)
    }

    /// How many devices account `owner` holds, and how many requests of it wait in a queue.
    pub(crate) fn account_slots(&self, owner: &str) -> (usize, usize) {
        let hosts = lock(&self.hosts);
        let held = hosts
            .values()
            .flat_map(|host| host.agent_leases.values())
            .filter(|slot| slot.owner().is_some_and(|name| name == owner))
            .count();
        let waiting = hosts
            .values()
            .flat_map(|host| host.queue.waiting_by(owner))
            .collect::<HashSet<_>>()
            .len();
        (held, waiting)
    }

    /// What Mac `id` says of `device` now. None when the Mac is away or does not list it.
    pub(crate) fn device_now(&self, id: &str, device: &str) -> Option<DeviceNow> {
        let hosts = lock(&self.hosts);
        let row = (hosts.get(id)?.devices.iter()).find(|row| row.id == device)?;
        let usable = row.unavailable_reason.is_none();
        Some(DeviceNow {
            runs: usable && row.state == "booted",
            stopped: !usable || (row.start.is_none() && row.state == "shutdown"),
            service_tier: row.service_tier.clone(),
        })
    }

    /// What Mac `id` lists of an agent's hold on `device` now. An error when the hub cannot tell
    /// any more: the connection `connection` or the device is gone.
    pub(crate) fn listed_hold(
        &self,
        id: &str,
        connection: u64,
        device: &str,
    ) -> Result<ListedHold, Unknown> {
        let hosts = lock(&self.hosts);
        let host = (hosts.get(id))
            .filter(|host| host.connection == connection && !host.cancel.is_cancelled())
            .ok_or(Unknown)?;
        if let Some(super::AgentSlot::Active { .. }) = host.agent_leases.get(device) {
            return Ok(ListedHold::Given);
        }
        let row = (host.devices.iter())
            .find(|row| row.id == device && row.unavailable_reason.is_none())
            .ok_or(Unknown)?;
        Ok((row.session.as_ref())
            .filter(|session| session.holder == super::HOLDER_AGENT)
            .map_or(ListedHold::Free, |session| {
                ListedHold::Held(session.id.clone())
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::super::circuit_tests::{agent_host, agent_hub};
    use super::*;

    fn device(id: &str) -> DeviceSummary {
        serde_json::from_value(json!({
            "id": id, "name": "Test iPhone", "platform": "iOS", "state": "booted",
            "kind": "simulator", "osVersion": "26.0",
        }))
        .unwrap()
    }

    #[test]
    fn a_device_given_to_the_next_one_was_listed_free_before() {
        let (_folder, shared) = agent_hub();
        let (_receiver, revisions) = agent_host(&shared, "mac");
        let connection = lock(&shared.hosts)["mac"].connection;
        let listed = || shared.listed_hold("mac", connection, "a");
        let list = |hold: Option<&str>| {
            let mut hosts = lock(&shared.hosts);
            let rows = &mut hosts.get_mut("mac").unwrap().devices;
            let row = rows.iter_mut().find(|row| row.id == "a").unwrap();
            row.session = hold.map(|id| {
                serde_json::from_value(json!({
                    "id": id, "state": "held", "holder": "agent", "since": 1,
                }))
                .unwrap()
            });
        };
        list(Some("first"));
        assert_eq!(listed(), Ok(ListedHold::Held(Some("first".into()))));
        assert!(shared.reserve_agent("mac", "a", &revisions["a"]).is_err());
        list(None);
        assert_eq!(listed(), Ok(ListedHold::Free));
        let next = shared.reserve_agent("mac", "a", &revisions["a"]).unwrap();
        assert_eq!(listed(), Ok(ListedHold::Given));
        drop(next);
        assert_eq!(listed(), Ok(ListedHold::Free));
        let after = shared.listed_hold("mac", connection + 1, "a");
        assert_eq!(after, Err(Unknown));
    }

    #[test]
    fn what_left_is_kept_for_a_day_and_never_without_end() {
        let lost = |at| Lost {
            row: device("a"),
            revision: String::new(),
            at,
        };
        let memory = |left, lost| Memory {
            token_hash: String::new(),
            mode: pools::Mode::Shared,
            left,
            lost,
            platforms: BTreeMap::new(),
        };
        let mut many = memory(
            None,
            (0..LOST_KEPT as i64 + 5)
                .map(|at| (format!("device-{at}"), lost(at)))
                .collect(),
        );
        many.trim();
        assert_eq!(many.lost.len(), LOST_KEPT);
        assert!(many.lost.values().all(|lost| lost.at >= 5));

        let mut away = Away::default();
        away.0
            .insert("gone".into(), memory(Some(1000), HashMap::new()));
        away.0.insert(
            "here".into(),
            memory(None, HashMap::from([("a".into(), lost(1000))])),
        );
        away.prune(1000 + KEPT_SECONDS - 1);
        assert_eq!((away.0.len(), away.0["here"].lost.len()), (2, 1));
        away.prune(1000 + KEPT_SECONDS);
        assert_eq!(away.0.keys().collect::<Vec<_>>(), ["here"]);
        assert!(away.0["here"].lost.is_empty());
    }

    #[test]
    fn a_disposable_device_is_gone_and_not_away() {
        for (single_use, kept) in [(false, true), (true, false)] {
            let (_folder, shared) = agent_hub();
            let (_receiver, _) = agent_host(&shared, "mac");
            let mut host = lock(&shared.hosts).remove("mac").unwrap();
            host.single_use = single_use;
            let mut away = lock(&shared.away);
            away.left("mac", &host);
            // The Mac itself is still known to be away.
            assert!(away.0["mac"].left.is_some());
            assert_eq!(away.0["mac"].lost.contains_key("a"), kept);
        }
    }

    #[test]
    fn a_mac_with_another_token_does_not_bring_a_device_back() {
        let (_folder, shared) = agent_hub();
        let (_receiver, revisions) = agent_host(&shared, "mac");
        let away = {
            let hosts = lock(&shared.hosts);
            let host = &hosts["mac"];
            AwayDevice {
                host: "mac".into(),
                token_hash: host.token_hash.clone(),
                label: host.label.clone(),
                revision: String::new(),
                row: host.devices[0].clone(),
                code: Code::HostOffline,
            }
        };
        assert_eq!(
            shared.returned(&away),
            Return::Back(revisions[&away.row.id].clone())
        );
        lock(&shared.hosts).get_mut("mac").unwrap().token_hash = "another".into();
        assert_eq!(shared.returned(&away), Return::Changed);
        lock(&shared.hosts).clear();
        assert_eq!(shared.returned(&away), Return::NotYet);
    }

    #[test]
    fn a_runtime_names_its_platform_and_version() {
        assert_eq!(runtime("Android 16 (API 36)"), Some(("Android", "16")));
        assert_eq!(family("iPadOS 26.1"), Some("ios"));
        assert_eq!(family("watchOS"), None);
    }
}

//! Events a Mac reports about itself and its devices ([`HostMessage::Events`]).
//!
//! The hub takes them only from a Mac whose hello listed `events_v1`, stamps each with the Mac of
//! the connection it came over (a Mac cannot speak for another), keeps only a device ID and a
//! short code or a baseline's name and version from what the Mac sent, and takes at most
//! [`PER_MINUTE`] a minute from one Mac, however often it connects; the rest are counted in one
//! `worker.events-limited` event a minute.
//!
//! [`HostMessage::Events`]: tether_hub_link::protocol::HostMessage::Events

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use tokio::time::Instant;

use tether_hub_link::protocol::{HostEvent, HostEventKind, agent_device_id};

use crate::journal::{Detail, Event, Journal};

/// The most events the hub takes from one Mac in a minute.
pub(crate) const PER_MINUTE: u32 = 120;

/// The longest code the hub keeps from a Mac's event.
const CODE_LIMIT: usize = 32;

/// The event a Mac's report is recorded as.
pub(crate) fn event(kind: HostEventKind) -> Option<Event> {
    Some(match kind {
        HostEventKind::Provisioned => Event::DeviceProvisioned,
        HostEventKind::Warmed => Event::DeviceReady,
        HostEventKind::Replenishing => Event::Replenishing,
        HostEventKind::Retired => Event::DeviceDeleted,
        HostEventKind::CleanupUnconfirmed => Event::DeviceQuarantined,
        HostEventKind::Crashed => Event::DeviceCrashed,
        HostEventKind::WorkerPressure => Event::MemoryPressure,
        HostEventKind::LowDisk => Event::DiskPressure,
        HostEventKind::SimulatorProblem => Event::SimulatorProblem,
        HostEventKind::SimulatorServiceRestarted => Event::SimulatorServiceRestarted,
        HostEventKind::SimulatorRecovered => Event::SimulatorRecovered,
        HostEventKind::ComponentStarted => Event::ComponentStarted,
        HostEventKind::ComponentInstalled => Event::ComponentInstalled,
        HostEventKind::ComponentFailed => Event::ComponentFailed,
        HostEventKind::ComponentRemoved => Event::ComponentRemoved,
        HostEventKind::BootStalled => Event::BootStalled,
        HostEventKind::Recovered => Event::DeviceRecovered,
        HostEventKind::RecoveryFailed => Event::RecoveryFailed,
        HostEventKind::Purged => Event::DevicePurged,
        HostEventKind::PurgeFailed => Event::PurgeFailed,
        HostEventKind::DriverStarted => Event::DriverStarted,
        HostEventKind::IdleCpu => Event::IdleCpu,
        HostEventKind::BaselineSaved => Event::BaselineSaved,
        HostEventKind::BaselineRemoved => Event::BaselineRemoved,
        HostEventKind::BaselineStale => Event::BaselineStale,
        HostEventKind::SettleStarted => Event::SettleStarted,
        HostEventKind::SettleEnded => Event::SettleEnded,
        HostEventKind::Unknown => return None,
    })
}

/// The name and version of a baseline, where the event is about one.
fn baseline(kind: HostEventKind, reason: Option<&str>) -> Option<&str> {
    use HostEventKind::{
        BaselineRemoved, BaselineSaved, BaselineStale, SettleEnded, SettleStarted,
    };
    matches!(
        kind,
        BaselineSaved | BaselineRemoved | BaselineStale | SettleStarted | SettleEnded
    )
    .then_some(reason)
    .flatten()
    .filter(|id| tether_hub_link::baseline::version(id).is_ok())
}

/// `reason` when it is a short code: letters, digits, `-` and `_`.
fn code(reason: Option<&str>) -> Option<&str> {
    reason.filter(|code| {
        !code.is_empty()
            && code.len() <= CODE_LIMIT
            && code
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    })
}

/// The Mac connection a report came over.
pub(crate) struct Sender<'a> {
    pub mac: &'a str,
    pub label: &'a str,
    pub connection: u64,
    /// When the hub last saw this Mac before this connection: no event is older.
    pub previous_end: Option<i64>,
}

/// What each Mac has sent this minute. It is kept by Mac, not by connection, so that connecting
/// again does not start a new minute. [`Reports::close`] removes it when the minute is over.
#[derive(Default)]
pub(crate) struct Reports(Mutex<HashMap<String, Minute>>);

struct Minute {
    started: Instant,
    label: String,
    accepted: u32,
    /// Events turned away over [`PER_MINUTE`].
    limited: u32,
    /// Whether a `worker.events-dropped` event was recorded this minute already.
    told: bool,
    /// Events the Mac says it dropped since then.
    dropped: u32,
}

impl Minute {
    fn over(&self, now: Instant) -> bool {
        now.duration_since(self.started) >= Duration::from_secs(60)
    }

    /// Records what was only counted, if anything.
    fn record(&self, journal: &Journal, mac: &str) {
        for (event, count) in [
            (Event::WorkerDropped, self.dropped),
            (Event::WorkerLimited, self.limited),
        ] {
            if count > 0 {
                let detail = Detail::mac(mac, Some(&self.label)).number(i64::from(count));
                journal.record_detail(event, None, detail);
            }
        }
    }
}

impl Reports {
    /// Records the events of one report that came over `from` at `now`.
    pub(crate) fn receive(
        &self,
        journal: &Journal,
        from: &Sender,
        events: Vec<HostEvent>,
        dropped: u32,
        now: Instant,
    ) {
        let mut minutes = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if minutes.get(from.mac).is_some_and(|minute| minute.over(now))
            && let Some(minute) = minutes.remove(from.mac)
        {
            minute.record(journal, from.mac);
        }
        let minute = minutes
            .entry(from.mac.to_owned())
            .or_insert_with(|| Minute {
                started: now,
                label: from.label.to_owned(),
                accepted: 0,
                limited: 0,
                told: false,
                dropped: 0,
            });
        // The number is the Mac's own, so each report with another one would be a row of its own:
        // the first is recorded, the rest of the minute is added up.
        if dropped > 0 && !std::mem::replace(&mut minute.told, true) {
            journal.record_detail(
                Event::WorkerDropped,
                Some(from.connection),
                Detail::mac(from.mac, Some(from.label)).number(i64::from(dropped)),
            );
        } else {
            minute.dropped = minute.dropped.saturating_add(dropped);
        }
        for reported in events {
            let Some(event) = event(reported.event) else {
                continue;
            };
            if minute.accepted >= PER_MINUTE {
                minute.limited = minute.limited.saturating_add(1);
                continue;
            }
            minute.accepted += 1;
            let mut detail = Detail::mac(from.mac, Some(from.label));
            if let Some(device) = reported.device.as_deref().filter(|id| agent_device_id(id)) {
                detail = detail.device(device);
            }
            let reason = reported.reason.as_deref();
            if let Some(code) = code(reason).or_else(|| baseline(reported.event, reason)) {
                detail = detail.reason(code);
            }
            if let Some(count) = reported.count {
                detail = detail.number(i64::from(count));
            }
            let at = dated(reported.at, from.previous_end, crate::fleet::now());
            journal.record_detail_at(event, Some(from.connection), detail, at);
        }
    }

    /// Records what was counted in each minute that is over at `now` (in all of them when None,
    /// as the hub stops) and forgets those minutes.
    pub(crate) fn close(&self, journal: &Journal, now: Option<Instant>) {
        let mut minutes = self.0.lock().unwrap_or_else(|e| e.into_inner());
        minutes.retain(|mac, minute| {
            let over = now.is_none_or(|now| minute.over(now));
            if over {
                minute.record(journal, mac);
            }
            !over
        });
    }
}

/// The furthest back a Mac's event may be dated.
const OLDEST: i64 = 24 * 60 * 60;

/// The time of an event the Mac dated `at`: its own clock, kept between the end of its previous
/// connection (at most a day back) and now.
pub(crate) fn dated(at: i64, previous_end: Option<i64>, now: i64) -> i64 {
    let floor = previous_end.unwrap_or(now).max(now - OLDEST).min(now);
    at.clamp(floor, now)
}

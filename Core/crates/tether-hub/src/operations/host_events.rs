//! Events a Mac reports about itself and its devices ([`HostMessage::Events`]).
//!
//! The hub takes them only from a Mac whose hello listed `events_v1`, stamps each with the Mac of
//! the connection it came over (a Mac cannot speak for another), keeps only a device ID and a
//! short code or a baseline's name and version from what the Mac sent, and takes at most
//! [`PER_MINUTE`] a minute from one Mac, however often it connects; the rest are counted in one
//! `worker.events-limited` event a minute. What a Mac says about updates of its Tether
//! ([`Reports::update`]) counts in the same minute.
//!
//! [`HostMessage::Events`]: tether_hub_link::protocol::HostMessage::Events

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

use tether_hub_link::baseline::valid_digest;
use tether_hub_link::device_events::{
    DELETIONS, REFUSALS, RETIREMENTS, SETTLES, STOPS, known_word,
};
use tether_hub_link::protocol::{
    self, COUNTS_LIMIT, HostEvent, HostEventKind, KEYS_LIMIT, agent_device_id, event_word,
};

use crate::journal::{Detail, Event, Journal, More};
use crate::updates::News;

/// The most events the hub takes from one Mac in a minute.
pub(crate) const PER_MINUTE: u32 = 120;

/// The longest code the hub keeps from a Mac's event.
const CODE_LIMIT: usize = 32;
/// The most slots a worker pool has.
const SLOT_LIMIT: u8 = 16;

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
        HostEventKind::BaselineSaveEnded => Event::BaselineSaveEnded,
        HostEventKind::SettleStarted => Event::SettleStarted,
        HostEventKind::SettleEnded => Event::SettleEnded,
        // The hub has said so itself since before a Mac could: one name for one fact.
        HostEventKind::Lost => Event::DeviceAbsent,
        HostEventKind::Stopped => Event::DeviceStopped,
        HostEventKind::Added => Event::DeviceAdded,
        HostEventKind::Removed => Event::DeviceRemoved,
        HostEventKind::Tier => Event::DeviceTier,
        HostEventKind::CleanupRetried => Event::CleanupRetried,
        HostEventKind::CleanupRecovered => Event::CleanupRecovered,
        HostEventKind::CleanupAbandoned => Event::CleanupAbandoned,
        HostEventKind::PhoneCleaned => Event::PhoneCleaned,
        HostEventKind::Reconciled => Event::Reconciled,
        HostEventKind::CleanupFinished => Event::CleanupFinished,
        HostEventKind::TargetMissed => Event::TargetMissed,
        HostEventKind::TargetMet => Event::TargetMet,
        HostEventKind::DeviceForeign => Event::DeviceForeign,
        HostEventKind::DeviceForeignState => Event::DeviceForeignState,
        HostEventKind::DeviceForeignEnded => Event::DeviceForeignEnded,
        HostEventKind::CleanupStalled => Event::CleanupStalled,
        HostEventKind::CreationStalled => Event::CreationStalled,
        HostEventKind::HostRefused => Event::HostRefused,
        HostEventKind::HostRefusalEnded => Event::HostRefusalEnded,
        HostEventKind::SettingsChanged => Event::SettingsChanged,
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

/// The words the reason of `kind` is one of, where the list is closed. Any other word is from a
/// newer Mac, and nothing in it is shown.
fn reasons(kind: HostEventKind) -> Option<&'static [&'static str]> {
    match kind {
        HostEventKind::Stopped => Some(STOPS),
        HostEventKind::Retired => Some(RETIREMENTS),
        HostEventKind::HostRefused | HostEventKind::HostRefusalEnded => Some(REFUSALS),
        _ => None,
    }
}

/// The same for what set an event off. A kind without a list has no trigger.
fn triggers(kind: HostEventKind) -> Option<&'static [&'static str]> {
    match kind {
        HostEventKind::Removed => Some(DELETIONS),
        HostEventKind::SettleStarted | HostEventKind::SettleEnded => Some(SETTLES),
        _ => None,
    }
}

/// The fields of a successful save, before the journal drops the save id and digest.
fn complete_save(told: &protocol::More) -> bool {
    told.save.as_deref().is_some_and(event_word)
        && told.digest.as_deref().is_some_and(valid_digest)
        && told
            .baseline
            .as_deref()
            .is_some_and(|id| tether_hub_link::baseline::version(id).is_ok())
}

/// What the hub keeps of `told`: ids, numbers and short codes, each within its bound.
fn more(kind: HostEventKind, told: &protocol::More) -> More {
    let word = |text: &Option<String>| text.clone().filter(|text| event_word(text));
    let trigger = triggers(kind).zip(told.trigger.as_deref());
    More {
        pool: word(&told.pool),
        slot: told.slot.filter(|slot| (1..=SLOT_LIMIT).contains(slot)),
        baseline: (told.baseline.clone())
            .filter(|id| tether_hub_link::baseline::version(id).is_ok()),
        counts: (told.counts.iter())
            .filter(|(name, _)| code(Some(name)).is_some())
            .take(COUNTS_LIMIT)
            .map(|(name, count)| (name.clone(), *count))
            .collect(),
        keys: (told.keys.iter())
            .filter(|name| event_word(name))
            .take(KEYS_LIMIT)
            .cloned()
            .collect(),
        trigger: trigger.map(|(known, word)| known_word(word, known).to_owned()),
        // Only the hub says which tags changed.
        ..More::default()
    }
}

/// The Mac connection a report came over.
pub(crate) struct Sender<'a> {
    pub mac: &'a str,
    pub label: &'a str,
    pub connection: u64,
    /// When the hub last saw this Mac before this connection: no event is older.
    pub previous_end: Option<i64>,
    pub worker: Option<protocol::WorkerPreparation>,
}

/// A device can disappear without a confirmation from the worker that held it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReleaseEvidence {
    Observed,
    Unconfirmed,
    Deleted {
        connection: u64,
        generation: uuid::Uuid,
        received: Instant,
    },
}

/// The identity available before a booking opens its circuit. An inconsistent
/// report cannot turn a known worker back into a legacy one.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum DeletionScope {
    Legacy,
    Worker(u64, uuid::Uuid),
    Uncertain,
}

#[derive(Clone, Copy)]
enum Retirement {
    Claimed(uuid::Uuid),
    UnusedCold,
    UnusedWarm(u32),
}

/// The existing slot generation is one random UUID per worker lifetime.
pub(crate) fn worker_generation(raw: &str) -> Option<uuid::Uuid> {
    let id = uuid::Uuid::parse_str(raw).ok()?;
    (id.get_version_num() == 4
        && id.get_variant() == uuid::Variant::RFC4122
        && id.to_string() == raw)
        .then_some(id)
}

/// A colon cannot come from a Mac's event id. Only current hubs strip
/// unverified worker counts, so never interpret those keys on an older row.
pub(crate) const WORKER_ORIGIN: &str = "worker:";

impl Sender<'_> {
    fn generation(&self, event: &HostEvent) -> Option<uuid::Uuid> {
        let worker = self.worker.as_ref()?;
        if event.device.as_ref() != Some(&worker.device)
            || event.more.as_ref()?.id.as_ref() != Some(&worker.generation)
        {
            return None;
        }
        worker_generation(&worker.generation)
    }

    fn retirement(&self, event: &HostEvent) -> Option<Retirement> {
        if event.event != HostEventKind::Retired {
            return None;
        }
        let generation = self.generation(event)?;
        let worker = self.worker.as_ref()?;
        let more = event.more.as_ref()?;
        match (
            more.counts.get("worker_claimed"),
            more.counts.get("unused_warm_ms"),
        ) {
            (Some(1), None) => Some(Retirement::Claimed(generation)),
            (Some(0), None) if !worker.prestarted => Some(Retirement::UnusedCold),
            (Some(0), Some(&ms))
                if worker.prestarted && event.reason.as_deref() != Some("crashed") =>
            {
                Some(Retirement::UnusedWarm(ms))
            }
            _ => None,
        }
    }
}

/// What each Mac has sent this minute. It is kept by Mac, not by connection, so that connecting
/// again does not start a new minute. [`Reports::close`] removes it when the minute is over.
#[derive(Default)]
pub(crate) struct Reports {
    minutes: Mutex<HashMap<String, Minute>>,
    devices: Devices,
    /// Who waits for a Mac's word that a device was deleted, by Mac, device and worker. A leaf lock.
    deletions: Mutex<Deletions>,
    /// Who asked for the removal of a baseline and when, by the word the Mac got for it: the Mac
    /// repeats the word in its event and never learns who it was. A leaf lock.
    removals: Mutex<HashMap<String, (String, i64)>>,
}

type Deletions = HashMap<(String, String, DeletionScope), watch::Sender<Option<ReleaseEvidence>>>;
/// The most removals whose asker is remembered, each for as long as a Mac's event may be late.
const REMOVALS: usize = 256;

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
    /// Whether the start of an update was recorded this minute, and whether the end of one was.
    update_started: bool,
    update_ended: bool,
}

/// The minute of the Mac `from` speaks for. One that is over at `now` is closed first.
fn current<'a>(
    minutes: &'a mut HashMap<String, Minute>,
    journal: &Journal,
    from: &Sender,
    now: Instant,
) -> &'a mut Minute {
    if minutes.get(from.mac).is_some_and(|minute| minute.over(now))
        && let Some(minute) = minutes.remove(from.mac)
    {
        minute.record(journal, from.mac);
    }
    minutes
        .entry(from.mac.to_owned())
        .or_insert_with(|| Minute {
            started: now,
            label: from.label.to_owned(),
            accepted: 0,
            limited: 0,
            told: false,
            dropped: 0,
            update_started: false,
            update_ended: false,
        })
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
    /// Waits for Mac `mac` to say that it deleted `device` or could not confirm it.
    /// The place goes with the receiver, so there are only as many as live bookings
    /// that ask.
    pub(crate) fn deletion(
        &self,
        mac: &str,
        device: &str,
        scope: DeletionScope,
    ) -> watch::Receiver<Option<ReleaseEvidence>> {
        if scope == DeletionScope::Uncertain {
            return watch::channel(Some(ReleaseEvidence::Unconfirmed)).1;
        }
        let mut deletions = self.deletions.lock().unwrap_or_else(|e| e.into_inner());
        deletions.retain(|_, sender| sender.receiver_count() > 0);
        deletions
            .entry((mac.to_owned(), device.to_owned(), scope))
            .or_insert_with(|| watch::channel(None).0)
            .subscribe()
    }

    /// Passes on what `event` says about a deletion, however many events the Mac sent this
    /// minute. A confirmed deletion stands.
    fn deleted(
        &self,
        from: &Sender<'_>,
        event: &HostEvent,
        retirement: Option<Retirement>,
        received: Instant,
    ) {
        // A worker can replay earlier events from a spool. Filter before
        // waking a waiter: a stale notice must leave the next one listening.
        let (scope, gone) = match (event.event, retirement) {
            (HostEventKind::Retired, Some(Retirement::Claimed(generation))) => (
                DeletionScope::Worker(from.connection, generation),
                ReleaseEvidence::Deleted {
                    connection: from.connection,
                    generation,
                    received,
                },
            ),
            (HostEventKind::Retired, _) if from.worker.is_none() => {
                (DeletionScope::Legacy, ReleaseEvidence::Observed)
            }
            (HostEventKind::CleanupUnconfirmed, _) => {
                let scope = match from.generation(event) {
                    Some(generation) => DeletionScope::Worker(from.connection, generation),
                    None if from.worker.is_none() => DeletionScope::Legacy,
                    None => return,
                };
                (scope, ReleaseEvidence::Unconfirmed)
            }
            _ => return,
        };
        let Some(device) = event.device.as_deref() else {
            return;
        };
        let deletions = self.deletions.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(sender) = deletions.get(&(from.mac.to_owned(), device.to_owned(), scope)) {
            sender.send_if_modified(|known| {
                let news = known.is_none_or(|current| current == ReleaseEvidence::Unconfirmed)
                    && *known != Some(gone);
                if news {
                    *known = Some(gone);
                }
                news
            });
        }
    }

    /// Remembers that `actor` asked for the removal that a Mac knows as `word`.
    pub(crate) fn asked_to_remove(&self, word: &str, actor: &str, at: i64) {
        let mut removals = self.removals.lock().unwrap_or_else(|e| e.into_inner());
        removals.retain(|_, (_, asked)| at - *asked < OLDEST);
        if removals.len() >= REMOVALS
            && let Some(oldest) = (removals.iter())
                .min_by_key(|(_, (_, asked))| *asked)
                .map(|(word, _)| word.clone())
        {
            removals.remove(&oldest);
        }
        removals.insert(word.to_owned(), (actor.to_owned(), at));
    }

    /// Who asked for the removal a Mac reports, when the hub passed it on.
    fn asker(&self, kind: HostEventKind, told: Option<&protocol::More>) -> Option<String> {
        if kind != HostEventKind::BaselineRemoved {
            return None;
        }
        let removals = self.removals.lock().unwrap_or_else(|e| e.into_inner());
        removals
            .get(told?.asked.as_deref()?)
            .map(|(actor, _)| actor.clone())
    }

    /// Records the events of one report that came over `from` at `now`.
    pub(crate) fn receive(
        &self,
        journal: &Journal,
        from: &Sender,
        events: Vec<HostEvent>,
        dropped: u32,
        now: Instant,
    ) {
        let mut minutes = self.minutes.lock().unwrap_or_else(|e| e.into_inner());
        let minute = current(&mut minutes, journal, from, now);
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
            let retirement = from.retirement(&reported);
            self.deleted(from, &reported, retirement, now);
            let Some(event) = event(reported.event) else {
                continue;
            };
            // An incomplete success must leave the event id free for a corrected report.
            if reported.event == HostEventKind::BaselineSaveEnded
                && reported.reason.as_deref() == Some("saved")
                && !reported.more.as_deref().is_some_and(complete_save)
            {
                continue;
            }
            if minute.accepted >= PER_MINUTE {
                minute.limited = minute.limited.saturating_add(1);
                continue;
            }
            minute.accepted += 1;
            let now_at = crate::fleet::now();
            let told = reported.more.as_deref();
            let origin = told.and_then(|more| more.id.as_deref().filter(|id| event_word(id)));
            // Use the same durable key even when a replay arrives over a new
            // connection and can no longer prove the original claim.
            let retirement_id = origin
                .filter(|_| reported.event == HostEventKind::Retired)
                .and_then(worker_generation)
                .map(|generation| format!("{WORKER_ORIGIN}{generation}"));
            let origin = retirement_id.as_deref().or(origin);
            // An event with an id waited in a file, whoever was connected meanwhile.
            let at = match origin {
                Some(_) => reported.at.clamp(now_at - OLDEST_KEPT, now_at),
                None => dated(reported.at, from.previous_end, now_at),
            };
            let mut detail = Detail::mac(from.mac, Some(from.label));
            if let Some(device) = reported.device.as_deref().filter(|id| agent_device_id(id)) {
                if reported.event == HostEventKind::Lost
                    && !self.devices.first_word(from.mac, device, Word::Mac, now)
                {
                    continue;
                }
                detail = detail.device(device);
                if let Some(booking) = self.devices.booking(from.mac, device, &reported, at) {
                    detail = detail.booking(&booking);
                }
            }
            let reason = reported.reason.as_deref();
            if let Some(code) = code(reason).or_else(|| baseline(reported.event, reason)) {
                detail = detail.reason(match reasons(reported.event) {
                    Some(known) => known_word(code, known),
                    None => code,
                });
            }
            if let Some(count) = reported.count {
                detail = detail.number(i64::from(count));
            }
            detail.more = (told.map(|told| more(reported.event, told))).unwrap_or_default();
            if reported.event == HostEventKind::Retired {
                // These two numbers are meaningful only from the same live worker.
                // Never count an arbitrary map entry as an idle interval.
                let counts = &mut detail.more.counts;
                counts.remove("worker_claimed");
                counts.remove("unused_warm_ms");
                if let Some(usage) = retirement
                    && counts.len() <= COUNTS_LIMIT - 2
                {
                    counts.insert(
                        "worker_claimed".into(),
                        u32::from(matches!(usage, Retirement::Claimed(_))),
                    );
                    if let Retirement::UnusedWarm(ms) = usage {
                        counts.insert("unused_warm_ms".into(), ms);
                    }
                }
            }
            if let Some(actor) = self.asker(reported.event, told) {
                detail = detail.actor(Some(&actor));
            }
            match origin {
                Some(id) => journal.record_once(event, Some(from.connection), detail, at, id),
                None => journal.record_detail_at(event, Some(from.connection), detail, at),
            }
        }
    }

    /// Records the start or the end of an update of the Mac's Tether, unless the Mac's minute is
    /// full: then it is counted with the rest, and the answer is false.
    ///
    /// Two places go beyond [`PER_MINUTE`], so that events before an update cannot hide it: the
    /// first start and the first end of each minute, and the one start and the one end of an
    /// update the hub asked for ([`News::asked`]), of which there are only as many as an
    /// administrator asked for.
    pub(crate) fn update(
        &self,
        journal: &Journal,
        from: &Sender,
        news: News,
        now: Instant,
    ) -> bool {
        let mut minutes = self.minutes.lock().unwrap_or_else(|e| e.into_inner());
        let minute = current(&mut minutes, journal, from, now);
        let recorded = if news.event == Event::UpdateStarted {
            &mut minute.update_started
        } else {
            &mut minute.update_ended
        };
        let is_first = !std::mem::replace(recorded, true);
        if minute.accepted >= PER_MINUTE && !is_first && !news.asked {
            // Counted once, however often the Mac repeats it.
            if !news.again {
                minute.limited = minute.limited.saturating_add(1);
            }
            return false;
        }
        minute.accepted = minute.accepted.saturating_add(1);
        journal.record_detail(news.event, Some(from.connection), news.detail);
        true
    }

    /// Whether the hub is the first to see that Mac `mac` no longer lists the held `device`. False
    /// when the Mac has reported the loss itself: one loss is one event and one alert.
    pub(crate) fn sees_lost(&self, mac: &str, device: &str, now: Instant) -> bool {
        self.devices.first_word(mac, device, Word::Hub, now)
    }

    /// Booking `booking` got `device` of Mac `mac` at `at`. A hold without a booking has none.
    pub(crate) fn held(&self, mac: &str, device: &str, booking: Option<&str>, at: i64) {
        self.devices.held(mac, device, booking, at);
    }

    /// Booking `booking` let `device` go at `at`.
    pub(crate) fn let_go(&self, mac: &str, device: &str, booking: &str, at: i64) {
        self.devices.let_go(mac, device, booking, at);
    }

    /// Records what was counted in each minute that is over at `now` (in all of them when None,
    /// as the hub stops) and forgets those minutes.
    pub(crate) fn close(&self, journal: &Journal, now: Option<Instant>) {
        let mut minutes = self.minutes.lock().unwrap_or_else(|e| e.into_inner());
        minutes.retain(|mac, minute| {
            let over = now.is_none_or(|now| minute.over(now));
            if over {
                minute.record(journal, mac);
            }
            !over
        });
    }
}

/// Who said that a held device was lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Word {
    /// The Mac, with the reason and at once.
    Mac,
    /// The hub, from the device missing in the Mac's list.
    Hub,
}

/// How long the other side's word about the same loss may follow. The Mac's comes first and the
/// row goes once the hold is over, which is at most this long after the device stopped. The Mac's
/// own word is late only when its report waited for the row's.
const HUB_AFTER_MAC: Duration = Duration::from_secs(15 * 60);
const MAC_AFTER_HUB: Duration = Duration::from_secs(2 * 60);
/// How long after a hold its device may be stopped for it to be that hold's stop, in seconds.
const STOPPED_AFTER_HOLD: i64 = 15 * 60;
/// How far the Mac's clock may differ from the hub's, in seconds, for a loss to count to a hold.
const CLOCKS_DIFFER: i64 = 120;
/// The most devices remembered at once, over all Macs.
const DEVICE_LIMIT: usize = 8192;

/// What the hub remembers of devices to complete a Mac's word about them: the last booking that
/// held each one, and who last said that it was lost. Both locks are leaves.
#[derive(Default)]
struct Devices {
    lost: Mutex<HashMap<(String, String), (Word, Instant)>>,
    bookings: Mutex<HashMap<(String, String), Held>>,
}

struct Held {
    booking: String,
    since: i64,
    until: Option<i64>,
}

impl Devices {
    fn first_word(&self, mac: &str, device: &str, word: Word, now: Instant) -> bool {
        let mut lost = self.lost.lock().unwrap_or_else(|e| e.into_inner());
        lost.retain(|_, (_, at)| now.duration_since(*at) < HUB_AFTER_MAC);
        let key = (mac.to_owned(), device.to_owned());
        let told = lost.get(&key).is_some_and(|&(first, at)| {
            let since = now.duration_since(at);
            match (first, word) {
                (Word::Mac, Word::Hub) => since < HUB_AFTER_MAC,
                (Word::Hub, Word::Mac) => since < MAC_AFTER_HUB,
                _ => false,
            }
        });
        if told {
            return false;
        }
        if lost.len() < DEVICE_LIMIT || lost.contains_key(&key) {
            lost.insert(key, (word, now));
        }
        true
    }

    fn held(&self, mac: &str, device: &str, booking: Option<&str>, at: i64) {
        let mut bookings = self.bookings.lock().unwrap_or_else(|e| e.into_inner());
        let key = (mac.to_owned(), device.to_owned());
        let Some(booking) = booking else {
            bookings.remove(&key);
            return;
        };
        if bookings.len() >= DEVICE_LIMIT {
            bookings.retain(|_, held| held.until.is_none_or(|end| at - end < STOPPED_AFTER_HOLD));
        }
        if bookings.len() < DEVICE_LIMIT || bookings.contains_key(&key) {
            bookings.insert(
                key,
                Held {
                    booking: booking.to_owned(),
                    since: at,
                    until: None,
                },
            );
        }
    }

    fn let_go(&self, mac: &str, device: &str, booking: &str, at: i64) {
        let mut bookings = self.bookings.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(held) = bookings.get_mut(&(mac.to_owned(), device.to_owned()))
            && held.booking == booking
        {
            held.until = Some(at);
        }
    }

    /// The booking a loss during a hold, or the stop at a hold's end, at `at` belongs to.
    fn booking(&self, mac: &str, device: &str, event: &HostEvent, at: i64) -> Option<String> {
        let after = match event.event {
            HostEventKind::Lost => 2,
            HostEventKind::Stopped
                if event.reason.as_deref()
                    == Some(tether_hub_link::device_events::STOPPED_FOR_HOLD) =>
            {
                STOPPED_AFTER_HOLD
            }
            _ => return None,
        };
        let bookings = self.bookings.lock().unwrap_or_else(|e| e.into_inner());
        bookings
            .get(&(mac.to_owned(), device.to_owned()))
            .filter(|held| {
                at >= held.since - CLOCKS_DIFFER && held.until.is_none_or(|end| at <= end + after)
            })
            .map(|held| held.booking.clone())
    }
}

/// The furthest back a Mac's event may be dated.
const OLDEST: i64 = 24 * 60 * 60;
/// The same for an event that waited in a file, such as one of a pool that had no worker.
const OLDEST_KEPT: i64 = 30 * 24 * 60 * 60;

/// The time of an event the Mac dated `at`: its own clock, kept between the end of its previous
/// connection (at most a day back) and now.
pub(crate) fn dated(at: i64, previous_end: Option<i64>, now: i64) -> i64 {
    let floor = previous_end.unwrap_or(now).max(now - OLDEST).min(now);
    at.clamp(floor, now)
}

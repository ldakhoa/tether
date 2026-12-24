//! What a Mac tells its hub about its devices as a whole: which it offers, and cleanups that did
//! not succeed at once.
//!
//! [`Offered`] tells the devices that come and go ([`HostEventKind::Added`] and
//! [`HostEventKind::Removed`]). The events come from the list the Mac sends its hub anyway, so they hold for every way a
//! device is offered or taken away: a phone enrolled in the lab, a device a person shares, a
//! simulator made or deleted. A list can also be short for a moment, or because the Mac cannot
//! read it, and that is no change:
//!
//! - what the first lists hold is where the comparison starts, for [`START`];
//! - a change counts once it has lasted [`SETTLE`];
//! - all simulators, or all emulators, missing at once means that their system does not answer.
//!   Nothing is said until some are listed again.
//!
//! The comparison goes on across connections: a Mac that connects again tells only what changed
//! while it was away.
//!
//! The list does not say why a device is gone. When Tether deleted it, the Mac's program says so
//! ([`Offered::deleted`]), and the removal carries that word.
//!
//! [`Cleanups`] turns the attempts to clean a device after a hold into the few events a person
//! needs: one an hour while they fail, one when it succeeds, one when Tether gives up. A device
//! given up on in an earlier run of the Mac's program ([`crate::memory`]) is told as clean when it
//! is offered for use again.

use std::collections::HashMap;
use std::time::Duration;

use tokio::time::Instant;

use crate::protocol::{DeviceSummary, HostEvent, HostEventKind, More};

/// The reason of a stop at the end of a hold ([`HostEventKind::Stopped`]).
pub const STOPPED_FOR_HOLD: &str = "hold";
/// Every reason of [`HostEventKind::Stopped`]. The second row are the Mac's own rules: nobody used
/// the device for as long as its owner set, the disk is full, `tether shutdown --all`.
pub const STOPS: &[&str] = &[
    "person",
    "tool",
    STOPPED_FOR_HOLD,
    "start_failed",
    "restart",
    "simulator_service",
    "outside",
    "idle_shutdown",
    "idle_delete",
    "free_disk",
    "shutdown_all",
];
/// Every word for why Tether deleted a device a Mac offered ([`HostEventKind::Removed`]).
pub const DELETIONS: &[&str] = &["person", "tool", "hold", "idle_delete", "free_disk"];
/// Why a disposable worker deleted a device nobody had used ([`HostEventKind::Retired`]).
pub const RETIREMENTS: &[&str] = &["memory_pressure", "drained", "released", "crashed"];
/// What answers on adb's port of a Mac is no adb server ([`HostEventKind::HostRefused`]).
pub const REFUSED_ADB_SERVER: &str = "adb-server";
/// A folder of a pool's worker is open to others, belongs to somebody else or was replaced.
pub const REFUSED_FOLDER: &str = "folder-open";
/// The same for what keeps a worker's device apart from every other device.
pub const REFUSED_DEVICE_SET: &str = "device-set";
/// Every reason of [`HostEventKind::HostRefused`].
pub const REFUSALS: &[&str] = &[REFUSED_ADB_SERVER, REFUSED_FOLDER, REFUSED_DEVICE_SET];
/// Why a worker waits until its device is quiet ([`HostEventKind::SettleStarted`] and
/// [`HostEventKind::SettleEnded`]): it was started ahead, or its files are to be kept.
pub const SETTLES: &[&str] = &["warm", "saved"];
/// What stands for a word that is not in its list, such as one from a newer Mac.
pub const OTHER: &str = "other";

/// `word` when it is one of `known`, else [`OTHER`].
pub fn known_word<'a>(word: &'a str, known: &[&str]) -> &'a str {
    if known.contains(&word) { word } else { OTHER }
}

/// How long after the first list new devices are part of what the Mac started with: each kind is
/// found in its own time.
pub const START: Duration = Duration::from_secs(60);
/// How long a change has to last.
pub const SETTLE: Duration = Duration::from_secs(5);
/// The kind of a real device, the only one whose last device can be taken away like any other.
const PHYSICAL: &str = "physical";
/// The most changes of one list told one by one; a Mac with more changed its settings.
const LIMIT: usize = 32;
/// The most deletions that wait for the list to show them, and for how long. Without a link no
/// list is compared.
const DELETED: usize = 64;
const DELETED_FOR: Duration = Duration::from_secs(60 * 60);

/// The devices a Mac offers.
#[derive(Default)]
pub struct Offered {
    since: Option<Instant>,
    /// What was told, or was there at the start: each device's kind by its ID.
    known: HashMap<String, String>,
    /// Changes that have not lasted long enough: since when.
    pending: HashMap<String, Instant>,
    /// Why Tether deleted a device, and when.
    deleted: HashMap<String, (String, Instant)>,
}

/// What a list changed.
#[derive(Default)]
pub struct Changes {
    pub events: Vec<HostEvent>,
    /// When to look again, while a change waits.
    pub again: Option<Instant>,
}

impl Offered {
    /// Tether deleted `device` at `now` because of `trigger`: the removal that follows says so.
    pub fn deleted(&mut self, device: String, trigger: String, now: Instant) {
        self.deleted
            .retain(|_, (_, at)| now.duration_since(*at) < DELETED_FOR);
        if self.deleted.len() >= DELETED
            && let Some(oldest) = (self.deleted.iter())
                .min_by_key(|(_, (_, at))| *at)
                .map(|(id, _)| id.clone())
        {
            self.deleted.remove(&oldest);
        }
        self.deleted.insert(device, (trigger, now));
    }

    /// What was said about the deletion of `device`, once.
    fn trigger(&mut self, device: &str, now: Instant) -> Option<Box<More>> {
        let (trigger, at) = self.deleted.remove(device)?;
        (now.duration_since(at) < DELETED_FOR).then(|| {
            Box::new(More {
                trigger: Some(trigger),
                ..More::default()
            })
        })
    }

    /// Compares the list of `devices` at `now` with those before.
    pub fn observe(&mut self, devices: &[DeviceSummary], now: Instant) -> Changes {
        let mut changes = Changes::default();
        if self.since.is_none() && devices.is_empty() {
            return changes;
        }
        let since = *self.since.get_or_insert(now);
        let starting = now.duration_since(since) < START;
        let listed: HashMap<&str, &str> = devices
            .iter()
            .map(|device| (device.id.as_str(), device.kind.as_str()))
            .collect();
        let answers = |kind: &str| kind == PHYSICAL || listed.values().any(|one| *one == kind);
        let mut changed: Vec<(String, String, HostEventKind)> = listed
            .iter()
            .filter(|(id, _)| !self.known.contains_key(**id))
            .map(|(id, kind)| (id.to_string(), kind.to_string(), HostEventKind::Added))
            .collect();
        if starting {
            for (id, kind, _) in changed.drain(..) {
                self.known.insert(id, kind);
            }
        }
        changed.extend(
            self.known
                .iter()
                .filter(|(id, kind)| !listed.contains_key(id.as_str()) && answers(kind))
                .map(|(id, kind)| (id.clone(), kind.clone(), HostEventKind::Removed)),
        );
        // A change that went back is none.
        self.pending
            .retain(|id, _| changed.iter().any(|(one, ..)| one == id));
        changed.sort_by(|a, b| a.0.cmp(&b.0));
        for (id, kind, event) in changed {
            let from = *self.pending.entry(id.clone()).or_insert(now);
            if now.duration_since(from) < SETTLE {
                let at = from + SETTLE;
                changes.again = Some(changes.again.map_or(at, |again| again.min(at)));
                continue;
            }
            self.pending.remove(&id);
            // A device that is there again was not the one that was deleted.
            let more = (self.trigger(&id, now)).filter(|_| event == HostEventKind::Removed);
            if event == HostEventKind::Added {
                self.known.insert(id.clone(), kind.clone());
            } else {
                self.known.remove(&id);
            }
            if changes.events.len() < LIMIT {
                changes.events.push(HostEvent {
                    event,
                    at: seconds_since_1970(),
                    device: Some(id),
                    reason: Some(kind),
                    count: None,
                    more,
                });
            }
        }
        changes
    }
}

/// How long a cleanup that keeps failing says nothing after an event about it.
pub const CLEANUP_QUIET: Duration = Duration::from_secs(60 * 60);

/// The cleanups that have failed and not succeeded since.
#[derive(Default)]
pub struct Cleanups(HashMap<String, Failing>);

struct Failing {
    since: Instant,
    /// How long it waited before this program started.
    before: Duration,
    /// Given up on by an earlier run, and this one has said nothing about it yet.
    remembered: bool,
    attempts: u32,
    told: Option<Instant>,
    abandoned: bool,
}

impl Failing {
    fn waited(&self, now: Instant) -> String {
        waiting(self.before + now.duration_since(self.since))
    }
}

impl Cleanups {
    /// Takes over a device that an earlier run gave up on, `before` this one began.
    pub fn remember(&mut self, device: String, before: Duration, now: Instant) {
        self.0.entry(device).or_insert(Failing {
            since: now,
            before,
            remembered: true,
            attempts: 0,
            told: Some(now),
            abandoned: false,
        });
    }

    /// Whether a device of an earlier run still waits for [`Self::usable_again`].
    pub fn remembers(&self) -> bool {
        self.0.values().any(|failing| failing.remembered)
    }

    /// The devices of an earlier run that `devices`, the Mac's list, offers for use: a person or
    /// the start of the Mac dealt with what was left on them. Pass the list some time after the
    /// start, when the cleanups the Mac begins by itself are known here or in the list.
    pub fn usable_again(&self, devices: &[DeviceSummary]) -> Vec<HostEvent> {
        (devices.iter())
            .filter(|row| row.unavailable_reason.is_none() && row.state != "unavailable")
            .filter(|row| self.0.get(&row.id).is_some_and(|one| one.remembered))
            .map(|row| HostEvent {
                device: Some(row.id.clone()),
                ..HostEvent::new(HostEventKind::CleanupRecovered, seconds_since_1970())
            })
            .collect()
    }

    /// Passes `event` on, or not. For the three events about cleanups, the Mac's program reports
    /// every attempt; `count` is the number of attempts so far where the program counts them. The
    /// first failure is no event: another attempt follows and usually succeeds.
    pub fn filter(&mut self, mut event: HostEvent, now: Instant) -> Option<HostEvent> {
        use HostEventKind::{CleanupAbandoned, CleanupRecovered, CleanupRetried};
        if !matches!(
            event.event,
            CleanupRetried | CleanupRecovered | CleanupAbandoned
        ) {
            return Some(event);
        }
        let device = event.device.clone()?;
        if event.event == CleanupRecovered {
            let failing = self.0.remove(&device)?;
            failing.told?;
            // Nobody counted the attempts of an earlier run.
            event.count = (!failing.remembered).then(|| failing.attempts.saturating_add(1));
            event.reason = Some(failing.waited(now));
            return Some(event);
        }
        let failing = self.0.entry(device).or_insert(Failing {
            since: now,
            before: Duration::ZERO,
            remembered: false,
            attempts: 0,
            told: None,
            abandoned: false,
        });
        failing.attempts = event
            .count
            .unwrap_or_else(|| failing.attempts.saturating_add(1));
        let abandoned = event.event == CleanupAbandoned;
        failing.remembered = false;
        let quiet = failing
            .told
            .is_some_and(|told| now.duration_since(told) < CLEANUP_QUIET);
        if failing.abandoned || (!abandoned && (failing.attempts < 2 || quiet)) {
            return None;
        }
        failing.abandoned = abandoned;
        failing.told = Some(now);
        event.count = Some(failing.attempts);
        event.reason = Some(failing.waited(now));
        Some(event)
    }
}

/// How long something has waited, as a reason: `waiting-90m`, or `waiting-5h` from two hours.
fn waiting(time: Duration) -> String {
    let minutes = time.as_secs() / 60;
    if minutes < 120 {
        format!("waiting-{minutes}m")
    } else {
        format!("waiting-{}h", minutes / 60)
    }
}

/// The Mac's clock now, as events are dated.
pub fn seconds_since_1970() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, kind: &str) -> DeviceSummary {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": "Test iPhone", "kind": kind, "platform": "iOS", "state": "shutdown",
        }))
        .unwrap()
    }

    /// A Mac at work: it offers a phone and two simulators since longer than [`START`].
    fn at_work() -> (Offered, Vec<DeviceSummary>, Instant) {
        let mut offered = Offered::default();
        let start = Instant::now();
        let rows = vec![
            row("phone-1", PHYSICAL),
            row("sim-1", "simulator"),
            row("sim-2", "simulator"),
        ];
        assert!(offered.observe(&[], start).events.is_empty());
        assert!(offered.observe(&rows[..1], start).events.is_empty());
        // The simulators are found later, and still belong to the start.
        let first = offered.observe(&rows, start + Duration::from_secs(20));
        assert!(first.events.is_empty() && first.again.is_none());
        (offered, rows, start + START)
    }

    fn told(changes: &Changes) -> Vec<(HostEventKind, &str, &str)> {
        changes
            .events
            .iter()
            .map(|event| {
                let (device, reason) = (event.device.as_deref(), event.reason.as_deref());
                (event.event, device.unwrap(), reason.unwrap())
            })
            .collect()
    }

    #[test]
    fn a_device_that_is_offered_or_taken_away_is_told_once_after_it_lasted() {
        let (mut offered, mut rows, now) = at_work();
        rows.push(row("phone-2", PHYSICAL));
        let first = offered.observe(&rows, now);
        assert!(first.events.is_empty());
        assert_eq!(first.again, Some(now + SETTLE));
        let after = offered.observe(&rows, now + SETTLE);
        assert_eq!(told(&after), [(HostEventKind::Added, "phone-2", PHYSICAL)]);
        assert_eq!(after.again, None);
        let later = now + Duration::from_secs(100);
        assert!(offered.observe(&rows, later).events.is_empty());

        rows.retain(|device| device.kind != PHYSICAL);
        offered.observe(&rows, later);
        assert_eq!(
            told(&offered.observe(&rows, later + SETTLE)),
            [
                (HostEventKind::Removed, "phone-1", PHYSICAL),
                (HostEventKind::Removed, "phone-2", PHYSICAL)
            ]
        );
    }

    #[test]
    fn a_removal_says_which_rule_deleted_the_device_and_only_that_one() {
        let (mut offered, mut rows, now) = at_work();
        offered.deleted("sim-1".into(), "idle_delete".into(), now);
        // The list may still show it for a moment.
        assert!(offered.observe(&rows, now).events.is_empty());
        rows.retain(|device| device.id == "sim-2");
        offered.observe(&rows, now);
        let gone = offered.observe(&rows, now + SETTLE);
        let words: Vec<_> = (gone.events.iter())
            .map(|event| {
                let trigger = event.more.as_ref().and_then(|more| more.trigger.as_deref());
                (event.device.as_deref().unwrap(), trigger)
            })
            .collect();
        assert_eq!(words, [("phone-1", None), ("sim-1", Some("idle_delete"))]);

        // The same device made again and taken away by something else has no word.
        let again = now + Duration::from_secs(60);
        for at in [again, again + SETTLE] {
            offered.observe(&[row("sim-1", "simulator"), row("sim-2", "simulator")], at);
        }
        offered.observe(&rows, again + SETTLE * 2);
        let gone = offered.observe(&rows, again + SETTLE * 3);
        assert_eq!(gone.events.len(), 1);
        assert_eq!(gone.events[0].more, None);
    }

    #[test]
    fn deletions_the_list_never_shows_are_forgotten() {
        let mut offered = Offered::default();
        let now = Instant::now();
        for number in 0..=DELETED {
            let at = now + Duration::from_secs(number as u64);
            offered.deleted(format!("sim-{number}"), "person".into(), at);
        }
        assert_eq!(offered.deleted.len(), DELETED);
        assert!(offered.trigger("sim-0", now).is_none(), "the oldest went");
        assert!(offered.trigger("sim-1", now + DELETED_FOR * 2).is_none());
        offered.deleted("sim-x".into(), "person".into(), now + DELETED_FOR * 2);
        assert_eq!(offered.deleted.len(), 1);
    }

    #[test]
    fn a_word_outside_its_list_is_told_as_other() {
        assert_eq!(known_word("free_disk", DELETIONS), "free_disk");
        assert_eq!(known_word("moon_phase", DELETIONS), OTHER);
        for word in STOPS.iter().chain(DELETIONS).chain(RETIREMENTS) {
            assert!(word.len() <= 32 && *word != OTHER);
        }
    }

    fn cleanup(event: HostEventKind) -> HostEvent {
        HostEvent {
            event,
            at: 1,
            device: Some("sim-1".into()),
            reason: None,
            count: None,
            more: None,
        }
    }

    #[test]
    fn a_cleanup_that_keeps_failing_is_one_event_an_hour_with_its_count() {
        use HostEventKind::{CleanupRecovered, CleanupRetried};
        let mut cleanups = Cleanups::default();
        let start = Instant::now();
        // An attempt every ten minutes for three hours, the first of which failed at the start.
        let told: Vec<_> = (0..=18)
            .filter_map(|n| {
                let at = start + Duration::from_secs(n * 600);
                cleanups.filter(cleanup(CleanupRetried), at)
            })
            .map(|event| (event.count.unwrap(), event.reason.unwrap()))
            .collect();
        let told: Vec<_> = told.iter().map(|(n, why)| (*n, why.as_str())).collect();
        assert_eq!(
            told,
            [(2, "waiting-10m"), (8, "waiting-70m"), (14, "waiting-2h")]
        );
        let at = start + Duration::from_secs(19 * 600);
        let recovered = cleanups.filter(cleanup(CleanupRecovered), at).unwrap();
        assert_eq!(recovered.count, Some(20));
        assert_eq!(recovered.reason.as_deref(), Some("waiting-3h"));
        // A success after that is an ordinary cleanup.
        assert!(cleanups.filter(cleanup(CleanupRecovered), at).is_none());
    }

    #[test]
    fn a_cleanup_that_works_the_second_time_is_no_news_and_an_abandoned_one_is_told_once() {
        use HostEventKind::{CleanupAbandoned, CleanupRecovered, CleanupRetried, Stopped};
        let mut cleanups = Cleanups::default();
        let now = Instant::now();
        assert!(cleanups.filter(cleanup(CleanupRetried), now).is_none());
        assert!(cleanups.filter(cleanup(CleanupRecovered), now).is_none());

        let given_up = cleanups.filter(cleanup(CleanupAbandoned), now).unwrap();
        assert_eq!(
            (given_up.count, given_up.reason.as_deref()),
            (Some(1), Some("waiting-0m"))
        );
        let later = now + CLEANUP_QUIET * 2;
        assert!(cleanups.filter(cleanup(CleanupAbandoned), later).is_none());
        assert!(cleanups.filter(cleanup(CleanupRetried), later).is_none());
        // A person helped.
        assert!(cleanups.filter(cleanup(CleanupRecovered), later).is_some());
        // Every other event passes as it is.
        let other = cleanup(Stopped);
        assert_eq!(cleanups.filter(other.clone(), now), Some(other));
    }

    #[test]
    fn a_device_an_earlier_run_gave_up_on_is_told_as_clean_when_it_is_offered_again() {
        use HostEventKind::{CleanupAbandoned, CleanupRecovered, CleanupRetried};
        let now = Instant::now();
        let hours = Duration::from_secs(5 * 3600);
        let mut cleanups = Cleanups::default();
        for id in ["sim-1", "sim-2", "sim-3"] {
            cleanups.remember(id.into(), hours, now);
        }
        // One is still out of use, one is not there, one that was never given up on is.
        let kept_out = DeviceSummary {
            unavailable_reason: Some("Cleaning up.".into()),
            ..row("sim-2", "simulator")
        };
        let list = [
            row("sim-1", "simulator"),
            kept_out,
            row("sim-4", "simulator"),
        ];
        let found = cleanups.usable_again(&list);
        assert_eq!(found.len(), 1);
        let event = cleanups.filter(found[0].clone(), now).unwrap();
        assert_eq!(event.event, CleanupRecovered);
        assert_eq!(event.device.as_deref(), Some("sim-1"));
        assert_eq!(
            (event.count, event.reason.as_deref()),
            (None, Some("waiting-5h"))
        );
        assert!(cleanups.usable_again(&list).is_empty(), "once");

        // What this run says itself counts from then on.
        let mut again = cleanup(CleanupAbandoned);
        again.device = Some("sim-2".into());
        let again = cleanups.filter(again, now).unwrap();
        assert_eq!(again.reason.as_deref(), Some("waiting-5h"));
        let mut retried = cleanup(CleanupRetried);
        retried.device = Some("sim-3".into());
        cleanups.filter(retried, now);
        assert!(!cleanups.remembers());
        let list = [row("sim-2", "simulator"), row("sim-3", "simulator")];
        assert!(cleanups.usable_again(&list).is_empty());
    }

    #[test]
    fn a_change_that_goes_back_is_not_told() {
        let (mut offered, rows, now) = at_work();
        assert!(offered.observe(&rows[1..], now).again.is_some());
        let back = offered.observe(&rows, now + Duration::from_secs(1));
        assert!(back.again.is_none());
        assert!(offered.observe(&rows, now + SETTLE * 2).events.is_empty());
    }

    #[test]
    fn simulators_that_all_vanish_say_nothing_and_neither_does_their_return() {
        let (mut offered, rows, now) = at_work();
        // The simulator service does not answer: the phone stays, every simulator is gone.
        for seconds in [0, 5, 600] {
            let at = now + Duration::from_secs(seconds);
            let gone = offered.observe(&rows[..1], at);
            assert!(gone.events.is_empty() && gone.again.is_none());
        }
        // It answers again, and one simulator was deleted meanwhile.
        let at = now + Duration::from_secs(700);
        offered.observe(&rows[..2], at);
        assert_eq!(
            told(&offered.observe(&rows[..2], at + SETTLE)),
            [(HostEventKind::Removed, "sim-2", "simulator")]
        );
    }
}

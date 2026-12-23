//! Compares the devices of a pool, and which of them run, with the slot records. A device nobody
//! recorded, or one that was started, stopped or deleted by somebody else, is told and never
//! touched: nothing here stops, deletes or adopts anything.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use tether_hub_link::protocol::{HostEvent, HostEventKind};

use super::config::WorkersFile;
use super::recover::{self, Guests};
use super::slots::{SlotRecord, State};
use super::tell;

/// The most findings that count on one slot.
const PER_SLOT: usize = 8;
/// A finding counts once it was the same at this many looks: a record follows what happens on
/// its slot by a moment.
const LOOKS: u32 = 2;
/// The same on a parked slot, five seconds apart. `worker recover` may be at work there, and it
/// waits up to three minutes for a device to stop and to go away.
const PARKED_LOOKS: u32 = 40;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum What {
    /// It is in the slot's storage and no record names it.
    Foreign,
    /// It runs, and should not.
    Running,
    /// It should run, and does not.
    Stopped,
    /// The record names it and it is gone.
    Missing,
}

impl What {
    fn word(self) -> Option<&'static str> {
        Some(match self {
            Self::Foreign => return None,
            Self::Running => "running",
            Self::Stopped => "stopped",
            Self::Missing => "missing",
        })
    }
}

/// One device that does not fit the records.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Found {
    pub device: String,
    pub what: What,
}

impl Found {
    pub fn new(device: &str, what: What) -> Self {
        Self {
            device: device.to_owned(),
            what,
        }
    }
}

/// What one look at the pool saw.
pub struct Sight {
    /// The devices that run, of this account's.
    pub running: Vec<String>,
    /// The devices in each slot's storage. A slot whose storage could not be listed is not here.
    pub there: BTreeMap<u8, Vec<String>>,
}

/// Looks at `slots`. It opens and lists, and takes no lock. None when the running devices cannot
/// be listed: that says nothing about any of them.
pub fn look(file: &WorkersFile, slots: &[u8], guests: &dyn Guests) -> Option<Sight> {
    let running = guests.running().ok()?;
    let there = slots
        .iter()
        .filter_map(|&slot| Some((slot, recover::devices(file, slot).ok()?)))
        .collect();
    Some(Sight { running, there })
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

fn has(devices: &[String], device: &str) -> bool {
    devices.iter().any(|other| same(other, device))
}

/// What does not fit `record`, with the devices in its slot's storage and those that run. None
/// while the record says that its device is made, started or removed just now.
pub fn judge(record: &SlotRecord, there: &[String], running: &[String]) -> Option<BTreeSet<Found>> {
    let mine = record.device.as_deref();
    let mut found = BTreeSet::new();
    match record.state {
        // An open slot's worker logs that it takes its place in the pool before it makes anything,
        // and leaves `Open` with that.
        State::Free | State::Open => {}
        // Without a logged device nothing tells the slot's own one from another.
        State::Parked if mine.is_none() => return Some(found),
        State::Parked => {}
        State::Ready | State::Held if record.release_at.is_none() && record.term_at.is_none() => {
            let mine = mine?;
            if !has(there, mine) {
                found.insert(Found::new(mine, What::Missing));
            } else if record.state == State::Ready {
                // Whoever holds a device may stop and start it.
                match (record.warm, has(running, mine)) {
                    (true, false) => found.insert(Found::new(mine, What::Stopped)),
                    (false, true) => found.insert(Found::new(mine, What::Running)),
                    _ => false,
                };
            }
        }
        _ => return None,
    }
    let mine = mine.filter(|_| record.state != State::Free);
    found.extend(
        there
            .iter()
            .filter(|device| !mine.is_some_and(|mine| same(mine, device)))
            .map(|device| Found::new(device, What::Foreign)),
    );
    while found.len() > PER_SLOT {
        found.pop_last();
    }
    Some(found)
}

/// That `found` began on `slot`, or is `over`.
fn event(found: &Found, over: bool, at: u64, slot: u8, record: &SlotRecord) -> HostEvent {
    HostEvent {
        device: Some(found.device.clone()),
        reason: found.what.word().map(str::to_owned),
        ..tell::on_slot(
            match (over, found.what) {
                (true, _) => HostEventKind::DeviceForeignEnded,
                (false, What::Foreign) => HostEventKind::DeviceForeign,
                (false, _) => HostEventKind::DeviceForeignState,
            },
            at,
            slot,
            record,
        )
    }
}

/// Takes back what was `told` about slots above `total`, which nobody follows any more: without
/// this it would stand at the hub for good.
pub fn let_go(told: &mut BTreeMap<u8, BTreeSet<Found>>, total: u8, at: u64) -> Vec<HostEvent> {
    let Some(first) = total.checked_add(1) else {
        return Vec::new();
    };
    let gone = told.split_off(&first);
    gone.iter()
        .flat_map(|(slot, found)| found.iter().map(move |one| (*slot, one)))
        .map(|(slot, one)| event(one, true, at, slot, &SlotRecord::default()))
        .collect()
}

/// Whether the record still says what it said when the look began.
fn unchanged(then: &SlotRecord, now: &SlotRecord) -> bool {
    let key = |record: &SlotRecord| {
        (
            (record.state, record.since, record.warm),
            (record.device.clone(), record.generation.clone()),
            (record.release_at, record.term_at),
        )
    };
    key(then) == key(now)
}

/// How a parked slot's device was at the first look since the slot was parked, or before what was
/// already told about it: a new supervisor goes on where the last one stopped.
struct Parked {
    since: u64,
    there: bool,
    runs: bool,
}

/// Turns looks into events: each change once, when it stayed the same for a few looks.
#[derive(Default)]
pub struct Watch {
    last: BTreeMap<u8, (BTreeSet<Found>, u32)>,
    parked: BTreeMap<u8, Parked>,
}

impl Watch {
    /// Takes in what a look saw on `slot`, whose record was `then` before the look and is `now`.
    /// `told` is what the hub was told about the slot and changes with the events.
    pub fn slot(
        &mut self,
        slot: u8,
        (then, now): (&SlotRecord, &SlotRecord),
        sight: &Sight,
        told: &mut BTreeSet<Found>,
        at: u64,
    ) -> Vec<HostEvent> {
        let judged = sight
            .there
            .get(&slot)
            .filter(|_| unchanged(then, now))
            .and_then(|there| {
                let mut found = judge(now, there, &sight.running)?;
                found.extend(self.since_parked(slot, now, (there, &sight.running), told));
                Some(found)
            });
        let Some(found) = judged else {
            self.last.remove(&slot);
            return Vec::new();
        };
        let looks = match self.last.remove(&slot) {
            Some((last, looks)) if last == found => looks.saturating_add(1),
            _ => 1,
        };
        self.last.insert(slot, (found.clone(), looks));
        let enough = if now.state == State::Parked {
            PARKED_LOOKS
        } else {
            LOOKS
        };
        if looks < enough || *told == found {
            return Vec::new();
        }
        let event = |found: &Found, over: bool| event(found, over, at, slot, now);
        // Ends first: a device that now has another finding must not end up without one.
        let ended = told.difference(&found).map(|found| event(found, true));
        let began = found.difference(told).map(|found| event(found, false));
        let events = ended.chain(began).collect();
        *told = found;
        events
    }

    /// What changed about a parked slot's own device since the first look, or since before what
    /// was `told`. Its record says nothing about whether it runs, and nobody but a person does
    /// anything there.
    fn since_parked(
        &mut self,
        slot: u8,
        record: &SlotRecord,
        (there, running): (&[String], &[String]),
        told: &BTreeSet<Found>,
    ) -> Option<Found> {
        let Some(mine) = record
            .device
            .as_deref()
            .filter(|_| record.state == State::Parked)
        else {
            self.parked.remove(&slot);
            return None;
        };
        let (is_there, runs) = (has(there, mine), has(running, mine));
        let told =
            |what: What| (told.iter()).any(|one| one.what == what && same(&one.device, mine));
        let begin = || Parked {
            since: record.since,
            there: is_there || told(What::Missing),
            runs: (runs || told(What::Stopped)) && !told(What::Running),
        };
        let first = self.parked.entry(slot).or_insert_with(begin);
        if first.since != record.since {
            *first = begin();
        }
        let what = if first.there && !is_there {
            What::Missing
        } else if runs && !first.runs {
            What::Running
        } else if first.runs && !runs {
            What::Stopped
        } else {
            return None;
        };
        Some(Found::new(mine, what))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINE: &str = "00000000-0000-0000-0000-00000000A001";
    const OTHER: &str = "00000000-0000-0000-0000-00000000A002";

    fn record(state: State, warm: bool) -> SlotRecord {
        let mut record = SlotRecord {
            warm,
            baseline: Some("phone@1".into()),
            device: Some(MINE.into()),
            ..SlotRecord::default()
        };
        record.set(state, 5, None);
        record
    }

    fn ids(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    fn sight(there: &[&str], running: &[&str]) -> Sight {
        Sight {
            running: ids(running),
            there: BTreeMap::from([(2, ids(there))]),
        }
    }

    #[test]
    fn a_device_is_held_against_what_its_record_says_should_be() {
        use What::{Foreign, Missing, Running, Stopped};
        let lower = MINE.to_lowercase();
        let found = |record: &SlotRecord, there: &[&str], running: &[&str]| {
            judge(record, &ids(there), &ids(running)).map(|found| {
                found
                    .into_iter()
                    .map(|one| (one.device == MINE, one.what))
                    .collect::<Vec<_>>()
            })
        };
        let (ready, cold) = (record(State::Ready, true), record(State::Ready, false));
        let held = record(State::Held, true);
        assert_eq!(found(&ready, &[MINE], &[lower.as_str()]), Some(vec![]));
        assert_eq!(found(&ready, &[MINE], &[]), Some(vec![(true, Stopped)]));
        assert_eq!(found(&cold, &[MINE], &[]), Some(vec![]));
        assert_eq!(found(&cold, &[MINE], &[MINE]), Some(vec![(true, Running)]));
        // Whoever holds it may stop it, but it does not go away.
        assert_eq!(found(&held, &[MINE], &[]), Some(vec![]));
        assert_eq!(found(&held, &[], &[]), Some(vec![(true, Missing)]));
        assert_eq!(
            found(&ready, &[MINE, OTHER], &[MINE]),
            Some(vec![(false, Foreign)])
        );
        // A free slot has nothing, whatever device its record still names.
        let free = record(State::Free, true);
        assert_eq!(found(&free, &[], &[]), Some(vec![]));
        assert_eq!(found(&free, &[MINE], &[]), Some(vec![(true, Foreign)]));
        // A parked slot whose worker logged no device could hold just that one.
        let parked = record(State::Parked, true);
        assert_eq!(found(&parked, &[MINE], &[]), Some(vec![]));
        assert_eq!(
            found(&parked, &[MINE, OTHER], &[]),
            Some(vec![(false, Foreign)])
        );
        let unlogged = SlotRecord {
            device: None,
            ..parked
        };
        assert_eq!(found(&unlogged, &[OTHER], &[]), Some(vec![]));
        // An open slot has none either, until its worker says that it makes one for a booking.
        let mut open = SlotRecord {
            creates: true,
            device: None,
            ..record(State::Open, false)
        };
        assert_eq!(found(&open, &[], &[]), Some(vec![]));
        assert_eq!(found(&open, &[OTHER], &[]), Some(vec![(false, Foreign)]));
        for (line, told) in [
            (
                r#"{"event":"pool_reserved","pool_slot":"2"}"#.to_owned(),
                None,
            ),
            (
                format!(r#"{{"event":"provisioned","device":"{MINE}"}}"#),
                None,
            ),
            (r#"{"event":"warmed"}"#.to_owned(), None),
            (r#"{"event":"claimed"}"#.to_owned(), Some(vec![])),
            (r#"{"event":"retiring"}"#.to_owned(), None),
        ] {
            open.apply(line.as_bytes(), 6);
            assert_eq!(found(&open, &[MINE], &[MINE]), told, "{line}");
        }
        // While a device is made or removed its record cannot be right.
        for state in [
            State::Provisioning,
            State::Starting,
            State::Retiring,
            State::Unknown,
        ] {
            assert_eq!(
                found(&record(state, true), &[OTHER], &[]),
                None,
                "{state:?}"
            );
        }
        let released = SlotRecord {
            release_at: Some(9),
            ..record(State::Ready, true)
        };
        assert_eq!(found(&released, &[MINE], &[]), None);
        // However many there are, a few are told.
        let many = (0..40).map(|n| format!("device-{n}")).collect::<Vec<_>>();
        assert_eq!(judge(&free, &many, &[]).unwrap().len(), PER_SLOT);
    }

    #[test]
    fn a_change_is_told_once_after_two_looks_and_so_is_its_end() {
        let (mut watch, mut told) = (Watch::default(), BTreeSet::new());
        let ready = record(State::Ready, true);
        let mut look = |record: (&SlotRecord, &SlotRecord), sight: &Sight| {
            watch
                .slot(2, record, sight, &mut told, 7_000)
                .into_iter()
                .map(|event| {
                    assert_eq!((event.at, event.more.unwrap().slot), (7, Some(2)));
                    (event.event, event.reason.unwrap_or_default())
                })
                .collect::<Vec<_>>()
        };
        let same = (&ready, &ready);
        assert_eq!(look(same, &sight(&[MINE], &[])), []);
        let state = |kind: HostEventKind, reason: &str| (kind, reason.to_owned());
        assert_eq!(
            look(same, &sight(&[MINE], &[])),
            [state(HostEventKind::DeviceForeignState, "stopped")]
        );
        assert_eq!(look(same, &sight(&[MINE], &[])), []);
        // One look that differs is not a change, and neither is a slot that could not be listed.
        assert_eq!(look(same, &sight(&[MINE], &[MINE])), []);
        assert_eq!(look(same, &sight(&[MINE], &[])), []);
        let unlisted = Sight {
            running: Vec::new(),
            there: BTreeMap::new(),
        };
        assert_eq!(look(same, &unlisted), []);
        // It went away altogether: one finding ends before the next begins.
        assert_eq!(look(same, &sight(&[], &[])), []);
        assert_eq!(
            look(same, &sight(&[], &[])),
            [
                state(HostEventKind::DeviceForeignEnded, "stopped"),
                state(HostEventKind::DeviceForeignState, "missing")
            ]
        );
        // The record moved on during the look, so the look says nothing about it.
        let free = record(State::Free, true);
        assert_eq!(look((&ready, &free), &sight(&[OTHER], &[])), []);
        assert_eq!(look((&free, &free), &sight(&[OTHER], &[])), []);
        assert_eq!(
            look((&free, &free), &sight(&[OTHER], &[])),
            [
                state(HostEventKind::DeviceForeignEnded, "missing"),
                state(HostEventKind::DeviceForeign, "")
            ]
        );
        assert_eq!(look((&free, &free), &sight(&[], &[])), []);
        assert_eq!(
            look((&free, &free), &sight(&[], &[])),
            [state(HostEventKind::DeviceForeignEnded, "")]
        );
    }

    #[test]
    fn a_parked_device_is_told_when_somebody_starts_it_and_not_while_recovery_works() {
        let (mut watch, mut told) = (Watch::default(), BTreeSet::new());
        let parked = record(State::Parked, true);
        let mut look = |sight: &Sight, times: u32| {
            (0..times)
                .flat_map(|_| watch.slot(2, (&parked, &parked), sight, &mut told, 7_000))
                .map(|event| (event.event, event.reason))
                .collect::<Vec<_>>()
        };
        assert_eq!(look(&sight(&[MINE], &[]), 3), []);
        assert_eq!(look(&sight(&[MINE], &[MINE]), PARKED_LOOKS - 1), []);
        assert_eq!(
            look(&sight(&[MINE], &[MINE]), 5),
            [(HostEventKind::DeviceForeignState, Some("running".into()))]
        );
        assert_eq!(
            look(&sight(&[MINE], &[]), PARKED_LOOKS),
            [(HostEventKind::DeviceForeignEnded, Some("running".into()))]
        );
    }

    #[test]
    fn a_new_supervisor_goes_on_with_what_was_told_about_a_parked_device() {
        let parked = record(State::Parked, true);
        let ended = |what: &str| (HostEventKind::DeviceForeignEnded, Some(what.to_owned()));
        for (what, word, still, over) in [
            (
                What::Running,
                "running",
                sight(&[MINE], &[MINE]),
                sight(&[MINE], &[]),
            ),
            (
                What::Stopped,
                "stopped",
                sight(&[MINE], &[]),
                sight(&[MINE], &[MINE]),
            ),
            (
                What::Missing,
                "missing",
                sight(&[], &[]),
                sight(&[MINE], &[]),
            ),
        ] {
            let mut told = BTreeSet::from([Found::new(MINE, what)]);
            let mut watch = Watch::default();
            let mut look = |sight: &Sight| {
                (0..=PARKED_LOOKS)
                    .flat_map(|_| watch.slot(2, (&parked, &parked), sight, &mut told, 7_000))
                    .map(|event| (event.event, event.reason))
                    .collect::<Vec<_>>()
            };
            assert!(look(&still).is_empty(), "{word}");
            assert_eq!(look(&over), [ended(word)]);
        }
    }

    #[test]
    fn what_was_told_about_a_slot_nobody_follows_any_more_is_taken_back() {
        let one = |what| BTreeSet::from([Found::new(MINE, what)]);
        let mut told = BTreeMap::from([(2, one(What::Foreign)), (3, one(What::Missing))]);
        let events = let_go(&mut told, 2, 7_000);
        assert_eq!(told, BTreeMap::from([(2, one(What::Foreign))]));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event, HostEventKind::DeviceForeignEnded);
        assert_eq!(events[0].device.as_deref(), Some(MINE));
        assert_eq!(events[0].more.as_ref().unwrap().slot, Some(3));
        assert!(let_go(&mut told, 2, 7_000).is_empty());
        assert!(let_go(&mut told, u8::MAX, 7_000).is_empty());
    }
}

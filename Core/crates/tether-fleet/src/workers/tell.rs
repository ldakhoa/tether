//! What the supervisor, `worker recover` and `worker empty` tell the hub. None of them has a link
//! to it, so their events wait in the pool's spool until one of its workers takes them along (see
//! [`tether_hub_link::spool`]). Telling never holds up the work it is about: an event that cannot
//! be written now is kept here and written at a later pass.
use std::collections::VecDeque;

use tether_hub_link::protocol::{HostEvent, HostEventKind, More};
use tether_hub_link::spool::{EVENTS, Spool};

use super::config::WorkersFile;
use super::slots::SlotRecord;

/// How often a command that is about to end tries to write its events.
const TRIES: usize = 5;

/// The events of one supervisor that are not in the spool yet.
pub struct Teller {
    spool: Spool,
    waiting: VecDeque<HostEvent>,
    /// How many could not be kept since the last successful write.
    lost: u32,
}

fn save_id(event: &HostEvent) -> Option<&str> {
    if event.event != HostEventKind::BaselineSaveEnded {
        return None;
    }
    event.more.as_ref()?.id.as_deref()
}

impl Teller {
    pub fn new(file: &WorkersFile) -> Self {
        Self {
            spool: Spool::of_pool(&file.pool),
            waiting: VecDeque::new(),
            lost: 0,
        }
    }

    /// Keeps `event` for the next [`Self::pass_on`].
    pub fn tell(&mut self, event: HostEvent) {
        // As in the spool, keep the first answer for each save.
        if let Some(id) = save_id(&event)
            && self.waiting.iter().any(|old| save_id(old) == Some(id))
        {
            return;
        }
        if self.waiting.len() >= EVENTS {
            self.lost = self.lost.saturating_add(1);
            // If only answers remain, lose the incoming event instead.
            let Some(oldest) = self
                .waiting
                .iter()
                .position(|old| old.event != HostEventKind::BaselineSaveEnded)
            else {
                return;
            };
            self.waiting.remove(oldest);
        }
        self.waiting.push_back(event);
    }

    /// Writes what waits to the spool, or keeps it when the spool cannot take it now.
    pub fn pass_on(&mut self) {
        // A full batch of ordinary events must not immediately displace the answers
        // to saves. Retry earlier answers even if this supervisor has nothing new.
        let (saves, events): (Vec<_>, Vec<_>) = self
            .waiting
            .drain(..)
            .partition(|e| e.event == HostEventKind::BaselineSaveEnded);
        if self.spool.add_after(self.lost, &events).is_ok() {
            self.lost = 0;
        } else {
            self.waiting.extend(events);
        }
        if self.spool.keep_save_ends(&saves).is_err() {
            self.waiting.extend(saves);
        }
    }
}

/// Writes `events` for a command that ends right after. False when the spool did not take them.
pub fn at_once(file: &WorkersFile, events: &[HostEvent]) -> bool {
    let spool = Spool::of_pool(&file.pool);
    if let [event] = events
        && event.event == HostEventKind::BaselineSaveEnded
    {
        return spool.keep_save_ends(events).is_ok();
    }
    (0..TRIES).any(|_| spool.add(events).is_ok())
}

/// `kind` at `now` (milliseconds since 1970) on one slot, about the device its record names.
pub fn on_slot(kind: HostEventKind, now: u64, slot: u8, record: &SlotRecord) -> HostEvent {
    HostEvent {
        device: record.device.clone(),
        more: Some(Box::new(More {
            slot: Some(slot),
            baseline: record.baseline.clone(),
            ..More::default()
        })),
        ..HostEvent::new(kind, seconds(now))
    }
}

/// What changed in what the workers of a slot refuse to use, since `before`: nothing while it is
/// the same, however many workers find it again. A worker that refuses its folders ends before it
/// has a link of its own.
pub fn refusals(before: Option<&str>, now: u64, slot: u8, record: &SlotRecord) -> Vec<HostEvent> {
    let after = record.refused.as_deref();
    if before == after {
        return Vec::new();
    }
    [
        (HostEventKind::HostRefusalEnded, before),
        (HostEventKind::HostRefused, after),
    ]
    .into_iter()
    .filter_map(|(kind, reason)| {
        Some(HostEvent {
            device: None,
            reason: Some(reason?.to_owned()),
            ..on_slot(kind, now, slot, record)
        })
    })
    .collect()
}

/// `kind` at `now` about the whole pool, with its counts.
pub fn counted(kind: HostEventKind, now: u64, reason: &str, counts: &[(&str, usize)]) -> HostEvent {
    let counts = counts
        .iter()
        .map(|(name, count)| {
            (
                (*name).to_owned(),
                u32::try_from(*count).unwrap_or(u32::MAX),
            )
        })
        .collect();
    HostEvent {
        reason: Some(reason.to_owned()),
        more: Some(Box::new(More {
            counts,
            ..More::default()
        })),
        ..HostEvent::new(kind, seconds(now))
    }
}

/// The one event of a clean-up over some slots: how many came free, how many did not, and how
/// many were left alone because something still runs there.
pub fn swept(now: u64, reason: &str, removed: usize, failed: usize, kept: usize) -> HostEvent {
    let counts = [("removed", removed), ("failed", failed), ("kept", kept)];
    counted(HostEventKind::CleanupFinished, now, reason, &counts)
}

/// `kind` at `now` about the started devices of one baseline.
pub fn on_target(kind: HostEventKind, now: u64, baseline: &str, reason: &str) -> HostEvent {
    HostEvent {
        reason: Some(reason.to_owned()),
        more: Some(Box::new(More {
            baseline: Some(baseline.to_owned()),
            ..More::default()
        })),
        ..HostEvent::new(kind, seconds(now))
    }
}

fn seconds(now: u64) -> i64 {
    i64::try_from(now / 1000).unwrap_or(i64::MAX)
}

/// What waits in the pool's spool, as its file has it.
#[cfg(test)]
pub(super) fn waiting(file: &WorkersFile) -> Vec<serde_json::Value> {
    let bytes = std::fs::read(file.pool.join(".tether-events/events.json")).unwrap_or_default();
    serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|stored| stored["events"].as_array().cloned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    use serde_json::json;

    #[test]
    fn a_refusal_is_told_once_and_again_when_it_is_over() {
        let mut record = SlotRecord {
            device: Some("Test-1".into()),
            ..SlotRecord::default()
        };
        let mut told = |after: Option<&str>| -> Vec<_> {
            let before = std::mem::replace(&mut record.refused, after.map(str::to_owned));
            refusals(before.as_deref(), 5_000, 3, &record)
                .into_iter()
                .map(|event| {
                    assert_eq!((event.at, event.device), (5, None));
                    assert_eq!(event.more.unwrap().slot, Some(3));
                    (event.event, event.reason.unwrap())
                })
                .collect()
        };
        let refused = |reason: &str| (HostEventKind::HostRefused, reason.to_owned());
        let ended = |reason: &str| (HostEventKind::HostRefusalEnded, reason.to_owned());
        assert!(told(None).is_empty());
        assert_eq!(told(Some("folder-open")), [refused("folder-open")]);
        assert!(told(Some("folder-open")).is_empty());
        assert_eq!(
            told(Some("device-set")),
            [ended("folder-open"), refused("device-set")]
        );
        assert_eq!(told(None), [ended("device-set")]);
    }

    #[test]
    fn events_wait_for_a_spool_that_cannot_be_written_and_the_oldest_make_room() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let file: WorkersFile =
            serde_json::from_value(json!({"version":1,"hub":"https://hub.example.com",
            "pool": base.join("pool"), "state": base.join("state"), "tokens": base.join("tokens"),
            "limits": {"total": 1}, "targets":[{"baseline":"phone@1","ready":1}]}))
            .unwrap();
        let mut teller = Teller::new(&file);
        let now = |n: usize| 1_700_000_000_000 + 1_000 * n as u64;
        for n in 0..EVENTS + 3 {
            teller.tell(swept(now(n), "empty", 1, 0, 0));
        }
        // There is no pool folder yet: nothing is written, and nothing more is lost by trying.
        teller.pass_on();
        teller.pass_on();
        assert_eq!((teller.waiting.len(), teller.lost), (EVENTS, 3));
        assert!(!at_once(&file, &[swept(now(0), "empty", 1, 0, 0)]));
        std::fs::create_dir(&file.pool).unwrap();
        std::fs::set_permissions(&file.pool, std::fs::Permissions::from_mode(0o700)).unwrap();
        teller.pass_on();
        assert_eq!((teller.waiting.len(), teller.lost), (0, 0));
        let told = waiting(&file);
        assert_eq!(told.len(), EVENTS);
        assert_eq!(told[0]["at"], 1_700_000_003);
        assert_eq!(
            told[0]["more"]["counts"],
            json!({"removed":1,"failed":0,"kept":0})
        );
        let path = file.pool.join(".tether-events/events.json");
        let stored: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(stored["dropped"], 3);
    }
}

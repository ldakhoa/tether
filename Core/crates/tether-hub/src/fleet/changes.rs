//! What changed about a Mac since the hub last said so: the figures of its capacity, and how many
//! requests wait for it. Each is said at most once in [`EVERY`] for one Mac, with what is so then,
//! so that figures that go back and forth are one event or none.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::Duration;

use tokio::time::Instant;

use super::{Shared, lock};
use crate::journal::{Detail, Event};

/// How far apart two events of one kind about one Mac are at least.
const EVERY: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(crate) struct Changes(Mutex<HashMap<String, Told>>);

#[derive(Default)]
struct Told {
    capacity: Option<Last<BTreeMap<String, u32>>>,
    waiting: Option<Last<u64>>,
}

/// What was last said, and when; no time for what was only noted.
struct Last<T> {
    value: T,
    at: Option<Instant>,
}

impl<T: PartialEq> Last<T> {
    /// Whether `value` is to be said at `at`. It is then what was said last.
    fn says(&mut self, value: T, at: Instant) -> bool {
        if self.value == value || self.at.is_some_and(|said| at < said + EVERY) {
            return false;
        }
        *self = Self {
            value,
            at: Some(at),
        };
        true
    }
}

impl Shared {
    /// Records what changed since it was last recorded. The hub asks each second.
    pub(crate) fn tell_changes(&self, at: Instant) {
        // Reads the bookings and the registry, which come before the hosts.
        let queues = self.pool_rows();
        let figures: HashMap<_, _> = (lock(&self.hosts).iter())
            .filter_map(|(id, host)| {
                let figures = host.figures()?;
                Some((id.clone(), (host.connection, host.label.clone(), figures)))
            })
            .collect();
        let mut told = lock(&self.changes.0);
        told.retain(|mac, _| queues.iter().any(|row| row["host"] == mac.as_str()));
        for row in &queues {
            let Some(id) = row["host"].as_str() else {
                continue;
            };
            let mac = told.entry(id.to_owned()).or_default();
            if let Some((connection, label, figures)) = figures.get(id) {
                match &mut mac.capacity {
                    // The first figures of a Mac are no change.
                    None => {
                        mac.capacity = Some(Last {
                            value: figures.clone(),
                            at: None,
                        });
                    }
                    Some(last) => {
                        if last.says(figures.clone(), at) {
                            let mut detail = Detail::mac(id, Some(label));
                            detail.more.counts = figures.clone();
                            self.notices.events.record_detail(
                                Event::CapacityChanged,
                                Some(*connection),
                                detail,
                            );
                        }
                    }
                }
            }
            let waiting = row["queue"]["waiting"].as_u64().unwrap_or(0);
            let last = mac.waiting.get_or_insert(Last { value: 0, at: None });
            if last.says(waiting, at) {
                let mut detail = Detail::mac(id, row["host_name"].as_str());
                let count = |value: u64| u32::try_from(value).unwrap_or(u32::MAX);
                detail
                    .more
                    .counts
                    .insert("waiting".to_owned(), count(waiting));
                if let Some(oldest) = row["queue"]["oldest_seconds"].as_u64() {
                    let counts = &mut detail.more.counts;
                    counts.insert("oldest_seconds".to_owned(), count(oldest));
                }
                self.notices
                    .events
                    .record_detail(Event::QueueChanged, None, detail);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_said_at_most_once_in_ten_seconds_with_what_is_so_then() {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut last = Last { value: 0, at: None };
        assert!(!last.says(0, start), "nothing changed");
        assert!(last.says(1, start));
        assert!(!last.says(2, after(1)));
        assert!(!last.says(3, after(9)));
        assert!(last.says(3, after(10)));
        // Back to what was said before the ten seconds are over: nothing to say.
        assert!(!last.says(4, after(12)));
        assert!(!last.says(3, after(30)));
    }
}

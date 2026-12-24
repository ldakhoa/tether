//! A small count per key: at most so many in a stretch of time, then a wait.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use super::lock;

/// Lets a key through `most` times within any `window` seconds. The table is bounded: once
/// `capacity` keys are on record, a new key waits until the first of them runs out, so that a
/// full table never forgets a count.
pub(crate) struct Few {
    most: usize,
    window: i64,
    capacity: usize,
    taken: Mutex<HashMap<String, VecDeque<i64>>>,
}

impl Few {
    pub(crate) fn new(most: usize, window: i64, capacity: usize) -> Self {
        Self {
            most,
            window,
            capacity,
            taken: Mutex::default(),
        }
    }

    /// Takes one of the turns of `key`, or says how many seconds to wait for the next.
    pub(crate) fn take(&self, key: &str, now: i64) -> Result<(), u32> {
        let mut taken = lock(&self.taken);
        taken.retain(|_, times| {
            while times.front().is_some_and(|time| time + self.window <= now) {
                times.pop_front();
            }
            !times.is_empty()
        });
        let wait = |time: Option<i64>| {
            u32::try_from(time.map_or(self.window, |time| time + self.window - now))
                .unwrap_or(1)
                .max(1)
        };
        if let Some(times) = taken.get_mut(key) {
            if times.len() >= self.most {
                return Err(wait(times.front().copied()));
            }
            times.push_back(now);
            return Ok(());
        }
        if taken.len() >= self.capacity {
            // A key goes when its last turn runs out.
            return Err(wait(
                taken
                    .values()
                    .filter_map(|times| times.back())
                    .min()
                    .copied(),
            ));
        }
        taken.insert(key.to_owned(), VecDeque::from([now]));
        Ok(())
    }

    /// Gives back the last turn `key` took, which should not count after all.
    pub(crate) fn give_back(&self, key: &str) {
        let mut taken = lock(&self.taken);
        if let Some(times) = taken.get_mut(key) {
            times.pop_back();
            if times.is_empty() {
                taken.remove(key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_has_a_few_turns_and_then_waits_for_the_first_to_run_out() {
        let few = Few::new(2, 60, 8);
        assert_eq!(few.take("a", 100), Ok(()));
        assert_eq!(few.take("a", 110), Ok(()));
        assert_eq!(few.take("a", 120), Err(40));
        assert_eq!(few.take("b", 120), Ok(()), "each key counts for itself");
        assert_eq!(few.take("a", 160), Ok(()));
        assert_eq!(few.take("a", 161), Err(9));
        few.give_back("a");
        assert_eq!(few.take("a", 161), Ok(()));
    }

    #[test]
    fn a_full_table_forgets_no_count_and_makes_room_with_time() {
        let few = Few::new(1, 60, 3);
        for (key, time) in [("a", 100), ("b", 101), ("c", 102)] {
            assert_eq!(few.take(key, time), Ok(()));
        }
        assert_eq!(few.take("d", 103), Err(57));
        assert!(few.take("a", 103).is_err(), "still counted");
        assert_eq!(few.take("d", 160), Ok(()));
        assert_eq!(lock(&few.taken).len(), 3);
    }
}

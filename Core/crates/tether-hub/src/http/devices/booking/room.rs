//! The Macs that had no room to make a device when they were asked.
//!
//! A Mac measures its disk and its memory right before it begins, and one that is being drained
//! begins nothing either. It says so while it still has nothing of the device, and the booking goes
//! back to its place in line; another Mac may be asked at once, this one not before it had time
//! to get room: after a pause that doubles with each refusal in a row, and after it reported its
//! load again. All slots of one Mac share its disk and memory, so they are left out together. One
//! whose pool was full, and that says itself when it is not any more, has the first pause alone:
//! two orders crossed, and the next place is for whoever is first in line.
//!
//! That is also what keeps two full Macs from passing a request to each other: each is asked once
//! in its pause, for all bookings of the hub together, and one booking is refused [`MOST`] times
//! at most.

use std::collections::HashMap;
use std::sync::Mutex;

use tether_hub_link::creation::Failure;
use tether_hub_link::refusal::Code;
use tokio::time::{Duration, Instant};

use super::preparing::Opening;

/// How often one booking goes back in line before it fails with the Mac's reason.
pub(super) const MOST: u32 = 24;
const FIRST_PAUSE: Duration = Duration::from_secs(10);
const LONGEST_PAUSE: Duration = Duration::from_secs(300);

struct Short {
    reason: Failure,
    refused: Instant,
    pause: Duration,
}

/// By the Mac and whether it was asked for an emulator. The lock is a leaf.
#[derive(Default)]
pub(super) struct Shorts(Mutex<HashMap<(String, bool), Short>>);

fn slots(opening: &Opening) -> (String, bool) {
    (opening.machine.clone(), opening.entry.kind() == "emulator")
}

impl Shorts {
    /// The Mac of `opening` said that it has no room, and made nothing.
    pub fn refused(&self, opening: &Opening, reason: Failure) {
        let mut shorts = self.0.lock().unwrap_or_else(|e| e.into_inner());
        // One that was not asked again for long after its pause starts anew.
        shorts.retain(|_, short| short.refused.elapsed() < 2 * LONGEST_PAUSE);
        let pause = (shorts.get(&slots(opening)))
            .filter(|_| !(opening.tells_full && reason == Failure::PoolFull))
            .map_or(FIRST_PAUSE, |last| (last.pause * 2).min(LONGEST_PAUSE));
        let short = Short {
            reason,
            refused: Instant::now(),
            pause,
        };
        shorts.insert(slots(opening), short);
    }

    /// The Mac of `opening` began to make a device, so it had room.
    pub fn began(&self, opening: &Opening) {
        let mut shorts = self.0.lock().unwrap_or_else(|e| e.into_inner());
        shorts.remove(&slots(opening));
    }

    /// Why the Mac of `opening` is not asked now, if it is not.
    pub fn of(&self, opening: &Opening) -> Option<Code> {
        let shorts = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let short = shorts.get(&slots(opening))?;
        // A Mac that never says how loaded it is has the pause alone.
        let silent = short.refused.elapsed() < LONGEST_PAUSE
            && !(opening.tells_full && short.reason == Failure::PoolFull)
            && opening.reported.is_some_and(|at| at <= short.refused);
        (silent || short.refused.elapsed() < short.pause).then_some(match short.reason {
            Failure::LowDisk => Code::InsufficientDisk,
            Failure::LowMemory => Code::LowMemory,
            _ => Code::Held,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(machine: &str) -> Opening {
        Opening::on(machine, "iOS", None)
    }

    #[tokio::test(start_paused = true)]
    async fn a_mac_without_room_is_left_out_for_a_while_with_all_its_slots() {
        let shorts = Shorts::default();
        assert_eq!(shorts.of(&slot("one")), None);
        shorts.refused(&slot("one"), Failure::LowDisk);
        let mut other_slot = slot("one");
        other_slot.host = "another slot".into();
        assert_eq!(shorts.of(&other_slot), Some(Code::InsufficientDisk));
        // Not its emulators, and not another Mac.
        assert_eq!(shorts.of(&Opening::on("one", "android", None)), None);
        assert_eq!(shorts.of(&slot("two")), None);
        tokio::time::advance(FIRST_PAUSE).await;
        assert_eq!(shorts.of(&slot("one")), None);

        // Two that are full for good are asked less and less, however many requests wait.
        let mut asked = 0;
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(3500) {
            for (machine, reason) in [("one", Failure::LowMemory), ("two", Failure::PoolFull)] {
                if shorts.of(&slot(machine)).is_none() {
                    shorts.refused(&slot(machine), reason);
                    asked += 1;
                }
            }
            tokio::time::advance(Duration::from_secs(1)).await;
        }
        assert!((20..=34).contains(&asked), "{asked}");
        assert_eq!(shorts.of(&slot("one")), Some(Code::LowMemory));
        assert_eq!(shorts.of(&slot("two")), Some(Code::Held));
        // One that began to make a device is as good as new.
        shorts.began(&slot("one"));
        assert_eq!(shorts.of(&slot("one")), None);
        shorts.refused(&slot("one"), Failure::LowDisk);
        tokio::time::advance(FIRST_PAUSE).await;
        assert_eq!(shorts.of(&slot("one")), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_mac_that_says_when_it_is_full_is_asked_again_soon() {
        let shorts = Shorts::default();
        let mut emulator = Opening::on("one", "android", Some(Instant::now()));
        emulator.tells_full = true;
        for _ in 0..4 {
            shorts.refused(&emulator, Failure::PoolFull);
            assert_eq!(shorts.of(&emulator), Some(Code::Held));
            assert_eq!(shorts.of(&slot("one")), None);
            tokio::time::advance(FIRST_PAUSE).await;
            assert_eq!(shorts.of(&emulator), None);
        }
        // Its disk is another matter.
        shorts.refused(&emulator, Failure::LowDisk);
        tokio::time::advance(FIRST_PAUSE).await;
        assert_eq!(shorts.of(&emulator), Some(Code::InsufficientDisk));
    }

    #[tokio::test(start_paused = true)]
    async fn a_mac_that_reports_its_load_is_asked_again_after_its_next_word() {
        let shorts = Shorts::default();
        let at = |reported| Opening::on("one", "iOS", Some(reported));
        let before = Instant::now();
        shorts.refused(&at(before), Failure::LowMemory);
        tokio::time::advance(2 * FIRST_PAUSE).await;
        assert_eq!(shorts.of(&at(before)), Some(Code::LowMemory));
        assert_eq!(shorts.of(&at(Instant::now())), None);
        // One that fell silent is not left out for ever.
        tokio::time::advance(LONGEST_PAUSE).await;
        assert_eq!(shorts.of(&at(before)), None);
    }
}

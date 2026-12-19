//! Turns at inspecting a device (a screenshot, an element tree or a reach check), shared out by
//! the device's Mac so that Macs that stop answering cannot keep the inspections of the others
//! waiting.
//!
//! An inspection takes two turns, at two moments:
//!
//! - A turn of its Mac, before the hub asks the Mac for a circuit. A Mac has `each` of them, or a
//!   single one while it is *stalled*: one of its inspections ran out of time in the last
//!   [`STALL_MEMORY`] and none has succeeded since. Its first success gives it back all of them.
//! - A turn of the hub, of which there are `all`, once the Mac has joined the circuit and said its
//!   device is ready. Only then does the inspection cost the hub anything much: the request, the
//!   answer of up to a few MiB and the work of checking it.
//!
//! A Mac that never joins its circuits therefore holds no turn of the hub at all, and one that
//! joins them and then goes quiet holds one turn of the hub once its first inspection has run out
//! of time, so a few such Macs leave the hub's turns to the rest.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

/// How long an inspection that ran out of time keeps its Mac down to one turn, unless one of the
/// Mac's inspections succeeds first.
pub const STALL_MEMORY: Duration = Duration::from_secs(60);

pub struct Inspections {
    each: usize,
    all: Arc<Semaphore>,
    macs: Mutex<HashMap<String, Mac>>,
}

struct Mac {
    turns: Arc<Semaphore>,
    /// When an inspection of this Mac last ran out of time, if none has succeeded since.
    stalled: Option<Instant>,
}

impl Mac {
    fn stalled(&self) -> bool {
        self.stalled.is_some_and(|at| at.elapsed() < STALL_MEMORY)
    }
}

/// A turn of one Mac. Dropping it gives the turn back.
pub struct MacTurn<'a> {
    inspections: &'a Inspections,
    mac: String,
    _turn: OwnedSemaphorePermit,
}

/// A turn of the hub, taken with [`MacTurn::admit`]. Dropping it gives the turn back.
pub struct HubTurn {
    _turn: OwnedSemaphorePermit,
}

impl Inspections {
    /// `all` turns of the hub, and `each` turns for each Mac that answers.
    pub fn new(each: usize, all: usize) -> Self {
        Self {
            each,
            all: Arc::new(Semaphore::new(all)),
            macs: Mutex::default(),
        }
    }

    fn macs(&self) -> MutexGuard<'_, HashMap<String, Mac>> {
        self.macs.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// A turn of `mac`, if one is free now and the hub has a turn free as well. The hub's turn is
    /// not taken here (see [`MacTurn::admit`]); this only spares the Mac a circuit for nothing
    /// while the hub is full.
    pub fn try_take(&self, mac: &str) -> Option<MacTurn<'_>> {
        if self.all.available_permits() == 0 {
            return None;
        }
        let mut macs = self.macs();
        let entry = macs.entry(mac.to_owned()).or_insert_with(|| Mac {
            turns: Arc::new(Semaphore::new(self.each)),
            stalled: None,
        });
        // Checked and taken under the same lock, so a stalled Mac never has two turns.
        if entry.stalled() && entry.turns.available_permits() < self.each {
            return None;
        }
        let turn = entry.turns.clone().try_acquire_owned().ok()?;
        Some(MacTurn {
            inspections: self,
            mac: mac.to_owned(),
            _turn: turn,
        })
    }

    /// Forgets Macs that hold no turn and have not stalled recently.
    pub fn sweep(&self) {
        self.macs()
            .retain(|_, mac| Arc::strong_count(&mac.turns) > 1 || mac.stalled());
    }
}

impl MacTurn<'_> {
    /// A turn of the hub, if one is free now. Taken once the Mac has answered.
    pub fn admit(&self) -> Option<HubTurn> {
        let turn = self.inspections.all.clone().try_acquire_owned().ok()?;
        Some(HubTurn { _turn: turn })
    }

    /// The inspection succeeded: the Mac has all of its turns again.
    pub fn succeeded(&self) {
        if let Some(mac) = self.inspections.macs().get_mut(&self.mac) {
            mac.stalled = None;
        }
    }

    /// The inspection ran out of time: the Mac has one turn until one of its inspections succeeds.
    pub fn timed_out(&self) {
        if let Some(mac) = self.inspections.macs().get_mut(&self.mac) {
            mac.stalled = Some(Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_stalled_mac_has_one_turn_until_an_inspection_succeeds() {
        let inspections = Inspections::new(4, 8);
        let held: Vec<_> = (0..4)
            .map(|_| inspections.try_take("slow").unwrap())
            .collect();
        assert!(inspections.try_take("slow").is_none());
        held[0].timed_out();
        drop(held);

        let one = inspections.try_take("slow").unwrap();
        assert!(
            inspections.try_take("slow").is_none(),
            "a stalled Mac has one turn"
        );
        one.timed_out();
        drop(one);

        // A success gives every turn back at once.
        let one = inspections.try_take("slow").unwrap();
        one.succeeded();
        let four: Vec<_> = (0..3)
            .map(|_| inspections.try_take("slow").unwrap())
            .collect();
        assert!(inspections.try_take("slow").is_none());
        drop((one, four));

        // So does a minute without another time-out, and the Mac is then forgotten.
        let one = inspections.try_take("slow").unwrap();
        one.timed_out();
        drop(one);
        inspections.sweep();
        assert_eq!(inspections.macs().len(), 1, "the stall is remembered");
        tokio::time::advance(STALL_MEMORY).await;
        inspections.sweep();
        assert!(inspections.macs().is_empty());
        let four: Vec<_> = (0..4)
            .map(|_| inspections.try_take("slow").unwrap())
            .collect();
        drop(four);
    }

    #[test]
    fn the_hub_turn_is_taken_only_when_admitted() {
        let inspections = Inspections::new(4, 2);
        let waiting: Vec<_> = (0..4)
            .map(|_| inspections.try_take("quiet").unwrap())
            .collect();
        let a = inspections.try_take("other").unwrap();
        let b = inspections.try_take("other").unwrap();
        let admitted = [a.admit().unwrap(), b.admit().unwrap()];
        assert!(waiting[0].admit().is_none());
        assert!(
            inspections.try_take("third").is_none(),
            "no circuit is asked for while the hub is full"
        );
        drop(admitted);
        assert!(inspections.try_take("third").is_some());
    }
}

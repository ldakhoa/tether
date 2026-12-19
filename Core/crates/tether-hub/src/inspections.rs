//! Turns at inspecting a device (a screenshot, an element tree or a reach check), shared out by
//! the device's Mac so that Macs that stop answering cannot keep the inspections of the others
//! waiting.
//!
//! An inspection takes two turns, at two moments:
//!
//! - A turn of its Mac, before the hub asks the Mac for a circuit. A Mac has `each` of them, or
//!   fewer while it is *stalled*: in the last [`STALL_MEMORY`], one of its inspections ran out of
//!   time, or ended without an answer after the hub had let it in (its client gave up, or the
//!   circuit was lost). A stall leaves the Mac one turn; each of its inspections that succeeds
//!   after that gives one back, up to `each`, and another stall takes it down to one again.
//! - A turn of the hub, of which there are `all`, once the Mac has joined the circuit and said its
//!   device is ready. Only then does the inspection cost the hub anything much: the request, the
//!   answer of up to a few MiB and the work of checking it. The inspection waits for this turn,
//!   within its own time limit, rather than ending the session the Mac has just started.
//!
//! A Mac that never joins its circuits therefore holds no turn of the hub at all. One that joins
//! them and then goes quiet holds one turn of the hub once an inspection of it has run out of
//! time or been given up, and only as many more as its inspections then succeed in a row, so a
//! few such Macs leave the hub's turns to the rest.
//!
//! Before a Mac answers, the only bound is the Macs' own turns: with N Macs connected, up to
//! `each` × N inspections can be waiting for their Macs at once. Each holds a client connection,
//! a circuit request to its Mac (at most 32 per Mac) and its device, which nobody else can use
//! until the inspection ends: within 10 seconds for a screenshot, 15 for an element tree and a
//! little more for a reach check. There is no cap on this across the hub, because Macs that never
//! answer would fill it and leave the Macs that do without a turn.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

/// How long a stall keeps its Mac short of turns, unless enough of the Mac's inspections succeed
/// first to give them all back.
pub const STALL_MEMORY: Duration = Duration::from_secs(60);

pub struct Inspections {
    each: usize,
    all: Arc<Semaphore>,
    macs: Mutex<HashMap<String, Mac>>,
}

struct Mac {
    turns: Arc<Semaphore>,
    /// When the Mac last stalled, and how many turns it may have had since, while it has not had
    /// all of them back.
    stalled: Option<(Instant, usize)>,
}

impl Mac {
    /// How many turns the Mac may have at once.
    fn allowed(&self, each: usize) -> usize {
        match self.stalled {
            Some((at, allowed)) if at.elapsed() < STALL_MEMORY => allowed,
            _ => each,
        }
    }

    fn recently_stalled(&self) -> bool {
        self.stalled
            .is_some_and(|(at, _)| at.elapsed() < STALL_MEMORY)
    }
}

// Where an inspection is, for what its end says about its Mac.
const ASKED: u8 = 0;
const READY: u8 = 1;
const ADMITTED: u8 = 2;
const SETTLED: u8 = 3;

/// A turn of one Mac. Dropping it gives the turn back; if the hub had let the inspection in and
/// it ended without an answer, that counts as a stall of the Mac.
pub struct MacTurn<'a> {
    inspections: &'a Inspections,
    mac: String,
    state: AtomicU8,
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
        // Counted and taken under the same lock, so a stalled Mac never has more than it may.
        let taken = self.each - entry.turns.available_permits();
        if taken >= entry.allowed(self.each) {
            return None;
        }
        let turn = entry.turns.clone().try_acquire_owned().ok()?;
        Some(MacTurn {
            inspections: self,
            mac: mac.to_owned(),
            state: AtomicU8::new(ASKED),
            _turn: turn,
        })
    }

    /// Forgets Macs that hold no turn and have not stalled recently.
    pub fn sweep(&self) {
        self.macs()
            .retain(|_, mac| Arc::strong_count(&mac.turns) > 1 || mac.recently_stalled());
    }

    fn stall(&self, mac: &str) {
        if let Some(mac) = self.macs().get_mut(mac) {
            mac.stalled = Some((Instant::now(), 1));
        }
    }
}

impl MacTurn<'_> {
    /// The Mac has joined the circuit and said its device is ready.
    pub fn ready(&self) {
        self.state.store(READY, Ordering::Relaxed);
    }

    /// Whether the inspection is waiting for a turn of the hub, which is not the Mac's doing.
    pub fn waiting(&self) -> bool {
        self.state.load(Ordering::Relaxed) == READY
    }

    /// A turn of the hub, once one is free. Taken once the Mac has answered.
    pub async fn admit(&self) -> HubTurn {
        let turn = self
            .inspections
            .all
            .clone()
            .acquire_owned()
            .await
            .expect("the hub's turns are never closed");
        self.state.store(ADMITTED, Ordering::Relaxed);
        HubTurn { _turn: turn }
    }

    /// The inspection succeeded: a stalled Mac may have one more turn.
    pub fn succeeded(&self) {
        self.state.store(SETTLED, Ordering::Relaxed);
        if let Some(mac) = self.inspections.macs().get_mut(&self.mac)
            && let Some((_, allowed)) = &mut mac.stalled
        {
            *allowed += 1;
            if *allowed >= self.inspections.each {
                mac.stalled = None;
            }
        }
    }

    /// The Mac answered, with a refusal or an error, or the hub ended the inspection for reasons
    /// of its own. Neither a stall nor a success.
    pub fn answered(&self) {
        self.state.store(SETTLED, Ordering::Relaxed);
    }

    /// The inspection ran out of time: the Mac stalled, unless all it was waiting for was a turn
    /// of the hub.
    pub fn timed_out(&self) {
        if self.state.swap(SETTLED, Ordering::Relaxed) != READY {
            self.inspections.stall(&self.mac);
        }
    }
}

impl Drop for MacTurn<'_> {
    fn drop(&mut self) {
        if *self.state.get_mut() == ADMITTED {
            self.inspections.stall(&self.mac);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn take<'a>(inspections: &'a Inspections, mac: &str, count: usize) -> Vec<MacTurn<'a>> {
        (0..count)
            .map(|_| inspections.try_take(mac).expect("a turn"))
            .collect()
    }

    #[tokio::test(start_paused = true)]
    async fn a_stalled_mac_gets_its_turns_back_one_success_at_a_time() {
        let inspections = Inspections::new(4, 8);
        let held = take(&inspections, "slow", 4);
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

        // Each success gives back one more turn, up to all four.
        for allowed in 2..=4 {
            let one = inspections.try_take("slow").unwrap();
            one.succeeded();
            drop(one);
            let held = take(&inspections, "slow", allowed);
            assert!(inspections.try_take("slow").is_none(), "{allowed} turns");
            drop(held);
        }

        // Any stall takes the Mac down to one again.
        let held = take(&inspections, "slow", 2);
        held[0].succeeded();
        held[1].timed_out();
        drop(held);
        let one = inspections.try_take("slow").unwrap();
        assert!(inspections.try_take("slow").is_none());

        // So does a minute without another stall, and the Mac is then forgotten.
        one.answered();
        drop(one);
        inspections.sweep();
        assert_eq!(inspections.macs().len(), 1, "the stall is remembered");
        tokio::time::advance(STALL_MEMORY).await;
        inspections.sweep();
        assert!(inspections.macs().is_empty());
        drop(take(&inspections, "slow", 4));
    }

    #[tokio::test]
    async fn an_admitted_inspection_that_ends_without_an_answer_is_a_stall() {
        let inspections = Inspections::new(4, 8);
        // Given up while the Mac was still to answer, or while waiting for the hub: no stall.
        drop(inspections.try_take("mac").unwrap());
        let waiting = inspections.try_take("mac").unwrap();
        waiting.ready();
        waiting.timed_out();
        drop(waiting);
        drop(take(&inspections, "mac", 4));
        // An answer that is an error is no stall either.
        let answered = inspections.try_take("mac").unwrap();
        answered.ready();
        let hub = answered.admit().await;
        answered.answered();
        drop((answered, hub));
        drop(take(&inspections, "mac", 4));

        // Given up once the hub had let it in: a stall.
        let admitted = inspections.try_take("mac").unwrap();
        admitted.ready();
        let hub = admitted.admit().await;
        drop((admitted, hub));
        let one = inspections.try_take("mac").unwrap();
        assert!(inspections.try_take("mac").is_none());
        drop(one);
    }

    #[tokio::test]
    async fn the_hub_turn_is_taken_only_when_admitted_and_is_waited_for() {
        let inspections = Inspections::new(4, 2);
        let waiting = take(&inspections, "quiet", 4);
        let other = take(&inspections, "other", 2);
        let admitted = [other[0].admit().await, other[1].admit().await];
        let mut late = std::pin::pin!(waiting[0].admit());
        tokio::select! {
            biased;
            _ = &mut late => panic!("a third turn of a hub of two"),
            _ = std::future::ready(()) => {}
        }
        assert!(
            inspections.try_take("third").is_none(),
            "no circuit is asked for while the hub is full"
        );
        drop(admitted);
        drop(late.await);
        assert!(inspections.try_take("third").is_some());
    }
}

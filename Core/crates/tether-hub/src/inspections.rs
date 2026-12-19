//! Turns at inspecting a device (a screenshot, an element tree or a reach check), shared out by
//! the device's Mac so that Macs that stop answering cannot keep the inspections of the others
//! waiting.
//!
//! An inspection takes two turns, at two moments:
//!
//! - A turn of its Mac, before the hub asks the Mac for a circuit. A Mac has `each` of them, or
//!   fewer while it is *stalled*. A turn is held until the inspection ends and, if the hub then
//!   keeps the device while the Mac lets it go, until that ends too (see
//!   `http/devices/inspect.rs`), so a Mac never has more devices kept for inspections than it has
//!   turns.
//! - A turn of the hub, of which there are `all`, once the Mac has joined the circuit and said its
//!   device is ready. Only then does the inspection cost the hub anything much: the request, the
//!   answer of up to a few MiB and the work of checking it. The inspection waits for this turn,
//!   within its own time limit, rather than ending the session the Mac has just started.
//!
//! A Mac *stalls* when, in the last [`STALL_MEMORY`], an inspection of it ran out of time, or its
//! client gave up once the hub had let it in, while the Mac still owed an answer and at least
//! [`STALL_FLOOR`] after the hub first asked it for something: the clock starts when the hub asks
//! for the circuit and again, once the Mac says the device is ready, at the hub's first request.
//! Answers do not restart it, so it also runs through any later request and the release exchange.
//! Before the hub lets an inspection in, a client giving up is never a stall. A Mac also stalls
//! when the circuit failed after the hub had let the inspection in. A reply the hub cannot read at
//! all (too large, or not a message) is a failed circuit; a readable reply with the wrong content
//! is an answer. A stall leaves the Mac one turn. Each inspection let in
//! after the latest stall that succeeds gives back one more, up to `each`, and another stall takes
//! it down to one again.
//!
//! What this bounds, and what it does not:
//!
//! - A Mac that never joins its circuits holds no turn of the hub at all.
//! - A Mac that joins them and then goes quiet holds one turn of the hub once it has stalled.
//! - A Mac that answers some inspections and stalls others wins its turns back between stalls,
//!   so it can hold up to `each` turns of the hub for much of the time.
//! - `all` or more Macs that each hold their one turn can still fill the hub.
//! - A Mac that says its device is ready within [`STALL_FLOOR`] of the inspection's limit and then
//!   never answers is never marked stalled. It holds each turn of the hub it gets for less than
//!   that, which over time costs the hub about as much as a stalled Mac's one turn.
//! - A device pool's lease limit can cut an inspection's limit below [`STALL_FLOOR`], and then
//!   that Mac's inspections never count as stalls; the pool's limit bounds how long each holds its
//!   turns instead.
//!
//! Before a Mac answers, the only bound is the Macs' own turns: with N Macs connected, up to `each`
//! × N inspections can be waiting for their Macs at once. Each holds a client connection, a
//! circuit request to its Mac (at most 32 per Mac) and its device, which nobody else can use until
//! the inspection ends (within 10 seconds for a screenshot, 15 for an element tree and a little
//! more for a reach check) and for up to 10 seconds more while the Mac lets it go. There is no cap
//! on this across the hub, because Macs that never answer would fill it and leave the Macs that do
//! without a turn.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

/// How long a stall keeps its Mac short of turns, unless enough of the Mac's inspections succeed
/// first to give them all back.
pub const STALL_MEMORY: Duration = Duration::from_secs(60);

/// How long after the hub first asks a Mac for something in an inspection (the circuit, then,
/// once the device is ready, the first request) the inspection's end can count against the Mac.
/// A booted simulator answers a screenshot or an element tree in well under that, so a Mac that
/// has been silent for 3 seconds is already late; an inspection that ends sooner was cut short by
/// its client, or by the time it spent waiting for a turn of the hub, and says nothing about the
/// Mac. It is well under the inspections' own limits (10 seconds and more), so a Mac that goes
/// quiet still stalls on every inspection it is given. A device pool's lease limit can be shorter
/// than this, and then that Mac's inspections never stall.
pub const STALL_FLOOR: Duration = Duration::from_secs(3);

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
    /// How many times the Mac has stalled, so that a success can tell whether its inspection was
    /// let in after the latest stall.
    stalls: u64,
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

/// Where an inspection is, for what its end says about its Mac.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The hub has asked the Mac for a circuit.
    Asked,
    /// The Mac has said the device is ready; the inspection waits for a turn of the hub.
    Ready,
    /// The hub has let the inspection in.
    Admitted,
    /// The end has been counted.
    Settled,
}

struct Progress {
    stage: Stage,
    /// Since when the Mac has had something to answer: the circuit request, then the first device
    /// request. None while the inspection waits for the hub.
    since: Option<Instant>,
    /// The Mac's stall count when the hub let the inspection in.
    stalls: u64,
    /// The Mac's turn, until the inspection ends or hands it to whatever keeps the device.
    turn: Option<OwnedSemaphorePermit>,
}

impl Progress {
    /// Whether the Mac has kept its request long enough for the end to count against it.
    fn overdue(&self) -> bool {
        self.since.is_some_and(|at| at.elapsed() >= STALL_FLOOR)
    }
}

/// A turn of one Mac and what its inspection has said about the Mac. Dropped after the hub had let
/// the inspection in, and with the Mac overdue, it counts as a stall: its client gave up.
pub struct MacTurn<'a> {
    inspections: &'a Inspections,
    mac: String,
    progress: Mutex<Progress>,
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
            stalls: 0,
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
            progress: Mutex::new(Progress {
                stage: Stage::Asked,
                since: Some(Instant::now()),
                stalls: 0,
                turn: Some(turn),
            }),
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
            mac.stalls += 1;
        }
    }

    fn stalls(&self, mac: &str) -> u64 {
        self.macs().get(mac).map_or(0, |mac| mac.stalls)
    }
}

impl MacTurn<'_> {
    fn progress(&self) -> MutexGuard<'_, Progress> {
        self.progress
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// Ends the inspection's count, returning how far it had got and whether the Mac was overdue.
    fn settle(&self) -> (Stage, bool) {
        let mut progress = self.progress();
        let stage = std::mem::replace(&mut progress.stage, Stage::Settled);
        (stage, progress.overdue())
    }

    /// The Mac has joined the circuit and said its device is ready.
    pub fn ready(&self) {
        let mut progress = self.progress();
        progress.stage = Stage::Ready;
        progress.since = None;
    }

    /// Whether the inspection is waiting for a turn of the hub, which is not the Mac's doing.
    pub fn waiting(&self) -> bool {
        self.progress().stage == Stage::Ready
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
        let stalls = self.inspections.stalls(&self.mac);
        let mut progress = self.progress();
        progress.stage = Stage::Admitted;
        progress.stalls = stalls;
        HubTurn { _turn: turn }
    }

    /// A request is on its way to the Mac. The first one starts the Mac's time to answer.
    pub fn sent(&self) {
        self.progress().since.get_or_insert_with(Instant::now);
    }

    /// The Mac's turn, for whatever keeps the device after the inspection: the turn is then given
    /// back when that ends.
    pub fn keep(&self) -> Option<OwnedSemaphorePermit> {
        self.progress().turn.take()
    }

    /// The inspection succeeded: a stalled Mac may have one more turn, if the hub let the
    /// inspection in after the Mac's latest stall.
    pub fn succeeded(&self) {
        self.settle();
        let since = self.progress().stalls;
        if let Some(mac) = self.inspections.macs().get_mut(&self.mac)
            && mac.stalls == since
            && let Some((_, allowed)) = &mut mac.stalled
        {
            *allowed += 1;
            if *allowed >= self.inspections.each {
                mac.stalled = None;
            }
        }
    }

    /// The Mac answered, with a refusal or an error, or the inspection ended for reasons that are
    /// not the Mac's. Neither a stall nor a success.
    pub fn answered(&self) {
        self.settle();
    }

    /// The inspection ran out of time: the Mac stalled if it had been asked for something and
    /// left it unanswered long enough, not if the inspection was waiting for a turn of the hub.
    pub fn timed_out(&self) {
        if let (Stage::Asked | Stage::Admitted, true) = self.settle() {
            self.inspections.stall(&self.mac);
        }
    }

    /// The circuit to the Mac failed, or the Mac went, after the hub had let the inspection in.
    pub fn lost(&self) {
        if self.settle().0 == Stage::Admitted {
            self.inspections.stall(&self.mac);
        }
    }
}

impl Drop for MacTurn<'_> {
    fn drop(&mut self) {
        if let (Stage::Admitted, true) = self.settle() {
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

    /// A turn whose Mac has had its request for long enough to stall.
    async fn overdue<'a>(inspections: &'a Inspections, mac: &str) -> MacTurn<'a> {
        let turn = inspections.try_take(mac).unwrap();
        turn.ready();
        drop(turn.admit().await);
        turn.sent();
        tokio::time::advance(STALL_FLOOR).await;
        turn
    }

    #[tokio::test(start_paused = true)]
    async fn a_stalled_mac_gets_its_turns_back_one_success_at_a_time() {
        let inspections = Inspections::new(4, 8);
        let held = take(&inspections, "slow", 4);
        assert!(inspections.try_take("slow").is_none());
        tokio::time::advance(STALL_FLOOR).await;
        held[0].timed_out();
        drop(held);

        let one = inspections.try_take("slow").unwrap();
        assert!(
            inspections.try_take("slow").is_none(),
            "a stalled Mac has one turn"
        );
        drop(one);

        // Each success gives back one more turn, up to all four.
        for allowed in 2..=4 {
            let one = inspections.try_take("slow").unwrap();
            drop(one.admit().await);
            one.succeeded();
            drop(one);
            let held = take(&inspections, "slow", allowed);
            assert!(inspections.try_take("slow").is_none(), "{allowed} turns");
            drop(held);
        }

        // Any stall takes the Mac down to one again.
        overdue(&inspections, "slow").await.timed_out();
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

    #[tokio::test(start_paused = true)]
    async fn a_success_let_in_before_the_latest_stall_gives_no_turn_back() {
        let inspections = Inspections::new(4, 8);
        let early = inspections.try_take("mac").unwrap();
        drop(early.admit().await);
        overdue(&inspections, "mac").await.timed_out();
        early.succeeded();
        drop(early);
        let one = inspections.try_take("mac").unwrap();
        assert!(inspections.try_take("mac").is_none(), "still one turn");
        drop(one);
    }

    #[tokio::test(start_paused = true)]
    async fn only_an_overdue_mac_stalls() {
        let inspections = Inspections::new(4, 8);
        let full = |inspections: &Inspections| drop(take(inspections, "mac", 4));
        // Given up while the Mac was still to answer, or while waiting for the hub: no stall.
        drop(inspections.try_take("mac").unwrap());
        let waiting = inspections.try_take("mac").unwrap();
        waiting.ready();
        tokio::time::advance(STALL_FLOOR).await;
        waiting.timed_out();
        drop(waiting);
        full(&inspections);
        // An answer that is an error is no stall either.
        let answered = overdue(&inspections, "mac").await;
        answered.answered();
        drop(answered);
        full(&inspections);
        // Given up, or run out of time, soon after the hub let it in: no stall.
        for time_out in [true, false] {
            let late = inspections.try_take("mac").unwrap();
            late.ready();
            drop(late.admit().await);
            late.sent();
            tokio::time::advance(STALL_FLOOR - Duration::from_millis(1)).await;
            if time_out {
                late.timed_out();
            }
            drop(late);
            full(&inspections);
        }

        // Given up once the Mac was overdue: a stall.
        drop(overdue(&inspections, "mac").await);
        let one = inspections.try_take("mac").unwrap();
        assert!(inspections.try_take("mac").is_none());
        drop(one);
    }

    #[tokio::test(start_paused = true)]
    async fn a_kept_turn_still_counts() {
        let inspections = Inspections::new(4, 8);
        let turn = overdue(&inspections, "mac").await;
        let kept = turn.keep().unwrap();
        drop(turn);
        assert!(
            inspections.try_take("mac").is_none(),
            "the stalled Mac's one turn is kept with its device"
        );
        drop(kept);
        assert!(inspections.try_take("mac").is_some());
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

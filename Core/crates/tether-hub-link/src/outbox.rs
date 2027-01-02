//! The Mac's queue of events for the hub ([`HostMessage::Events`]).
//!
//! The embedding program reports events whether or not the link is up; they wait here, at most
//! [`EVENT_OUTBOX_LIMIT`] of them, and go to the hub once it is connected and takes them. Events
//! that do not fit are counted, and the count goes with the next report. A report taken for the
//! link waits for a write, and for a negotiated receipt if it carries a save result.
//! If the link drops first, its events go
//! back to the front of the queue. The Mac's last memory level is sent again on every connection,
//! so the hub always knows it.
//!
//! The outbox also takes along what waits in files of programs without a link
//! ([`EventOutbox::carry`]): one process at a time reads a [`Spool`], sends its events a few at a
//! time, and removes them from the file only when delivery completes.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

use crate::protocol::{EVENT_OUTBOX_LIMIT, EVENTS_PER_MESSAGE, HostEvent, HostMessage};
use crate::spool::{self, Spool, Turn};

/// The most spools one Mac takes along: its own and its pool's.
const SPOOLS: usize = 4;
/// How often the spools are looked at. The Mac's own events never wait for this.
const SPOOL_INTERVAL: Duration = Duration::from_secs(2);
/// How many spooled events may go at once, and one more for each second since: a hub takes a
/// bounded number of events a minute, and those of the Mac itself come first.
const SPOOL_BURST: u64 = 16;

/// A report still waiting for a write or a save receipt.
struct Flight {
    events: Vec<HostEvent>,
    dropped: u32,
    /// The file its events are still in.
    from: Option<Spool>,
}

impl Flight {
    fn saving(&self) -> bool {
        self.events.iter().any(HostEvent::ends_save)
    }
}

/// Delivered events of a file, to be removed from it.
#[derive(Clone)]
struct Written {
    from: Spool,
    ids: Vec<String>,
    dropped: u32,
}

#[derive(Default)]
struct Waiting {
    events: VecDeque<HostEvent>,
    dropped: u32,
    /// The reports still in flight, oldest first. At most one can carry a save.
    flight: VecDeque<Flight>,
    /// The files whose events this outbox takes along.
    spools: Vec<Spool>,
    /// What the link has written of them and is still in the file.
    written: Vec<Written>,
    /// The last memory level reported, to repeat on each connection.
    level: Option<HostEvent>,
}

/// Events waiting for the hub.
#[derive(Default)]
pub struct EventOutbox {
    waiting: Mutex<Waiting>,
    ready: Notify,
    /// Whether a link to a hub that takes events is sending them now.
    sending: std::sync::atomic::AtomicBool,
}

impl EventOutbox {
    /// Queues `event`. When the queue is full the oldest event makes room and is counted, so
    /// the hub hears what happened last. Never blocks.
    pub fn push(&self, event: HostEvent) {
        {
            let mut waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
            if event.event == crate::protocol::HostEventKind::WorkerPressure {
                waiting.level = Some(event.clone());
            }
            if waiting.events.len() >= EVENT_OUTBOX_LIMIT {
                waiting.events.pop_front();
                waiting.dropped = waiting.dropped.saturating_add(1);
            }
            waiting.events.push_back(event);
        }
        self.ready.notify_one();
    }

    /// Queues the last memory level again, stamped `at`, unless one waits already: a new
    /// connection starts with it, so that the hub knows the level after a reconnect too.
    fn repeat_level(&self, at: i64) {
        let level = {
            let waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
            let pending = waiting
                .events
                .iter()
                .any(|event| event.event == crate::protocol::HostEventKind::WorkerPressure);
            waiting.level.clone().filter(|_| !pending)
        };
        if let Some(mut level) = level {
            level.at = at;
            self.push(level);
        }
    }

    /// Takes along what waits in `spool`, now and later, whenever a link sends events. The same
    /// spool counts once, and more than a few are ignored.
    pub fn carry(&self, spool: Spool) {
        {
            let mut waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
            if waiting.spools.len() >= SPOOLS || waiting.spools.contains(&spool) {
                return;
            }
            waiting.spools.push(spool);
        }
        self.ready.notify_one();
    }

    /// Ordinary reports can still go out while a save waits for the hub.
    /// Finish only the oldest report of the right kind.
    pub(crate) fn delivered(&self, save: bool) {
        {
            let mut waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
            let Some(index) = waiting
                .flight
                .iter()
                .position(|report| report.saving() == save)
            else {
                return;
            };
            if let Some(Flight {
                events,
                dropped,
                from: Some(from),
            }) = waiting.flight.remove(index)
            {
                waiting.written.push(Written {
                    from,
                    ids: events.iter().filter_map(spool::id).cloned().collect(),
                    dropped,
                });
            }
        }
        self.ready.notify_one();
    }

    /// Queues a report of events that stay in `from` until delivery.
    fn take_along(&self, from: Spool, events: Vec<HostEvent>, dropped: u32) -> HostMessage {
        // A count has no ID to deduplicate. Keep it in the file for the first
        // ordinary report instead of replaying it on every missing receipt.
        let dropped = if events.iter().any(HostEvent::ends_save) {
            0
        } else {
            dropped
        };
        let mut waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        waiting.flight.push_back(Flight {
            events: events.clone(),
            dropped,
            from: Some(from),
        });
        HostMessage::Events {
            events,
            dropped,
            receipt: None,
        }
    }

    /// The spools to read, unless events of one are on their way already, and what to remove
    /// from them first.
    fn spools(&self) -> (Vec<Spool>, Vec<Written>) {
        let waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        if waiting
            .flight
            .iter()
            .any(|flight| flight.from.is_some() || flight.saving())
        {
            return Default::default();
        }
        (waiting.spools.clone(), waiting.written.clone())
    }

    fn carries(&self) -> bool {
        let waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        !waiting.spools.is_empty()
    }

    /// Puts the events of undelivered reports back at the front of the queue, oldest
    /// first, within the limit, and their counts of dropped events back on the count: the link
    /// that took them has ended.
    fn restore(&self) {
        let mut waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        let mut taken = Vec::new();
        for flight in std::mem::take(&mut waiting.flight) {
            // Those of a spool are still in its file.
            if flight.from.is_none() {
                taken.extend(flight.events);
                waiting.dropped = waiting.dropped.saturating_add(flight.dropped);
            }
        }
        for event in taken.into_iter().rev() {
            if waiting.events.len() >= EVENT_OUTBOX_LIMIT {
                waiting.dropped = waiting.dropped.saturating_add(1);
                continue;
            }
            waiting.events.push_front(event);
        }
    }

    /// Waits until every queued event has been delivered, or `within` has passed;
    /// returns whether nothing waits. Returns at once when no link is sending, such as to a hub
    /// from before event reports.
    pub async fn drained(&self, within: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + within;
        while !self.settled() {
            if !self.sending.load(std::sync::atomic::Ordering::Acquire)
                || tokio::time::Instant::now() >= deadline
            {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        true
    }

    /// The next report: at most [`EVENTS_PER_MESSAGE`] events and the count of those dropped.
    /// None when there is nothing to say.
    pub fn take(&self) -> Option<HostMessage> {
        let mut waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        if waiting.events.is_empty() && waiting.dropped == 0 {
            return None;
        }
        let mut count = waiting.events.len().min(EVENTS_PER_MESSAGE);
        // A pending save has its own place in flight. Send other events up to the
        // next save without allowing a second batch to claim that receipt.
        if waiting.flight.iter().any(Flight::saving)
            && let Some(next) = waiting
                .events
                .iter()
                .take(count)
                .position(HostEvent::ends_save)
        {
            if next == 0 {
                return None;
            }
            count = next;
        }
        let events: Vec<HostEvent> = waiting.events.drain(..count).collect();
        let dropped = if events.iter().any(HostEvent::ends_save) {
            0
        } else {
            std::mem::take(&mut waiting.dropped)
        };
        waiting.flight.push_back(Flight {
            events: events.clone(),
            dropped,
            from: None,
        });
        Some(HostMessage::Events {
            events,
            dropped,
            receipt: None,
        })
    }

    /// Whether every event has been delivered, and what was taken from a file is out of
    /// it. What still waits in a file does not count: another process can take it.
    fn settled(&self) -> bool {
        let waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        waiting.events.is_empty() && waiting.flight.is_empty() && waiting.written.is_empty()
    }

    /// Takes every event out that no link has written and that is still worth telling after this
    /// Mac started again, oldest first, and the count of those that did not fit. How busy the Mac
    /// or its simulator service was is left out: the next start tells how they are then.
    pub fn leftover(&self) -> (Vec<HostEvent>, u32) {
        use crate::protocol::HostEventKind::{
            IdleCpu, LowDisk, SimulatorProblem, SimulatorRecovered, WorkerPressure,
        };
        self.restore();
        let mut waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        let events = std::mem::take(&mut waiting.events)
            .into_iter()
            .filter(|event| {
                !matches!(
                    event.event,
                    IdleCpu | LowDisk | SimulatorProblem | SimulatorRecovered | WorkerPressure
                )
            })
            .collect();
        (events, std::mem::take(&mut waiting.dropped))
    }

    /// How many events wait.
    pub fn len(&self) -> usize {
        self.waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .events
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// One link's work on the spools: the turns it has, and how much it may still send.
#[derive(Default)]
struct Carrying {
    turns: Vec<(Spool, Arc<Turn>)>,
}

/// What one look at the spools found.
struct Looked {
    turns: Vec<(Spool, Arc<Turn>)>,
    /// How many entries of [`Waiting::written`] are out of their files now.
    removed: usize,
    next: Option<(Spool, Vec<HostEvent>, u32)>,
}

/// Removes what the hub has, then reads the oldest events of the first spool that has some and
/// whose turn this process has or gets. Only files, no waiting for others beyond
/// [`spool::PATIENCE`].
fn look(
    spools: Vec<Spool>,
    written: &[Written],
    mut turns: Vec<(Spool, Arc<Turn>)>,
    most: usize,
) -> Looked {
    let removed = written
        .iter()
        .take_while(|done| done.from.remove(&done.ids, done.dropped).is_ok())
        .count();
    let mut next = None;
    // Reading before the removal would send the same events again.
    if removed == written.len() {
        for spool in spools {
            if !turns.iter().any(|(held, _)| *held == spool) {
                let Some(turn) = spool.turn() else { continue };
                turns.push((spool.clone(), Arc::new(turn)));
            }
            if next.is_none() && most > 0 {
                let (events, dropped) = spool.oldest(most);
                if !events.is_empty() || dropped > 0 {
                    next = Some((spool, events, dropped));
                }
            }
        }
    }
    Looked {
        turns,
        removed,
        next,
    }
}

/// Sends the outbox's reports on `outgoing` until `session` ends or the link closes.
pub(crate) async fn send_events(
    outbox: Arc<EventOutbox>,
    outgoing: mpsc::Sender<HostMessage>,
    session: CancellationToken,
) {
    struct Sending<'a>(&'a EventOutbox, Carrying);
    impl Drop for Sending<'_> {
        fn drop(&mut self) {
            self.0
                .sending
                .store(false, std::sync::atomic::Ordering::Release);
            // The link has ended: what it did not write goes again on the next one.
            self.0.restore();
            let written = {
                let mut waiting = self.0.waiting.lock().unwrap_or_else(|e| e.into_inner());
                std::mem::take(&mut waiting.written)
            };
            if !written.is_empty() {
                // Files are not touched on the link's own thread. The turn ends after this, so
                // the next process does not find what the hub already has.
                let turns = std::mem::take(&mut self.1.turns);
                let _ = std::thread::Builder::new()
                    .name("tether-event-spool".into())
                    .spawn(move || drop(look(Vec::new(), &written, turns, 0)));
            }
        }
    }
    outbox
        .sending
        .store(true, std::sync::atomic::Ordering::Release);
    let mut sending = Sending(&outbox, Carrying::default());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        });
    outbox.repeat_level(now);
    let mut looks = tokio::time::interval(SPOOL_INTERVAL);
    looks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut allowed = SPOOL_BURST;
    let mut since = tokio::time::Instant::now();
    loop {
        while let Some(report) = outbox.take() {
            if outgoing.send(report).await.is_err() {
                return;
            }
        }
        let seconds = since.elapsed().as_secs();
        since += Duration::from_secs(seconds);
        allowed = (allowed + seconds).min(SPOOL_BURST);
        let (spools, written) = outbox.spools();
        if !spools.is_empty() {
            let turns = sending.1.turns.clone();
            let most = usize::try_from(allowed)
                .unwrap_or(0)
                .min(EVENTS_PER_MESSAGE);
            // On its own thread, which finishes with the turns it was given when this task ends.
            let looked =
                tokio::task::spawn_blocking(move || look(spools, &written, turns, most)).await;
            let Ok(looked) = looked else { return };
            sending.1.turns = looked.turns;
            {
                let mut waiting = outbox.waiting.lock().unwrap_or_else(|e| e.into_inner());
                waiting.written.drain(..looked.removed);
            }
            if let Some((from, events, dropped)) = looked.next {
                allowed = allowed.saturating_sub(events.len() as u64);
                let report = outbox.take_along(from, events, dropped);
                if outgoing.send(report).await.is_err() {
                    return;
                }
            }
        }
        tokio::select! {
            () = session.cancelled() => return,
            () = outbox.ready.notified() => {}
            _ = looks.tick(), if outbox.carries() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::HostEventKind;

    fn event(n: u32) -> HostEvent {
        HostEvent {
            event: HostEventKind::Warmed,
            at: 1_700_000_000,
            device: None,
            reason: None,
            count: Some(n),
            more: None,
        }
    }

    #[test]
    fn keeps_at_most_its_limit_and_counts_the_rest() {
        let outbox = EventOutbox::default();
        for n in 0..EVENT_OUTBOX_LIMIT as u32 + 7 {
            outbox.push(event(n));
        }
        assert_eq!(outbox.len(), EVENT_OUTBOX_LIMIT);
        let Some(HostMessage::Events {
            events, dropped, ..
        }) = outbox.take()
        else {
            panic!("a report")
        };
        assert_eq!((events.len(), dropped), (EVENTS_PER_MESSAGE, 7));
        // The oldest made room for the newest.
        assert_eq!(events[0].count, Some(7));
        let mut rest = 0;
        while let Some(HostMessage::Events {
            events, dropped, ..
        }) = outbox.take()
        {
            assert_eq!(dropped, 0);
            rest += events.len();
        }
        assert_eq!(rest, EVENT_OUTBOX_LIMIT - EVENTS_PER_MESSAGE);
        assert!(outbox.take().is_none());
    }

    #[test]
    fn what_a_quitting_mac_did_not_send_is_taken_out_whole_without_how_it_was() {
        let outbox = EventOutbox::default();
        for n in 0..EVENT_OUTBOX_LIMIT as u32 + 2 {
            outbox.push(event(n));
        }
        // On its way when the link ended.
        assert!(outbox.take().is_some());
        for kind in [HostEventKind::WorkerPressure, HostEventKind::LowDisk] {
            outbox.push(HostEvent::new(kind, 1_700_000_000));
        }
        let (events, dropped) = outbox.leftover();
        assert_eq!((events.len(), dropped), (EVENT_OUTBOX_LIMIT - 2, 4));
        let counts: Vec<_> = events.iter().filter_map(|event| event.count).collect();
        assert!(counts.is_sorted(), "oldest first: {counts:?}");
        assert_eq!(counts.last(), Some(&(EVENT_OUTBOX_LIMIT as u32 + 1)));
        assert_eq!(outbox.leftover(), (Vec::new(), 0));
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    /// A [`runtime`] whose clock jumps to the next timer when nothing else is left to do.
    fn paused_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build()
            .unwrap()
    }

    async fn next(queue: &mut mpsc::Receiver<HostMessage>) -> Vec<HostEvent> {
        match tokio::time::timeout(Duration::from_secs(2), queue.recv()).await {
            Ok(Some(HostMessage::Events { events, .. })) => events,
            other => panic!("no report: {other:?}"),
        }
    }

    /// A link that has not yet written a report, such as one whose hub reads slowly, has not
    /// sent it: a retiring worker that waits for the queue waits for that too.
    #[test]
    fn a_report_counts_as_waiting_until_the_link_wrote_it() {
        runtime().block_on(async {
            let outbox = Arc::new(EventOutbox::default());
            let (outgoing, mut queue) = mpsc::channel(4);
            let session = CancellationToken::new();
            let task = tokio::spawn(send_events(outbox.clone(), outgoing, session.clone()));
            outbox.push(event(1));
            assert_eq!(next(&mut queue).await.len(), 1);
            assert!(outbox.is_empty());
            // Taken, not written.
            assert!(!outbox.drained(Duration::from_millis(100)).await);
            outbox.delivered(false);
            assert!(outbox.drained(Duration::from_millis(100)).await);
            session.cancel();
            task.await.unwrap();
        });
    }

    #[test]
    fn a_report_the_link_did_not_write_goes_again_on_the_next() {
        runtime().block_on(async {
            let outbox = Arc::new(EventOutbox::default());
            let (outgoing, mut queue) = mpsc::channel(4);
            let session = CancellationToken::new();
            let task = tokio::spawn(send_events(outbox.clone(), outgoing, session.clone()));
            outbox.waiting.lock().unwrap().dropped = 7;
            outbox.push(event(1));
            outbox.push(event(2));
            let mut taken = next(&mut queue).await.len();
            while taken < 2 {
                taken += next(&mut queue).await.len();
            }
            // The link drops before it wrote them.
            session.cancel();
            task.await.unwrap();
            outbox.push(event(3));
            let Some(HostMessage::Events {
                events, dropped, ..
            }) = outbox.take()
            else {
                panic!("a report")
            };
            assert_eq!(dropped, 7);
            let counts: Vec<_> = events.iter().map(|event| event.count).collect();
            assert_eq!(counts, [Some(1), Some(2), Some(3)]);
        });
    }

    fn a_spool(events: u32) -> (tempfile::TempDir, Spool) {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let spool = Spool::of_pool(root.path());
        let events: Vec<_> = (0..events).map(event).collect();
        spool.add(&events).unwrap();
        (root, spool)
    }

    async fn until(what: &str, mut holds: impl FnMut() -> bool) {
        let limit = tokio::time::Instant::now() + Duration::from_secs(30);
        while !holds() {
            assert!(tokio::time::Instant::now() < limit, "never: {what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn carried(queue: &mut mpsc::Receiver<HostMessage>) -> Vec<u32> {
        match tokio::time::timeout(Duration::from_secs(30), queue.recv()).await {
            Ok(Some(HostMessage::Events { events, .. })) => {
                events.iter().map(|event| event.count.unwrap()).collect()
            }
            other => panic!("no report: {other:?}"),
        }
    }

    /// Events of a file leave it only when the link has written them, and wait their turn behind
    /// the Mac's own.
    #[test]
    fn events_of_a_file_leave_it_once_the_link_wrote_them() {
        paused_runtime().block_on(async {
            let (_root, spool) = a_spool(3);
            let outbox = Arc::new(EventOutbox::default());
            outbox.push(event(100));
            outbox.carry(spool.clone());
            outbox.carry(spool.clone());
            assert_eq!(outbox.waiting.lock().unwrap().spools.len(), 1);
            let (outgoing, mut queue) = mpsc::channel(4);
            let session = CancellationToken::new();
            let task = tokio::spawn(send_events(outbox.clone(), outgoing, session.clone()));
            assert_eq!(carried(&mut queue).await, [100]);
            outbox.delivered(false);
            assert_eq!(carried(&mut queue).await, [0, 1, 2]);
            // Taken, not written: still in the file, and not sent twice.
            assert_eq!(spool.oldest(9).0.len(), 3);
            outbox.push(event(101));
            assert_eq!(carried(&mut queue).await, [101]);
            assert!(!outbox.drained(Duration::from_millis(100)).await);
            outbox.delivered(false);
            until("the file is empty", || spool.oldest(9).0.is_empty()).await;
            outbox.delivered(false);
            assert!(outbox.drained(Duration::from_secs(30)).await);
            // What comes later goes without a push.
            spool.add(&[event(7)]).unwrap();
            assert_eq!(carried(&mut queue).await, [7]);
            session.cancel();
            task.await.unwrap();
        });
    }

    /// Two workers of a pool: one takes the events, and the other goes on when it ends.
    #[test]
    fn one_worker_of_a_pool_takes_the_events_and_the_next_takes_over() {
        runtime().block_on(async {
            let (_root, spool) = a_spool(1);
            let start = || {
                let outbox = Arc::new(EventOutbox::default());
                outbox.carry(spool.clone());
                let (outgoing, queue) = mpsc::channel(4);
                let session = CancellationToken::new();
                let task = tokio::spawn(send_events(outbox.clone(), outgoing, session.clone()));
                (outbox, queue, session, task)
            };
            let (first, mut from_first, first_session, first_task) = start();
            assert_eq!(carried(&mut from_first).await, [0]);
            let (_second, mut from_second, second_session, second_task) = start();
            tokio::time::pause();
            let none = tokio::time::timeout(SPOOL_INTERVAL * 2, from_second.recv()).await;
            assert!(none.is_err(), "{none:?}");
            tokio::time::resume();
            // Written right before the link ends: the event is out before the turn is.
            first.delivered(false);
            first_session.cancel();
            first_task.await.unwrap();
            until("the file is empty", || spool.oldest(9).0.is_empty()).await;
            spool.add(&[event(5)]).unwrap();
            assert_eq!(carried(&mut from_second).await, [5]);
            second_session.cancel();
            second_task.await.unwrap();
            // It was not written, so it is still there for the next one.
            assert_eq!(spool.oldest(9).0.len(), 1);
        });
    }

    #[test]
    fn a_full_file_goes_a_few_events_at_a_time() {
        paused_runtime().block_on(async {
            let (_root, spool) = a_spool(60);
            let outbox = Arc::new(EventOutbox::default());
            outbox.carry(spool);
            let (outgoing, mut queue) = mpsc::channel(64);
            let session = CancellationToken::new();
            let task = tokio::spawn(send_events(outbox.clone(), outgoing, session.clone()));
            let began = tokio::time::Instant::now();
            let mut sent = 0;
            while began.elapsed() < Duration::from_secs(5) {
                let next = tokio::time::timeout(Duration::from_secs(1), queue.recv()).await;
                if let Ok(Some(HostMessage::Events { events, .. })) = next {
                    sent += events.len() as u64;
                    outbox.delivered(false);
                }
            }
            let most = SPOOL_BURST + began.elapsed().as_secs();
            assert!((SPOOL_BURST..=most).contains(&sent), "{sent} of {most}");
            session.cancel();
            task.await.unwrap();
        });
    }

    #[test]
    fn every_connection_starts_with_the_last_memory_level() {
        runtime().block_on(async {
            let outbox = Arc::new(EventOutbox::default());
            outbox.push(HostEvent {
                event: HostEventKind::WorkerPressure,
                at: 1_700_000_000,
                device: None,
                reason: Some("warning".into()),
                count: None,
                more: None,
            });
            for _ in 0..2 {
                let (outgoing, mut queue) = mpsc::channel(4);
                let session = CancellationToken::new();
                let task = tokio::spawn(send_events(outbox.clone(), outgoing, session.clone()));
                let events = next(&mut queue).await;
                assert_eq!(events.len(), 1);
                assert_eq!(events[0].event, HostEventKind::WorkerPressure);
                assert_eq!(events[0].reason.as_deref(), Some("warning"));
                outbox.delivered(false);
                session.cancel();
                task.await.unwrap();
            }
        });
    }
}

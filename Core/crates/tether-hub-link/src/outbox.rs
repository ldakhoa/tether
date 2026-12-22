//! The Mac's queue of events for the hub ([`HostMessage::Events`]).
//!
//! The embedding program reports events whether or not the link is up; they wait here, at most
//! [`EVENT_OUTBOX_LIMIT`] of them, and go to the hub once it is connected and takes them. Events
//! that do not fit are counted, and the count goes with the next report. A report taken for the
//! link counts as waiting until the link has written it; if the link drops first, its events go
//! back to the front of the queue. The Mac's last memory level is sent again on every connection,
//! so the hub always knows it.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

use crate::protocol::{EVENT_OUTBOX_LIMIT, EVENTS_PER_MESSAGE, HostEvent, HostMessage};

#[derive(Default)]
struct Waiting {
    events: VecDeque<HostEvent>,
    dropped: u32,
    /// The reports taken for the link and not yet written, oldest first: their events and the
    /// count of dropped ones each carries.
    flight: VecDeque<(Vec<HostEvent>, u32)>,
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

    /// Notes that the link wrote the oldest report taken.
    pub(crate) fn written(&self) {
        let mut waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        waiting.flight.pop_front();
    }

    /// Puts the events of reports taken but not written back at the front of the queue, oldest
    /// first, within the limit, and their counts of dropped events back on the count: the link
    /// that took them has ended.
    fn restore(&self) {
        let mut waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        let mut taken = Vec::new();
        for (events, dropped) in std::mem::take(&mut waiting.flight) {
            taken.extend(events);
            waiting.dropped = waiting.dropped.saturating_add(dropped);
        }
        for event in taken.into_iter().rev() {
            if waiting.events.len() >= EVENT_OUTBOX_LIMIT {
                waiting.dropped = waiting.dropped.saturating_add(1);
                continue;
            }
            waiting.events.push_front(event);
        }
    }

    /// Waits until every queued event has been written to the link, or `within` has passed;
    /// returns whether nothing waits. Returns at once when no link is sending, such as to a hub
    /// from before event reports.
    pub async fn drained(&self, within: std::time::Duration) -> bool {
        let deadline = tokio::time::Instant::now() + within;
        while !self.settled() {
            if !self.sending.load(std::sync::atomic::Ordering::Acquire)
                || tokio::time::Instant::now() >= deadline
            {
                return false;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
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
        let count = waiting.events.len().min(EVENTS_PER_MESSAGE);
        let events: Vec<HostEvent> = waiting.events.drain(..count).collect();
        let dropped = std::mem::take(&mut waiting.dropped);
        waiting.flight.push_back((events.clone(), dropped));
        Some(HostMessage::Events { events, dropped })
    }

    /// Whether every event has been written to a link.
    fn settled(&self) -> bool {
        let waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        waiting.events.is_empty() && waiting.flight.is_empty()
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

/// Sends the outbox's reports on `outgoing` until `session` ends or the link closes.
pub(crate) async fn send_events(
    outbox: Arc<EventOutbox>,
    outgoing: mpsc::Sender<HostMessage>,
    session: CancellationToken,
) {
    struct Sending<'a>(&'a EventOutbox);
    impl Drop for Sending<'_> {
        fn drop(&mut self) {
            self.0
                .sending
                .store(false, std::sync::atomic::Ordering::Release);
            // The link has ended: what it did not write goes again on the next one.
            self.0.restore();
        }
    }
    outbox
        .sending
        .store(true, std::sync::atomic::Ordering::Release);
    let _sending = Sending(&outbox);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        });
    outbox.repeat_level(now);
    loop {
        while let Some(report) = outbox.take() {
            if outgoing.send(report).await.is_err() {
                return;
            }
        }
        tokio::select! {
            () = session.cancelled() => return,
            () = outbox.ready.notified() => {}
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
        }
    }

    #[test]
    fn keeps_at_most_its_limit_and_counts_the_rest() {
        let outbox = EventOutbox::default();
        for n in 0..EVENT_OUTBOX_LIMIT as u32 + 7 {
            outbox.push(event(n));
        }
        assert_eq!(outbox.len(), EVENT_OUTBOX_LIMIT);
        let Some(HostMessage::Events { events, dropped }) = outbox.take() else {
            panic!("a report")
        };
        assert_eq!((events.len(), dropped), (EVENTS_PER_MESSAGE, 7));
        // The oldest made room for the newest.
        assert_eq!(events[0].count, Some(7));
        let mut rest = 0;
        while let Some(HostMessage::Events { events, dropped }) = outbox.take() {
            assert_eq!(dropped, 0);
            rest += events.len();
        }
        assert_eq!(rest, EVENT_OUTBOX_LIMIT - EVENTS_PER_MESSAGE);
        assert!(outbox.take().is_none());
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    async fn next(queue: &mut mpsc::Receiver<HostMessage>) -> Vec<HostEvent> {
        match tokio::time::timeout(std::time::Duration::from_secs(2), queue.recv()).await {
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
            assert!(!outbox.drained(std::time::Duration::from_millis(100)).await);
            outbox.written();
            assert!(outbox.drained(std::time::Duration::from_millis(100)).await);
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
            let Some(HostMessage::Events { events, dropped }) = outbox.take() else {
                panic!("a report")
            };
            assert_eq!(dropped, 7);
            let counts: Vec<_> = events.iter().map(|event| event.count).collect();
            assert_eq!(counts, [Some(1), Some(2), Some(3)]);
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
            });
            for _ in 0..2 {
                let (outgoing, mut queue) = mpsc::channel(4);
                let session = CancellationToken::new();
                let task = tokio::spawn(send_events(outbox.clone(), outgoing, session.clone()));
                let events = next(&mut queue).await;
                assert_eq!(events.len(), 1);
                assert_eq!(events[0].event, HostEventKind::WorkerPressure);
                assert_eq!(events[0].reason.as_deref(), Some("warning"));
                outbox.written();
                session.cancel();
                task.await.unwrap();
            }
        });
    }
}

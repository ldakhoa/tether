//! What this Mac tells its hub about its devices, on its way to the link's queue.
//!
//! The device sessions in Swift and the lab report every attempt to clean a device;
//! [`Cleanups`] keeps the few events that matter. The lab starts before the link does, so what it
//! says until then waits here.

use std::sync::{Arc, Mutex};

use tether_core::lab::LabHost;
use tether_core::lab::hold::LabEvent;
use tether_hub_link::device_events::Cleanups;
use tether_hub_link::outbox::EventOutbox;
use tether_hub_link::protocol::{HostEvent, HostEventKind};

/// The most events kept until the link is there.
const WAITING: usize = 64;

#[derive(Default)]
pub(super) struct Reports(Mutex<State>);

#[derive(Default)]
struct State {
    cleanups: Cleanups,
    waiting: Vec<HostEvent>,
    outbox: Option<Arc<EventOutbox>>,
}

impl Reports {
    /// Sends what waited, and everything from now on, to `outbox`.
    pub(super) fn connect(&self, outbox: Arc<EventOutbox>) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for event in std::mem::take(&mut state.waiting) {
            outbox.push(event);
        }
        state.outbox = Some(outbox);
    }

    pub(super) fn push(&self, event: HostEvent) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let Some(event) = state.cleanups.filter(event, tokio::time::Instant::now()) else {
            return;
        };
        match &state.outbox {
            Some(outbox) => outbox.push(event),
            None if state.waiting.len() < WAITING => state.waiting.push(event),
            None => {}
        }
    }

    /// Takes what the lab says about a phone's cleanup, under the phone's alias.
    pub(super) fn lab(&self, event: &LabEvent) {
        let (event, device, count) = match event {
            LabEvent::CleanupFailed {
                alias,
                attempts,
                stopped,
                ..
            } => {
                let event = if *stopped {
                    HostEventKind::CleanupAbandoned
                } else {
                    HostEventKind::CleanupRetried
                };
                (event, alias, Some(*attempts))
            }
            LabEvent::Cleaned { alias, .. } => (HostEventKind::CleanupRecovered, alias, None),
            _ => return,
        };
        self.push(HostEvent {
            event,
            at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| {
                    i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
                }),
            device: Some(device.clone()),
            reason: None,
            count,
        });
    }
}

/// The name the hub knows a device by: an enrolled phone's alias, never its ID, and every other
/// device's own ID.
pub(super) fn hub_name(phones: &LabHost, id: String) -> String {
    phones
        .store()
        .read()
        .ok()
        .and_then(|file| file.phones.into_iter().find(|phone| phone.id == id))
        .map_or(id, |phone| phone.alias)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_lab_says_before_the_link_is_there_reaches_the_hub_by_alias() {
        let reports = Reports::default();
        let failed = |attempts, stopped| LabEvent::CleanupFailed {
            alias: "lab-ios-0a1b2c3d".into(),
            reason: "apps",
            attempts,
            stopped,
        };
        for attempt in 1..4 {
            reports.lab(&failed(attempt, false));
        }
        let outbox = Arc::new(EventOutbox::default());
        reports.connect(outbox.clone());
        reports.lab(&failed(4, true));
        reports.lab(&LabEvent::Cleaned {
            alias: "lab-ios-0a1b2c3d".into(),
            removed: 0,
            missing: 0,
        });
        let Some(tether_hub_link::protocol::HostMessage::Events { events, .. }) = outbox.take()
        else {
            panic!("nothing was reported");
        };
        let told: Vec<_> = events
            .iter()
            .map(|event| (event.event, event.device.as_deref(), event.count))
            .collect();
        let phone = Some("lab-ios-0a1b2c3d");
        assert_eq!(
            told,
            [
                (HostEventKind::CleanupRetried, phone, Some(2)),
                (HostEventKind::CleanupAbandoned, phone, Some(4)),
                (HostEventKind::CleanupRecovered, phone, Some(5)),
            ]
        );
    }
}

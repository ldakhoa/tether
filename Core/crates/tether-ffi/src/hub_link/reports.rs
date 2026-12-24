//! What this Mac tells its hub about its devices, on its way to the link's queue.
//!
//! The device sessions in Swift and the lab report every attempt to clean a device;
//! [`Cleanups`] keeps the few events that matter. The lab starts before the link does, so what it
//! says until then waits here.
//!
//! With a [`Memory`] three more things reach the hub although they happened while there was no
//! link: what the last run told of its own end, the settings changed since, and a device the last
//! run gave up on that is in use again. Files are written on threads of their own.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tether_core::lab::LabHost;
use tether_core::lab::hold::LabEvent;
use tether_hub_link::connector::HostActions;
use tether_hub_link::device_events::{Cleanups, seconds_since_1970};
use tether_hub_link::memory::Memory;
use tether_hub_link::outbox::EventOutbox;
use tether_hub_link::protocol::{HostEvent, HostEventKind, More};

/// The most events kept until the link is there.
const WAITING: usize = 64;
/// How long after a connection the Mac's list is compared with the devices an earlier run gave up
/// on, and how often after that. By then the cleanups a Mac starts with are under way.
const LOOK_AGAIN: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct Reports(Mutex<State>, Option<Remembered>);

/// Settings by name and value.
type Settings = Vec<(String, String)>;

/// What a Mac with a private folder for it remembers.
struct Remembered {
    memory: Arc<Memory>,
    /// The Mac's settings until they were compared.
    settings: Arc<Mutex<Option<Settings>>>,
}

#[derive(Default)]
struct State {
    cleanups: Cleanups,
    waiting: Vec<HostEvent>,
    outbox: Option<Arc<EventOutbox>>,
    /// Whether the hub has been there yet.
    connected: bool,
}

impl Reports {
    /// Reports of a Mac with `memory`, whose owner runs it with `settings` now.
    pub(super) fn remembering(memory: Memory, settings: Settings) -> Self {
        let mut cleanups = Cleanups::default();
        let (now, instant) = (seconds_since_1970(), tokio::time::Instant::now());
        for (device, since) in memory.abandoned() {
            let before = Duration::from_secs(u64::try_from(now - since).unwrap_or(0));
            cleanups.remember(device, before, instant);
        }
        Self(
            Mutex::new(State {
                cleanups,
                ..State::default()
            }),
            Some(Remembered {
                memory: Arc::new(memory),
                settings: Arc::new(Mutex::new(Some(settings))),
            }),
        )
    }

    /// Compares the settings with those of the last connection, once. Call it when the link is
    /// connected; it returns at once.
    pub(super) fn connected(&self) {
        self.lock().connected = true;
        let Some(remembered) = &self.1 else { return };
        let (memory, settings) = (remembered.memory.clone(), remembered.settings.clone());
        on_a_thread(move || {
            let mut settings = settings.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(now) = settings.as_deref()
                && memory.compare_settings(now, seconds_since_1970())
            {
                *settings = None;
            }
        });
    }

    /// Looks at the Mac's list until every device an earlier run gave up on is in use again, or
    /// this run has said something about it.
    pub(super) async fn follow_remembered(&self, actions: &dyn HostActions, every: Duration) {
        loop {
            tokio::time::sleep(every).await;
            let (connected, remembers) = {
                let state = self.lock();
                (state.connected, state.cleanups.remembers())
            };
            if !remembers {
                return;
            }
            // The hub hears of the end after what the last run left for it.
            if !connected {
                continue;
            }
            let devices = actions.devices().await;
            let found = self.lock().cleanups.usable_again(&devices);
            for event in found {
                self.push(event);
            }
        }
    }

    pub(super) const LOOK_AGAIN: Duration = LOOK_AGAIN;

    /// Puts what no link has written into the Mac's own file, for the next connection. It waits
    /// for the disk. Nothing is kept without a [`Memory`].
    pub(super) fn keep(&self) -> bool {
        let Some(remembered) = &self.1 else {
            return false;
        };
        let outbox = self.lock().outbox.clone();
        let (events, dropped) = outbox.map(|outbox| outbox.leftover()).unwrap_or_default();
        let kept = remembered
            .memory
            .spool()
            .add_after(dropped, &events)
            .is_ok();
        remembered.memory.save().is_some() && kept
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Sends what waited, and everything from now on, to `outbox`.
    pub(super) fn connect(&self, outbox: Arc<EventOutbox>) {
        if let Some(remembered) = &self.1 {
            outbox.carry(remembered.memory.spool());
        }
        let mut state = self.lock();
        for event in std::mem::take(&mut state.waiting) {
            outbox.push(event);
        }
        state.outbox = Some(outbox);
    }

    pub(super) fn push(&self, event: HostEvent) {
        let mut state = self.lock();
        let Some(event) = state.cleanups.filter(event, tokio::time::Instant::now()) else {
            return;
        };
        if let Some(remembered) = &self.1
            && remembered.memory.note(&event)
        {
            let memory = remembered.memory.clone();
            on_a_thread(move || {
                memory.save();
            });
        }
        match &state.outbox {
            Some(outbox) => outbox.push(event),
            None if state.waiting.len() < WAITING => state.waiting.push(event),
            None => {}
        }
    }

    /// Takes what the lab says about a phone's cleanup, under the phone's alias.
    pub(super) fn lab(&self, said: &LabEvent) {
        let (kind, device, count) = match said {
            LabEvent::CleanupFailed {
                alias,
                attempts,
                stopped,
                ..
            } => {
                let kind = if *stopped {
                    HostEventKind::CleanupAbandoned
                } else {
                    HostEventKind::CleanupRetried
                };
                (kind, alias, Some(*attempts))
            }
            LabEvent::Cleaned { alias, .. } => (HostEventKind::CleanupRecovered, alias, None),
            _ => return,
        };
        let told = |kind, count| HostEvent {
            device: Some(device.clone()),
            count,
            ..HostEvent::new(kind, seconds_since_1970())
        };
        self.push(told(kind, count));
        // The event above is only for a cleanup that had failed. This one is for every cleanup.
        if let LabEvent::Cleaned {
            removed, missing, ..
        } = said
        {
            self.push(cleaned(
                told(HostEventKind::PhoneCleaned, None),
                *removed,
                *missing,
            ));
        }
    }
}

/// `event` with how many apps a cleanup removed and how many of the phone's own are gone.
fn cleaned(event: HostEvent, removed: usize, missing: usize) -> HostEvent {
    let number = |count: usize| u32::try_from(count).unwrap_or(u32::MAX);
    let state = if missing == 0 {
        "complete"
    } else {
        "apps_missing"
    };
    HostEvent {
        reason: Some(state.into()),
        more: Some(Box::new(More {
            counts: [("removed", removed), ("missing", missing)]
                .map(|(name, count)| (name.to_owned(), number(count)))
                .into(),
            ..More::default()
        })),
        ..event
    }
}

/// Runs `work`, which waits for the disk, where nobody waits for it.
fn on_a_thread(work: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("tether-hub-memory".into())
        .spawn(work);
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
    use tether_hub_link::protocol::{DeviceSummary, HostMessage};

    /// A Mac that offers one simulator.
    struct OneSimulator;

    #[async_trait::async_trait]
    impl HostActions for OneSimulator {
        async fn start_pairing(
            &self,
            _: &str,
            _: Option<tether_hub_link::protocol::MemberRef>,
        ) -> Result<String, String> {
            Err("Not here.".into())
        }

        async fn devices(&self) -> Vec<DeviceSummary> {
            serde_json::from_value(serde_json::json!([{
                "id": SIMULATOR, "name": "Test iPhone", "kind": "simulator", "platform": "iOS",
                "state": "shutdown",
            }]))
            .unwrap()
        }
    }

    const SIMULATOR: &str = "00000000-0000-0000-0000-00000000A001";

    fn event(kind: HostEventKind) -> HostEvent {
        HostEvent {
            device: Some(SIMULATOR.into()),
            ..HostEvent::new(kind, seconds_since_1970())
        }
    }

    fn taken(outbox: &EventOutbox) -> Vec<HostEvent> {
        match outbox.take() {
            Some(HostMessage::Events { events, .. }) => events,
            _ => Vec::new(),
        }
    }

    #[tokio::test]
    async fn a_device_the_last_run_gave_up_on_is_told_as_clean_once_it_is_offered() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("Hub");
        let open = || {
            let memory = Memory::open(&folder, "https://fleet.example.com").unwrap();
            let reports = Reports::remembering(memory, Vec::new());
            let outbox = Arc::new(EventOutbox::default());
            reports.connect(outbox.clone());
            (reports, outbox)
        };
        let (last, _) = open();
        last.push(event(HostEventKind::CleanupAbandoned));
        assert!(last.keep());

        let (reports, outbox) = open();
        reports.connected();
        let looks = reports.follow_remembered(&OneSimulator, Duration::from_millis(5));
        (tokio::time::timeout(Duration::from_secs(30), looks).await).expect("it ends by itself");
        let told = taken(&outbox);
        assert_eq!(told.len(), 1);
        assert_eq!(told[0].event, HostEventKind::CleanupRecovered);
        assert_eq!(told[0].device.as_deref(), Some(SIMULATOR));
        assert!(reports.keep());
        // A third run has nothing left to look for, however short the wait.
        let (reports, outbox) = open();
        reports
            .follow_remembered(&OneSimulator, Duration::ZERO)
            .await;
        assert!(taken(&outbox).is_empty());
    }

    #[test]
    fn what_a_mac_tells_while_it_quits_waits_in_its_file() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("Hub");
        let memory = || Memory::open(&folder, "https://fleet.example.com").unwrap();
        let reports = Reports::remembering(memory(), Vec::new());
        assert!(reports.keep(), "with nothing to keep");
        assert!(!folder.join("events.json").exists());
        let outbox = Arc::new(EventOutbox::default());
        reports.connect(outbox.clone());
        reports.push(event(HostEventKind::Stopped));
        assert!(reports.keep());
        assert!(outbox.is_empty());
        let text = std::fs::read_to_string(folder.join("events.json")).unwrap();
        assert!(
            text.contains("stopped") && text.contains(SIMULATOR),
            "{text}"
        );
        // One that remembers nothing keeps nothing.
        assert!(!Reports::default().keep());
    }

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
                (HostEventKind::PhoneCleaned, phone, None),
            ]
        );
    }

    #[test]
    fn every_cleanup_of_a_lab_phone_is_told_with_its_numbers() {
        let reports = Reports::default();
        let outbox = Arc::new(EventOutbox::default());
        reports.connect(outbox.clone());
        for (removed, missing) in [(2, 0), (0, 1)] {
            reports.lab(&LabEvent::Cleaned {
                alias: "lab-ios-0a1b2c3d".into(),
                removed,
                missing,
            });
        }
        let told: Vec<_> = taken(&outbox)
            .into_iter()
            .map(|event| {
                assert_eq!(event.event, HostEventKind::PhoneCleaned);
                let counts = event.more.unwrap().counts;
                (event.reason.unwrap(), counts["removed"], counts["missing"])
            })
            .collect();
        let wanted = [("complete", 2, 0), ("apps_missing", 0, 1)];
        assert_eq!(told, wanted.map(|(state, a, b)| (state.to_owned(), a, b)));
    }
}

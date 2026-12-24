//! The Mac's side of making a device for a booking: takes one order from the hub, holds it to the
//! operator's rules again, and sees to it that the device is gone when nobody uses it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::{Notify, mpsc};
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;

use super::{CREATE_LIMIT, Entry, Failure, Offer, Progress, READY_LIMIT, Rules, valid_booking};
use crate::agent::services::ServiceTier;
use crate::connector::HostActions;
use crate::mac::Tiers;
use crate::protocol::HostMessage;

/// How long [`HostActions::installed`] may take: the simulator service is slow to answer first.
pub(crate) const INSTALLED_TIMEOUT: Duration = Duration::from_secs(90);

/// What the hub asked for in [`crate::protocol::HubMessage::CreateDevice`].
pub(crate) struct Order {
    pub booking: String,
    pub entry: Entry,
    pub service_tier: Option<serde_json::Value>,
}

/// Takes orders over one control connection. Dropping it, as the connection ends, takes the
/// device away unless an agent uses it.
pub(crate) struct Creator {
    inner: Arc<Inner>,
}

struct Inner {
    actions: Arc<dyn HostActions>,
    rules: Rules,
    tiers: Tiers,
    /// Whether an emulator takes one of them too.
    android_tiers: bool,
    outgoing: mpsc::Sender<HostMessage>,
    devices_changed: Arc<Notify>,
    /// Whether this Mac took an order, on this connection or an earlier one. A worker makes one
    /// device in its life.
    taken: Arc<AtomicBool>,
    order: Mutex<Current>,
    ready_limit: Duration,
}

#[derive(Default)]
struct Current {
    booking: Option<String>,
    cancel: CancellationToken,
    /// The finished device. It can be used only from here on.
    device: Option<String>,
    served: bool,
    /// The device is on its way out; nobody gets it any more.
    discarded: bool,
}

impl Creator {
    pub fn new(
        actions: Arc<dyn HostActions>,
        rules: Rules,
        tiers: Tiers,
        android_tiers: bool,
        outgoing: mpsc::Sender<HostMessage>,
        devices_changed: Arc<Notify>,
        taken: Arc<AtomicBool>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                actions,
                rules,
                tiers,
                android_tiers,
                outgoing,
                devices_changed,
                taken,
                order: Mutex::default(),
                ready_limit: READY_LIMIT,
            }),
        }
    }

    /// Takes `order`, or says why not. Never waits.
    pub fn take(&self, order: Order) {
        if !valid_booking(&order.booking) {
            return;
        }
        let inner = self.inner.clone();
        if inner.taken.swap(true, Ordering::AcqRel) {
            // The same order twice is one order.
            if inner.current().booking.as_ref() != Some(&order.booking) {
                tokio::spawn(async move {
                    let failed = Progress::Failed {
                        reason: Failure::Busy,
                    };
                    inner.tell(&order.booking, failed).await;
                });
            }
            return;
        }
        let cancel = CancellationToken::new();
        *inner.current() = Current {
            booking: Some(order.booking.clone()),
            cancel: cancel.clone(),
            ..Current::default()
        };
        // Not ended with the connection: what was begun is finished and then taken away.
        tokio::spawn(inner.carry_out(order, cancel));
    }

    /// The hub no longer wants the device of `booking`.
    pub fn cancel(&self, booking: &str) {
        let current = self.inner.current();
        if current.booking.as_deref() == Some(booking) {
            current.cancel.cancel();
        }
    }

    /// Whether an agent may use `device`: None when it is on its way out. The device goes when the
    /// answer is dropped, since it was made for one use.
    pub fn serve(&self, device: &str) -> Option<Serving> {
        let mut current = self.inner.current();
        if current.discarded || current.served || current.device.as_deref() != Some(device) {
            return None;
        }
        current.served = true;
        Some(Serving(self.inner.clone()))
    }
}

impl Drop for Creator {
    fn drop(&mut self) {
        self.inner.current().cancel.cancel();
    }
}

/// An agent uses the device that was made.
pub(crate) struct Serving(Arc<Inner>);

impl Drop for Serving {
    fn drop(&mut self) {
        self.0.current().served = false;
        self.0.discard();
    }
}

impl Inner {
    fn current(&self) -> MutexGuard<'_, Current> {
        self.order.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn tell(&self, booking: &str, progress: Progress) {
        let booking = booking.to_owned();
        let _ = self
            .outgoing
            .send(HostMessage::Creation { booking, progress })
            .await;
    }

    /// Takes the device away unless an agent uses it. Whether that worked is the worker's to say,
    /// as at the end of any other device it made.
    fn discard(&self) {
        let mut current = self.current();
        if current.served || std::mem::replace(&mut current.discarded, true) {
            return;
        }
        drop(current);
        self.actions.discard_created();
    }

    async fn carry_out(self: Arc<Self>, order: Order, cancel: CancellationToken) {
        let booking = order.booking.clone();
        let offer = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(Failure::Cancelled),
            offer = self.offered(&order) => offer,
        };
        let (offer, tier) = match offer {
            Ok(found) => found,
            Err(reason) => {
                // Nothing was begun, so the next order may be one this Mac can carry out.
                *self.current() = Current::default();
                self.taken.store(false, Ordering::Release);
                self.tell(&booking, Progress::Failed { reason }).await;
                return;
            }
        };
        let made = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(Failure::Cancelled),
            made = timeout(CREATE_LIMIT, self.make(&booking, offer, tier)) => {
                made.unwrap_or(Err(Failure::TimedOut))
            }
        };
        let device = match made {
            Ok(device) => device,
            Err(reason) => {
                self.discard();
                self.tell(&booking, Progress::Failed { reason }).await;
                return;
            }
        };
        self.current().device = Some(device.clone());
        self.devices_changed.notify_one();
        self.tell(&booking, Progress::Ready { device }).await;
        // The hub takes back what nobody came for; this is for a hub that does not.
        tokio::select! {
            () = cancel.cancelled() => {}
            () = sleep(self.ready_limit) => {}
        }
        self.discard();
    }

    /// The operator's rules and what is installed now decide, never the hub's word for it.
    async fn offered(&self, order: &Order) -> Result<(Offer, Option<ServiceTier>), Failure> {
        let tier = match &order.service_tier {
            None => None,
            Some(value) => {
                let tier = ServiceTier::parse(value).map_err(|_| Failure::NotOffered)?;
                let entry = &order.entry;
                if !self.tiers.accepts(tier.name())
                    || (entry.kind() == "emulator" && !self.android_tiers)
                    || !tier.fits(entry.kind(), &entry.platform, &entry.os_version)
                {
                    return Err(Failure::NotOffered);
                }
                Some(tier)
            }
        };
        if !order.entry.valid() || !self.rules.allow(&order.entry) {
            return Err(Failure::NotOffered);
        }
        let installed = timeout(INSTALLED_TIMEOUT, self.actions.installed())
            .await
            .ok()
            .flatten()
            .ok_or(Failure::Busy)?;
        let (offers, _) = self.rules.offers(installed.offers);
        let offer = (offers.into_iter())
            .find(|offer| offer.entry == order.entry)
            .ok_or(Failure::NotOffered)?;
        // Last, so that it is as fresh as it can be. A Mac that says it here has begun nothing,
        // and the hub may ask another one; [`Self::make`] says it when it is too late for that.
        match self.actions.no_room(order.entry.kind()) {
            Some(reason) => Err(reason),
            None => Ok((offer, tier)),
        }
    }

    async fn make(
        &self,
        booking: &str,
        offer: Offer,
        tier: Option<ServiceTier>,
    ) -> Result<String, Failure> {
        self.tell(booking, Progress::Creating).await;
        // Tasks of their own: whoever stops waiting for one does not stop it halfway.
        let actions = self.actions.clone();
        let device =
            tokio::spawn(async move { actions.create_device(offer.template, offer.runtime).await })
                .await
                .unwrap_or(Err(Failure::Create))?;
        self.tell(booking, Progress::Booting).await;
        let actions = self.actions.clone();
        tokio::spawn(async move { actions.boot_created(tier).await })
            .await
            .unwrap_or(Err(Failure::Boot))?;
        Ok(device)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::creation::Installed;
    use crate::protocol::{DeviceSummary, MemberRef};

    const DEVICE: &str = "00000000-0000-0000-0000-00000000A001";

    fn phone(model: &str) -> Offer {
        Offer {
            entry: Entry {
                platform: "iOS".into(),
                model_key: format!("apple/{model}"),
                name: format!("Test {model}"),
                form: Some("phone".into()),
                os_version: "26.0".into(),
                abi: None,
                image: "com.apple.CoreSimulator.SimRuntime.iOS-26-0".into(),
            },
            template: format!("type.{model}"),
            runtime: "runtime".into(),
        }
    }

    fn pixel() -> Offer {
        Offer {
            entry: Entry {
                platform: "android".into(),
                model_key: "google/pixel-9".into(),
                name: "Pixel 9".into(),
                form: Some("phone".into()),
                os_version: "16".into(),
                abi: Some("arm64-v8a".into()),
                image: "android-36.google_apis.arm64-v8a".into(),
            },
            template: "pixel_9".into(),
            runtime: "image".into(),
        }
    }

    /// A Mac with three models installed, which notes what it was asked to do.
    #[derive(Default)]
    struct Worker {
        done: Mutex<Vec<String>>,
        fails: Option<Failure>,
        /// Why it has no room, until the test makes some.
        no_room: Mutex<Option<Failure>>,
        /// Creating waits until the test lets it go on.
        held: Option<Arc<Notify>>,
        discarded: Notify,
    }

    impl Worker {
        fn note(&self, what: String) {
            self.done.lock().unwrap().push(what);
        }

        fn done(&self) -> Vec<String> {
            self.done.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl HostActions for Worker {
        async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
            Err("no".into())
        }
        async fn devices(&self) -> Vec<DeviceSummary> {
            Vec::new()
        }
        async fn installed(&self) -> Option<Installed> {
            Some(Installed {
                offers: vec![phone("iphone-17"), phone("iphone-16"), pixel()],
                ..Installed::default()
            })
        }
        fn no_room(&self, kind: &str) -> Option<Failure> {
            assert!(matches!(kind, "simulator" | "emulator"), "{kind}");
            *self.no_room.lock().unwrap()
        }
        async fn create_device(&self, template: String, _: String) -> Result<String, Failure> {
            self.note(format!("create {template}"));
            if let Some(held) = &self.held {
                held.notified().await;
                self.note("created".into());
            }
            match self.fails {
                Some(Failure::Boot) | None => Ok(DEVICE.into()),
                Some(reason) => Err(reason),
            }
        }
        async fn boot_created(&self, tier: Option<ServiceTier>) -> Result<(), Failure> {
            let tier = tier.map_or("default".into(), |tier| tier.name().to_owned());
            self.note(format!("boot {tier}"));
            self.fails.map_or(Ok(()), Err)
        }
        fn discard_created(&self) {
            self.note("discard".into());
            self.discarded.notify_one();
        }
    }

    fn creator(worker: &Arc<Worker>) -> (Creator, mpsc::Receiver<HostMessage>) {
        let rules = r#"{"platform":"ios","models":["apple/iphone-17*"],"os":["*"]}"#;
        creator_for(worker, rules, false)
    }

    fn creator_for(
        worker: &Arc<Worker>,
        rules: &str,
        android_tiers: bool,
    ) -> (Creator, mpsc::Receiver<HostMessage>) {
        let (outgoing, told) = mpsc::channel(16);
        let creator = Creator::new(
            worker.clone(),
            Rules::parse(rules).unwrap(),
            Tiers::parse("stock,lean", "tiers").unwrap(),
            android_tiers,
            outgoing,
            Arc::default(),
            Arc::default(),
        );
        (creator, told)
    }

    fn order(booking: &str, entry: Entry, tier: Option<&str>) -> Order {
        Order {
            booking: booking.into(),
            entry,
            service_tier: tier.map(|name| serde_json::json!({"name": name, "keep": []})),
        }
    }

    async fn next(told: &mut mpsc::Receiver<HostMessage>) -> (String, Progress) {
        match timeout(Duration::from_secs(20), told.recv()).await {
            Ok(Some(HostMessage::Creation { booking, progress })) => (booking, progress),
            other => panic!("{other:?}"),
        }
    }

    async fn until_ready(told: &mut mpsc::Receiver<HostMessage>) {
        assert_eq!(next(told).await.1, Progress::Creating);
        assert_eq!(next(told).await.1, Progress::Booting);
        let device = DEVICE.to_owned();
        assert_eq!(next(told).await.1, Progress::Ready { device });
    }

    async fn discarded(worker: &Worker) {
        timeout(Duration::from_secs(20), worker.discarded.notified())
            .await
            .expect("the device goes");
    }

    #[tokio::test]
    async fn a_device_is_made_for_one_booking_and_goes_after_its_one_use() {
        let worker = Arc::new(Worker::default());
        let (creator, mut told) = creator(&worker);
        let entry = phone("iphone-17").entry;
        assert!(creator.serve(DEVICE).is_none());
        creator.take(order("one", entry.clone(), Some("lean")));
        until_ready(&mut told).await;
        // Another booking gets no second device, and the same order again is not a new one.
        creator.take(order("one", entry.clone(), None));
        creator.take(order("two", entry, None));
        let reason = Failure::Busy;
        assert_eq!(
            next(&mut told).await,
            ("two".into(), Progress::Failed { reason })
        );
        let serving = creator.serve(DEVICE).unwrap();
        assert!(creator.serve(DEVICE).is_none());
        // Neither a cancel that came too late nor the end of the connection takes a device from
        // the agent that uses it.
        creator.cancel("one");
        tokio::task::yield_now().await;
        drop(creator);
        sleep(Duration::from_millis(50)).await;
        assert_eq!(worker.done(), ["create type.iphone-17", "boot lean"]);
        drop(serving);
        assert_eq!(worker.done().last().unwrap(), "discard");
    }

    #[tokio::test]
    async fn an_order_outside_the_operators_rules_makes_nothing() {
        let worker = Arc::new(Worker::default());
        let (creator, mut told) = creator(&worker);
        let allowed = phone("iphone-17").entry;
        let not_installed = Entry {
            os_version: "18.0".into(),
            ..allowed.clone()
        };
        let renamed = Entry {
            name: "Something else".into(),
            ..allowed.clone()
        };
        for (entry, tier) in [
            // Installed, but not allowed.
            (phone("iphone-16").entry, None),
            (not_installed, None),
            (renamed, None),
            // The Mac's own settings leave this tier out.
            (allowed.clone(), Some("slim")),
            (allowed.clone(), Some("other")),
        ] {
            creator.take(order("one", entry, tier));
            let reason = Failure::NotOffered;
            assert_eq!(next(&mut told).await.1, Progress::Failed { reason });
        }
        assert!(worker.done().is_empty());
        // The slot is still there for an order that is allowed.
        creator.take(order("two", allowed, None));
        until_ready(&mut told).await;
    }

    #[tokio::test]
    async fn an_emulator_gets_a_tier_only_where_its_mac_offers_emulators_tiers() {
        let rules = r#"{"platform":"android","models":["google/*"],"os":["*"]}"#;
        for offers in [false, true] {
            let worker = Arc::new(Worker::default());
            let (creator, mut told) = creator_for(&worker, rules, offers);
            creator.take(order("one", pixel().entry, Some("lean")));
            if offers {
                until_ready(&mut told).await;
                assert_eq!(worker.done(), ["create pixel_9", "boot lean"]);
            } else {
                let reason = Failure::NotOffered;
                assert_eq!(next(&mut told).await.1, Progress::Failed { reason });
                assert!(worker.done().is_empty());
            }
        }
    }

    #[tokio::test]
    async fn a_mac_without_room_says_so_before_it_begins_and_keeps_its_slot() {
        let worker = Arc::new(Worker::default());
        let (creator, mut told) = creator(&worker);
        let entry = phone("iphone-17").entry;
        for reason in [Failure::LowDisk, Failure::LowMemory, Failure::PoolFull] {
            *worker.no_room.lock().unwrap() = Some(reason);
            creator.take(order("one", entry.clone(), None));
            // Without a word that it creates anything, which is what the hub goes by.
            assert_eq!(next(&mut told).await.1, Progress::Failed { reason });
        }
        assert!(worker.done().is_empty());
        *worker.no_room.lock().unwrap() = None;
        creator.take(order("one", entry, None));
        until_ready(&mut told).await;
    }

    #[tokio::test]
    async fn a_device_that_fails_to_start_is_taken_away_and_the_booking_told() {
        for reason in [Failure::PoolFull, Failure::Create, Failure::Boot] {
            let worker = Arc::new(Worker {
                fails: Some(reason),
                ..Worker::default()
            });
            let (creator, mut told) = creator(&worker);
            creator.take(order("one", phone("iphone-17").entry, None));
            assert_eq!(next(&mut told).await.1, Progress::Creating);
            if reason == Failure::Boot {
                assert_eq!(next(&mut told).await.1, Progress::Booting);
            }
            assert_eq!(next(&mut told).await.1, Progress::Failed { reason });
            discarded(&worker).await;
            assert!(creator.serve(DEVICE).is_none());
        }
    }

    #[tokio::test]
    async fn a_cancel_or_a_lost_connection_while_preparing_takes_the_device_away() {
        for lost in [false, true] {
            let held = Arc::new(Notify::new());
            let worker = Arc::new(Worker {
                held: Some(held.clone()),
                ..Worker::default()
            });
            let (creator, mut told) = creator(&worker);
            creator.take(order("one", phone("iphone-17").entry, None));
            assert_eq!(next(&mut told).await.1, Progress::Creating);
            creator.cancel("another");
            if lost {
                drop(creator);
            } else {
                creator.cancel("one");
            }
            let reason = Failure::Cancelled;
            assert_eq!(next(&mut told).await.1, Progress::Failed { reason });
            discarded(&worker).await;
            // What was begun is never stopped halfway, and nothing follows it.
            held.notify_one();
            timeout(Duration::from_secs(20), async {
                while !worker.done().contains(&"created".to_owned()) {
                    sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(
                worker.done(),
                ["create type.iphone-17", "discard", "created"]
            );
        }
    }

    #[tokio::test]
    async fn a_finished_device_nobody_comes_for_is_taken_away() {
        let worker = Arc::new(Worker::default());
        let (mut creator, mut told) = creator(&worker);
        Arc::get_mut(&mut creator.inner).unwrap().ready_limit = Duration::from_millis(50);
        creator.take(order("one", phone("iphone-17").entry, None));
        until_ready(&mut told).await;
        discarded(&worker).await;
        assert!(creator.serve(DEVICE).is_none());
    }
}

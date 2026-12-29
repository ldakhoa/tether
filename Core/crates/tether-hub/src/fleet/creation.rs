//! Devices made for a booking: what connected Macs could make, and the one slot a disposable
//! worker has for it.
//!
//! A slot is given to one booking for as long as the Mac's connection lasts. It opens again only
//! when the Mac was never asked, or says it refused before it began: a worker makes one device in
//! its life. The device belongs to the booking's token from the moment the Mac names it, and
//! nobody can claim it on another way ([`LiveHost::check_reservation`]).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tether_components::Platform;
use tether_hub_link::agent::services::ServiceTier;
use tether_hub_link::creation::{Entry, Progress, Report};
use tether_hub_link::protocol::HubMessage;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::{AgentLease, AgentPurpose, AgentSlot, CircuitError, LiveHost, Shared, SlotOwner, lock};
use crate::secrets;

/// Where the Mac's agent leases count a device that is being made. No device has this id.
const PLACE: &str = "";

/// What one Mac could make, and whether it could do so now.
#[derive(Clone)]
pub(crate) struct Catalog {
    pub report: Arc<Report>,
    pub open: bool,
    /// When the Mac last said how loaded it is.
    pub reported: Option<std::time::Instant>,
    /// Since when it offers this much.
    pub since: std::time::Instant,
}

/// What a Mac said it could make.
pub(super) struct Offered {
    pub(super) report: Arc<Report>,
    /// When it last offered something new. A booking that has not looked since does not know.
    since: std::time::Instant,
}

/// Whether `now` offers what somebody found missing in `before`.
fn offers_more(now: &Report, before: &Report) -> bool {
    now.entries != before.entries
        || now.capabilities != before.capabilities
        || now.kinds.iter().any(|(kind, now)| {
            (before.kinds.get(kind)).is_none_or(|before| {
                now.capabilities != before.capabilities || before.full && !now.full
            })
        })
}

/// The device a Mac makes for a booking, from the moment the booking has the slot.
pub(super) struct Making {
    /// Names the order on the wire. Made for this one, so that a late answer to an earlier order
    /// is never taken for one to this.
    order: String,
    /// The hash of the only token that learns of the device.
    token: String,
    progress: watch::Sender<Option<Progress>>,
    /// Whether the order went to the Mac.
    sent: bool,
    /// Whether the Mac said that it began.
    began: bool,
    /// Set when the Mac refuses before it began, which [`Creation::refused`] reads.
    refused: Arc<AtomicBool>,
    device: Option<String>,
    /// Nobody wants the device any more.
    over: bool,
}

impl Making {
    fn failed(&self) -> bool {
        matches!(*self.progress.borrow(), Some(Progress::Failed { .. }))
    }
}

/// How far a stage is. An answer that goes back, or that follows the last one, is not heard.
fn rank(progress: Option<&Progress>) -> u8 {
    match progress {
        None | Some(Progress::Unknown) => 0,
        Some(Progress::Creating) => 1,
        Some(Progress::Booting) => 2,
        Some(Progress::Ready { .. } | Progress::Failed { .. }) => 3,
    }
}

impl LiveHost {
    /// Whether a device can be made here now, as far as the slot goes.
    fn open_slot(&self) -> bool {
        self.creates && self.making.is_none() && self.devices.is_empty() && !self.takes_no_grants()
    }

    /// Whether `device` was made for a booking of the token with the hash `token`.
    pub(super) fn made_for(&self, device: &str, token: &str) -> bool {
        self.making
            .as_ref()
            .is_some_and(|making| making.device.as_deref() == Some(device) && making.token == token)
    }

    /// The booking has no use for the device any more, or never had: the Mac takes it away.
    fn end_making(&mut self) {
        let Some(making) = self.making.as_mut().filter(|making| !making.over) else {
            return;
        };
        making.over = true;
        let failed = making.failed();
        if !making.sent || (failed && !making.began) {
            self.making = None;
        } else if !failed {
            // When this cannot be sent, the answer that comes next is met with another.
            let booking = making.order.clone();
            let _ = self.sender.try_send(HubMessage::CancelCreation { booking });
        }
    }

    /// The lease of `device` ended. One that was made for it goes too, used or not.
    pub(super) fn made_ended(&mut self, device: &str) {
        let made = self.making.as_ref();
        if made.is_some_and(|making| making.device.as_deref() == Some(device)) {
            self.end_making();
        }
    }

    /// Whether the order for `booking` may still go to the Mac. One that nobody wants by the time
    /// it could be written is dropped, and the Mac never hears of it.
    pub(super) fn still_ordered(&mut self, booking: &str) -> bool {
        let Some(making) = self.making.as_ref().filter(|one| one.order == booking) else {
            return false;
        };
        if making.over {
            self.making = None;
            return false;
        }
        true
    }
}

/// A Mac's slot in the hands of one booking. Dropping it, for whatever reason, tells the Mac that
/// nobody wants the device, unless the booking has it ([`Creation::adopt`]).
pub(crate) struct Creation<'a> {
    shared: &'a Shared,
    host: &'a str,
    connection: u64,
    order: String,
    owner: String,
    adopted: bool,
    refused: Arc<AtomicBool>,
    /// What the Mac said last; None before it said anything.
    pub progress: watch::Receiver<Option<Progress>>,
    /// Cancelled when the Mac's connection goes.
    pub disconnected: CancellationToken,
}

impl<'a> Creation<'a> {
    fn making<'h>(&self, hosts: &'h mut HashMap<String, LiveHost>) -> Option<&'h mut LiveHost> {
        hosts.get_mut(self.host).filter(|host| {
            host.connection == self.connection
                && !host.cancel.is_cancelled()
                && (host.making.as_ref())
                    .is_some_and(|making| making.order == self.order && !making.over)
        })
    }

    /// Asks the Mac for the device. Nothing was asked when this is an error.
    pub(crate) fn ask(
        &self,
        entry: &Entry,
        tier: Option<&ServiceTier>,
    ) -> Result<(), CircuitError> {
        let mut hosts = lock(&self.shared.hosts);
        let host = self.making(&mut hosts).ok_or(CircuitError::NotConnected)?;
        if host.takes_no_grants() {
            return Err(CircuitError::Busy);
        }
        let message = HubMessage::CreateDevice {
            booking: self.order.clone(),
            entry: entry.clone(),
            service_tier: tier.map(|tier| serde_json::json!(tier)),
        };
        (host.sender.try_send(message)).map_err(|_| CircuitError::Busy)?;
        if let Some(making) = &mut host.making {
            making.sent = true;
        }
        Ok(())
    }

    /// Whether the Mac said that it does not make the device, and had not begun: it has nothing of
    /// it, and another Mac may be asked.
    pub(crate) fn refused(&self) -> bool {
        self.refused.load(Ordering::Acquire)
    }

    /// Takes the finished device for the booking, in one step with giving up its place.
    pub(crate) fn adopt(
        &mut self,
        device: &'a str,
        revision: &str,
    ) -> Result<AgentLease<'a>, CircuitError> {
        let mut hosts = lock(&self.shared.hosts);
        let host = self.making(&mut hosts).ok_or(CircuitError::NotConnected)?;
        let made = host.making.as_ref().and_then(|one| one.device.as_deref());
        if made != Some(device) || !host.matches_agent(device, revision) {
            return Err(CircuitError::NotConnected);
        }
        // The grant must consume the same platform slot as the order.
        let reserved = host.agent_leases.get(PLACE).and_then(AgentSlot::claim);
        if reserved.is_none_or(|owner| owner.platform != host.device_platform(device)) {
            return Err(CircuitError::NotConnected);
        }
        if host.agent_cold(device) != Some(false) || host.agent_leases.contains_key(device) {
            return Err(CircuitError::Busy);
        }
        host.agent_leases.remove(PLACE);
        self.adopted = true;
        Ok(self.shared.grant_locked(
            host,
            self.host,
            device,
            revision,
            AgentPurpose::Automation,
            Some(&self.owner),
        ))
    }
}

impl Drop for Creation<'_> {
    fn drop(&mut self) {
        if self.adopted {
            return;
        }
        let mut hosts = lock(&self.shared.hosts);
        if let Some(host) = hosts.get_mut(self.host)
            && host.connection == self.connection
        {
            host.agent_leases.remove(PLACE);
            host.end_making();
        }
        // The account has room again.
        for host in hosts.values() {
            host.queue.wake_owner(&self.owner);
        }
    }
}

impl Shared {
    pub(crate) fn set_catalog(&self, id: &str, connection: u64, report: Report) {
        let report = Arc::new(report.bounded());
        if let Some(host) = lock(&self.hosts)
            .get_mut(id)
            .filter(|host| host.connection == connection && host.creates)
        {
            let since = (host.catalog.as_ref())
                .filter(|before| !offers_more(&report, &before.report))
                .map_or_else(std::time::Instant::now, |before| before.since);
            host.catalog = Some(Offered { report, since });
        }
    }

    /// The catalogs of the connected Macs by the Macs' ids. A Mac whose pool lends only devices
    /// with certain tags is left out: a device has no tags before it exists.
    pub(crate) fn catalogs(&self) -> HashMap<String, Catalog> {
        let fleet = self.fleet();
        let macs: HashMap<_, _> = fleet.pool_macs().collect();
        let rules = self.pools();
        lock(&self.hosts)
            .iter()
            .filter(|(_, host)| !host.cancel.is_cancelled())
            .filter(|(_, host)| !rules.wants_tags(macs.get(host.token_hash.as_str()).copied()))
            .filter_map(|(id, host)| {
                let offered = host.catalog.as_ref()?;
                let catalog = Catalog {
                    report: offered.report.clone(),
                    open: host.open_slot(),
                    reported: host.load.map(|load| load.received),
                    since: offered.since,
                };
                Some((id.clone(), catalog))
            })
            .collect()
    }

    /// Kinds that would exceed an account limit now. A worker may still have room for another
    /// kind. The grant itself always checks again under the hosts lock.
    pub(crate) fn capped_kinds(&self, hash: &str) -> HashSet<&'static str> {
        use tether_hub_link::creation::{EMULATOR, SIMULATOR};
        let Some(owner) = self.device_principal(hash) else {
            return HashSet::from([SIMULATOR, EMULATOR]);
        };
        let usage = self.account_usage(&lock(&self.hosts));
        [(SIMULATOR, Platform::Ios), (EMULATOR, Platform::Android)]
            .into_iter()
            .filter_map(|(kind, platform)| usage.full(&owner, Some(platform)).then_some(kind))
            .collect()
    }

    /// Takes the slot of Mac `id` for a booking of account `owner`, made with the token whose hash
    /// is `token`. The Mac hears nothing before [`Creation::ask`]. The slot counts for the account
    /// like a device it holds, and is held to what a start of a listed device is held to.
    pub(crate) fn reserve_creation<'a>(
        &'a self,
        id: &'a str,
        emulator: bool,
        token: &str,
        owner: &str,
    ) -> Result<Creation<'a>, CircuitError> {
        let mut hosts = lock(&self.hosts);
        let counts = self.apply_account_limit(&hosts);
        let platform = if emulator {
            Platform::Android
        } else {
            Platform::Ios
        };
        let host = hosts
            .get_mut(id)
            .filter(|host| self.routes_agents(host) && !host.cancel.is_cancelled())
            .ok_or(CircuitError::NotConnected)?;
        if !host.open_slot() {
            return Err(CircuitError::Busy);
        }
        if host.overloaded_until(self.load_limit).is_some() {
            return Err(CircuitError::Overloaded);
        }
        let limit =
            (host.capacity.as_ref()).and_then(|capacity| capacity.next_start(emulator, (0, 0)));
        if let Some(limit) = limit {
            return Err(CircuitError::Limit(limit));
        }
        if counts.full(owner, Some(platform)) {
            return Err(CircuitError::AccountFull);
        }
        let order = secrets::random_secret();
        let (sender, progress) = watch::channel(None);
        let refused = Arc::new(AtomicBool::new(false));
        host.making = Some(Making {
            order: order.clone(),
            token: token.to_owned(),
            progress: sender,
            sent: false,
            began: false,
            refused: refused.clone(),
            device: None,
            over: false,
        });
        host.agent_leases.insert(
            PLACE.to_owned(),
            AgentSlot::Making {
                owner: Some(SlotOwner {
                    principal: owner.to_owned(),
                    platform: Some(platform),
                }),
            },
        );
        let creation = Creation {
            shared: self,
            host: id,
            connection: host.connection,
            order,
            owner: owner.to_owned(),
            adopted: false,
            refused,
            progress,
            disconnected: host.cancel.child_token(),
        };
        self.apply_account_limit(&hosts);
        Ok(creation)
    }

    /// What Mac `id` says of the device it makes for the order `booking`.
    pub(crate) fn note_creation(
        &self,
        id: &str,
        connection: u64,
        booking: &str,
        progress: Progress,
    ) {
        let mut hosts = lock(&self.hosts);
        let Some(host) = hosts
            .get_mut(id)
            .filter(|host| host.connection == connection)
        else {
            return;
        };
        let Some(making) = (host.making.as_mut()).filter(|one| one.order == booking && one.sent)
        else {
            return;
        };
        if rank(Some(&progress)) <= rank(making.progress.borrow().as_ref()) {
            return;
        }
        match &progress {
            Progress::Creating | Progress::Booting => making.began = true,
            Progress::Ready { device } => {
                making.began = true;
                making.device = Some(device.clone())
                    .filter(|device| tether_hub_link::protocol::agent_device_id(device));
            }
            Progress::Failed { .. } | Progress::Unknown => {}
        }
        let (failed, began) = (matches!(progress, Progress::Failed { .. }), making.began);
        // Before the word itself, so that whoever reads the word can ask.
        making.refused.store(failed && !began, Ordering::Release);
        making.progress.send_replace(Some(progress));
        if !making.over {
            return;
        }
        if !failed {
            // The first word that nobody wants it did not arrive, or crossed this.
            let booking = making.order.clone();
            let _ = host.sender.try_send(HubMessage::CancelCreation { booking });
        } else if !began {
            host.making = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::circuit_tests::{agent_host, agent_hub};
    use super::*;
    use tether_hub_link::creation::Failure;
    use tokio::sync::mpsc;

    const DEVICE: &str = "00000000-0000-0000-0000-00000000A001";

    fn entry() -> Entry {
        serde_json::from_value(serde_json::json!({
            "platform": "iOS", "modelKey": "apple/iphone-17", "name": "iPhone 17",
            "form": "phone", "osVersion": "26.0", "abi": "arm64",
            "image": "com.apple.CoreSimulator.SimRuntime.iOS-26-0",
        }))
        .unwrap()
    }

    /// A Mac with an open slot, and its connection.
    fn slot(shared: &Shared) -> (mpsc::Receiver<HubMessage>, u64) {
        let (receiver, _) = agent_host(shared, "mac");
        let mut hosts = lock(&shared.hosts);
        let host = hosts.get_mut("mac").unwrap();
        host.single_use = true;
        host.creates = true;
        host.devices.clear();
        host.agent_revisions.clear();
        (receiver, host.connection)
    }

    /// The Mac's list has the device it made.
    fn list(shared: &Shared, state: &str) -> String {
        let row: tether_hub_link::protocol::DeviceSummary =
            serde_json::from_value(serde_json::json!({
                "id": DEVICE, "name": "iPhone 17", "platform": "iOS", "state": state,
                "kind": "simulator", "osVersion": "26.0",
            }))
            .unwrap();
        let mut hosts = lock(&shared.hosts);
        let host = hosts.get_mut("mac").unwrap();
        host.refresh_agent_revisions(std::slice::from_ref(&row));
        host.devices = vec![row];
        host.agent_revisions[DEVICE].clone()
    }

    fn open(shared: &Shared) -> bool {
        lock(&shared.hosts)["mac"].open_slot()
    }

    /// The order the Mac gets, whatever else it gets before.
    fn ordered(receiver: &mut mpsc::Receiver<HubMessage>) -> String {
        loop {
            match receiver.try_recv().expect("an order") {
                HubMessage::CreateDevice { booking, .. } => return booking,
                _ => continue,
            }
        }
    }

    fn cancelled(receiver: &mut mpsc::Receiver<HubMessage>) -> Vec<String> {
        std::iter::from_fn(|| receiver.try_recv().ok())
            .filter_map(|message| match message {
                HubMessage::CancelCreation { booking } => Some(booking),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn one_slot_goes_to_one_booking() {
        let (_folder, shared) = agent_hub();
        let (mut receiver, _) = slot(&shared);
        let first = shared
            .reserve_creation("mac", false, "one", "account")
            .unwrap();
        let second = shared.reserve_creation("mac", false, "two", "other");
        assert!(matches!(second, Err(CircuitError::Busy)));
        assert_eq!(shared.account_slots("account").0, 1);
        // The Mac was not asked yet, so the slot is as it was.
        drop(first);
        assert!(open(&shared) && cancelled(&mut receiver).is_empty());
        assert_eq!(shared.account_slots("account").0, 0);
        let again = shared.reserve_creation("mac", false, "two", "other");
        assert!(again.is_ok());
    }

    #[test]
    fn an_order_takes_one_platform_place_and_cannot_switch_at_adoption() {
        let (_folder, shared) = agent_hub();
        let (_other, other) = agent_host(&shared, "other");
        let (mut receiver, connection) = slot(&shared);
        shared.set_limits(crate::settings::Limits {
            ios_devices_per_account: Some(1),
            android_devices_per_account: Some(1),
            ..Default::default()
        });
        let held = shared
            .reserve_agent_for("other", "a", &other["a"], Some("account"))
            .unwrap();
        assert!(matches!(
            shared.reserve_creation("mac", false, "one", "account"),
            Err(CircuitError::AccountFull)
        ));
        assert!(open(&shared));
        let android = shared
            .reserve_creation("mac", true, "one", "account")
            .unwrap();
        assert_eq!(shared.account_slots("account").0, 2);
        drop(android);
        drop(held);
        let ios = shared
            .reserve_creation("mac", false, "two", "account")
            .unwrap();
        assert!(matches!(
            shared.reserve_agent_for("other", "a", &other["a"], Some("account")),
            Err(CircuitError::AccountFull)
        ));
        drop(ios);
        assert_eq!(shared.account_slots("account").0, 0);
        let mut order = shared
            .reserve_creation("mac", true, "two", "account")
            .unwrap();
        // A worker returning an iPhone for an Android slot cannot turn it into an iOS hold.
        let pixel = Entry {
            platform: "android".into(),
            model_key: "google/pixel-9".into(),
            name: "Pixel 9".into(),
            form: Some("phone".into()),
            os_version: "16".into(),
            abi: Some("arm64-v8a".into()),
            image: "android-36.google_apis.arm64-v8a".into(),
        };
        order.ask(&pixel, None).unwrap();
        let booking = ordered(&mut receiver);
        let revision = list(&shared, "booted");
        shared.note_creation(
            "mac",
            connection,
            &booking,
            Progress::Ready {
                device: DEVICE.into(),
            },
        );
        assert!(matches!(
            order.adopt(DEVICE, &revision),
            Err(CircuitError::NotConnected)
        ));
        drop(order);
        assert_eq!(cancelled(&mut receiver), [booking]);
        assert_eq!(shared.account_slots("account").0, 0);
    }

    #[test]
    fn a_device_nobody_wants_any_more_is_taken_back_and_the_slot_stays_closed() {
        let (_folder, shared) = agent_hub();
        let (mut receiver, connection) = slot(&shared);
        let creation = shared
            .reserve_creation("mac", false, "one", "account")
            .unwrap();
        creation.ask(&entry(), None).unwrap();
        let order = ordered(&mut receiver);
        shared.note_creation("mac", connection, &order, Progress::Creating);
        drop(creation);
        assert_eq!(cancelled(&mut receiver), std::slice::from_ref(&order));
        assert!(!open(&shared));
        // The device was ready before the Mac heard of it.
        let ready = Progress::Ready {
            device: DEVICE.into(),
        };
        shared.note_creation("mac", connection, &order, ready);
        assert_eq!(cancelled(&mut receiver), [order]);
        list(&shared, "booted");
        assert!(!open(&shared));
        assert!(
            shared
                .reserve_creation("mac", false, "two", "other")
                .is_err()
        );
    }

    #[test]
    fn a_mac_that_refuses_before_it_began_is_open_again() {
        let (_folder, shared) = agent_hub();
        let (mut receiver, connection) = slot(&shared);
        let refused = || Progress::Failed {
            reason: Failure::NotOffered,
        };
        // While the booking waits for it, and after it left.
        for leaves_first in [false, true] {
            let creation = shared
                .reserve_creation("mac", false, "one", "account")
                .unwrap();
            creation.ask(&entry(), None).unwrap();
            let order = ordered(&mut receiver);
            if leaves_first {
                drop(creation);
                assert!(!open(&shared));
                shared.note_creation("mac", connection, &order, refused());
            } else {
                shared.note_creation("mac", connection, &order, refused());
                assert!(!open(&shared));
                drop(creation);
            }
            assert!(open(&shared), "{leaves_first}");
        }
        // The booking hears that nothing was made, also when the Mac has gone since.
        let creation = shared
            .reserve_creation("mac", false, "one", "account")
            .unwrap();
        creation.ask(&entry(), None).unwrap();
        let order = ordered(&mut receiver);
        assert!(!creation.refused());
        shared.note_creation("mac", connection, &order, refused());
        assert!(creation.refused());
        drop(creation);
        // One that had begun is not.
        let creation = shared
            .reserve_creation("mac", false, "one", "account")
            .unwrap();
        creation.ask(&entry(), None).unwrap();
        let order = ordered(&mut receiver);
        shared.note_creation("mac", connection, &order, Progress::Creating);
        shared.note_creation("mac", connection, &order, refused());
        assert!(!creation.refused());
        drop(creation);
        assert!(!open(&shared));
    }

    #[test]
    fn an_order_nobody_wants_by_the_time_it_could_be_sent_never_leaves_the_hub() {
        let (_folder, shared) = agent_hub();
        let (mut receiver, connection) = slot(&shared);
        let creation = shared
            .reserve_creation("mac", false, "one", "account")
            .unwrap();
        creation.ask(&entry(), None).unwrap();
        let message = receiver.try_recv().unwrap();
        assert!(shared.control_current("mac", connection, &message));
        drop(creation);
        assert!(!shared.control_current("mac", connection, &message));
        assert!(open(&shared));
    }

    #[test]
    fn only_the_booking_gets_the_device_and_it_goes_with_the_hold() {
        let (_folder, shared) = agent_hub();
        let (mut receiver, connection) = slot(&shared);
        let mut creation = shared
            .reserve_creation("mac", false, "one", "account")
            .unwrap();
        creation.ask(&entry(), None).unwrap();
        let order = ordered(&mut receiver);
        let revision = list(&shared, "booted");
        // Listed before the Mac said that it is ready.
        assert!(creation.adopt(DEVICE, &revision).is_err());
        let ready = Progress::Ready {
            device: DEVICE.into(),
        };
        // An answer to another order is nobody's.
        shared.note_creation("mac", connection, "other", ready.clone());
        assert!(creation.adopt(DEVICE, &revision).is_err());
        shared.note_creation("mac", connection, &order, ready);
        // Nobody else can claim it, not even with its revision.
        let claimed = shared.reserve_agent_for("mac", DEVICE, &revision, Some("account"));
        assert!(matches!(claimed, Err(CircuitError::Busy)));
        {
            let hosts = lock(&shared.hosts);
            assert!(hosts["mac"].made_for(DEVICE, "one"));
            assert!(!hosts["mac"].made_for(DEVICE, "two"));
        }
        assert!(creation.adopt(DEVICE, "another").is_err());
        let lease = creation.adopt(DEVICE, &revision).unwrap();
        assert_eq!(shared.account_slots("account").0, 1);
        drop(creation);
        assert!(cancelled(&mut receiver).is_empty());
        drop(lease);
        assert_eq!(cancelled(&mut receiver), [order]);
        assert_eq!(shared.account_slots("account").0, 0);
        assert!(!open(&shared));
    }

    #[test]
    fn a_stage_is_never_taken_back() {
        let (_folder, shared) = agent_hub();
        let (mut receiver, connection) = slot(&shared);
        let creation = shared
            .reserve_creation("mac", false, "one", "account")
            .unwrap();
        creation.ask(&entry(), None).unwrap();
        let order = ordered(&mut receiver);
        let told = || creation.progress.borrow().clone();
        for (said, heard) in [
            (Progress::Unknown, None),
            (Progress::Booting, Some(Progress::Booting)),
            (Progress::Creating, Some(Progress::Booting)),
        ] {
            shared.note_creation("mac", connection, &order, said);
            assert_eq!(told(), heard);
        }
        let failed = Progress::Failed {
            reason: Failure::Boot,
        };
        shared.note_creation("mac", connection, &order, failed.clone());
        let ready = Progress::Ready {
            device: DEVICE.into(),
        };
        shared.note_creation("mac", connection, &order, ready);
        assert_eq!(told(), Some(failed));
    }

    #[test]
    fn a_paused_mac_is_not_asked() {
        let (_folder, shared) = agent_hub();
        let (_receiver, _) = slot(&shared);
        let creation = shared
            .reserve_creation("mac", false, "one", "account")
            .unwrap();
        lock(&shared.hosts).get_mut("mac").unwrap().drain_agents = true;
        assert!(creation.ask(&entry(), None).is_err());
        drop(creation);
        assert!(!open(&shared));
        lock(&shared.hosts).get_mut("mac").unwrap().drain_agents = false;
        assert!(open(&shared));
    }
}

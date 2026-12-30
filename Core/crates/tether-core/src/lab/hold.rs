//! Enrolled phones offered to a fleet: their states, holds and the cleanup after each hold.
//!
//! The rules, in the order they apply:
//!
//! - Only phones in the enrollment file exist here. A phone is offered under its alias, never
//!   under its ID, serial or address.
//! - Before a hold is granted, the phone must be plugged in (or on the network when enrolled with
//!   `--allow-network`), ready, running a supported OS and have its enrolled hardware ID. The marker of the
//!   hold is written to the enrollment file before the grant is returned.
//! - Every call of the holder passes [`HeldPhones::holds`]: the phone is enrolled and its marker
//!   names this holder.
//! - A phone counts as absent after two checks in a row that did not find it ready. A hold on a
//!   phone absent for a minute ends. A different phone or an unsupported system ends the hold
//!   at the first check. An absent phone is cleaned when it comes back, before it is
//!   offered again.
//! - When a hold ends the marker becomes a cleanup, which removes every app that was not on the
//!   phone at enrollment and every app the holder installed, then lists the apps again. Only a
//!   cleanup that succeeded removes the marker. A failed one is retried with growing delays, and
//!   after [`MAX_ATTEMPTS`] the phone stays blocked until the operator enrolls it again.
//! - An install can go on in the phone's own system after the hold that started it. The cleanup
//!   waits for it, also in a host that starts again, so that the app is there to be removed. When
//!   nothing says for [`OPERATION_LIMIT`] that it is over, the phone stays blocked until the
//!   operator enrolls it again.
//! - A phone nobody could see for a while is treated like an absent one: its tool did not answer
//!   twice in a row, the Mac slept, or no host ran. Every phone is cleaned before a host that
//!   starts offers it, whether or not a hold was left on it ([`LabHost::recover`]).
//! - A cleanup never puts anything back. On an Android phone it notices what a holder could use
//!   to reach the next one, and leaves the phone blocked: a kept app that was replaced, `adb`
//!   opened to the network, a second user.
//! - A marker the state folder does not take (a full disk) is written by a later check. Until
//!   then nobody holds the phone and nobody gets it.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use async_trait::async_trait;

use super::enroll;
use super::store::{Claims, Hold, LabFile, LabStore, Phase, Phone};
use super::{Attached, Condition, Connection, Form, LabPlatform, PhoneProbe, Scope};

/// Cleanups that may fail before the phone waits for the operator.
pub const MAX_ATTEMPTS: u32 = 5;
/// The first retry waits this long; each one after waits twice as long.
pub const FIRST_RETRY: Duration = Duration::from_secs(30);
/// How long a held phone may be absent before its hold ends.
pub const ABSENT_LIMIT: Duration = Duration::from_secs(60);
/// The longest time between two checks a platform's tool answered that still counts as watching
/// its phones: several checks, slow ones included.
const UNSEEN_LIMIT: i64 = 60;
/// How long a cleanup waits for an operation of an earlier hold: longer than any operation that
/// was cut off gets to end by itself.
pub const OPERATION_LIMIT: Duration = Duration::from_secs(10 * 60);
/// Why a phone is blocked whose operation did not end within [`OPERATION_LIMIT`].
pub const OPERATION_UNFINISHED: &str = "operation_unfinished";
/// Checks in a row that must miss a phone before it counts as absent.
const MISSES: u32 = 2;

/// Why an enrolled phone cannot be used now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AbsentReason {
    Unplugged,
    Locked,
    Untrusted,
    DifferentPhone,
    UnsupportedOs,
    DeveloperModeOff,
    /// The phone answered but Tether cannot tell whether it is ready.
    Unknown,
}

impl AbsentReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unplugged => "unplugged",
            Self::Locked => "locked",
            Self::Untrusted => "untrusted",
            Self::DifferentPhone => "different_phone",
            Self::UnsupportedOs => "unsupported_os",
            Self::DeveloperModeOff => "developer_mode_off",
            Self::Unknown => "state_unknown",
        }
    }

    /// An otherwise ready phone answered, but it can no longer satisfy the enrollment.
    fn immediate(self) -> bool {
        matches!(self, Self::DifferentPhone | Self::UnsupportedOs)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneState {
    Ready,
    Held,
    Cleaning,
    Absent(AbsentReason),
    Blocked,
}

impl PhoneState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Held => "held",
            Self::Cleaning => "cleaning",
            Self::Absent(_) => "absent",
            Self::Blocked => "blocked",
        }
    }

    pub fn reason(self) -> Option<&'static str> {
        match self {
            Self::Absent(reason) => Some(reason.as_str()),
            _ => None,
        }
    }
}

/// An enrolled phone as the hub may see it: nothing that identifies the phone itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offered {
    pub alias: String,
    pub platform: LabPlatform,
    pub model: String,
    /// The system version the phone last said, or the one at enrollment.
    pub os: String,
    /// Android: the ABIs the phone runs, its own first. Empty until it was seen ready.
    pub abis: Vec<String>,
    pub form: Form,
    pub tags: Vec<String>,
    pub state: PhoneState,
}

/// What a host logs and reports to its hub: aliases, counts and typed reasons only, never an
/// app name, an ID or an address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LabEvent {
    HoldStarted {
        alias: String,
    },
    HoldEnded {
        alias: String,
        reason: &'static str,
    },
    Absent {
        alias: String,
        reason: &'static str,
    },
    Returned {
        alias: String,
    },
    Cleaned {
        alias: String,
        removed: usize,
        /// Apps from the enrollment list that are gone. Reported, never put back.
        missing: usize,
    },
    CleanupFailed {
        alias: String,
        reason: &'static str,
        attempts: u32,
        /// The phone now waits for the operator.
        stopped: bool,
    },
    AutoEnrolled {
        alias: String,
    },
}

impl LabEvent {
    /// The event's typed name, for logs and the hub's journal.
    pub fn name(&self) -> &'static str {
        match self {
            Self::HoldStarted { .. } => "lab_hold_started",
            Self::HoldEnded { .. } => "lab_hold_ended",
            Self::Absent { .. } => "lab_phone_absent",
            Self::Returned { .. } => "lab_phone_returned",
            Self::Cleaned { .. } => "lab_phone_cleaned",
            Self::CleanupFailed { .. } => "lab_cleanup_failed",
            Self::AutoEnrolled { .. } => "lab_phone_enrolled",
        }
    }
}

/// Why a holder may not install or uninstall an app on its lab phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AppRefusal {
    #[error(
        "The phone keeps the app with that ID between holds. Tether does not replace or remove it."
    )]
    Kept,
    #[error("That is not an app ID Tether can use.")]
    InvalidId,
    #[error("The hold on this lab phone has ended.")]
    Ended,
    #[error("Tether could not record the change. Check the state folder at the Mac.")]
    Unrecorded,
}

impl From<std::io::Error> for AppRefusal {
    fn from(_: std::io::Error) -> Self {
        Self::Unrecorded
    }
}

/// The one check a call on a real device passes: the device is an enrolled phone of this Mac
/// and the hold of this lease is on it now. A pinned session asks it before every call
/// (`ToolSession::pin_device`), and so does the fleet circuit.
#[async_trait]
pub trait HeldPhones: Send + Sync {
    /// Whether `device_id` (the ID the tools use) is held by this lease now.
    async fn holds(&self, device_id: &str) -> bool;
    /// Records, before an install starts, that the holder installs `app`. Refused for an app the
    /// phone keeps between holds and for Tether's own test runner.
    async fn installing(&self, device_id: &str, app: &str) -> Result<(), AppRefusal>;
    /// Whether the holder may uninstall `app`: any app but the ones [`Self::installing`] refuses.
    async fn uninstalling(&self, device_id: &str, app: &str) -> Result<(), AppRefusal>;
}

/// The host's device sessions, which hold a lab phone as they hold a simulator. A cleanup
/// starts only once they let the phone go and finished their own cleanup of it: no session
/// holds it, no call is still running on it and nothing they started there is left to stop.
#[async_trait]
pub trait SessionsGate: Send + Sync {
    async fn settled(&self, device_id: &str) -> bool;
    /// Whether an operation of an earlier hold, of this host or one that stopped, may still change
    /// `phone`: an install that was cut off, which the phone may finish by itself. One that nothing
    /// would ever call over counts until the operator enrolls the phone again
    /// ([`Phone::checked_at`]).
    fn may_still_change(&self, _phone: &Phone) -> bool {
        false
    }
}

#[derive(Debug, Clone, Default)]
pub struct LabOptions {
    /// `--auto-enroll`: enroll ready phones plugged in by cable.
    pub auto_enroll: bool,
}

#[derive(Default)]
struct Inner {
    /// Per alias: checks in a row that missed it, why, and since when.
    misses: HashMap<String, (u32, AbsentReason, i64)>,
    /// Aliases reported absent, so that their return is reported once.
    absent: HashSet<String>,
    /// Per platform: looks in a row whose tool did not answer, and since when. One such look
    /// changes nothing; from the second on the platform's phones are of unknown state.
    failures: HashMap<LabPlatform, (u32, i64)>,
    /// Platforms whose tool has answered since the host started. Until then their phones are of
    /// unknown state.
    answered: HashSet<LabPlatform>,
    /// Per platform: when its tool last answered a check, once the cleanups that check asked for
    /// were recorded.
    watched: HashMap<LabPlatform, i64>,
    /// What each phone said of itself when it was last seen ready, by alias.
    seen: HashMap<String, Seen>,
    /// The leases this host granted, by alias. Any other hold in the file is left from a host
    /// that stopped.
    granted: HashMap<String, String>,
    /// Marker changes the state folder did not take, by alias.
    unwritten: HashMap<String, Change>,
    /// The holds of a stopped host could not be ended yet.
    recovering: bool,
}

/// What can change on a phone after its enrollment, such as with a system update.
struct Seen {
    os: String,
    abis: Vec<String>,
}

/// A change of a phone's marker when a hold ends or the phone goes away.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Change {
    /// The device sessions refused the hold: nothing ran on the phone, so the marker goes.
    Refused { lease: String },
    /// The hold ended: the marker becomes a cleanup.
    Ended { lease: String, reason: &'static str },
    /// The phone was away while nobody held it: anyone may have used it, so it is cleaned when
    /// it comes back.
    Away { reason: AbsentReason, since: i64 },
}

impl Change {
    fn lease(&self) -> Option<&str> {
        match self {
            Self::Refused { lease } | Self::Ended { lease, .. } => Some(lease),
            Self::Away { .. } => None,
        }
    }

    /// Makes the change in `file`. Returns whether there was anything to change.
    fn apply(&self, alias: &str, file: &mut LabFile) -> bool {
        if let Self::Away { reason, since } = self {
            if file.by_alias(alias).is_none() || file.holds.contains_key(alias) {
                return false;
            }
            let mut marker = Hold::new(Phase::Cleaning, "", *since);
            marker.reason = Some(reason.as_str().into());
            file.holds.insert(alias.to_owned(), marker);
            return true;
        }
        let Some(hold) = file
            .holds
            .get_mut(alias)
            .filter(|hold| hold.phase == Phase::Held && Some(hold.lease.as_str()) == self.lease())
        else {
            return false;
        };
        if let Self::Ended { reason, .. } = self {
            hold.phase = Phase::Cleaning;
            hold.reason = Some((*reason).into());
        } else {
            file.holds.remove(alias);
        }
        true
    }
}

impl Inner {
    fn unknown(&self, platform: LabPlatform) -> bool {
        !self.answered.contains(&platform)
            || self
                .failures
                .get(&platform)
                .is_some_and(|(count, _)| *count >= MISSES)
    }

    /// Whether the platform's phones were out of sight until `now`: longer than a few checks
    /// take, or since its tool stopped answering. The clock may have been set back.
    fn unseen(&self, platform: LabPlatform, now: i64) -> bool {
        self.failures
            .get(&platform)
            .is_some_and(|(count, _)| *count >= MISSES)
            || self
                .watched
                .get(&platform)
                .is_some_and(|last| (now - last).abs() > UNSEEN_LIMIT)
    }
}

type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
type Events = Arc<dyn Fn(&LabEvent) + Send + Sync>;

/// The enrolled phones of one host.
pub struct LabHost {
    store: LabStore,
    claims: Option<Claims>,
    probe: Arc<dyn PhoneProbe>,
    options: LabOptions,
    inner: Mutex<Inner>,
    gate: Option<Arc<dyn SessionsGate>>,
    events: Events,
    clock: Clock,
}

fn system_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

/// The delay before retry number `attempts` (counting from one).
pub fn retry_delay(attempts: u32) -> Duration {
    FIRST_RETRY * 2u32.saturating_pow(attempts.saturating_sub(1).min(10))
}

/// How long a released hold waits for the device sessions to let the phone go before the
/// periodic check takes the cleanup over.
const SETTLE_WAIT: Duration = Duration::from_secs(120);
const SETTLE_POLL: Duration = Duration::from_millis(250);

impl LabHost {
    pub fn new(store: LabStore, probe: Arc<dyn PhoneProbe>, options: LabOptions) -> Self {
        Self {
            store,
            claims: None,
            probe,
            options,
            inner: Mutex::default(),
            gate: None,
            events: Arc::new(|_| {}),
            clock: Arc::new(system_now),
        }
    }

    pub fn with_claims(mut self, claims: Option<Claims>) -> Self {
        self.claims = claims;
        self
    }

    pub fn with_gate(mut self, gate: Arc<dyn SessionsGate>) -> Self {
        self.gate = Some(gate);
        self
    }

    pub fn with_events(mut self, events: impl Fn(&LabEvent) + Send + Sync + 'static) -> Self {
        self.events = Arc::new(events);
        self
    }

    pub fn with_clock(mut self, clock: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        self.clock = Arc::new(clock);
        self
    }

    pub fn store(&self) -> &LabStore {
        &self.store
    }

    fn now(&self) -> i64 {
        (self.clock)()
    }

    fn emit(&self, event: LabEvent) {
        (self.events)(&event);
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// One cleanup at a time per phone; phones are cleaned side by side. Shared by every
    /// [`LabHost`] of this process: when the hub link starts again, a cleanup the earlier one
    /// began may still run.
    fn turn(&self, alias: &str) -> Arc<tokio::sync::Mutex<()>> {
        type Turns = Mutex<HashMap<(PathBuf, String), Arc<tokio::sync::Mutex<()>>>>;
        static TURNS: LazyLock<Turns> = LazyLock::new(Mutex::default);
        let dir =
            std::fs::canonicalize(self.store.dir()).unwrap_or_else(|_| self.store.dir().to_owned());
        let mut turns = TURNS.lock().unwrap_or_else(|p| p.into_inner());
        turns.entry((dir, alias.to_owned())).or_default().clone()
    }

    /// Writes `change` to the phone's marker. When the state folder does not take it, the change
    /// is kept and a later check writes it ([`write_unwritten`](Self::write_unwritten)). Returns
    /// whether the change was made or kept.
    fn record(&self, alias: &str, change: Change) -> bool {
        let written = self
            .store
            .update(|file| Ok::<_, std::io::Error>(change.apply(alias, file)));
        let mut inner = self.inner();
        let granted = change.lease().is_some_and(|lease| {
            inner
                .granted
                .get(alias)
                .is_some_and(|holder| holder == lease)
        });
        if granted {
            inner.granted.remove(alias);
        }
        match written {
            Ok(changed) => changed,
            // Never for a lease that does not hold the phone.
            Err(_) if granted || change.lease().is_none() => {
                inner.unwritten.insert(alias.to_owned(), change);
                true
            }
            Err(_) => false,
        }
    }

    /// Tries the marker changes again that the state folder did not take.
    fn write_unwritten(&self) {
        let (unwritten, recovering) = {
            let inner = self.inner();
            (inner.unwritten.clone(), inner.recovering)
        };
        if recovering {
            self.recover();
        }
        if unwritten.is_empty() {
            return;
        }
        let written = self.store.update(|file| {
            for (alias, change) in &unwritten {
                change.apply(alias, file);
            }
            Ok::<_, std::io::Error>(())
        });
        if written.is_ok() {
            self.inner()
                .unwritten
                .retain(|alias, change| unwritten.get(alias) != Some(change));
        }
    }

    /// The enrolled phone offered under `alias`.
    pub fn resolve(&self, alias: &str) -> Option<Phone> {
        self.store.read().ok()?.by_alias(alias).cloned()
    }

    /// Why `phone` cannot be used now, from what the probe sees; None when it is ready.
    fn condition(phone: &Phone, attached: &[Attached]) -> Option<AbsentReason> {
        let mut matching = attached.iter().filter(|seen| seen.id == phone.id);
        let Some(seen) = matching.next() else {
            return Some(AbsentReason::Unplugged);
        };
        if matching.next().is_some()
            || seen.virtual_device
            || seen.platform != phone.platform
            || seen
                .hardware
                .as_ref()
                .is_some_and(|hardware| *hardware != phone.hardware)
        {
            return Some(AbsentReason::DifferentPhone);
        }
        if seen.connection == Connection::Network && !phone.network {
            return Some(AbsentReason::Unplugged);
        }
        match seen.condition {
            // It does not say which phone it is.
            Condition::Ready if seen.hardware.is_none() => Some(AbsentReason::Unknown),
            Condition::Ready if !super::supported_os(seen.platform, &seen.os) => {
                Some(AbsentReason::UnsupportedOs)
            }
            Condition::Ready => None,
            Condition::Locked => Some(AbsentReason::Locked),
            Condition::Untrusted | Condition::DebuggingNotAllowed => Some(AbsentReason::Untrusted),
            Condition::DeveloperModeOff => Some(AbsentReason::DeveloperModeOff),
            Condition::Unknown => Some(AbsentReason::Unknown),
        }
    }

    /// One look at `phone` alone: the phone as seen when it is ready, else why not. Nothing
    /// else plugged into the Mac is asked anything.
    async fn look_at(&self, phone: &Phone) -> Result<Attached, Failure> {
        let only = [(phone.platform, phone.id.clone())];
        let sighting = self
            .probe
            .attached(Scope::Only(&only))
            .await
            .map_err(|_| Failure::Absent)?;
        if !sighting.answered(phone.platform) || Self::condition(phone, &sighting.phones).is_some()
        {
            return Err(Failure::Absent);
        }
        sighting
            .phones
            .into_iter()
            .find(|seen| seen.id == phone.id)
            .ok_or(Failure::Absent)
    }

    /// One check of the enrolled phones (and, with `--auto-enroll`, of every phone): counts the
    /// misses of each platform that answered, writes a cleanup marker for a phone that became
    /// absent or was out of sight, and reports changes. Returns what it saw and each alias'
    /// absence once confirmed.
    async fn observe(&self) -> Option<(Vec<Attached>, HashMap<String, AbsentReason>)> {
        let file = self.store.read().ok()?;
        if file.phones.is_empty() && !self.options.auto_enroll {
            // Nothing enrolled: nothing to ask, and no command for any phone.
            return Some((Vec::new(), HashMap::new()));
        }
        let enrolled: Vec<(LabPlatform, String)> = file
            .phones
            .iter()
            .map(|phone| (phone.platform, phone.id.clone()))
            .collect();
        let scope = if self.options.auto_enroll {
            Scope::All
        } else {
            Scope::Only(&enrolled)
        };
        let sighting = self.probe.attached(scope).await.unwrap_or_default();
        let now = self.now();
        let mut confirmed = HashMap::new();
        let mut newly_absent = Vec::new();
        let mut unseen = HashSet::new();
        {
            let mut inner = self.inner();
            for platform in [LabPlatform::Ios, LabPlatform::Android] {
                if inner.unseen(platform, now) {
                    unseen.insert(platform);
                }
                if sighting.answered(platform) {
                    inner.answered.insert(platform);
                    inner.failures.remove(&platform);
                } else if !scope.asks(platform) {
                    inner.failures.remove(&platform);
                    inner.watched.remove(&platform);
                } else {
                    let entry = inner.failures.entry(platform).or_insert((0, now));
                    entry.0 = entry.0.saturating_add(1);
                    if entry.0 >= MISSES {
                        unseen.insert(platform);
                    }
                }
            }
            inner
                .misses
                .retain(|alias, _| file.by_alias(alias).is_some());
            inner.seen.retain(|alias, _| file.by_alias(alias).is_some());
            for phone in &file.phones {
                // A platform whose tool did not answer says nothing about its phones.
                if !sighting.answered(phone.platform) {
                    continue;
                }
                match Self::condition(phone, &sighting.phones) {
                    None => {
                        if let Some(seen) = sighting.phones.iter().find(|seen| seen.id == phone.id)
                        {
                            let (os, abis) = (seen.os.clone(), seen.abis.clone());
                            inner.seen.insert(phone.alias.clone(), Seen { os, abis });
                        }
                        inner.misses.remove(&phone.alias);
                        if inner.absent.remove(&phone.alias) {
                            self.emit(LabEvent::Returned {
                                alias: phone.alias.clone(),
                            });
                        }
                    }
                    Some(reason) => {
                        let entry = inner
                            .misses
                            .entry(phone.alias.clone())
                            .or_insert((0, reason, now));
                        entry.0 = if reason.immediate() {
                            MISSES
                        } else {
                            entry.0.saturating_add(1)
                        };
                        entry.1 = reason;
                        if entry.0 >= MISSES {
                            confirmed.insert(phone.alias.clone(), reason);
                            if inner.absent.insert(phone.alias.clone()) {
                                newly_absent.push((phone.alias.clone(), reason));
                            }
                        }
                    }
                }
            }
        }
        for (alias, reason) in &newly_absent {
            self.emit(LabEvent::Absent {
                alias: alias.clone(),
                reason: reason.as_str(),
            });
        }
        // A phone that was absent or out of sight, and that nobody holds, is cleaned before it is
        // offered again: anyone may have used it meanwhile.
        for phone in &file.phones {
            let reason = match confirmed.get(&phone.alias) {
                Some(reason) => *reason,
                None if unseen.contains(&phone.platform) => AbsentReason::Unknown,
                None => continue,
            };
            if !file.holds.contains_key(&phone.alias) {
                self.record(&phone.alias, Change::Away { reason, since: now });
            }
        }
        // Only now: until then a claim that comes in between is refused.
        let mut inner = self.inner();
        for platform in &sighting.answered {
            inner.watched.insert(*platform, now);
        }
        drop(inner);
        Some((sighting.phones, confirmed))
    }

    /// The states as the last check left them, without checking again: what a host's periodic
    /// [`tick`](Self::tick) found. Until a platform's tool has answered once, its phones are of
    /// unknown state; after one look it did not answer they keep their state, after two they
    /// are of unknown state again. A held phone stays held, with the tags it had when the hold
    /// began, until the hold ends.
    pub fn snapshot(&self) -> Vec<Offered> {
        let Ok(file) = self.store.read() else {
            return Vec::new();
        };
        let inner = self.inner();
        file.phones
            .iter()
            .map(|phone| {
                let hold = file.holds.get(&phone.alias);
                // A hold that ended, or an absence, whose marker is still to be written.
                let ended = inner.unwritten.contains_key(&phone.alias);
                let missed = inner
                    .misses
                    .get(&phone.alias)
                    .filter(|(misses, _, _)| *misses >= MISSES)
                    .map(|(_, reason, _)| *reason);
                let state = match (hold, missed) {
                    (Some(hold), _) if hold.phase == Phase::Blocked => PhoneState::Blocked,
                    (Some(hold), _) if hold.phase == Phase::Held && !ended => PhoneState::Held,
                    _ if inner.unknown(phone.platform) => PhoneState::Absent(AbsentReason::Unknown),
                    (_, Some(reason)) => PhoneState::Absent(reason),
                    (Some(_), None) => PhoneState::Cleaning,
                    (None, None) if ended => PhoneState::Cleaning,
                    (None, None) => PhoneState::Ready,
                };
                let mut row = offered(phone, state, inner.seen.get(&phone.alias));
                if let Some(tags) = hold
                    .filter(|_| state == PhoneState::Held)
                    .and_then(|hold| hold.tags.clone())
                {
                    row.tags = tags;
                }
                row
            })
            .collect()
    }

    /// Starts a hold of the phone offered as `alias` for `lease`: checks that phone alone is
    /// here, ready and the same hardware, then writes the marker. Returns the phone. The
    /// caller then claims it in the host's device sessions, and takes the marker back with
    /// [`abort_hold`](Self::abort_hold) when they refuse.
    pub async fn begin_hold(&self, alias: &str, lease: &str) -> Result<Phone, &'static str> {
        const GONE: &str = "No such lab phone.";
        const BUSY: &str = "The lab phone is held, being cleaned or blocked.";
        const NOT_READY: &str = "The lab phone is not ready. Check it at the Mac.";
        if lease.is_empty() {
            return Err(GONE);
        }
        self.write_unwritten();
        if self.inner().unwritten.contains_key(alias) {
            return Err(BUSY);
        }
        let file = self.store.read().map_err(|_| NOT_READY)?;
        let phone = file.by_alias(alias).cloned().ok_or(GONE)?;
        if file.holds.contains_key(alias) {
            return Err(BUSY);
        }
        self.look_at(&phone).await.map_err(|_| NOT_READY)?;
        let now = self.now();
        // Here now, but out of sight before: the next check has it cleaned first.
        if self.inner().unseen(phone.platform, now) {
            return Err(NOT_READY);
        }
        self.store
            .update(|file| {
                // Checked again under the lock: unenrolled, re-enrolled or taken meanwhile.
                if file.by_alias(alias) != Some(&phone) {
                    return Err(GONE.into());
                }
                if file.holds.contains_key(alias) {
                    return Err(BUSY.into());
                }
                let mut marker = Hold::new(Phase::Held, lease, now);
                marker.tags = Some(phone.tags.clone());
                file.holds.insert(alias.to_owned(), marker);
                Ok(())
            })
            .map_err(|error: HoldError| error.0)?;
        self.inner()
            .granted
            .insert(alias.to_owned(), lease.to_owned());
        self.emit(LabEvent::HoldStarted {
            alias: alias.to_owned(),
        });
        Ok(phone)
    }

    /// Takes back the marker of a hold that was never granted (the device sessions refused it):
    /// nothing ran on the phone, so nothing needs cleaning.
    pub fn abort_hold(&self, alias: &str, lease: &str) {
        let lease = lease.to_owned();
        if self.record(alias, Change::Refused { lease }) {
            self.emit(LabEvent::HoldEnded {
                alias: alias.to_owned(),
                reason: "refused",
            });
        }
    }

    /// Whether `lease` holds the enrolled phone the tools call `device_id` now.
    pub fn holds(&self, device_id: &str, lease: &str) -> bool {
        let Ok(file) = self.store.read() else {
            return false;
        };
        let Some(phone) = file.phone(device_id) else {
            return false;
        };
        if self.inner().unwritten.contains_key(&phone.alias) {
            return false;
        }
        !lease.is_empty()
            && file
                .holds
                .get(&phone.alias)
                .is_some_and(|hold| hold.phase == Phase::Held && hold.lease == lease)
    }

    /// Whether `lease` may uninstall `app` from its phone: not an app the phone keeps, and not
    /// Tether's own test runner.
    pub fn uninstalling(&self, device_id: &str, lease: &str, app: &str) -> Result<(), AppRefusal> {
        if !self.holds(device_id, lease) {
            return Err(AppRefusal::Ended);
        }
        if !crate::tools::call::exact_app_id(app) {
            return Err(AppRefusal::InvalidId);
        }
        let file = self.store.read()?;
        let phone = file.phone(device_id).ok_or(AppRefusal::Ended)?;
        let runner = super::runner_id(self.store.dir());
        if super::is_tether_runner(phone.platform, app, &runner)
            || phone.apps.iter().any(|kept| {
                kept == app
                    || (phone.platform == LabPlatform::Ios && kept.eq_ignore_ascii_case(app))
            })
        {
            return Err(AppRefusal::Kept);
        }
        Ok(())
    }

    /// Records that `lease` installs `app` on its phone. Refused as an uninstall of it is.
    pub fn installing(&self, device_id: &str, lease: &str, app: &str) -> Result<(), AppRefusal> {
        self.uninstalling(device_id, lease, app)?;
        let unwritten = self.inner().unwritten.clone();
        self.store.update(|file| {
            let phone = file.phone(device_id).cloned().ok_or(AppRefusal::Ended)?;
            let hold = file
                .holds
                .get_mut(&phone.alias)
                .filter(|hold| hold.phase == Phase::Held && hold.lease == lease)
                .filter(|_| !unwritten.contains_key(&phone.alias))
                .ok_or(AppRefusal::Ended)?;
            if !hold.installed.iter().any(|known| known == app)
                && hold.installed.len() < super::store::MAX_APPS
            {
                hold.installed.push(app.to_owned());
            }
            Ok(())
        })
    }

    /// Ends the hold of `lease`: the marker becomes a cleanup, which runs on its own
    /// ([`clean_after_release`](Self::clean_after_release) or the periodic check), so that this
    /// returns at once. Returns whether this lease held the phone.
    pub fn end_hold(&self, alias: &str, lease: &str) -> bool {
        let (lease, reason) = (lease.to_owned(), "released");
        let ended = self.record(alias, Change::Ended { lease, reason });
        if ended {
            self.emit(LabEvent::HoldEnded {
                alias: alias.to_owned(),
                reason,
            });
        }
        ended
    }

    /// The cleanup after a released hold: waits until the device sessions let the phone go and no
    /// operation of the hold may still change it ([`SessionsGate`]), then cleans it. A wait that
    /// runs out leaves the cleanup to the periodic check.
    pub async fn clean_after_release(&self, alias: &str) {
        let Some(phone) = self.resolve(alias) else {
            return;
        };
        let deadline = tokio::time::Instant::now() + SETTLE_WAIT;
        while !self.settled(&phone).await {
            if tokio::time::Instant::now() >= deadline {
                return;
            }
            tokio::time::sleep(SETTLE_POLL).await;
        }
        self.clean(alias).await;
    }

    async fn settled(&self, phone: &Phone) -> bool {
        let Some(gate) = &self.gate else {
            return true;
        };
        !self.unfinished(phone) && gate.settled(&phone.id).await
    }

    /// Whether an operation of an earlier hold may still change `phone`, so that its cleanup has to
    /// wait. Its marker says since when; after [`OPERATION_LIMIT`] the phone is blocked until the
    /// operator enrolls it again.
    fn unfinished(&self, phone: &Phone) -> bool {
        let may = self.operation_left(phone);
        let alias = &phone.alias;
        let noted = self.store.read().is_ok_and(|file| {
            file.holds
                .get(alias)
                .is_some_and(|marker| marker.waiting_since.is_some())
        });
        if !may && !noted {
            return false;
        }
        let now = self.now();
        let stopped = self.store.update(|file| {
            let Some(marker) = file
                .holds
                .get_mut(alias)
                .filter(|marker| marker.phase == Phase::Cleaning)
            else {
                return Ok::<_, std::io::Error>(None);
            };
            // The clock may have been set back.
            let since = marker
                .waiting_since
                .filter(|since| *since <= now)
                .unwrap_or(now);
            marker.waiting_since = may.then_some(since);
            if !may || now - since < OPERATION_LIMIT.as_secs() as i64 {
                return Ok(None);
            }
            marker.waiting_since = None;
            marker.phase = Phase::Blocked;
            marker.next_try = i64::MAX;
            marker.reason = Some(OPERATION_UNFINISHED.into());
            Ok(Some(marker.attempts))
        });
        // A note the state folder does not take is made by a later check. The phone waits anyway.
        if let Ok(Some(attempts)) = stopped {
            self.emit(LabEvent::CleanupFailed {
                alias: alias.clone(),
                reason: OPERATION_UNFINISHED,
                attempts,
                stopped: true,
            });
        }
        may
    }

    fn operation_left(&self, phone: &Phone) -> bool {
        self.gate
            .as_ref()
            .is_some_and(|gate| gate.may_still_change(phone))
    }

    /// Goes through the phones whose cleanup waits for an operation, those that are absent too, and
    /// closes a phone that has no marker while an operation may still change it: it was enrolled
    /// again meanwhile.
    fn check_operations(&self) {
        let Ok(file) = self.store.read() else {
            return;
        };
        for phone in &file.phones {
            match file.holds.get(&phone.alias) {
                Some(marker) if marker.waiting_since.is_some() => {
                    self.unfinished(phone);
                }
                None if self.operation_left(phone) => {
                    let (reason, since) = (AbsentReason::Unknown, self.now());
                    self.record(&phone.alias, Change::Away { reason, since });
                }
                _ => {}
            }
        }
    }

    /// At start, with the lab lock held: every hold in the file that this host did not grant
    /// belongs to a host that stopped, so each becomes a cleanup, and a cleanup marked running
    /// is not running any more. A phone without a marker gets a cleanup too: nobody watched it
    /// while no host ran. The first check then cleans the phones due. Nothing is offered as
    /// ready before this ran; when the file cannot be written, each check tries again.
    pub fn recover(&self) {
        let granted = self.inner().granted.clone();
        let now = self.now();
        let ended = self.store.update(|file| {
            let mut ended = Vec::new();
            for (alias, hold) in &mut file.holds {
                if hold.phase == Phase::Held && granted.get(alias) != Some(&hold.lease) {
                    hold.phase = Phase::Cleaning;
                    hold.reason = Some("host_restarted".into());
                    ended.push(alias.clone());
                }
                // A cleanup of this process that still runs keeps its turn.
                if hold.running && self.turn(alias).try_lock().is_ok() {
                    hold.running = false;
                }
            }
            for phone in &file.phones {
                file.holds.entry(phone.alias.clone()).or_insert_with(|| {
                    let mut marker = Hold::new(Phase::Cleaning, "", now);
                    marker.reason = Some("host_restarted".into());
                    marker
                });
            }
            Ok::<_, std::io::Error>(ended)
        });
        self.inner().recovering = ended.is_err();
        for alias in ended.unwrap_or_default() {
            self.emit(LabEvent::HoldEnded {
                alias,
                reason: "host_restarted",
            });
        }
    }

    /// One [`check`](Self::check) and the cleanups it found due, one after another.
    pub async fn tick(&self) {
        for alias in self.check().await {
            self.clean_due(&alias).await;
        }
    }

    /// The periodic work, without the cleanups: checks the enrolled phones, ends holds on phones
    /// absent or of unknown state for a minute, and enrolls new phones with `--auto-enroll`.
    /// Returns the phones whose cleanup is due. A cleanup can take minutes, so a host runs each
    /// one on its own ([`clean_due`](Self::clean_due)) and goes on checking.
    pub async fn check(&self) -> Vec<String> {
        self.write_unwritten();
        let Some((attached, absent)) = self.observe().await else {
            return Vec::new();
        };
        let Ok(file) = self.store.read() else {
            return Vec::new();
        };
        let now = self.now();
        let limit = ABSENT_LIMIT.as_secs() as i64;
        let overdue: Vec<(String, String, AbsentReason)> = {
            let inner = self.inner();
            file.holds
                .iter()
                .filter(|(_, hold)| hold.phase == Phase::Held)
                .filter_map(|(alias, hold)| {
                    let phone = file.by_alias(alias)?;
                    let (reason, since) = if let Some(reason) = absent.get(alias) {
                        (*reason, inner.misses.get(alias)?.2)
                    } else {
                        // The tool has not answered for a while: the phone's state is unknown.
                        let (count, since) = inner.failures.get(&phone.platform)?;
                        (*count >= MISSES).then_some((AbsentReason::Unknown, *since))?
                    };
                    (reason.immediate() || now - since >= limit)
                        .then(|| (alias.clone(), hold.lease.clone(), reason))
                })
                .collect()
        };
        for (alias, lease, reason) in overdue {
            let reason = reason.as_str();
            if self.record(&alias, Change::Ended { lease, reason }) {
                self.emit(LabEvent::HoldEnded { alias, reason });
            }
        }
        if self.options.auto_enroll {
            self.auto_enroll(&attached).await;
        }
        self.check_operations();
        let Ok(file) = self.store.read() else {
            return Vec::new();
        };
        let inner = self.inner();
        file.holds
            .iter()
            .filter(|(alias, hold)| {
                let reachable = !absent.contains_key(*alias)
                    && file
                        .by_alias(alias)
                        .is_some_and(|phone| !inner.unknown(phone.platform));
                reachable
                    && match hold.phase {
                        Phase::Held => false,
                        Phase::Cleaning => true,
                        Phase::Blocked => hold.next_try <= now,
                    }
            })
            .map(|(alias, _)| alias.clone())
            .collect()
    }

    /// A cleanup [`check`](Self::check) found due, unless the device sessions still use the phone or
    /// an operation may still change it; a later check then finds it again.
    pub async fn clean_due(&self, alias: &str) {
        let Some(phone) = self.resolve(alias) else {
            return;
        };
        if self.settled(&phone).await {
            self.clean(alias).await;
        }
    }

    async fn auto_enroll(&self, attached: &[Attached]) {
        let Ok(file) = self.store.read() else { return };
        for phone in enroll::automatic_candidates(&file, attached) {
            let request = enroll::Request {
                id: &phone.id,
                tags: None,
                allow_network: false,
                automatic: true,
                keep_new_apps: None,
            };
            let checked =
                enroll::check(&self.store, self.claims.as_ref(), &*self.probe, &request).await;
            if let Ok(checked) = checked
                && let Ok(enrolled) = enroll::enroll(
                    &self.store,
                    self.claims.as_ref(),
                    &*self.probe,
                    &request,
                    &checked,
                    self.now(),
                )
                .await
            {
                self.emit(LabEvent::AutoEnrolled {
                    alias: enrolled.phone.alias,
                });
            }
        }
    }

    /// Cleans the phone `alias` if its marker asks for it and no cleanup of it runs already. The
    /// marker is removed only after the phone was checked, cleaned and listed again.
    async fn clean(&self, alias: &str) {
        let turn = self.turn(alias);
        let Ok(_turn) = turn.try_lock() else { return };
        let Ok(file) = self.store.read() else { return };
        let (Some(phone), Some(hold)) = (
            file.by_alias(alias).cloned(),
            file.holds.get(alias).cloned(),
        ) else {
            return;
        };
        if hold.phase == Phase::Held || (hold.phase == Phase::Blocked && hold.next_try > self.now())
        {
            return;
        }
        let marked = self
            .store
            .update(|file| {
                let same = file
                    .holds
                    .get_mut(alias)
                    .filter(|now| now.phase != Phase::Held && now.since == hold.since);
                Ok::<_, std::io::Error>(same.map(|marker| marker.running = true).is_some())
            })
            .unwrap_or(false);
        if !marked {
            return;
        }
        let outcome = self.cleanup(&phone, &hold).await;
        let now = self.now();
        let cleared = self
            .store
            .update(|file| {
                // Only the marker this cleanup ran for.
                let Some(marker) = file
                    .holds
                    .get_mut(alias)
                    .filter(|now| now.phase != Phase::Held && now.since == hold.since)
                else {
                    return Ok::<_, std::io::Error>(false);
                };
                marker.running = false;
                match &outcome {
                    Ok(_) => {
                        file.holds.remove(alias);
                        return Ok(true);
                    }
                    // Not here or not ready: the phone stays in cleanup, without counting an
                    // attempt.
                    Err(Failure::Absent) => {}
                    Err(Failure::Failed(reason)) => {
                        let attempts = hold.attempts.saturating_add(1);
                        marker.phase = Phase::Blocked;
                        marker.attempts = attempts;
                        marker.next_try = if attempts >= MAX_ATTEMPTS {
                            i64::MAX
                        } else {
                            now + retry_delay(attempts).as_secs() as i64
                        };
                        marker.reason = Some((*reason).into());
                    }
                }
                Ok(false)
            })
            .unwrap_or(false);
        match outcome {
            Ok((removed, missing)) if cleared => self.emit(LabEvent::Cleaned {
                alias: alias.to_owned(),
                removed,
                missing,
            }),
            Err(Failure::Failed(reason)) => {
                let attempts = hold.attempts.saturating_add(1);
                self.emit(LabEvent::CleanupFailed {
                    alias: alias.to_owned(),
                    reason,
                    attempts,
                    stopped: attempts >= MAX_ATTEMPTS,
                });
            }
            _ => {}
        }
    }

    async fn cleanup(&self, phone: &Phone, hold: &Hold) -> Result<(usize, usize), Failure> {
        let seen = self.look_at(phone).await?;
        let kept = phone.platform.app_keys(&phone.apps);
        let installed = phone.platform.app_keys(&hold.installed);
        // Tether's own test runner always stays: `tether control on` put it there.
        let runner = super::runner_id(self.store.dir());
        let remove = |app: &str| {
            !super::is_tether_runner(phone.platform, app, &runner)
                && (!kept.contains(app) || installed.contains(app))
        };
        let before = self
            .probe
            .apps(&seen)
            .await
            .map_err(|_| Failure::Failed("apps_unreadable"))?;
        let mut removed = HashSet::new();
        for app in &before {
            let key = phone.platform.app_key(app);
            if !remove(&key) || !removed.insert(key) {
                continue;
            }
            // This phone alone is checked again before each change: it may have been swapped.
            // So is its marker: without it the phone is not this lab's to clean any more.
            let seen = self.look_at(phone).await?;
            if phone.platform == LabPlatform::Android
                && self
                    .probe
                    .other_users(&seen)
                    .await
                    .map_err(|_| Failure::Failed("apps_unreadable"))?
            {
                return Err(Failure::Failed("other_users"));
            }
            if !self.still_cleaning(phone, hold) {
                return Err(Failure::Absent);
            }
            self.probe
                .uninstall(&seen, app)
                .await
                .map_err(|_| Failure::Failed("uninstall_failed"))?;
        }
        // The list that proves the cleanup must come from this phone too.
        let seen = self.look_at(phone).await?;
        let after = self
            .probe
            .apps(&seen)
            .await
            .map_err(|_| Failure::Failed("apps_unreadable"))?;
        let left = phone.platform.app_keys(&after);
        if left
            .iter()
            .any(|app| remove(app) && (!kept.contains(app) || removed.contains(app)))
        {
            return Err(Failure::Failed("apps_remain"));
        }
        let marks = self
            .probe
            .marks(&seen)
            .await
            .map_err(|_| Failure::Failed("apps_unreadable"))?;
        // A swap during the final inventory could make a different phone look clean.
        self.look_at(phone).await?;
        if marks.other_users {
            return Err(Failure::Failed("other_users"));
        }
        if marks.wireless_debugging && !phone.wireless_debugging {
            return Err(Failure::Failed("wireless_debugging_on"));
        }
        let replaced = |(app, at): (&String, &i64)| {
            left.contains(app.as_str()) && marks.installed_at.get(app) != Some(at)
        };
        if phone.installed_at.iter().any(replaced) {
            return Err(Failure::Failed("kept_app_replaced"));
        }
        let missing = kept.difference(&left).count();
        Ok((removed.len(), missing))
    }

    fn still_cleaning(&self, phone: &Phone, hold: &Hold) -> bool {
        self.store.read().is_ok_and(|file| {
            file.phone(&phone.id)
                .is_some_and(|now| now.hardware == phone.hardware)
                && file
                    .holds
                    .get(&phone.alias)
                    .is_some_and(|now| now.phase != Phase::Held && now.since == hold.since)
        })
    }
}

enum Failure {
    Absent,
    Failed(&'static str),
}

struct HoldError(&'static str);

impl From<&'static str> for HoldError {
    fn from(message: &'static str) -> Self {
        Self(message)
    }
}

impl From<std::io::Error> for HoldError {
    fn from(_: std::io::Error) -> Self {
        Self("Tether could not record the hold. Check the state folder at the Mac.")
    }
}

fn offered(phone: &Phone, state: PhoneState, seen: Option<&Seen>) -> Offered {
    Offered {
        alias: phone.alias.clone(),
        platform: phone.platform,
        model: phone.model.clone(),
        os: seen
            .map(|seen| &seen.os)
            .filter(|os| !os.is_empty())
            .unwrap_or(&phone.os)
            .clone(),
        abis: seen.map(|seen| seen.abis.clone()).unwrap_or_default(),
        form: phone.form,
        tags: phone.tags.clone(),
        state,
    }
}

/// One lease's view of [`LabHost`], for a pinned session.
pub struct LeaseHold {
    pub host: Arc<LabHost>,
    pub lease: String,
}

#[async_trait]
impl HeldPhones for LeaseHold {
    async fn holds(&self, device_id: &str) -> bool {
        self.host.holds(device_id, &self.lease)
    }

    async fn installing(&self, device_id: &str, app: &str) -> Result<(), AppRefusal> {
        self.host.installing(device_id, &self.lease, app)
    }

    async fn uninstalling(&self, device_id: &str, app: &str) -> Result<(), AppRefusal> {
        self.host.uninstalling(device_id, &self.lease, app)
    }
}

/// A probe that answers from a list the test changes, and records every change it is asked
/// to make. Never touches a real phone.
#[cfg(any(test, feature = "testing"))]
pub mod fake {
    use super::*;

    use super::super::{Marks, Sighting};

    /// Runs while the probe lists apps, as something that happens meanwhile.
    pub type During = Box<dyn FnOnce() + Send>;

    #[derive(Default)]
    pub struct State {
        pub attached: Vec<Attached>,
        /// Apps per phone ID.
        pub apps: HashMap<String, Vec<String>>,
        /// Android: what else the phones say, by ID. An app without a time here was first
        /// installed at 1.
        pub marks: HashMap<String, Marks>,
        /// Phones whose apps cannot all be read.
        pub unreadable: HashSet<String>,
        /// Runs once, during the next listing of apps.
        pub during_apps: Option<During>,
        /// Uninstalls asked for, per phone ID.
        pub uninstalled: Vec<(String, String)>,
        /// Uninstalls of these apps fail.
        pub failing: HashSet<String>,
        /// Uninstalls of these apps "succeed" but leave the app.
        pub stubborn: HashSet<String>,
        /// Uninstalls of these apps wait until the test lets them go on.
        pub slow: HashMap<String, Arc<tokio::sync::Notify>>,
        /// The probe itself fails (neither tool runs).
        pub broken: bool,
        /// Only this platform's tool fails.
        pub broken_platform: Option<LabPlatform>,
        /// The phone IDs each look asked about: None for every phone.
        pub looks: Vec<Option<Vec<String>>>,
        /// Every phone ID a command was run for (lock state, properties, apps, uninstall).
        pub asked: Vec<String>,
    }

    #[derive(Default)]
    pub struct FakeProbe(pub Mutex<State>);

    impl FakeProbe {
        pub fn with(phones: Vec<Attached>) -> Arc<Self> {
            Arc::new(Self(Mutex::new(State {
                attached: phones,
                ..State::default()
            })))
        }

        pub fn state(&self) -> std::sync::MutexGuard<'_, State> {
            self.0.lock().unwrap()
        }
    }

    #[async_trait]
    impl PhoneProbe for FakeProbe {
        async fn attached(&self, scope: Scope<'_>) -> Result<Sighting, String> {
            let mut state = self.state();
            state.looks.push(match scope {
                Scope::All => None,
                Scope::Id(id) => Some(vec![id.to_owned()]),
                Scope::Only(phones) => Some(phones.iter().map(|(_, id)| id.clone()).collect()),
            });
            if state.broken {
                return Err("tool_failed".into());
            }
            let answered: Vec<LabPlatform> = [LabPlatform::Ios, LabPlatform::Android]
                .into_iter()
                .filter(|platform| {
                    scope.asks(*platform) && state.broken_platform != Some(*platform)
                })
                .collect();
            let phones: Vec<Attached> = state
                .attached
                .iter()
                .filter(|phone| {
                    answered.contains(&phone.platform)
                        && scope.includes_phone(phone.platform, &phone.id)
                })
                .cloned()
                .collect();
            let asked: Vec<String> = phones.iter().map(|phone| phone.id.clone()).collect();
            state.asked.extend(asked);
            Ok(Sighting { phones, answered })
        }

        async fn apps(&self, phone: &Attached) -> Result<Vec<String>, String> {
            let during = self.state().during_apps.take();
            if let Some(during) = during {
                during();
            }
            let state = self.state();
            if state.broken || state.unreadable.contains(&phone.id) {
                return Err("tool_failed".into());
            }
            Ok(state.apps.get(&phone.id).cloned().unwrap_or_default())
        }

        async fn marks(&self, phone: &Attached) -> Result<Marks, String> {
            let state = self.state();
            if state.broken {
                return Err("tool_failed".into());
            }
            let mut marks = state.marks.get(&phone.id).cloned().unwrap_or_default();
            if phone.platform == LabPlatform::Android {
                for app in state.apps.get(&phone.id).into_iter().flatten() {
                    marks.installed_at.entry(app.clone()).or_insert(1);
                }
            }
            Ok(marks)
        }

        async fn uninstall(&self, phone: &Attached, app: &str) -> Result<(), String> {
            let slow = {
                let mut state = self.state();
                state.asked.push(phone.id.clone());
                state.uninstalled.push((phone.id.clone(), app.to_owned()));
                state.slow.get(app).cloned()
            };
            if let Some(slow) = slow {
                slow.notified().await;
            }
            let state = &mut *self.state();
            if state.failing.contains(app) {
                return Err("tool_failed".into());
            }
            if !state.stubborn.contains(app)
                && let Some(apps) = state.apps.get_mut(&phone.id)
            {
                apps.retain(|known| known != app);
            }
            Ok(())
        }
    }

    /// A ready iPhone by cable.
    pub fn iphone(id: &str, hardware: &str) -> Attached {
        Attached {
            id: id.into(),
            platform: LabPlatform::Ios,
            hardware: Some(hardware.into()),
            address: None,
            connection: Connection::Usb,
            model: "iPhone 18".into(),
            os: "27.2".into(),
            abis: Vec::new(),
            form: Form::Phone,
            condition: Condition::Ready,
            virtual_device: false,
        }
    }

    /// A ready Android phone by cable.
    pub fn android(serial: &str) -> Attached {
        Attached {
            id: serial.into(),
            platform: LabPlatform::Android,
            hardware: Some(serial.into()),
            address: None,
            connection: Connection::Usb,
            model: "Example Test Phone".into(),
            os: "15".into(),
            abis: vec!["arm64-v8a".into()],
            form: Form::Phone,
            condition: Condition::Ready,
            virtual_device: false,
        }
    }
}

#[cfg(test)]
#[path = "hold_tests.rs"]
mod tests;

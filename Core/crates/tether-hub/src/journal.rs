//! Recent operational events for the owner of this running hub. Keep only
//! typed events. Never buffer stderr, which may contain peer-supplied values,
//! paths, member or computer names. Each hub gets its own bounded journal.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tether_hub_link::mac::MAX_TAGS;

use crate::status::{self, AskError};

const LIMIT: usize = 512;
/// The most events waiting for the database writer. More are counted and reported as one
/// `events.dropped` event.
pub(crate) const QUEUE_LIMIT: usize = 4096;
/// How long the same event (the same name and details) is collapsed into one row.
pub(crate) const COLLAPSE_SECONDS: i64 = 60;
/// The most distinct events collapsed at once.
const COLLAPSE_KEYS: usize = 1024;
/// The same for what an administrator token reads. A script that asks every few seconds would
/// otherwise push everything else out of the history.
const READ_COLLAPSE_SECONDS: i64 = 3600;
/// The most reads collapsed for that long at once, so that they leave room for other events.
/// Further ones are collapsed for [`COLLAPSE_SECONDS`].
const READ_COLLAPSE_KEYS: usize = 256;
/// The most events of one Mac, and of the hub itself, that wait for the alerts.
const ALERT_SHARE: usize = 256;
/// How many ids of events that waited in a file are remembered, to leave out a repeat.
pub(crate) const ORIGIN_LIMIT: usize = 4096;
const INVALID: &str = "Invalid response from the hub log socket.";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
pub(crate) enum Event {
    #[serde(rename = "hub.started")]
    Started,
    #[serde(rename = "hub.web-unavailable")]
    NoPage,
    #[serde(rename = "worker.connected")]
    Connected,
    #[serde(rename = "worker.disconnected")]
    Disconnected,
    /// A Mac came back with other tags on some devices; `number` says on how many.
    #[serde(rename = "worker.tags-changed")]
    TagsChanged,
    /// A Mac nobody saw for as long as `host-retention` allows left the list; `number` is for
    /// how many days it was away.
    #[serde(rename = "host.retired")]
    HostRetired,
    #[serde(rename = "worker.drain-started")]
    Draining,
    #[serde(rename = "worker.drain-ended")]
    Resumed,
    #[serde(rename = "request.dispatched")]
    Dispatched,
    #[serde(rename = "worker.slot-returned")]
    Returned,
    #[serde(rename = "config.reloaded")]
    Reloaded,
    #[serde(rename = "config.failed")]
    ReloadFailed,
    #[serde(rename = "history.failed")]
    HistoryFailed,
    #[serde(rename = "history.recovered")]
    HistoryRecovered,
    #[serde(rename = "request.invalid-host")]
    Host,
    #[serde(rename = "request.invalid-origin")]
    Origin,
    #[serde(rename = "request.missing-upgrade")]
    Upgrade,
    #[serde(rename = "request.failed")]
    ServerError,
    #[serde(rename = "sessions.unsaved")]
    Sessions,
    #[serde(rename = "sessions.saved")]
    SessionsSaved,
    #[serde(rename = "tunnel.connected")]
    TunnelConnected,
    #[serde(rename = "tunnel.lost")]
    TunnelLost,
    #[serde(rename = "hub.stopping")]
    Stopping,
    #[serde(rename = "worker.refused")]
    Refused,
    #[serde(rename = "worker.removed")]
    Removed,
    #[serde(rename = "booking.requested")]
    BookingRequested,
    #[serde(rename = "booking.queued")]
    BookingQueued,
    #[serde(rename = "booking.granted")]
    BookingGranted,
    #[serde(rename = "booking.renewed")]
    BookingRenewed,
    #[serde(rename = "booking.handed-over")]
    BookingHandedOver,
    #[serde(rename = "booking.released")]
    BookingReleased,
    #[serde(rename = "booking.expired")]
    BookingExpired,
    #[serde(rename = "booking.declined")]
    BookingDeclined,
    #[serde(rename = "booking.rejected")]
    BookingRejected,
    /// The admission program gave no decision; the reason says why.
    #[serde(rename = "admission.failed")]
    AdmissionFailed,
    #[serde(rename = "events.dropped")]
    Dropped,
    #[serde(rename = "events.failed")]
    EventsFailed,
    #[serde(rename = "events.recovered")]
    EventsRecovered,
    #[serde(rename = "alert.failed")]
    AlertFailed,
    // Reported by a Mac (see `tether_hub_link::protocol::HostEventKind`).
    #[serde(rename = "device.provisioned")]
    DeviceProvisioned,
    #[serde(rename = "device.ready")]
    DeviceReady,
    #[serde(rename = "warm-pool.replenishing")]
    Replenishing,
    #[serde(rename = "device.deleted")]
    DeviceDeleted,
    #[serde(rename = "device.quarantined")]
    DeviceQuarantined,
    #[serde(rename = "device.crash-detected")]
    DeviceCrashed,
    #[serde(rename = "memory.pressure-changed")]
    MemoryPressure,
    #[serde(rename = "device.absence-detected")]
    DeviceAbsent,
    #[serde(rename = "disk.pressure-detected")]
    DiskPressure,
    #[serde(rename = "simulator.problem-detected")]
    SimulatorProblem,
    #[serde(rename = "simulator.service-restarted")]
    SimulatorServiceRestarted,
    #[serde(rename = "simulator.recovered")]
    SimulatorRecovered,
    // An administrator's request, then what each Mac reports.
    #[serde(rename = "component.requested")]
    ComponentRequested,
    #[serde(rename = "component.install-started")]
    ComponentStarted,
    #[serde(rename = "component.installed")]
    ComponentInstalled,
    #[serde(rename = "component.install-failed")]
    ComponentFailed,
    #[serde(rename = "component.removed")]
    ComponentRemoved,
    // An administrator's request, then what each Mac reports about its own Tether.
    #[serde(rename = "update.requested")]
    UpdateRequested,
    #[serde(rename = "update.started")]
    UpdateStarted,
    #[serde(rename = "update.finished")]
    UpdateFinished,
    #[serde(rename = "update.failed")]
    UpdateFailed,
    #[serde(rename = "device.boot_stalled")]
    BootStalled,
    #[serde(rename = "device.recovered")]
    DeviceRecovered,
    #[serde(rename = "device.recovery_failed")]
    RecoveryFailed,
    #[serde(rename = "device.purged")]
    DevicePurged,
    #[serde(rename = "device.purge_failed")]
    PurgeFailed,
    #[serde(rename = "driver.started")]
    DriverStarted,
    #[serde(rename = "device.idle_cpu")]
    IdleCpu,
    // What the hub sees in a Mac's list of devices.
    #[serde(rename = "capacity.empty")]
    CapacityEmpty,
    #[serde(rename = "capacity.back")]
    CapacityBack,
    /// The limits of a Mac, or how many of its devices are reserved or warm, changed
    /// (`counts`: the figures as they are now).
    #[serde(rename = "capacity.changed")]
    CapacityChanged,
    /// A Mac can run a platform (`reason`) again, or no longer.
    #[serde(rename = "platform.available")]
    PlatformAvailable,
    #[serde(rename = "platform.unavailable")]
    PlatformUnavailable,
    /// How many requests wait for a Mac changed (`counts`: how many, and the longest wait).
    #[serde(rename = "queue.changed")]
    QueueChanged,
    #[serde(rename = "baseline.saved")]
    BaselineSaved,
    #[serde(rename = "baseline.removed")]
    BaselineRemoved,
    #[serde(rename = "baseline.stale")]
    BaselineStale,
    /// How a holder's request to save its device ended; `reason` is `saved` or why not.
    #[serde(rename = "baseline.save_ended")]
    BaselineSaveEnded,
    #[serde(rename = "seed.settle_started")]
    SettleStarted,
    #[serde(rename = "seed.settle_ended")]
    SettleEnded,
    // A Mac's own word about a device; `device.absence-detected` above is also one of these.
    #[serde(rename = "device.stopped")]
    DeviceStopped,
    #[serde(rename = "device.added")]
    DeviceAdded,
    #[serde(rename = "device.removed")]
    DeviceRemoved,
    #[serde(rename = "device.tier")]
    DeviceTier,
    #[serde(rename = "cleanup.retried")]
    CleanupRetried,
    #[serde(rename = "cleanup.recovered")]
    CleanupRecovered,
    #[serde(rename = "cleanup.abandoned")]
    CleanupAbandoned,
    /// A lab phone was cleaned (`counts`: how many apps were removed and are missing).
    #[serde(rename = "lab-phone.cleaned")]
    PhoneCleaned,
    #[serde(rename = "cleanup.stalled")]
    CleanupStalled,
    #[serde(rename = "device.creation_stalled")]
    CreationStalled,
    /// A Mac does not use something of its own that it cannot trust (`reason`), and that is over.
    #[serde(rename = "host.refused")]
    HostRefused,
    #[serde(rename = "host.refusal_ended")]
    HostRefusalEnded,
    /// Names the settings (`keys`) whose values a Mac's owner changed.
    #[serde(rename = "settings.changed")]
    SettingsChanged,
    // What the supervisor of a worker pool found. It has no link of its own: a worker of the pool
    // brings these, so the Mac named is that worker's, and `pool` and `slot` say where it was.
    #[serde(rename = "worker.reconciled")]
    Reconciled,
    #[serde(rename = "cleanup.finished")]
    CleanupFinished,
    #[serde(rename = "warm-pool.target_missed")]
    TargetMissed,
    #[serde(rename = "warm-pool.target_met")]
    TargetMet,
    #[serde(rename = "device.foreign")]
    DeviceForeign,
    #[serde(rename = "device.foreign_state")]
    DeviceForeignState,
    #[serde(rename = "device.foreign_ended")]
    DeviceForeignEnded,
    // What an administrator did without the fleet page (see `crate::administration`). `actor` is
    // the person or the administrator token; the hub's own user has none.
    #[serde(rename = "admin.token-used")]
    AdminTokenUsed,
    #[serde(rename = "admin.hold-released")]
    AdminHoldReleased,
    #[serde(rename = "admin.token-created")]
    AdminTokenCreated,
    #[serde(rename = "admin.token-revoked")]
    AdminTokenRevoked,
    /// Gave a device tags or took them off; `number` is how many it has from the hub now.
    #[serde(rename = "admin.device-tagged")]
    AdminDeviceTagged,
    /// Changed on the fleet page what only the hub's own computer could change before. `reason`
    /// says what it was about and `keys` which entries, never their values.
    #[serde(rename = "admin.changed")]
    AdminChanged,
    /// A person's account has another address. `label` is the person, and no address is kept.
    #[serde(rename = "account.email-changed")]
    AccountEmailChanged,
    /// A member signed in a command line. `label` is its token.
    #[serde(rename = "account.cli-login")]
    AccountCliLogin,
    #[serde(rename = "worker.events-dropped")]
    WorkerDropped,
    #[serde(rename = "worker.events-limited")]
    WorkerLimited,
    /// An event from a newer hub, read from a shared database.
    #[serde(rename = "unknown", other)]
    Unknown,
}

impl Event {
    /// The event's typed name, such as `worker.connected`.
    pub(crate) fn name(self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_default()
    }

    /// The event named `name`, if there is one.
    pub(crate) fn named(name: &str) -> Option<Self> {
        serde_json::from_value(serde_json::Value::String(name.to_owned()))
            .ok()
            .filter(|event| *event != Self::Unknown)
    }
}

/// What an event is about. Only ids and labels that exist for the purpose, enumerated reason
/// codes and numbers: never a path, token, address, app content or text someone typed. One text is
/// typed for the record: the reason an administrator gives for ending a hold.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct Detail {
    /// The Mac's id, and the label it had then (for `alert.failed`, the label is the name of
    /// the destination in alerts.json, and for launch defaults the id of the app).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub booking: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// The token id or member id the event concerns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<i64>,
    #[serde(flatten)]
    pub more: More,
}

/// What only some events have.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct More {
    /// The random id of the worker pool the event is about, and the slot in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<u8>,
    /// A baseline's `name@version`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<String>,
    /// Numbers by a short code.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub counts: BTreeMap<String, u32>,
    /// Names of settings and of what an administrator changed, never their values.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<String>,
    /// Tags that were given, and tags that were taken off, at most [`MAX_TAGS`] of each. Tags
    /// are the operator's own labels, which every member sees.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<String>,
    /// What set the event off, where `reason` says something else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
}

impl More {
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The tags `added` and `removed`, each set in order and cut to what an event carries.
    pub(crate) fn tags(added: BTreeSet<String>, removed: BTreeSet<String>) -> Self {
        Self {
            added: added.into_iter().take(MAX_TAGS).collect(),
            removed: removed.into_iter().take(MAX_TAGS).collect(),
            ..Self::default()
        }
    }

    /// The names of settings that changed, each once, in order and cut to what an event carries.
    pub(crate) fn keys(names: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let names: BTreeSet<String> = names.into_iter().map(Into::into).collect();
        Self {
            keys: names
                .into_iter()
                .take(tether_hub_link::protocol::KEYS_LIMIT)
                .collect(),
            ..Self::default()
        }
    }

    /// Each part that is there, as one word and one text without spaces.
    fn parts(&self) -> [(&'static str, String); 8] {
        let counts: Vec<_> = (self.counts.iter())
            .map(|(code, count)| format!("{code}:{count}"))
            .collect();
        [
            ("pool", self.pool.clone().unwrap_or_default()),
            ("slot", self.slot.map(|n| n.to_string()).unwrap_or_default()),
            ("baseline", self.baseline.clone().unwrap_or_default()),
            ("counts", counts.join(";")),
            ("keys", self.keys.join(";")),
            ("added", self.added.join(";")),
            ("removed", self.removed.join(";")),
            ("trigger", self.trigger.clone().unwrap_or_default()),
        ]
    }
}

impl Detail {
    pub(crate) fn mac(id: &str, label: Option<&str>) -> Self {
        Self {
            mac: Some(id.to_owned()),
            label: label.map(str::to_owned),
            ..Self::default()
        }
    }

    pub(crate) fn reason(mut self, code: &str) -> Self {
        self.reason = Some(code.to_owned());
        self
    }

    pub(crate) fn number(mut self, number: i64) -> Self {
        self.number = Some(number);
        self
    }

    pub(crate) fn booking(mut self, id: &str) -> Self {
        self.booking = Some(id.to_owned());
        self
    }

    pub(crate) fn device(mut self, id: &str) -> Self {
        self.device = Some(id.to_owned());
        self
    }

    pub(crate) fn actor(mut self, id: Option<&str>) -> Self {
        self.actor = id.map(str::to_owned);
        self
    }

    pub(crate) fn label(mut self, label: &str) -> Self {
        self.label = Some(label.to_owned());
        self
    }
}

/// An event waiting for the database writer.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Record {
    pub at: i64,
    pub event: Event,
    pub connection: Option<u64>,
    pub detail: Detail,
    /// How many more times it happened while its first row stood for all of them.
    pub repeated: u64,
    /// The id a Mac gave an event that waited in a file, which may come more than once.
    pub origin: Option<String>,
}

struct Window {
    started: i64,
    /// How many seconds it stays open.
    length: i64,
    repeats: u64,
}

/// What repeats of `event` are told apart by. A client chooses its booking IDs, so a refused
/// booking is collapsed by token and reason alone, and a renewal by its booking without the new
/// length; otherwise a client asking again and again with new IDs would write a row each time and
/// push everything else out of the history. The first row keeps the full detail.
fn collapse_key(event: Event, detail: &Detail) -> Detail {
    match event {
        Event::BookingRejected | Event::AdmissionFailed => Detail {
            actor: detail.actor.clone(),
            reason: detail.reason.clone(),
            ..Detail::default()
        },
        Event::BookingRenewed => Detail {
            number: None,
            ..detail.clone()
        },
        _ => detail.clone(),
    }
}

/// Events for the database: a bounded queue, a count of what did not fit, and the events being
/// collapsed.
#[derive(Default)]
struct Durable {
    queue: VecDeque<Record>,
    dropped: u64,
    windows: HashMap<(Event, Detail), Window>,
}

impl Durable {
    fn push(&mut self, record: Record) {
        if self.queue.len() >= QUEUE_LIMIT {
            self.dropped += 1;
        } else {
            self.queue.push_back(record);
        }
    }

    /// Queues the rows for collapsed repeats whose time is over at `now` (all when None).
    fn close_windows(&mut self, now: Option<i64>) {
        let over: Vec<(Event, Detail)> = self
            .windows
            .iter()
            .filter(|(_, window)| now.is_none_or(|now| now - window.started >= window.length))
            .map(|(key, _)| key.clone())
            .collect();
        for key in over {
            if let Some(window) = self.windows.remove(&key)
                && window.repeats > 0
            {
                self.push(Record {
                    at: now.unwrap_or_else(crate::fleet::now),
                    event: key.0,
                    connection: None,
                    detail: key.1,
                    repeated: window.repeats,
                    origin: None,
                });
            }
        }
    }

    /// How long repeats of a new `key` are collapsed.
    fn length(&self, key: &(Event, Detail)) -> i64 {
        let read = key.0 == Event::AdminTokenUsed
            && (key.1.reason.as_deref()).is_some_and(crate::administration::only_reads);
        let long = |window: &&Window| window.length == READ_COLLAPSE_SECONDS;
        if read && self.windows.values().filter(long).count() < READ_COLLAPSE_KEYS {
            READ_COLLAPSE_SECONDS
        } else {
            COLLAPSE_SECONDS
        }
    }

    fn add(&mut self, record: Record) {
        // Each of these is one thing that happened, however alike two of them are. Figures that
        // go back and forth are already said at most once in ten seconds, and joining them would
        // put the history out of order.
        if record.origin.is_some()
            || matches!(record.event, Event::CapacityChanged | Event::QueueChanged)
        {
            self.push(record);
            return;
        }
        let key = (record.event, collapse_key(record.event, &record.detail));
        if let Some(window) = self.windows.get_mut(&key) {
            if record.at - window.started < window.length && record.at >= window.started {
                window.repeats += 1;
                return;
            }
            let repeats = window.repeats;
            self.windows.remove(&key);
            if repeats > 0 {
                self.push(Record {
                    at: record.at,
                    event: record.event,
                    connection: None,
                    detail: key.1.clone(),
                    repeated: repeats,
                    origin: None,
                });
            }
        }
        if self.windows.len() >= COLLAPSE_KEYS {
            self.close_windows(Some(record.at));
        }
        if self.windows.len() < COLLAPSE_KEYS {
            let length = self.length(&key);
            self.windows.insert(
                key,
                Window {
                    started: record.at,
                    length,
                    repeats: 0,
                },
            );
        }
        self.push(record);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Entry {
    sequence: u64,
    at: i64,
    event: Event,
    #[serde(skip_serializing_if = "Option::is_none")]
    connection: Option<u64>,
    #[serde(flatten)]
    detail: Detail,
    #[serde(default, skip_serializing_if = "is_zero")]
    repeated: u64,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// An event as the alerts read it: what happened, when, and its detail.
pub(crate) type Noted = (Event, i64, Detail);

pub(crate) struct Journal {
    stream: String,
    entries: Mutex<VecDeque<Entry>>,
    durable: Mutex<Durable>,
    /// The events alerts come from, until the alerts read them, by Mac ("" for the hub's own).
    /// They wait apart from `entries`, which a client can fill with refused bookings, and each
    /// Mac has its own share, so that none can push out what another reported.
    alerts: Mutex<BTreeMap<String, VecDeque<Noted>>>,
    origins: Mutex<Origins>,
}

/// The newest ids of events that waited in a file.
#[derive(Default)]
struct Origins {
    known: HashSet<String>,
    order: VecDeque<String>,
}

impl Origins {
    /// Remembers `id`; false when it is known.
    fn first(&mut self, id: &str) -> bool {
        if !self.known.insert(id.to_owned()) {
            return false;
        }
        self.order.push_back(id.to_owned());
        if self.order.len() > ORIGIN_LIMIT
            && let Some(oldest) = self.order.pop_front()
        {
            self.known.remove(&oldest);
        }
        true
    }
}

impl std::fmt::Debug for Journal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Journal")
            .field("stream", &self.stream)
            .finish()
    }
}

impl Default for Journal {
    fn default() -> Self {
        Self {
            // An instance label, independent of account and host identities.
            stream: crate::secrets::random_secret()[..16].to_owned(),
            entries: Mutex::default(),
            durable: Mutex::default(),
            alerts: Mutex::default(),
            origins: Mutex::default(),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    stream: String,
    entries: Vec<Entry>,
}

impl Journal {
    pub(crate) fn record(&self, event: Event, connection: Option<u64>) {
        self.record_detail(event, connection, Detail::default());
    }

    /// Records `event` in memory and queues it for the database. Never blocks on the database
    /// and never fails: when the queue is full the event is counted instead.
    pub(crate) fn record_detail(&self, event: Event, connection: Option<u64>, detail: Detail) {
        self.record_detail_at(event, connection, detail, crate::fleet::now());
    }

    /// Records `event` as having happened at `at`, such as an event a Mac kept while it was away.
    pub(crate) fn record_detail_at(
        &self,
        event: Event,
        connection: Option<u64>,
        detail: Detail,
        at: i64,
    ) {
        self.add(event, connection, detail, at, None);
    }

    /// Records an event that has an id of its own, unless one with that id was recorded before.
    pub(crate) fn record_once(
        &self,
        event: Event,
        connection: Option<u64>,
        detail: Detail,
        at: i64,
        origin: &str,
    ) {
        let first = self
            .origins
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .first(origin);
        if first {
            self.add(event, connection, detail, at, Some(origin.to_owned()));
        }
    }

    /// Remembers the `ids` in the database as the hub starts, newest first.
    pub(crate) fn know(&self, ids: &[String]) {
        let mut origins = self.origins.lock().unwrap_or_else(|e| e.into_inner());
        for id in ids.iter().rev() {
            origins.first(id);
        }
    }

    fn add(
        &self,
        event: Event,
        connection: Option<u64>,
        detail: Detail,
        at: i64,
        origin: Option<String>,
    ) {
        if crate::level_enabled(crate::operations::LogLevel::Debug) {
            crate::log_open(
                crate::LogLevel::Debug,
                &format!(
                    "event {}{}{}",
                    event.name(),
                    detail
                        .mac
                        .as_deref()
                        .map(|mac| format!(" mac {mac}"))
                        .unwrap_or_default(),
                    detail
                        .reason
                        .as_deref()
                        .map(|reason| format!(" reason {reason}"))
                        .unwrap_or_default()
                ),
            );
        }
        if crate::alerts::uses(event, &detail) {
            let mut alerts = self.alerts.lock().unwrap_or_else(|e| e.into_inner());
            let share = alerts
                .entry(detail.mac.clone().unwrap_or_default())
                .or_default();
            if share.len() == ALERT_SHARE {
                share.pop_front();
            }
            share.push_back((event, at, detail.clone()));
        }
        {
            let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            let sequence = entries.back().map_or(1, |last| last.sequence + 1);
            if entries.len() == LIMIT {
                entries.pop_front();
            }
            entries.push_back(Entry {
                sequence,
                at,
                event,
                connection,
                detail: detail.clone(),
                repeated: 0,
            });
        }
        self.durable
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .add(Record {
                at,
                event,
                connection,
                detail,
                repeated: 0,
                origin,
            });
    }

    /// Takes the events waiting for the alerts: each Mac's oldest first, one Mac after another.
    pub(crate) fn take_for_alerts(&self) -> Vec<Noted> {
        let waiting = std::mem::take(&mut *self.alerts.lock().unwrap_or_else(|e| e.into_inner()));
        waiting.into_values().flatten().collect()
    }

    /// The events in memory, oldest first.
    #[cfg(test)]
    pub(crate) fn kept(&self) -> Vec<Noted> {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries
            .iter()
            .map(|entry| (entry.event, entry.at, entry.detail.clone()))
            .collect()
    }

    /// Takes the events waiting for the database at `now` (all of them when None, as the hub
    /// stops), with an `events.dropped` row for those that did not fit in the queue.
    pub(crate) fn take(&self, now: Option<i64>) -> Vec<Record> {
        let mut durable = self.durable.lock().unwrap_or_else(|e| e.into_inner());
        durable.close_windows(now);
        let mut records: Vec<Record> = durable.queue.drain(..).collect();
        let dropped = std::mem::take(&mut durable.dropped);
        if dropped > 0 {
            records.push(Record {
                at: now.unwrap_or_else(crate::fleet::now),
                event: Event::Dropped,
                connection: None,
                detail: Detail::default().number(i64::try_from(dropped).unwrap_or(i64::MAX)),
                repeated: 0,
                origin: None,
            });
        }
        records
    }

    /// Puts back events that could not be written, ahead of newer ones, within the bound.
    pub(crate) fn restore(&self, records: Vec<Record>) {
        let mut durable = self.durable.lock().unwrap_or_else(|e| e.into_inner());
        let newer = std::mem::take(&mut durable.queue);
        for record in records {
            if record.event == Event::Dropped {
                durable.dropped += record.detail.number.unwrap_or(0).max(0) as u64;
            } else {
                durable.push(record);
            }
        }
        for record in newer {
            durable.push(record);
        }
    }

    pub(crate) fn snapshot(&self) -> serde_json::Value {
        let entries = self
            .entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect();
        serde_json::json!(Snapshot {
            stream: self.stream.clone(),
            entries
        })
    }
}

pub(crate) fn valid_stream(value: &str) -> bool {
    value.len() == 16
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    lines: usize,
    since: Option<i64>,
    after: Option<(String, u64)>,
    follow: bool,
    event: Option<Event>,
    /// A Mac's id or name, as given; resolved to its id before reading.
    host: Option<String>,
    csv: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            lines: crate::EVENT_LINES,
            since: None,
            after: None,
            follow: false,
            event: None,
            host: None,
            csv: false,
        }
    }
}

/// The time `--since` names: whole seconds since 1970, or how long before `now`.
pub(crate) fn since_time(text: &str, now: i64) -> Result<i64, String> {
    if let Ok(at) = text.parse::<i64>() {
        return (at >= 0).then_some(at).ok_or_else(invalid_since);
    }
    tether_hub_link::since::seconds(text)
        .map(|ago| (now - ago).max(0))
        .ok_or_else(invalid_since)
}

fn invalid_since() -> String {
    "--since needs a time in whole seconds since 1970, or a duration such as 10m, 2h or 3d, up to 400d.".to_owned()
}

impl Options {
    pub(crate) fn parse(
        lines: Option<&str>,
        since: Option<&str>,
        after: Option<&str>,
        follow: bool,
    ) -> Result<Self, String> {
        let mut options = Self {
            follow,
            ..Self::default()
        };
        if let Some(s) = lines {
            options.lines = s
                .parse()
                .ok()
                .filter(|v| (1..=LIMIT).contains(v))
                .ok_or("--lines must be an integer from 1 through 512.")?;
        }
        if let Some(s) = since {
            options.since = Some(since_time(s, crate::fleet::now())?);
        }
        if let Some(s) = after {
            if since.is_some() {
                return Err("Choose either --after or --since.".into());
            }
            let invalid = "--after needs the cursor from an earlier JSON response.";
            let (stream, n) = s
                .split_once(':')
                .filter(|(id, _)| valid_stream(id))
                .ok_or(invalid)?;
            options.after = Some((stream.to_owned(), n.parse().map_err(|_| invalid)?));
        }
        Ok(options)
    }

    /// Adds the filters: only events named `event`, only those about Mac `host` (an id or a
    /// name), and comma-separated values instead of text.
    pub(crate) fn filters(
        mut self,
        event: Option<&str>,
        host: Option<&str>,
        csv: bool,
    ) -> Result<Self, String> {
        if let Some(name) = event {
            self.event = Some(Event::named(name).ok_or_else(|| {
                "--event needs an event name, such as worker.disconnected or booking.granted; docs/fleet-hub.md lists them.".to_owned()
            })?);
        }
        if let Some(host) = host {
            if host.is_empty() || host.len() > 128 || host.chars().any(char::is_control) {
                return Err("--host needs a Mac's name or id.".into());
            }
            self.host = Some(host.to_owned());
        }
        self.csv = csv;
        Ok(self)
    }

    pub(crate) fn lines(&self) -> usize {
        self.lines
    }

    pub(crate) fn since(&self) -> Option<i64> {
        self.since
    }

    pub(crate) fn after(&self) -> Option<&(String, u64)> {
        self.after.as_ref()
    }

    pub(crate) fn event(&self) -> Option<Event> {
        self.event
    }

    pub(crate) fn host(&self) -> Option<&str> {
        self.host.as_deref()
    }

    /// Asks for what follows event `sequence` of `stream` from now on.
    pub(crate) fn go_on(&mut self, stream: &str, sequence: u64) {
        self.after = Some((stream.to_owned(), sequence));
    }

    /// Resolves the Mac filter to the id of the Mac with that id or name in `hosts`; a value
    /// that names none is kept, for Macs removed since.
    pub(crate) fn resolve_host(&mut self, hosts: &[crate::store::HostRecord]) {
        if let Some(host) = &self.host
            && let Some(record) = hosts.iter().find(|record| record.id == *host).or_else(|| {
                hosts
                    .iter()
                    .find(|record| record.name.eq_ignore_ascii_case(host))
            })
        {
            self.host = Some(record.id.clone());
        }
    }

    fn matches(&self, entry: &Entry) -> bool {
        self.since.is_none_or(|since| entry.at >= since)
            && self.event.is_none_or(|event| entry.event == event)
            && self.host.as_ref().is_none_or(|host| {
                entry.detail.mac.as_ref() == Some(host)
                    || (entry.detail.mac.is_some() && entry.detail.label.as_ref() == Some(host))
            })
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct Page {
    pub(crate) entries: Vec<Entry>,
    pub(crate) cursor: String,
    #[serde(skip)]
    pub(crate) sequence: u64,
    pub(crate) truncated: bool,
    pub(crate) more: bool,
}

pub(crate) const FOREIGN_CURSOR: &str =
    "This cursor does not belong to the current hub. Read logs again without --after.";
pub(crate) const EXPIRED_CURSOR: &str = "Hub events have expired since this cursor. Read logs again without --after and check the service log for the gap.";

impl Snapshot {
    fn select(&self, query: &Options) -> Result<Page, String> {
        if !valid_stream(&self.stream)
            || self.entries.len() > LIMIT
            || self.entries.first().is_some_and(|v| v.sequence == 0)
            || self
                .entries
                .windows(2)
                .any(|pair| pair[0].sequence.checked_add(1) != Some(pair[1].sequence))
        {
            return Err(INVALID.into());
        }
        let latest = self.entries.last().map_or(0, |e| e.sequence);
        let oldest = self.entries.first().map_or(0, |e| e.sequence);
        let (entries, sequence, truncated) = if let Some((stream, n)) = &query.after {
            if stream != &self.stream || *n > latest {
                return Err(FOREIGN_CURSOR.into());
            }
            if *n < oldest.saturating_sub(1) {
                return Err(EXPIRED_CURSOR.into());
            }
            let start = self.entries.partition_point(|e| e.sequence <= *n);
            let end = (start + query.lines).min(self.entries.len());
            let next = if end == start {
                *n
            } else {
                self.entries[end - 1].sequence
            };
            // Advance across older timestamps too. The clock can move
            // backwards while sequences keep increasing during --follow.
            let page = self.entries[start..end]
                .iter()
                .filter(|entry| query.matches(entry))
                .cloned()
                .collect();
            (page, next, false)
        } else {
            let mut entries: Vec<_> = self
                .entries
                .iter()
                .filter(|entry| query.matches(entry))
                .cloned()
                .collect();
            let skip = entries.len().saturating_sub(query.lines);
            entries.drain(..skip);
            (entries, latest, skip > 0 || oldest > 1)
        };
        Ok(Page {
            entries,
            cursor: format!("{}:{sequence}", self.stream),
            sequence,
            truncated,
            more: sequence < latest,
        })
    }
}

impl Entry {
    pub(crate) fn from_row(
        sequence: u64,
        at: i64,
        event: Event,
        connection: Option<u64>,
        detail: Detail,
        repeated: u64,
    ) -> Self {
        Self {
            sequence,
            at,
            event,
            connection,
            detail,
            repeated,
        }
    }

    pub(crate) fn sequence(&self) -> u64 {
        self.sequence
    }

    /// The entry as one line of text.
    pub(crate) fn line(&self) -> Result<String, String> {
        let time = chrono::DateTime::from_timestamp(self.at, 0).ok_or(INVALID)?;
        let mut line = format!(
            "{}  {}  {}",
            time.format("%Y-%m-%dT%H:%M:%SZ"),
            self.sequence,
            self.event.name()
        );
        let detail = &self.detail;
        if let Some(mac) = &detail.mac {
            line += &format!("  mac {}", printable(mac));
            if let Some(label) = &detail.label {
                line += &format!(" ({})", printable(label));
            }
        } else if let Some(label) = &detail.label {
            line += &format!("  {}", printable(label));
        }
        for (name, value) in [
            ("device", &detail.device),
            ("booking", &detail.booking),
            ("by", &detail.actor),
            ("reason", &detail.reason),
        ] {
            if let Some(value) = value {
                line += &format!("  {name} {}", printable(value));
            }
        }
        if let Some(number) = detail.number {
            line += &format!("  number {number}");
        }
        for (name, value) in detail.more.parts() {
            if !value.is_empty() {
                line += &format!("  {name} {}", printable(&value));
            }
        }
        if self.repeated > 0 {
            line += &format!("  repeated {} more times", self.repeated);
        }
        if let Some(connection) = self.connection {
            line += &format!("  connection {connection}");
        }
        Ok(line)
    }

    /// The entry's cells, in the order of [`CSV_HEADER`].
    pub(crate) fn cells(&self) -> Vec<String> {
        let time = chrono::DateTime::from_timestamp(self.at, 0)
            .map(|time| time.format("%Y-%m-%dT%H:%M:%SZ").to_string())
            .unwrap_or_default();
        let detail = &self.detail;
        let text = |value: &Option<String>| value.clone().unwrap_or_default();
        let mut cells = vec![
            self.sequence.to_string(),
            time,
            self.event.name(),
            text(&detail.mac),
            text(&detail.label),
            text(&detail.device),
            text(&detail.booking),
            text(&detail.actor),
            text(&detail.reason),
            detail.number.map(|n| n.to_string()).unwrap_or_default(),
            self.repeated.to_string(),
            self.connection.map(|n| n.to_string()).unwrap_or_default(),
        ];
        cells.extend(detail.more.parts().map(|(_, value)| value));
        cells
    }
}

pub(crate) const CSV_HEADER: &[&str] = &[
    "sequence",
    "time",
    "event",
    "mac",
    "label",
    "device",
    "booking",
    "actor",
    "reason",
    "number",
    "repeated",
    "connection",
    "pool",
    "slot",
    "baseline",
    "counts",
    "keys",
    "added",
    "removed",
    "trigger",
];

/// A value as it may appear on a terminal: controls written as `?`.
fn printable(value: &str) -> String {
    value
        .chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// One comma-separated line. A control character becomes `?`, since the line may go to a terminal.
/// A cell that a spreadsheet would take for a formula (one starting with `=`, `+`, `-` or `@`) gets
/// a `'` in front, and a cell with a comma or quotation mark is quoted.
pub(crate) fn csv_line(cells: &[impl AsRef<str>]) -> String {
    cells
        .iter()
        .map(|cell| {
            let mut value = printable(cell.as_ref());
            if value.starts_with(['=', '+', '-', '@']) {
                value.insert(0, '\'');
            }
            if value.contains([',', '"']) {
                format!("\"{}\"", value.replace('"', "\"\""))
            } else {
                value
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// Writes `page` as text, JSON or CSV (with the header when `header`).
pub(crate) fn write_page(
    out: &mut impl Write,
    page: &Page,
    json: bool,
    csv: bool,
    header: bool,
) -> Result<(), String> {
    let failed = |e: std::io::Error| e.to_string();
    if csv {
        if header {
            writeln!(out, "{}", csv_line(CSV_HEADER)).map_err(failed)?;
        }
        for entry in &page.entries {
            writeln!(out, "{}", csv_line(&entry.cells())).map_err(failed)?;
        }
    } else if json {
        writeln!(out, "{}", serde_json::json!(page)).map_err(failed)?;
    } else {
        if page.truncated {
            writeln!(
                out,
                "Earlier events omitted. See the service log for older entries."
            )
            .map_err(failed)?;
        }
        for entry in &page.entries {
            writeln!(out, "{}", entry.line()?).map_err(failed)?;
        }
    }
    out.flush().map_err(failed)
}

/// What the admission program last wrote to standard error, as the running hub remembers it. It is
/// in no table and no event.
fn write_said(out: &mut impl Write, last: &serde_json::Value) -> Result<(), String> {
    let failed = |e: std::io::Error| e.to_string();
    let (Some(at), Some(text)) = (last["at"].as_i64(), last["text"].as_str()) else {
        return Ok(());
    };
    if text.is_empty() {
        return Ok(());
    }
    let time = chrono::DateTime::from_timestamp(at, 0)
        .map(|time| time.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_default();
    writeln!(
        out,
        "The admission program last wrote to standard error at {time}:"
    )
    .map_err(failed)?;
    for line in text.lines() {
        writeln!(out, "  {}", printable(line)).map_err(failed)?;
    }
    out.flush().map_err(failed)
}

pub(crate) async fn run(
    state: &Path,
    options: &Options,
    json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let mut query = options.clone();
    if query.host.is_some()
        && let Ok(fleet) = crate::store::StateDir::open_to_read(state).and_then(|dir| dir.load())
    {
        query.resolve_host(&fleet.hosts);
    }
    // The event history in the database, kept across restarts; the running hub's memory when
    // the database is from a hub without one.
    let history = crate::operations::events::Reader::open(state)?;
    // Reading the database shows only what was saved: say so when the running hub cannot save.
    if history.is_some()
        && let Ok(status) = status::query(state, "/v1/status").await
        && let Some(warning) = crate::operations::history_warning(&status)
    {
        eprintln!("{warning}");
    }
    let mut first = true;
    // Text only: a program that reads JSON or CSV gets the events and nothing else.
    let mut said = None;
    loop {
        let (page, stream) = match &history {
            Some(reader) => reader.select(&query)?,
            None => {
                let value = status::query(state, "/v1/logs").await.map_err(|error| {
                    match error {
                        AskError::NotRunning(_) => "No running hub answered in this state folder. Check the service log for earlier events.".to_owned(),
                        AskError::Failed(reason) => format!("Cannot read current hub logs: {reason}"),
                    }
                })?;
                let snapshot: Snapshot = serde_json::from_value(value).map_err(|_| INVALID)?;
                (snapshot.select(&query)?, snapshot.stream)
            }
        };
        if first || !page.entries.is_empty() {
            write_page(out, &page, json, query.csv, first)?;
            if !json && !query.csv {
                let last = status::query(state, "/v1/admission")
                    .await
                    .unwrap_or_default();
                if said.as_ref() != Some(&last) {
                    write_said(out, &last)?;
                    said = Some(last);
                }
            }
        }
        if !query.follow {
            return Ok(());
        }
        first = false;
        query.go_on(&stream, page.sequence);
        if !page.more {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use tether_hub_link::mac::MAX_TAG_LENGTH;

    use super::*;

    #[test]
    fn since_is_a_time_or_how_long_ago() {
        let now = 1_000_000;
        assert_eq!(since_time("500", now), Ok(500));
        assert_eq!(since_time("10m", now), Ok(now - 600));
        assert_eq!(since_time("3d", now), Ok(now - 259_200));
        // Longer ago than the clock has run.
        assert_eq!(since_time("400d", now), Ok(0));
        for text in ["-1", "1w", "90s", "", "soon"] {
            assert!(since_time(text, now).is_err(), "{text:?}");
        }
    }

    fn read(journal: &Journal) -> Snapshot {
        serde_json::from_value(journal.snapshot()).unwrap()
    }

    #[test]
    fn a_full_journal_of_the_largest_entries_is_within_what_the_command_reads() {
        let journal = Journal::default();
        let long = |first: char| -> BTreeSet<String> {
            (0..MAX_TAGS)
                .map(|n| format!("{first}{n:0>width$}", width = MAX_TAG_LENGTH - 1))
                .collect()
        };
        let id = "0".repeat(64);
        for _ in 0..LIMIT {
            let mut detail = Detail::mac(&id, Some(&"m".repeat(128))).device(&id);
            detail.actor = Some(id.clone());
            detail.number = Some(i64::MAX);
            detail.more = More::tags(long('a'), long('r'));
            journal.record_detail(Event::AdminDeviceTagged, Some(u64::MAX), detail);
        }
        assert_eq!(read(&journal).entries.len(), LIMIT);
        let bytes = serde_json::to_vec(&journal.snapshot()).unwrap().len();
        assert!(bytes < crate::status::LOG_SNAPSHOT_LIMIT, "{bytes}");
    }

    #[test]
    fn restart_and_eviction_report_gaps_but_pagination_keeps_order() {
        let journal = Journal::default();
        let cursor = |n: usize| {
            let s = format!("{}:{n}", journal.stream);
            Options::parse(Some("2"), None, Some(&s), false).unwrap()
        };
        for _ in 0..LIMIT + 3 {
            journal.record(Event::Returned, Some(11));
        }
        let snapshot = read(&journal);
        assert_eq!(snapshot.entries.len(), LIMIT);
        assert_eq!(snapshot.entries.first().unwrap().sequence, 4);
        let tail = snapshot.select(&Options::default()).unwrap();
        assert!(tail.truncated && !tail.more);
        assert_eq!(tail.entries.len(), 100);
        let first = snapshot.select(&cursor(3)).unwrap();
        assert_eq!(first.entries[0].sequence, 4);
        assert_eq!(first.entries[1].sequence, 5);
        assert!(first.more && !first.truncated);
        let next = Options::parse(None, None, Some(&first.cursor), false).unwrap();
        assert_eq!(snapshot.select(&next).unwrap().entries[0].sequence, 6);
        assert!(
            snapshot
                .select(&cursor(2))
                .err()
                .unwrap()
                .contains("expired")
        );
        assert!(snapshot.select(&cursor(LIMIT + 4)).is_err());
        assert!(read(&Journal::default()).select(&cursor(0)).is_err());
        let done = snapshot.select(&cursor(LIMIT + 3)).unwrap();
        assert!(done.entries.is_empty() && !done.more);
        assert_eq!(done.cursor, tail.cursor);
    }

    #[test]
    fn time_filter_is_inclusive_and_handles_clock_changes_while_following() {
        let journal = Journal::default();
        for _ in 0..3 {
            journal.record(Event::Reloaded, None);
        }
        let mut snapshot = read(&journal);
        for (entry, t) in snapshot.entries.iter_mut().zip([20, 18, 22]) {
            entry.at = t;
        }
        let mut query = Options::parse(Some("1"), Some("20"), None, true).unwrap();
        let page = snapshot.select(&query).unwrap();
        assert_eq!(page.entries[0].sequence, 3);
        assert!(page.truncated);
        query.after = Some((journal.stream.clone(), 0));
        assert_eq!(snapshot.select(&query).unwrap().entries[0].at, 20);
        query.after = Some((journal.stream.clone(), 1));
        let page = snapshot.select(&query).unwrap();
        assert!(page.entries.is_empty() && page.more);
        assert_eq!(page.sequence, 2);
        query.after = Some((journal.stream.clone(), page.sequence));
        assert_eq!(snapshot.select(&query).unwrap().entries[0].at, 22);
        assert!(Options::parse(None, Some("1"), Some(&page.cursor), false).is_err());
        snapshot.entries[2].sequence = 8;
        assert!(snapshot.select(&query).is_err());
        assert!(Options::parse(None, Some("-1"), None, false).is_err());
    }

    fn used(journal: &Journal, token: &str, word: &str, at: i64) {
        let detail = Detail::default().actor(Some(token)).reason(word);
        journal.record_detail_at(Event::AdminTokenUsed, None, detail, at);
    }

    #[test]
    fn a_day_of_reads_by_one_token_takes_two_rows_an_hour() {
        const DAY: i64 = 86_400;
        let journal = Journal::default();
        let start = 1_700_000_000;
        let mut rows = Vec::new();
        for at in (start..start + DAY).step_by(10) {
            used(&journal, "token-1", "status", at);
            rows.extend(journal.take(Some(at)));
        }
        rows.extend(journal.take(None));
        assert_eq!(rows.len(), 48);
        // No use is lost.
        let uses: u64 = rows.iter().map(|row| row.repeated.max(1)).sum();
        assert_eq!(uses, DAY as u64 / 10);
    }

    #[test]
    fn a_change_another_word_and_another_token_have_rows_of_their_own() {
        let journal = Journal::default();
        let start = 1_700_000_000;
        for at in [start, start + 120, start + 240] {
            used(&journal, "token-1", "status", at);
            used(&journal, "token-1", "holds", at);
            used(&journal, "token-2", "status", at);
            used(&journal, "token-1", "release", at);
        }
        let rows = journal.take(Some(start + 240));
        let count = |token: &str, word: &str| {
            (rows.iter())
                .filter(|row| {
                    row.detail.actor.as_deref() == Some(token)
                        && row.detail.reason.as_deref() == Some(word)
                })
                .count()
        };
        assert_eq!(count("token-1", "status"), 1);
        assert_eq!(count("token-1", "holds"), 1);
        assert_eq!(count("token-2", "status"), 1);
        assert_eq!(count("token-1", "release"), 3);
    }

    #[test]
    fn collapsed_reads_leave_room_for_other_events() {
        let journal = Journal::default();
        let start = 1_700_000_000;
        for n in 0..COLLAPSE_KEYS {
            used(&journal, &format!("token-{n}"), "status", start);
        }
        journal.take(Some(start + COLLAPSE_SECONDS));
        assert_eq!(
            journal.durable.lock().unwrap().windows.len(),
            READ_COLLAPSE_KEYS
        );
        for _ in 0..5 {
            let detail = Detail::default().actor(Some("token-1")).reason("busy");
            journal.record_detail_at(Event::BookingRejected, None, detail, start + 60);
        }
        assert_eq!(journal.take(Some(start + 60)).len(), 1);
    }

    #[test]
    fn repeated_notices_never_store_the_supplied_message() {
        let notices = crate::notices::Notices::default();
        for _ in 0..3 {
            notices.log(crate::notices::Kind::Config, || "synthetic-message".into());
        }
        let snapshot = notices.events.snapshot();
        assert!(!snapshot.to_string().contains("synthetic-message"));
        assert_eq!(snapshot["entries"].as_array().unwrap().len(), 1);
        assert_eq!(snapshot["entries"][0]["event"], "config.failed");
    }
}

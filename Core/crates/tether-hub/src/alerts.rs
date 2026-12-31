//! Alerts: messages to Slack or a webhook when something in the fleet needs a person.
//!
//! The destinations are in `alerts.json` in the state folder, which only the hub's user may read
//! (it holds Slack's secret URLs). Without the file the hub sends no alerts. The hub watches its
//! own event history and the live fleet every few seconds ([`Watch`]), raises an alert once per
//! kind and Mac until it clears (and again after a day), keeps the messages in a queue in the
//! database, and sends them from a task of their own ([`delivery`]) with the retries, timeout,
//! signature and address checks of review webhooks. Nothing here runs on the path of a booking,
//! a release, a cleanup or the hub's shutdown, so a slow or dead destination delays none of them.
//!
//! An alert carries a typed kind, the Mac's id and label, a count and a link to the fleet page:
//! never a member's name or address, app content, a token or an IP address.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::fleet::Shared;
use crate::journal::{Detail, Event};

pub(crate) mod attention;
#[cfg(test)]
mod attention_tests;
pub(crate) mod delivery;
#[cfg(test)]
mod tests;

pub(crate) use delivery::{Network, Sent};

/// The file in the state folder that lists the destinations.
pub const CONFIG: &str = "alerts.json";
/// The most destinations `alerts.json` may list.
pub const MAX_DESTINATIONS: usize = 16;
/// The largest `alerts.json` and secret file the hub reads.
const MAX_FILE: u64 = 64 * 1024;
/// How long a Mac must be gone before it is reported offline.
pub const OFFLINE_AFTER: i64 = 120;
/// How long a Mac must report memory pressure before it is reported.
pub const PRESSURE_FOR: i64 = 5 * 60;
/// How long a booking may wait before it is reported.
pub const WAITING_FOR: i64 = 10 * 60;
/// How soon a certificate's end is reported.
pub const CERTIFICATE_DUE: i64 = 14 * 24 * 60 * 60;
/// An alert that has not cleared is sent again after this long.
pub const REPEAT_AFTER: i64 = 24 * 60 * 60;
/// The most alerts one destination gets in an hour; the rest are counted in one summary.
pub const PER_HOUR: u32 = 30;
/// The most of them about one Mac, so that a Mac that reports a lot leaves room for the others.
pub const PER_MAC: u32 = 10;
/// How often the hub looks for alerts.
const TICK: Duration = Duration::from_secs(5);
/// The most Macs, waits and pressures the watch remembers at once.
const WATCH_LIMIT: usize = 4096;

/// What an alert is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    MacOffline,
    MacRefused,
    CleanupUnconfirmed,
    MemoryPressure,
    LowDisk,
    DeviceLost,
    PoolBelowTarget,
    DeviceForeign,
    BookingWaiting,
    Certificate,
    SettingsRefused,
    HistoryFailing,
    /// A test sent by `tether-hub alerts test`.
    Test,
}

impl Kind {
    pub const ALL: [Kind; 12] = [
        Kind::MacOffline,
        Kind::MacRefused,
        Kind::CleanupUnconfirmed,
        Kind::MemoryPressure,
        Kind::LowDisk,
        Kind::DeviceLost,
        Kind::PoolBelowTarget,
        Kind::DeviceForeign,
        Kind::BookingWaiting,
        Kind::Certificate,
        Kind::SettingsRefused,
        Kind::HistoryFailing,
    ];

    /// The name `alerts.json` and webhooks use.
    pub fn name(self) -> &'static str {
        match self {
            Kind::MacOffline => "mac.offline",
            Kind::MacRefused => "mac.refused",
            Kind::CleanupUnconfirmed => "cleanup.unconfirmed",
            Kind::MemoryPressure => "memory.pressure",
            Kind::LowDisk => "disk.low",
            Kind::DeviceLost => "device.lost",
            Kind::PoolBelowTarget => "pool.below-target",
            Kind::DeviceForeign => "device.foreign",
            Kind::BookingWaiting => "booking.waiting",
            Kind::Certificate => "certificate.due",
            Kind::SettingsRefused => "settings.refused",
            Kind::HistoryFailing => "history.failing",
            Kind::Test => "alert.test",
        }
    }

    fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// Whether it lasts: raised while its condition holds, sent again every 24 hours while it
    /// does and cleared when it no longer does. The others are single events, sent once per
    /// subject a day.
    pub fn lasting(self) -> bool {
        !matches!(
            self,
            Kind::MacRefused
                | Kind::CleanupUnconfirmed
                | Kind::DeviceLost
                | Kind::PoolBelowTarget
                | Kind::DeviceForeign
                | Kind::Test
        )
    }

    /// One plain sentence about it, for Slack.
    fn sentence(self, subject: &Subject, count: Option<i64>, cleared: bool) -> String {
        let label = subject.label.as_deref();
        let mac = label.unwrap_or("A Mac");
        match (self, cleared) {
            (Kind::MacOffline, false) => format!("{mac} has been offline for over two minutes."),
            (Kind::MacOffline, true) => format!("{mac} is back online."),
            (Kind::MacRefused, _) => match label {
                Some(label) => format!("The hub refused {label}: its token has expired."),
                None => "The hub refused a Mac whose token has expired.".into(),
            },
            (Kind::CleanupUnconfirmed, _) if subject.pool.is_some() => format!(
                "A used device could not be cleaned up and waits for a person: {}.",
                subject.in_pool(mac)
            ),
            (Kind::PoolBelowTarget, _) => format!(
                "The worker pool of {mac} has had too few started devices of {} for a while.",
                subject.part.as_deref().unwrap_or("a baseline")
            ),
            (Kind::DeviceForeign, _) => format!(
                "Something other than Tether made, started or stopped a device: {}.",
                subject.in_pool(mac)
            ),
            (Kind::CleanupUnconfirmed, _) => format!(
                "{mac} could not confirm that a used device was cleaned up; it keeps the device out of use."
            ),
            (Kind::MemoryPressure, _) => {
                format!("{mac} has been under memory pressure for five minutes.")
            }
            (Kind::LowDisk, _) => match count {
                Some(gib) => format!("{mac} has {gib} GiB of disk left."),
                None => format!("{mac} is running out of disk."),
            },
            (Kind::DeviceLost, _) => format!("{mac} lost a device while someone held it."),
            (Kind::BookingWaiting, _) => format!(
                "A booking has waited over ten minutes for a device on {}.",
                label.unwrap_or("a Mac")
            ),
            (Kind::Certificate, _) => match count {
                Some(days) if days <= 0 => "The hub's HTTPS certificate has expired.".into(),
                Some(days) => format!("The hub's HTTPS certificate expires in {days} days."),
                None => "The hub's HTTPS certificate is due for renewal.".into(),
            },
            (Kind::SettingsRefused, _) => format!(
                "The hub refused a changed {} and keeps the previous one.",
                subject.part.as_deref().unwrap_or("settings file")
            ),
            (Kind::HistoryFailing, _) => {
                "The hub cannot write its history; recent events are kept in memory only.".into()
            }
            (Kind::Test, _) => "This is a test alert from your Tether hub.".into(),
        }
    }
}

/// Who an alert is about: a Mac (by id, with its label), or the hub itself, and for some kinds a
/// part of it: the device of `cleanup.unconfirmed`, `device.lost` and `device.foreign`, the file of
/// `settings.refused`, the baseline of `pool.below-target`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Subject {
    pub mac: Option<String>,
    pub label: Option<String>,
    pub part: Option<String>,
    /// The worker pool, by its random id, and the slot in it. The Mac is then only the worker
    /// that told the hub.
    pub pool: Option<(String, Option<u8>)>,
}

impl Subject {
    fn hub() -> Self {
        Self::default()
    }

    fn mac(id: &str, label: Option<&str>) -> Self {
        Self {
            mac: Some(id.to_owned()),
            label: label.map(str::to_owned),
            ..Self::default()
        }
    }

    /// The Mac an event is about, and the pool.
    fn of(detail: &Detail) -> Self {
        let pool = detail.more.pool.clone();
        Self {
            pool: pool.map(|pool| (pool, detail.more.slot)),
            ..Self::mac(
                detail.mac.as_deref().unwrap_or_default(),
                detail.label.as_deref(),
            )
        }
    }

    /// The slot in words, for a pool that worker `mac` belongs to.
    fn in_pool(&self, mac: &str) -> String {
        match &self.pool {
            Some((_, Some(slot))) => format!("slot {slot} in the worker pool of {mac}"),
            _ => format!("a device on {mac}"),
        }
    }

    fn part(mut self, part: &str) -> Self {
        self.part = Some(part.to_owned());
        self
    }

    /// What `alert_state` keys it by.
    fn key(&self) -> String {
        let mac = match &self.pool {
            // Whichever worker of the pool brings it.
            Some((pool, Some(slot))) => format!("{pool}/{slot}"),
            Some((pool, None)) => pool.clone(),
            None => self.mac.clone().unwrap_or_else(|| "hub".into()),
        };
        match &self.part {
            Some(part) => format!("{mac}/{part}"),
            None => mac,
        }
    }
}

/// Where alerts go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Slack,
    Webhook,
}

impl Channel {
    /// The word `alerts.json` has for it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Channel::Slack => "slack",
            Channel::Webhook => "webhook",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    destinations: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: String,
    #[serde(rename = "type")]
    channel: Channel,
    url: String,
    events: Vec<String>,
    #[serde(default)]
    secret_file: Option<PathBuf>,
    /// The secret itself, as the fleet page saves it.
    #[serde(default)]
    secret: Option<String>,
    #[serde(default)]
    private: bool,
}

/// One destination of `alerts.json`.
#[derive(Clone)]
pub struct Destination {
    pub name: String,
    pub channel: Channel,
    url: String,
    pub events: Vec<Kind>,
    secret: Option<Vec<u8>>,
    /// Where the secret was read from, so that a change to it reloads the file.
    secret_path: Option<PathBuf>,
    /// Whether it may be on a private or loopback address (`"private": true`).
    pub private: bool,
}

impl std::fmt::Debug for Destination {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The URL of a Slack destination is its secret, so neither it nor the secret is shown.
        f.debug_struct("Destination")
            .field("name", &self.name)
            .field("channel", &self.channel)
            .field("events", &self.events)
            .field("private", &self.private)
            .finish_non_exhaustive()
    }
}

impl Destination {
    /// Whether what it is sent is signed.
    pub(crate) fn signed(&self) -> bool {
        self.secret.is_some()
    }

    /// Whether its secret is in a file of its own, which only the operator writes.
    pub(crate) fn has_secret_file(&self) -> bool {
        self.secret_path.is_some()
    }

    /// The host it is sent to, which is all `alerts list` shows of the URL.
    pub fn host(&self) -> &str {
        crate::webhooks::destination(&self.url).map_or("", |(host, _)| host)
    }

    fn wants(&self, kind: Kind) -> bool {
        kind == Kind::Test || self.events.contains(&kind)
    }
}

/// The destinations in force.
#[derive(Clone, Debug, Default)]
pub struct Config {
    pub destinations: Vec<Destination>,
}

impl Config {
    pub(crate) fn named(&self, name: &str) -> Option<&Destination> {
        self.destinations
            .iter()
            .find(|destination| destination.name == name)
    }
}

/// Refuses a file that someone other than the hub's user may read.
pub(crate) fn private_file(path: &Path, what: &str) -> Result<std::fs::Metadata, String> {
    let metadata = std::fs::metadata(path).map_err(|_| format!("Could not read {what}."))?;
    check_private_file(&metadata, what)?;
    Ok(metadata)
}

/// Check the metadata of an already open configuration file.
pub(crate) fn check_private_file(metadata: &std::fs::Metadata, what: &str) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(format!(
                "Make {what} readable only by the hub's user (chmod 600)."
            ));
        }
    }
    if !metadata.is_file() || metadata.len() > MAX_FILE {
        return Err(format!("{what} must be a file of at most 64 KiB."));
    }
    Ok(())
}

/// Reads `alerts.json` in `folder`: no file is no alerts. The errors name the file and the
/// destination by its position or name, never a URL or a secret.
pub fn load(folder: &Path) -> Result<Config, String> {
    let path = folder.join(CONFIG);
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Config::default()),
        Err(_) => return Err(format!("Could not read {CONFIG}.")),
        Ok(_) => {}
    }
    private_file(&path, CONFIG)?;
    let bytes = std::fs::read(&path).map_err(|_| format!("Could not read {CONFIG}."))?;
    parse(folder, &bytes)
}

/// Whether `name` can be the name of a destination.
pub(crate) fn is_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && (name.bytes()).all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// Reads `bytes` as the `alerts.json` of `folder`.
pub(crate) fn parse(folder: &Path, bytes: &[u8]) -> Result<Config, String> {
    if bytes.len() as u64 > MAX_FILE {
        return Err(format!("{CONFIG} must be a file of at most 64 KiB."));
    }
    let file: File = serde_json::from_slice(bytes).map_err(|_| {
        format!(
            "{CONFIG} must be {{\"destinations\": [...]}} with name, type, url, events and, for a \
             webhook, secret_file or secret, and private. See docs/fleet-alerts.md."
        )
    })?;
    if file.destinations.len() > MAX_DESTINATIONS {
        return Err(format!(
            "{CONFIG} lists more than {MAX_DESTINATIONS} destinations."
        ));
    }
    let mut names = HashSet::new();
    let mut destinations = Vec::new();
    for (index, entry) in file.destinations.into_iter().enumerate() {
        let at = format!("Destination {} in {CONFIG}", index + 1);
        if !is_name(&entry.name) {
            return Err(format!(
                "{at}: use a name of letters, digits and -, at most 64."
            ));
        }
        let at = format!("Destination {} in {CONFIG}", entry.name);
        if !names.insert(entry.name.clone()) {
            return Err(format!("{at} is listed twice."));
        }
        if crate::webhooks::destination(&entry.url).is_none() {
            return Err(format!(
                "{at}: use an https:// URL with a host name and a path."
            ));
        }
        let mut events = Vec::new();
        for name in &entry.events {
            if name == "*" {
                events.extend(Kind::ALL);
            } else {
                events.push(
                    Kind::named(name)
                        .ok_or_else(|| format!("{at}: there is no alert named {name:?}."))?,
                );
            }
        }
        events.sort();
        events.dedup();
        if events.is_empty() {
            return Err(format!("{at}: list the alerts it gets in events."));
        }
        let secret_path = entry.secret_file.as_ref().map(|file| folder.join(file));
        let secret = match (&entry.secret_file, &entry.secret) {
            (None, None) => None,
            _ if entry.channel == Channel::Slack => {
                return Err(format!("{at}: only a webhook takes a secret."));
            }
            (Some(_), Some(_)) => {
                return Err(format!("{at}: give secret_file or secret, not both."));
            }
            (None, Some(secret)) => {
                if !is_secret(secret) {
                    return Err(format!("{at}: use a secret of one line, up to 512 bytes."));
                }
                Some(secret.as_bytes().to_vec())
            }
            (Some(file), None) => {
                let file = folder.join(file);
                let what = format!("the secret file of {}", entry.name);
                private_file(&file, &what)?;
                let text = std::fs::read_to_string(&file)
                    .map_err(|_| format!("Could not read {what}."))?;
                let secret = text.trim();
                if !is_secret(secret) {
                    return Err(format!("{what} must hold one line of up to 512 bytes."));
                }
                Some(secret.as_bytes().to_vec())
            }
        };
        destinations.push(Destination {
            name: entry.name,
            channel: entry.channel,
            url: entry.url,
            events,
            secret,
            secret_path,
            private: entry.private,
        });
    }
    Ok(Config { destinations })
}

/// One line of up to 512 bytes, without spaces around it.
fn is_secret(text: &str) -> bool {
    (1..=512).contains(&text.len()) && text.trim() == text && !text.chars().any(char::is_control)
}

/// What the running alerts share with the fleet page.
#[derive(Default)]
pub(crate) struct Desk {
    /// The destinations in force.
    pub config: Arc<std::sync::RwLock<Config>>,
    /// How the hub reaches them, once it sends alerts at all.
    network: std::sync::OnceLock<Arc<dyn Network>>,
}

impl Desk {
    pub(crate) fn network(&self) -> Option<Arc<dyn Network>> {
        self.network.get().cloned()
    }

    #[cfg(test)]
    pub(crate) fn reach(&self, network: Arc<dyn Network>) {
        let _ = self.network.set(network);
    }
}

/// How long after its last report a Mac's low disk is taken to have ended. A Mac reports low disk
/// every five minutes while it lasts.
pub const DISK_STALE: i64 = 15 * 60;
/// The most single events kept for the next round when the database cannot take them.
pub const SINGLE_LIMIT: usize = 256;

/// What the hub has learnt from its events, for deciding what is raised now. Every map and list is
/// bounded by [`WATCH_LIMIT`] (single events by [`SINGLE_LIMIT`]).
#[derive(Default)]
pub(crate) struct Watch {
    /// Macs whose connection now is a single-use one (a disposable worker).
    single_use: HashSet<String>,
    /// Macs to remember (`true`) or forget (`false`) as having ended a single-use connection
    /// normally, which is no reason to report them offline. Kept in `alert_quiet`, so that a
    /// restarted hub knows too.
    quiet: Vec<(String, bool)>,
    /// Macs whose memory pressure is above normal, and since when.
    pressure: HashMap<String, (Option<String>, i64)>,
    /// Macs that have reported their memory level on their present connection. Until one has,
    /// the hub does not know whether an alert sent earlier is over.
    memory_known: HashSet<String>,
    /// Macs low on disk: their last report and the GiB left.
    disk: HashMap<String, (Option<String>, i64, Option<i64>)>,
    /// Settings files the hub refused and has not loaded since.
    settings: HashSet<String>,
    /// Whether samples, or events, cannot be written now.
    history_failed: bool,
    events_failed: bool,
    /// Single events not yet decided on, oldest first.
    single: Vec<(Kind, Subject, Option<i64>)>,
    /// How many of them the round under way has decided on: the first ones.
    claimed: usize,
    /// When the hub started, and when its HTTPS certificate expires.
    started: i64,
    certificate: Option<i64>,
    /// What the attention list shows beside the conditions.
    standing: attention::Standing,
}

/// Whether [`Watch::event`] looks at this event, so that the journal keeps it for the alerts.
pub(crate) fn uses(event: Event, detail: &Detail) -> bool {
    match event {
        Event::Connected
        | Event::Disconnected
        | Event::Removed
        | Event::HostRetired
        | Event::DeviceQuarantined
        | Event::DeviceAbsent
        | Event::DiskPressure
        | Event::Draining
        | Event::Resumed
        | Event::DeviceDeleted
        | Event::DevicePurged
        | Event::DeviceRecovered
        | Event::CleanupAbandoned
        | Event::CleanupRecovered
        | Event::PurgeFailed
        | Event::RecoveryFailed
        | Event::TargetMissed
        | Event::TargetMet
        | Event::DeviceForeign
        | Event::DeviceForeignState
        | Event::DeviceForeignEnded
        | Event::SimulatorProblem
        | Event::SimulatorRecovered
        | Event::HostRefused
        | Event::HostRefusalEnded
        | Event::MemoryPressure => detail.mac.is_some(),
        Event::Refused => detail.mac.is_some() && detail.reason.as_deref() == Some("token-expired"),
        Event::ReloadFailed
        | Event::Reloaded
        | Event::HistoryFailed
        | Event::HistoryRecovered
        | Event::EventsFailed
        | Event::EventsRecovered
        | Event::AlertFailed => true,
        _ => false,
    }
}

fn bounded_insert<V>(map: &mut HashMap<String, V>, key: &str, value: V) {
    if map.len() < WATCH_LIMIT || map.contains_key(key) {
        map.insert(key.to_owned(), value);
    }
}

/// The settings file a `config.*` event's reason names.
fn settings_file(reason: Option<&str>) -> String {
    match reason {
        Some("alerts-json") => CONFIG.to_owned(),
        Some("settings-json") => crate::settings::FILE.to_owned(),
        Some("launch-defaults-json") => crate::launch_defaults::FILE.to_owned(),
        Some("device-pools-json") => crate::fleet::pools::FILE.to_owned(),
        Some("hub-json") | None => "hub.json".to_owned(),
        Some(other) => other.to_owned(),
    }
}

/// What the live fleet looks like at one moment.
#[derive(Default)]
pub(crate) struct Live {
    /// The Macs of the fleet whose tokens may connect, by id, with their labels.
    pub macs: Vec<(String, String)>,
    /// The Macs connected now.
    pub connected: HashSet<String>,
    /// When each Mac was last seen.
    pub last_seen: HashMap<String, i64>,
    /// When this hub started: a Mac gone before then counts from here.
    pub started: i64,
    /// The bookings waiting now: the Mac of each, its label and how long it has waited.
    pub waiting: Vec<(String, Option<String>, i64)>,
    /// When the HTTPS certificate expires.
    pub certificate: Option<i64>,
}

/// What [`Watch::decide`] found, for [`apply`].
#[derive(Default)]
pub(crate) struct Decided {
    /// Lasting conditions that hold now. `mac.offline` here is checked against `alert_quiet`.
    pub lasting: Vec<(Kind, Subject, Option<i64>)>,
    /// Single events since the last successful round.
    pub single: Vec<(Kind, Subject, Option<i64>)>,
    /// Changes to `alert_quiet`.
    pub quiet: Vec<(String, bool)>,
    /// The labels of the Macs whose tokens may connect, for the message that one is back.
    pub labels: HashMap<String, String>,
    /// The Macs connected now: a stored `mac.offline` of one of them is over.
    pub connected: HashSet<String>,
    /// Stored alerts that do not hold now but may not be over either, so that they are neither
    /// cleared nor sent again: a memory level not yet reported, a pressure not yet five minutes
    /// old, low disk within [`DISK_STALE`] of the hub's start. By kind and subject key.
    pub keep: HashSet<(Kind, String)>,
}

impl Watch {
    /// The watch of a hub that starts at `started`, with the Macs it knows to be resting.
    pub(crate) fn begin(started: i64, history: &crate::history::History) -> Self {
        let mut watch = Self {
            started,
            ..Self::default()
        };
        let quiet = history
            .database()
            .prepare("SELECT host_id FROM alert_quiet LIMIT 4096")
            .and_then(|mut query| {
                let rows = query.query_map([], |row| row.get(0))?;
                rows.collect::<rusqlite::Result<_>>()
            });
        // Without the table's answer a resting Mac is listed as offline, which is all it changes.
        watch.standing.resting = quiet.unwrap_or_default();
        watch
    }

    /// Alerts reach destination `name` again.
    pub(crate) fn delivered(&mut self, name: &str) {
        self.standing.delivered(name, crate::fleet::now());
    }

    /// When destination `name` took an alert last, and when and why one was given up since.
    pub(crate) fn destination(&self, name: &str) -> (Option<i64>, Option<(i64, Option<String>)>) {
        let (delivered, failed) = self.standing.destination(name);
        let failed = failed.map(|(at, reason)| (at, reason.map(str::to_owned)));
        (delivered, failed)
    }

    /// Reads the events recorded since the last call.
    pub(crate) fn read(&mut self, shared: &Shared) {
        for (event, at, detail) in shared.notices.events.take_for_alerts() {
            self.event(event, at, &detail);
        }
    }

    fn single(&mut self, kind: Kind, subject: Subject, count: Option<i64>) {
        if self.single.len() >= SINGLE_LIMIT {
            // The Mac with the most gives up its oldest, so that none pushes out another's.
            let mut counts: HashMap<Option<&str>, usize> = HashMap::new();
            for (_, subject, _) in &self.single {
                *counts.entry(subject.mac.as_deref()).or_default() += 1;
            }
            let most = counts.into_iter().max_by_key(|(_, count)| *count);
            let oldest = most.and_then(|(mac, _)| {
                let of_mac = |(_, subject, _): &(Kind, Subject, _)| subject.mac.as_deref() == mac;
                self.single.iter().position(of_mac)
            });
            let oldest = oldest.unwrap_or(0);
            self.single.remove(oldest);
            if oldest < self.claimed {
                self.claimed -= 1;
            }
        }
        self.single.push((kind, subject, count));
    }

    fn quiet(&mut self, mac: &str, quiet: bool) {
        if self.quiet.len() >= WATCH_LIMIT {
            self.quiet.remove(0);
        }
        self.quiet.push((mac.to_owned(), quiet));
    }

    /// Takes in one event. One that is handled here has to be named in [`uses`] too.
    fn event(&mut self, event: Event, at: i64, detail: &Detail) {
        self.standing.event(event, at, detail);
        let mac = detail.mac.as_deref();
        let reason = detail.reason.as_deref();
        let subject = || Subject::of(detail);
        match (event, mac) {
            (Event::Connected, Some(mac)) => {
                if reason == Some("single-use") {
                    if self.single_use.len() < WATCH_LIMIT {
                        self.single_use.insert(mac.to_owned());
                    }
                } else {
                    self.single_use.remove(mac);
                }
                self.quiet(mac, false);
                self.standing.rest(mac, false);
                // The level is reported again on each connection.
                self.memory_known.remove(mac);
            }
            (Event::Disconnected, Some(mac)) => {
                // A disposable worker that closed its link when its one job was done is not
                // missed; one that went away or stopped answering is.
                if self.single_use.remove(mac) && reason == Some("closed") {
                    self.quiet(mac, true);
                    self.standing.rest(mac, true);
                }
                // The five minutes of pressure start again with the next report; an alert sent
                // already stays until a report of `normal`. Low disk ends by itself after
                // DISK_STALE without a report.
                self.pressure.remove(mac);
                self.memory_known.remove(mac);
            }
            (Event::Removed | Event::HostRetired, Some(mac)) => {
                self.quiet(mac, false);
                self.pressure.remove(mac);
                self.memory_known.remove(mac);
                self.disk.remove(mac);
            }
            // Only an expired token the hub could name a Mac by: an unknown token stays
            // anonymous, and a removed Mac was removed on purpose.
            (Event::Refused, Some(_)) if reason == Some("token-expired") => {
                self.single(Kind::MacRefused, subject(), None);
            }
            (
                Event::DeviceQuarantined
                | Event::CleanupAbandoned
                | Event::PurgeFailed
                | Event::RecoveryFailed,
                Some(_),
            ) => {
                let subject = subject().part(detail.device.as_deref().unwrap_or("unknown"));
                self.single(Kind::CleanupUnconfirmed, subject, None);
            }
            (Event::DeviceAbsent, Some(_)) => {
                let subject = subject().part(detail.device.as_deref().unwrap_or("unknown"));
                self.single(Kind::DeviceLost, subject, None);
            }
            (Event::TargetMissed, Some(_)) => {
                let baseline = detail.more.baseline.as_deref().unwrap_or("unknown");
                self.single(
                    Kind::PoolBelowTarget,
                    subject().part(baseline),
                    detail.number,
                );
            }
            (Event::DeviceForeign | Event::DeviceForeignState, Some(_)) => {
                let subject = subject().part(detail.device.as_deref().unwrap_or("unknown"));
                self.single(Kind::DeviceForeign, subject, None);
            }
            (Event::DiskPressure, Some(mac)) => {
                bounded_insert(
                    &mut self.disk,
                    mac,
                    (detail.label.clone(), at, detail.number),
                );
            }
            (Event::MemoryPressure, Some(mac)) => {
                if self.memory_known.len() < WATCH_LIMIT {
                    self.memory_known.insert(mac.to_owned());
                }
                if matches!(reason, Some("warning" | "critical")) {
                    let since = self.pressure.get(mac).map_or(at, |(_, since)| *since);
                    bounded_insert(&mut self.pressure, mac, (detail.label.clone(), since));
                } else {
                    self.pressure.remove(mac);
                }
            }
            (Event::ReloadFailed, _) => {
                if self.settings.len() < WATCH_LIMIT {
                    self.settings.insert(settings_file(reason));
                }
            }
            (Event::Reloaded, _) => {
                self.settings.remove(&settings_file(reason));
            }
            (Event::HistoryFailed, _) => self.history_failed = true,
            (Event::HistoryRecovered, _) => {
                self.history_failed = false;
                self.standing.history_over(self.history_failing());
            }
            (Event::EventsFailed, _) => self.events_failed = true,
            (Event::EventsRecovered, _) => {
                self.events_failed = false;
                self.standing.history_over(self.history_failing());
            }
            _ => {}
        }
    }

    /// Whether the history cannot be written now.
    pub(crate) fn history_failing(&self) -> bool {
        self.history_failed || self.events_failed
    }

    /// Forgets the single events: nobody is told of them.
    pub(crate) fn drop_single(&mut self) {
        self.claimed = 0;
        self.single.clear();
    }

    /// Takes the changes to `alert_quiet`.
    pub(crate) fn take_quiet(&mut self) -> Vec<(String, bool)> {
        std::mem::take(&mut self.quiet)
    }

    /// The single events [`apply`] has taken; newer ones stay.
    pub(crate) fn taken(&mut self, count: usize) {
        self.single
            .drain(..count.min(self.claimed).min(self.single.len()));
        self.claimed = 0;
    }

    /// What holds at `now`, given the live fleet. The single events stay until [`Watch::taken`].
    pub(crate) fn decide(&mut self, now: i64, live: &Live) -> Decided {
        let mut keep = HashSet::new();
        for (mac, _) in &live.macs {
            let pressing = self
                .pressure
                .get(mac)
                .is_some_and(|(_, since)| now - since < PRESSURE_FOR);
            if pressing || !self.memory_known.contains(mac) {
                keep.insert((Kind::MemoryPressure, mac.clone()));
            }
            // After a restart a Mac low on disk has DISK_STALE from the start to report again.
            if now - live.started <= DISK_STALE {
                keep.insert((Kind::LowDisk, mac.clone()));
            }
        }
        self.disk
            .retain(|_, (_, last, _)| now - *last <= DISK_STALE);
        self.claimed = self.single.len();
        Decided {
            lasting: self.conditions(now, live),
            single: self.single.clone(),
            quiet: self.take_quiet(),
            labels: live.macs.iter().cloned().collect(),
            connected: live.connected.clone(),
            keep,
        }
    }

    /// The conditions that hold at `now`, for the alerts and the attention list alike. A Mac that
    /// is offline may be a resting one, which each of them leaves out itself.
    fn conditions(&self, now: i64, live: &Live) -> Vec<(Kind, Subject, Option<i64>)> {
        let mut lasting = Vec::new();
        for (mac, label) in &live.macs {
            // Only a Mac that has been connected before can be missed, counting from when it
            // was last seen or, if that was before this hub started, from the start.
            let Some(seen) = live.last_seen.get(mac) else {
                continue;
            };
            if !live.connected.contains(mac) && now - (*seen).max(live.started) >= OFFLINE_AFTER {
                lasting.push((Kind::MacOffline, Subject::mac(mac, Some(label)), None));
            }
        }
        // A Mac that was removed, or whose token ended, is no longer watched, whatever it said last.
        let enrolled: HashSet<&str> = live.macs.iter().map(|(mac, _)| mac.as_str()).collect();
        for (mac, (label, since)) in &self.pressure {
            if enrolled.contains(mac.as_str()) && now - since >= PRESSURE_FOR {
                lasting.push((
                    Kind::MemoryPressure,
                    Subject::mac(mac, label.as_deref()),
                    None,
                ));
            }
        }
        for (mac, (label, last, gib)) in &self.disk {
            if enrolled.contains(mac.as_str()) && now - last <= DISK_STALE {
                lasting.push((Kind::LowDisk, Subject::mac(mac, label.as_deref()), *gib));
            }
        }
        let mut waited = HashSet::new();
        for (mac, label, seconds) in &live.waiting {
            if *seconds >= WAITING_FOR && waited.insert(mac.clone()) {
                lasting.push((
                    Kind::BookingWaiting,
                    Subject::mac(mac, label.as_deref()),
                    None,
                ));
            }
        }
        if let Some(expires) = live.certificate
            && expires - now <= CERTIFICATE_DUE
        {
            let days = (expires - now).div_euclid(24 * 60 * 60);
            lasting.push((Kind::Certificate, Subject::hub(), Some(days)));
        }
        for file in &self.settings {
            lasting.push((Kind::SettingsRefused, Subject::hub().part(file), None));
        }
        lasting
    }
}

/// A destination, and how many alerts of each kind it had held back in an hour.
type HeldBack = (String, Vec<(Kind, usize)>);

/// How many alerts each destination got this hour, and which were held back.
#[derive(Clone, Default)]
pub(crate) struct Budget {
    hour: i64,
    sent: HashMap<String, u32>,
    /// How many of them were about each Mac, by destination and Mac.
    about: HashMap<(String, String), u32>,
    /// The alerts held back from each destination, by kind; each counts once however often it
    /// is raised.
    held: HashMap<String, HashMap<Kind, HashSet<String>>>,
}

impl Budget {
    /// Whether `destination` may get one more alert this hour; counts it either way.
    fn take(&mut self, destination: &str, kind: Kind, subject: &Subject) -> bool {
        let sent = self.sent.entry(destination.to_owned()).or_default();
        let about = subject.mac.as_ref().map(|mac| {
            self.about
                .entry((destination.to_owned(), mac.clone()))
                .or_default()
        });
        if *sent < PER_HOUR && about.as_ref().is_none_or(|about| **about < PER_MAC) {
            *sent += 1;
            if let Some(about) = about {
                *about += 1;
            }
            return true;
        }
        let held = self
            .held
            .entry(destination.to_owned())
            .or_default()
            .entry(kind)
            .or_default();
        if held.len() < WATCH_LIMIT {
            held.insert(subject.key());
        }
        false
    }

    /// Starts a new hour at `now` if one has begun, returning what each destination had held
    /// back in the last: how many of each kind. `None` while the hour goes on.
    fn roll(&mut self, now: i64) -> Option<Vec<HeldBack>> {
        let hour = now.div_euclid(3600);
        if hour == self.hour {
            return None;
        }
        self.hour = hour;
        self.sent.clear();
        self.about.clear();
        std::mem::take(&mut self.held)
            .into_iter()
            .map(|(name, kinds)| {
                let mut kinds: Vec<(Kind, usize)> = kinds
                    .into_iter()
                    .map(|(kind, held)| (kind, held.len()))
                    .collect();
                kinds.sort();
                (name, kinds)
            })
            .collect::<Vec<_>>()
            .into()
    }
}

/// `text` safe to put in a Slack message: Slack reads `&`, `<` and `>` as markup.
fn slack_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// What one message says.
pub(crate) enum Message<'a> {
    Raised(Kind, &'a Subject, Option<i64>),
    Cleared(Kind, &'a Subject),
    /// The alerts held back in the last hour, by kind.
    Summary(&'a [(Kind, usize)]),
    Test,
}

/// The body of message `message` for `destination`, with delivery id `id`.
fn body(
    destination: &Destination,
    message: &Message,
    id: &str,
    at: i64,
    fleet: Option<&str>,
) -> Value {
    let link = fleet.map(|origin| format!("{}/fleet", origin.trim_end_matches('/')));
    match destination.channel {
        Channel::Slack => {
            let mut text = slack_escape(&match message {
                Message::Raised(kind, subject, count) => kind.sentence(subject, *count, false),
                Message::Cleared(kind, subject) => kind.sentence(subject, None, true),
                Message::Summary(held) => {
                    let total: usize = held.iter().map(|(_, count)| count).sum();
                    let kinds: Vec<String> = held
                        .iter()
                        .map(|(kind, count)| format!("{count} {}", kind.name()))
                        .collect();
                    format!(
                        "{total} more alerts in the last hour were held back to keep within \
                         {PER_HOUR} an hour, {PER_MAC} about one Mac: {}. Run `tether hub \
                         logs` to see what happened.",
                        kinds.join(", ")
                    )
                }
                Message::Test => Kind::Test.sentence(&Subject::hub(), None, false),
            });
            if let Some(link) = &link {
                text = format!("{text} <{link}|Open the fleet>");
            }
            json!({ "text": format!("Tether hub: {text}") })
        }
        Channel::Webhook => {
            let (state, kind, subject, count) = match message {
                Message::Raised(kind, subject, count) => {
                    ("raised", Some(*kind), Some(*subject), *count)
                }
                Message::Cleared(kind, subject) => ("cleared", Some(*kind), Some(*subject), None),
                Message::Summary(held) => {
                    let total: usize = held.iter().map(|(_, count)| count).sum();
                    ("summary", None, None, i64::try_from(total).ok())
                }
                Message::Test => ("test", Some(Kind::Test), None, None),
            };
            let mut body = json!({
                "event": format!("alert.{state}"),
                "delivery": id,
                "alert": kind.map(Kind::name),
                "occurred_at": at,
                "mac": subject.and_then(|subject| subject.mac.clone()),
                "label": subject.and_then(|subject| subject.label.clone()),
                "count": count,
                "fleet": link,
            });
            if let Some(part) = subject.and_then(|subject| subject.part.as_deref()) {
                let field = match kind {
                    Some(Kind::SettingsRefused) => "file",
                    Some(Kind::PoolBelowTarget) => "baseline",
                    _ => "device",
                };
                body[field] = json!(part);
            }
            if let Some((pool, slot)) = subject.and_then(|subject| subject.pool.as_ref()) {
                body["pool"] = json!(pool);
                body["slot"] = json!(slot);
            }
            if let Message::Summary(held) = message {
                body["held"] = held
                    .iter()
                    .map(|(kind, count)| (kind.name().to_owned(), json!(count)))
                    .collect::<serde_json::Map<_, _>>()
                    .into();
                body["see"] = json!("tether hub logs");
            }
            body
        }
    }
}

/// The most messages waiting in the queue; the oldest go first.
pub const QUEUE_LIMIT: i64 = 1000;

/// Queues `message` for `destination` under a new delivery id, which stays the same through
/// every attempt.
fn enqueue(
    database: &Connection,
    destination: &Destination,
    message: &Message,
    at: i64,
    fleet: Option<&str>,
) -> rusqlite::Result<()> {
    let id = uuid::Uuid::new_v4().to_string();
    let body = body(destination, message, &id, at, fleet);
    database.execute(
        "INSERT INTO alert_deliveries(delivery,destination,body,occurred_at,next_at,attempts)
         VALUES(?1,?2,?3,?4,?4,0)",
        params![id, destination.name, body.to_string().into_bytes(), at],
    )?;
    database.execute(
        "DELETE FROM alert_deliveries WHERE id<=(SELECT MAX(id) FROM alert_deliveries)-?1",
        [QUEUE_LIMIT],
    )?;
    Ok(())
}

/// Raises and clears alerts in the database and queues their messages, in one transaction.
/// Returns how many messages were queued.
pub(crate) fn apply(
    database: &mut Connection,
    config: &Config,
    budget: &mut Budget,
    now: i64,
    decided: Decided,
    fleet: Option<&str>,
) -> rusqlite::Result<usize> {
    let transaction = database.transaction()?;
    for (mac, quiet) in &decided.quiet {
        if *quiet {
            transaction.execute(
                "INSERT OR REPLACE INTO alert_quiet(host_id,since) VALUES(?1,?2)",
                params![mac, now],
            )?;
        } else {
            transaction.execute("DELETE FROM alert_quiet WHERE host_id=?1", [mac])?;
        }
    }
    if config.destinations.is_empty() {
        transaction.commit()?;
        return Ok(0);
    }
    let quiet: HashSet<String> = transaction
        .prepare("SELECT host_id FROM alert_quiet")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut queued = 0;
    let rolled = budget.roll(now);
    let new_hour = rolled.is_some();
    for (name, held) in rolled.unwrap_or_default() {
        if let Some(destination) = config.named(&name) {
            enqueue(
                &transaction,
                destination,
                &Message::Summary(&held),
                now,
                fleet,
            )?;
            queued += 1;
        }
    }
    // Queues `message` for every destination that wants `kind` and has room this hour; returns
    // whether any did.
    let mut send = |transaction: &Connection,
                    budget: &mut Budget,
                    kind: Kind,
                    subject: &Subject,
                    message: &Message|
     -> rusqlite::Result<bool> {
        let mut any = false;
        for destination in config.destinations.iter().filter(|d| d.wants(kind)) {
            if budget.take(&destination.name, kind, subject) {
                enqueue(transaction, destination, message, now, fleet)?;
                queued += 1;
                any = true;
            }
        }
        Ok(any)
    };
    let lasting: Vec<_> = decided
        .lasting
        .into_iter()
        .filter(|(kind, subject, _)| {
            *kind != Kind::MacOffline
                || !subject.mac.as_ref().is_some_and(|mac| quiet.contains(mac))
        })
        .collect();
    // A lasting alert that no longer holds has cleared, unless it may still hold. Only a Mac
    // coming back is told: a Mac that is away keeps its `mac.offline` (after a restart it is not
    // raised again for two minutes), and one removed or whose token ended goes without a word.
    let now_raised: HashSet<(&str, String)> = lasting
        .iter()
        .map(|(kind, subject, _)| (kind.name(), subject.key()))
        .collect();
    let stored: Vec<(String, String)> = transaction
        .prepare("SELECT kind,subject FROM alert_state")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (name, key) in stored {
        let Some(kind) = Kind::named(&name).filter(|kind| kind.lasting()) else {
            continue;
        };
        if now_raised.contains(&(kind.name(), key.clone())) {
            continue;
        }
        let enrolled = decided.labels.contains_key(&key);
        let back = kind == Kind::MacOffline && decided.connected.contains(&key);
        let away = kind == Kind::MacOffline && enrolled && !back;
        if away || (enrolled && decided.keep.contains(&(kind, key.clone()))) {
            continue;
        }
        transaction.execute(
            "DELETE FROM alert_state WHERE kind=?1 AND subject=?2",
            params![name, key],
        )?;
        if back && !quiet.contains(&key) {
            let subject = Subject::mac(&key, decided.labels.get(&key).map(String::as_str));
            send(
                &transaction,
                budget,
                kind,
                &subject,
                &Message::Cleared(kind, &subject),
            )?;
        }
    }
    for (kind, subject, count) in lasting.iter().chain(&decided.single) {
        let last: Option<i64> = transaction
            .query_row(
                "SELECT last_sent FROM alert_state WHERE kind=?1 AND subject=?2",
                params![kind.name(), subject.key()],
                |row| row.get(0),
            )
            .optional()?;
        if last.is_some_and(|last| now - last < REPEAT_AFTER) {
            continue;
        }
        // Only an alert that went out counts as sent: one held back by every destination's
        // hourly limit is raised again once there is room.
        if send(
            &transaction,
            budget,
            *kind,
            subject,
            &Message::Raised(*kind, subject, *count),
        )? {
            transaction.execute(
                "INSERT INTO alert_state(kind,subject,raised_at,last_sent) VALUES(?1,?2,?3,?3)
                 ON CONFLICT(kind,subject) DO UPDATE SET last_sent=?3",
                params![kind.name(), subject.key(), now],
            )?;
        }
    }
    // Single events are kept a day past their last message, to send each once a day at most.
    // Pruned once an hour, so that a quiet round writes nothing.
    if new_hour {
        transaction.execute(
            "DELETE FROM alert_state WHERE last_sent<?1",
            [now - 2 * REPEAT_AFTER],
        )?;
    }
    transaction.commit()?;
    Ok(queued)
}

/// The bookings waiting now: the Mac of each, its label and how long it has waited.
fn waiting(
    shared: &Shared,
    labels: &HashMap<String, String>,
) -> Vec<(String, Option<String>, i64)> {
    let waits = shared.bookings.waits();
    waits
        .into_iter()
        .map(|(mac, seconds)| {
            let label = labels.get(&mac).cloned();
            (mac, label, seconds)
        })
        .collect()
}

/// The live fleet now, for a hub that started at `started`. Never call it while holding the watch.
fn live(shared: &Shared, started: i64, certificate: Option<i64>) -> Live {
    let macs = shared.enrolled_hosts();
    let labels: HashMap<String, String> = macs.iter().cloned().collect();
    Live {
        waiting: waiting(shared, &labels),
        macs,
        connected: shared.connected_hosts().into_iter().collect(),
        last_seen: shared.history.last_seen(),
        started,
        certificate,
    }
}

/// What decides whether `alerts.json` changed: the file's and each secret file's identity,
/// size, mode and change times.
type Stamp = Vec<Option<(u64, u64, u32, i64, i64, i64, i64)>>;

fn stamp(folder: &Path, config: &Config) -> Stamp {
    let one = |path: &Path| {
        let metadata = std::fs::metadata(path).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Some((
                metadata.ino(),
                metadata.len(),
                metadata.mode(),
                metadata.mtime(),
                metadata.mtime_nsec(),
                metadata.ctime(),
                metadata.ctime_nsec(),
            ))
        }
        #[cfg(not(unix))]
        {
            let modified = metadata.modified().ok()?;
            let since = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
            Some((
                0,
                metadata.len(),
                0,
                since.as_secs() as i64,
                since.subsec_nanos().into(),
                0,
                0,
            ))
        }
    };
    std::iter::once(one(&folder.join(CONFIG)))
        .chain(
            config
                .destinations
                .iter()
                .filter_map(|destination| destination.secret_path.as_deref())
                .map(one),
        )
        .collect()
}

/// Tells the destinations that want `history.failing`, straight from memory: the queue is in
/// the database that is failing. Each gets one message, tried a few times.
fn history_failing(
    shared: &Arc<Shared>,
    config: &Config,
    network: &Arc<dyn Network>,
    budget: &mut Budget,
) {
    let subject = Subject::hub();
    for destination in config
        .destinations
        .iter()
        .filter(|d| d.wants(Kind::HistoryFailing))
    {
        if !budget.take(&destination.name, Kind::HistoryFailing, &subject) {
            continue;
        }
        let (shared, network, destination) = (shared.clone(), network.clone(), destination.clone());
        let fleet = shared.fleet().public_origin;
        tokio::spawn(async move {
            let id = uuid::Uuid::new_v4().to_string();
            let hub = Subject::hub();
            let message = Message::Raised(Kind::HistoryFailing, &hub, None);
            let body = body(
                &destination,
                &message,
                &id,
                crate::fleet::now(),
                fleet.as_deref(),
            )
            .to_string();
            let mut sent = Sent::Retry;
            for delay in [0, 15, 60, 300] {
                tokio::select! {
                    () = shared.shutdown.cancelled() => return,
                    () = tokio::time::sleep(Duration::from_secs(delay)) => {}
                }
                sent = delivery::send(
                    network.as_ref(),
                    &destination,
                    &id,
                    body.as_bytes(),
                    crate::fleet::now(),
                )
                .await;
                if sent != Sent::Retry {
                    break;
                }
            }
            if sent != Sent::Delivered {
                delivery::failed(&shared, &destination.name, sent.code());
            }
        });
    }
}

/// What the alert loop carries from one round to the next.
pub(crate) struct Rounds {
    budget: Budget,
    /// When this hub started.
    started: i64,
    /// When `history.failing` was last sent.
    history_sent: Option<i64>,
    /// Whether the last round could not be applied, so that the log says so once per failure.
    unqueued: bool,
}

impl Rounds {
    pub(crate) fn new(started: i64) -> Self {
        Self {
            budget: Budget::default(),
            started,
            history_sent: None,
            unqueued: false,
        }
    }

    /// One round at `now`: reads the events recorded since the last, decides what holds against
    /// the live fleet and queues the messages. Returns how many were queued, or `None` if the
    /// database refused the round, which then changes nothing.
    pub(crate) async fn round(
        &mut self,
        shared: &Arc<Shared>,
        config: &Config,
        network: &Arc<dyn Network>,
        certificate: Option<i64>,
        now: i64,
    ) -> Option<usize> {
        let failing = {
            let mut watch = shared.watch();
            watch.read(shared);
            watch.certificate = certificate;
            watch.history_failing()
        };
        let decided = if config.destinations.is_empty() {
            // Nobody to tell: keep what lasts, forget the single events.
            self.history_sent = None;
            let mut watch = shared.watch();
            watch.drop_single();
            Decided {
                quiet: watch.take_quiet(),
                ..Decided::default()
            }
        } else {
            if failing {
                if self
                    .history_sent
                    .is_none_or(|sent| now - sent >= REPEAT_AFTER)
                {
                    self.history_sent = Some(now);
                    history_failing(shared, config, network, &mut self.budget);
                }
            } else {
                self.history_sent = None;
            }
            let live = live(shared, self.started, certificate);
            shared.watch().decide(now, &live)
        };
        if decided.quiet.is_empty() && config.destinations.is_empty() {
            return Some(0);
        }
        let single = decided.single.len();
        let quiet = decided.quiet.clone();
        let writer = shared.clone();
        let fleet = shared.fleet().public_origin;
        let current = config.clone();
        // A round the database refused changes nothing: the hour's count and summary stay.
        let before = self.budget.clone();
        let mut moved = std::mem::take(&mut self.budget);
        let (result, back) = tokio::task::spawn_blocking(move || {
            let result = apply(
                &mut writer.history.database(),
                &current,
                &mut moved,
                now,
                decided,
                fleet.as_deref(),
            );
            (result, moved)
        })
        .await
        .unwrap_or_else(|_| (Err(rusqlite::Error::InvalidQuery), Budget::default()));
        match result {
            Ok(queued) => {
                self.budget = back;
                shared.watch().taken(single);
                self.unqueued = false;
                Some(queued)
            }
            Err(_) => {
                self.budget = before;
                // Keep the single events and quiet changes for the next round, within bounds.
                let mut watch = shared.watch();
                for (mac, quiet) in quiet {
                    watch.quiet(&mac, quiet);
                }
                drop(watch);
                if !self.unqueued {
                    crate::log_open(crate::LogLevel::Error, "could not queue alerts");
                }
                self.unqueued = true;
                None
            }
        }
    }
}

/// The state of `alerts.json` between two looks at it.
#[derive(Default)]
struct Reload {
    /// What the last configuration that loaded was read from.
    seen: Option<Stamp>,
    /// Whether the file was ever tried.
    tried: bool,
    /// What was wrong the last time, while the file is refused.
    refused: Option<String>,
}

impl Reload {
    /// The configuration to use from now on, when the file or a secret changed and loads. A
    /// refused file is tried again each time, since what is wrong with it can end without a
    /// change to it, such as the mode of a secret file it names; each reason is said once.
    fn look(&mut self, shared: &Shared, folder: &Path, current: &Config) -> Option<Config> {
        let before = stamp(folder, current);
        if self.refused.is_none() && self.seen.as_ref() == Some(&before) {
            return None;
        }
        let first = !std::mem::replace(&mut self.tried, true);
        match load(folder) {
            Ok(loaded) => {
                if !first {
                    shared.notices.events.record_detail(
                        Event::Reloaded,
                        None,
                        Detail::default().reason("alerts-json"),
                    );
                }
                self.refused = None;
                // A file that changed while it was read is read again at the next look.
                self.seen =
                    Some(stamp(folder, &loaded)).filter(|after| after.first() == before.first());
                Some(loaded)
            }
            Err(message) => {
                if self.refused.as_ref() != Some(&message) {
                    shared.notices.events.record_detail(
                        Event::ReloadFailed,
                        None,
                        Detail::default().reason("alerts-json"),
                    );
                    crate::log_error(&message);
                    self.refused = Some(message);
                }
                None
            }
        }
    }
}

/// Runs the alerts until the hub stops: reloads `alerts.json` when it or a secret file changes,
/// decides what is raised every few seconds, and wakes the senders when it queued a message.
pub(crate) async fn run(
    shared: Arc<Shared>,
    https: Option<tokio::sync::watch::Receiver<Value>>,
    network: Arc<dyn Network>,
) {
    let folder = shared.history.path().parent().map(Path::to_path_buf);
    let Some(folder) = folder else { return };
    let config = shared.alerts.config.clone();
    let _ = shared.alerts.network.set(network.clone());
    let (wake, woken) = tokio::sync::watch::channel(0u64);
    let sender = tokio::spawn(delivery::run(
        shared.clone(),
        config.clone(),
        network.clone(),
        woken,
    ));
    let mut rounds = Rounds::new(crate::fleet::now());
    let mut reload = Reload::default();
    let mut tick = tokio::time::interval(TICK);
    loop {
        tokio::select! {
            () = shared.shutdown.cancelled() => break,
            _ = tick.tick() => {}
        }
        // Reload when the file or a secret changed; keep the last good one.
        let current = config.read().unwrap_or_else(|e| e.into_inner()).clone();
        // Until a file loads the senders wait: nothing queued is sent or dropped.
        if let Some(loaded) = reload.look(&shared, &folder, &current) {
            *config.write().unwrap_or_else(|e| e.into_inner()) = loaded;
            wake.send_modify(|count| *count += 1);
        }
        let current = config.read().unwrap_or_else(|e| e.into_inner()).clone();
        let certificate = https
            .as_ref()
            .and_then(|status| status.borrow()["expires"].as_i64());
        let queued = rounds
            .round(
                &shared,
                &current,
                &network,
                certificate,
                crate::fleet::now(),
            )
            .await;
        if queued.is_some_and(|queued| queued > 0) {
            wake.send_modify(|count| *count += 1);
        }
    }
    sender.abort();
}

/// `tether-hub alerts list|check|test <name>` for the state folder `folder`.
pub(crate) async fn command(
    operation: &crate::command::AlertsOperation,
    folder: &Path,
    out: &mut impl std::io::Write,
) -> Result<(), String> {
    use crate::command::AlertsOperation;
    let config = load(folder)?;
    let write = |out: &mut dyn std::io::Write, line: String| {
        writeln!(out, "{line}").map_err(|error| error.to_string())
    };
    match operation {
        AlertsOperation::Check => write(
            out,
            format!(
                "{CONFIG} is valid: {} destination{}.",
                config.destinations.len(),
                if config.destinations.len() == 1 {
                    ""
                } else {
                    "s"
                }
            ),
        ),
        AlertsOperation::List => {
            if config.destinations.is_empty() {
                return write(
                    out,
                    format!(
                        "No alert destinations. List them in {CONFIG}; see docs/fleet-alerts.md."
                    ),
                );
            }
            for destination in &config.destinations {
                let events: Vec<&str> = destination.events.iter().map(|kind| kind.name()).collect();
                write(
                    out,
                    format!(
                        "{}\t{}\t{}\t{}{}",
                        destination.name,
                        destination.channel.name(),
                        destination.host(),
                        events.join(","),
                        if destination.private { "\tprivate" } else { "" }
                    ),
                )?;
            }
            Ok(())
        }
        AlertsOperation::Test(name) => {
            let destination = config
                .named(name)
                .ok_or_else(|| format!("{CONFIG} has no destination named {name:?}."))?;
            let network = delivery::Internet::new()
                .map_err(|_| "Could not set up TLS for alerts.".to_owned())?;
            let sent = test(&network, destination, None).await;
            write(out, told(name, sent)?)
        }
    }
}

/// What became of a test alert to `name`, in a sentence.
pub(crate) fn told(name: &str, sent: Sent) -> Result<String, String> {
    Err(match sent {
        Sent::Delivered => return Ok(format!("Sent a test alert to {name}.")),
        Sent::Retry => format!("{name} did not answer in time, or answered with a server error."),
        Sent::Rejected => format!(
            "{name} turned the test alert away or answered with a redirect, which is not followed."
        ),
        Sent::Private => format!(
            "{name} is on a private address; add \"private\": true to it in {CONFIG} if that is intended."
        ),
    })
}

/// Sends a test alert to `destination` now, outside the queue.
pub(crate) async fn test(
    network: &dyn Network,
    destination: &Destination,
    fleet: Option<&str>,
) -> Sent {
    let now = crate::fleet::now();
    let id = uuid::Uuid::new_v4().to_string();
    let body = body(destination, &Message::Test, &id, now, fleet);
    delivery::send(network, destination, &id, body.to_string().as_bytes(), now).await
}

//! What whoever runs the hub needs to look back on: typed events kept across restarts
//! ([`events`]), who holds and waits for devices and how much they were used ([`usage`]), and
//! alerts sent to a chat or a webhook when something needs a person ([`alerts`]).
//!
//! Recording never waits for the database and never fails a request. Events go into the
//! journal's bounded queue (see [`crate::journal`]); once a second the maintenance task writes
//! them in one transaction. When the database cannot be written the events stay in memory, within
//! the bound, and the failure is said once. Nothing here holds free text: only typed names, ids
//! and labels that exist for the purpose, enumerated reason codes and numbers.

pub(crate) mod bookings;
pub(crate) mod events;
pub(crate) mod host_events;
pub(crate) mod usage;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::fleet::Shared;
use crate::journal::{Detail, Event};

/// How much the hub writes to its log (standard error).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    /// Failures only.
    Error,
    /// What needs a look as well: a setting that is not used, a file that cannot be read.
    Warn,
    /// What the hub does, as it always has.
    #[default]
    Info,
    /// Every recorded event as well, by name and ids.
    Debug,
}

impl LogLevel {
    /// Reads a level; `label` names the setting in the refusal.
    pub fn parse(text: &str, label: &str) -> Result<Self, String> {
        [Self::Error, Self::Warn, Self::Info, Self::Debug]
            .into_iter()
            .find(|level| level.word() == text)
            .ok_or_else(|| format!("{label} is error, warn, info or debug."))
    }

    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
        }
    }
}

/// How long the hub keeps its operational history, and how much it logs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Days of events to keep (1 to 365); at most [`events::MAX_ROWS`] rows either way.
    pub event_days: u32,
    /// Days of finished bookings and refusal counts to keep (1 to 400).
    pub usage_days: u32,
    pub log_level: LogLevel,
}

pub const DEFAULT_EVENT_DAYS: u32 = 30;
pub const DEFAULT_USAGE_DAYS: u32 = 90;

impl Default for Settings {
    fn default() -> Self {
        Self {
            event_days: DEFAULT_EVENT_DAYS,
            usage_days: DEFAULT_USAGE_DAYS,
            log_level: LogLevel::default(),
        }
    }
}

impl Settings {
    /// Reads the settings as given on the command line or in the environment.
    pub fn parse(
        event_days: Option<&str>,
        usage_days: Option<&str>,
        log_level: Option<&str>,
    ) -> Result<Self, String> {
        Ok(Self {
            event_days: event_days.map_or(Ok(DEFAULT_EVENT_DAYS), |text| {
                self::event_days(text, "--event-days")
            })?,
            usage_days: usage_days.map_or(Ok(DEFAULT_USAGE_DAYS), |text| {
                self::usage_days(text, "--usage-days")
            })?,
            log_level: log_level.map_or(Ok(LogLevel::default()), |text| {
                LogLevel::parse(text, "--log-level")
            })?,
        })
    }
}

/// Reads how many days of events to keep; `label` names the setting in the refusal.
pub fn event_days(text: &str, label: &str) -> Result<u32, String> {
    days(text, 365, label)
}

/// Reads how many days of usage to keep; `label` names the setting in the refusal.
pub fn usage_days(text: &str, label: &str) -> Result<u32, String> {
    days(text, 400, label)
}

fn days(text: &str, most: u32, label: &str) -> Result<u32, String> {
    text.trim()
        .parse::<u32>()
        .ok()
        .filter(|days| (1..=most).contains(days))
        .ok_or_else(|| format!("{label} is a whole number of days from 1 to {most}."))
}

/// The most connections whose close reason is remembered until the Mac's link is gone.
const CLOSING_LIMIT: usize = 1024;

/// The hub's live operational state.
#[derive(Default)]
pub(crate) struct Operations {
    pub(crate) settings: Settings,
    /// Why each closing Mac connection ended, until `worker.disconnected` is recorded.
    closing: Mutex<HashMap<u64, &'static str>>,
    /// The events each Mac reported this minute.
    pub(crate) reports: host_events::Reports,
    /// Whether the last write of events failed.
    failing: AtomicBool,
    /// How often events were saved, for those who follow them.
    pub(crate) saved: AtomicU64,
    /// How many follow the events, for each person.
    pub(crate) listeners: crate::http::listening::Listeners,
    /// Finished grants and refusal counts waiting for the writer.
    usage: Mutex<usage::Pending>,
    /// Connect figures per Mac and model, read at most once a minute.
    pub(crate) figures: Mutex<usage::Figures>,
}

impl Operations {
    pub(crate) fn new(settings: Settings) -> Self {
        Self {
            settings,
            ..Self::default()
        }
    }

    /// Notes why Mac connection `connection` ends, for its `worker.disconnected` event.
    pub(crate) fn closing(&self, connection: u64, reason: &'static str) {
        let mut closing = self.closing.lock().unwrap_or_else(|e| e.into_inner());
        // The first reason stands: the control channel ends with a generic one after `enforce`
        // or `sweep` has said why it closes the connection.
        if closing.len() < CLOSING_LIMIT || closing.contains_key(&connection) {
            closing.entry(connection).or_insert(reason);
        }
    }

    /// Counts a direct refusal that carries no booking ID.
    pub(crate) fn refused(&self, token: Option<&str>, reason: &'static str) {
        self.usage
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .refusal(crate::fleet::now().div_euclid(3600), token, reason);
    }

    /// A request rejected before admission, or the terminal outcome of a wait with no grant.
    fn ungranted(
        &self,
        request: &bookings::Requested,
        token: Option<&str>,
        waited: Option<&'static str>,
        reason: &'static str,
    ) {
        let outcome = match waited {
            Some("expired") => "queue-expired",
            Some("cancelled") => "cancelled-before-grant",
            Some("ended") => "interrupted-before-grant",
            _ => "declined",
        };
        self.usage
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ungranted(usage::Attempt {
                request: request.clone(),
                ended: crate::fleet::now(),
                token: token.map(str::to_owned),
                outcome,
                reason,
                queued: waited.is_some(),
            });
    }

    /// Queues the usage row of a grant that finished now.
    pub(crate) fn finished(
        &self,
        facts: &bookings::Facts,
        ending: bookings::Ending,
        reason: &'static str,
    ) {
        let now = crate::fleet::now();
        let queue = ending.queue_ms.unwrap_or(0);
        let held_ms = ending.granted_ms.unwrap_or_else(|| {
            (u64::try_from(now - ending.created).unwrap_or(0) * 1000).saturating_sub(queue)
        });
        self.usage
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .grant(usage::Grant {
                started: ending.created,
                ended: now,
                facts: facts.clone(),
                outcome: ending.outcome,
                reason,
                ending,
                held_ms,
            });
    }

    /// Completes the original booking's cleanup without counting another grant.
    pub(crate) fn cleanup(
        &self,
        request: &bookings::Requested,
        generation: uuid::Uuid,
        result: bookings::Cleanup,
    ) {
        self.usage
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cleanup(request.hash.clone(), generation, result);
    }

    /// Queues the row of a device session that was no booking.
    pub(crate) fn session(
        &self,
        facts: bookings::Facts,
        started: i64,
        ended: i64,
        reason: &'static str,
    ) {
        self.usage
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .grant(usage::Grant {
                started,
                ended,
                facts,
                outcome: "ended",
                reason,
                ending: bookings::Ending::default(),
                held_ms: u64::try_from(ended - started).unwrap_or(0) * 1000,
            });
    }

    /// The reason noted for `connection`, once.
    pub(crate) fn close_reason(&self, connection: u64) -> Option<&'static str> {
        self.closing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&connection)
    }
}

/// Why a token for the operational history cannot be made, if it cannot: only an administrator
/// may make one, and it does nothing else.
pub(crate) fn token_refusal(
    admin: bool,
    operations: bool,
    other_scope: bool,
) -> Option<&'static str> {
    match (operations, admin, other_scope) {
        (false, ..) => None,
        (true, false, _) => {
            Some("Only administrators can create tokens that read the operational history.")
        }
        (true, true, true) => Some(
            "A token that reads the operational history cannot also write builds, control virtual devices or connect a Mac. Create a separate token for each.",
        ),
        (true, true, false) => None,
    }
}

/// The reason code for how a Mac's control link ended, from the words the hub logs.
pub(crate) fn close_code(ended: &str) -> &'static str {
    match ended {
        "closed the link" => "closed",
        "went away" => "went-away",
        "was disconnected" => "disconnected",
        "stopped answering" => "unresponsive",
        "sent an unreadable message" => "unreadable",
        _ => "other",
    }
}

/// Writes the events waiting in the journal (all of them when `now` is None, as the hub stops),
/// and removes old ones once an hour. Blocks on the database: call it from a blocking task.
pub(crate) fn write(shared: &Shared, now: Option<i64>, prune: bool) {
    let journal = &shared.notices.events;
    let operations = &shared.operations;
    operations
        .reports
        .close(journal, now.map(|_| tokio::time::Instant::now()));
    let (batch, dropped) = {
        let mut pending = operations.usage.lock().unwrap_or_else(|e| e.into_inner());
        (pending.take(), std::mem::take(&mut pending.dropped))
    };
    if dropped > 0 {
        journal.record_detail(
            Event::Dropped,
            None,
            Detail::default()
                .reason("usage")
                .number(i64::try_from(dropped).unwrap_or(i64::MAX)),
        );
    }
    let records = journal.take(now);
    let at = now.unwrap_or_else(crate::fleet::now);
    let mut database = shared.history.database();
    // Events and usage are saved in one transaction: when it fails, nothing of it was saved, so
    // putting everything back writes nothing twice.
    let saved = if records.is_empty() && batch.is_empty() {
        Ok(())
    } else {
        (|| {
            let transaction = database.transaction()?;
            events::insert(&transaction, &records)?;
            batch.insert(&transaction)?;
            transaction.commit()
        })()
    };
    if let Err(error) = saved {
        drop(database);
        journal.restore(records);
        operations
            .usage
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .restore(batch);
        failed(shared, &error);
        return;
    }
    if !records.is_empty() {
        operations.saved.fetch_add(1, Ordering::Release);
    }
    // Removing old rows saves nothing new: a failure is reported, and nothing is put back.
    let pruned = if prune {
        events::prune(&database, at, operations.settings.event_days)
            .and_then(|()| usage::prune(&database, at, operations.settings.usage_days))
    } else {
        Ok(())
    };
    drop(database);
    match pruned {
        Ok(()) => {
            if operations.failing.swap(false, Ordering::Relaxed) {
                journal.record(Event::EventsRecovered, None);
                crate::log_open(
                    crate::LogLevel::Info,
                    "writing the event history works again",
                );
            }
        }
        Err(error) => failed(shared, &error),
    }
}

/// What `status` and `logs` say when the running hub reports, in its status, that it cannot write
/// the event history.
pub(crate) const HISTORY_FAILING: &str = "The hub cannot write its event history now: recent events are kept in memory and \
     written once it can. Check the hub's log.";

/// [`HISTORY_FAILING`] when the status `status` says so.
pub(crate) fn history_warning(status: &serde_json::Value) -> Option<&'static str> {
    (status["eventHistory"]["failing"] == true).then_some(HISTORY_FAILING)
}

/// Says once that the event history cannot be written, until it can again.
fn failed(shared: &Shared, error: &rusqlite::Error) {
    if !shared.operations.failing.swap(true, Ordering::Relaxed) {
        shared
            .notices
            .events
            .record_detail(Event::EventsFailed, None, Detail::default());
        crate::log_error(&format!("could not write the event history: {error}"));
    }
}

impl Operations {
    /// Whether the last write of the event history failed.
    pub(crate) fn failing(&self) -> bool {
        self.failing.load(Ordering::Relaxed)
    }
}

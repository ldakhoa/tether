//! Usage: one row per finished booking, requests without grants, and hourly refusal counts kept for
//! `--usage-days` (90 by default) and read by `tether-hub usage`, `GET /api/operations/usage`,
//! `tether-fleet bookings stats --since` and the connect times in `devices explain`.
//!
//! The same table holds the device sessions that were no booking, for the list of sessions
//! (`GET /api/account/sessions`). Every figure here counts bookings alone.
//!
//! The rows hold ids, model, pool and platform names, codes and milliseconds. Deleting a member or a
//! token keeps the figures; the names are only ever looked up from `hub.json`, so they go with it.

use std::collections::{BTreeMap, HashMap, VecDeque};

use rusqlite::{Connection, params};
use serde::Serialize;
use serde_json::{Value, json};

use super::bookings::{Cleanup, Ending, Facts, Requested, WorkerStart};

/// The most finished grants kept, whatever their age.
pub const MAX_GRANT_ROWS: i64 = 200_000;
/// The most finished grants waiting for the writer; more are counted as dropped.
const QUEUE_LIMIT: usize = 1024;
/// The most distinct (hour, token, reason) refusal counts waiting for the writer.
const REFUSAL_KEYS: usize = 1024;
/// The token of refusals that came without a device token.
pub(crate) const NO_TOKEN: &str = "-";
/// The fewest samples a percentile is reported from.
pub const MIN_SAMPLES: usize = 5;

/// A finished grant, waiting for the writer.
#[derive(Clone, Debug)]
pub(crate) struct Grant {
    pub started: i64,
    pub ended: i64,
    pub facts: Facts,
    pub outcome: &'static str,
    pub reason: &'static str,
    pub ending: Ending,
    pub held_ms: u64,
}

/// A request rejected at admission or ended without a grant. Never a device session.
#[derive(Clone, Debug)]
pub(crate) struct Attempt {
    pub request: Requested,
    pub ended: i64,
    pub token: Option<String>,
    pub outcome: &'static str,
    pub reason: &'static str,
    pub queued: bool,
}

/// The hour, the token and the reason that refusals are counted by.
pub(crate) type Refusal = (i64, String, &'static str);

#[derive(Default)]
pub(crate) struct Pending {
    grants: VecDeque<Grant>,
    cleanups: HashMap<(String, uuid::Uuid), Cleanup>,
    attempts: HashMap<String, Attempt>,
    refusals: HashMap<Refusal, u64>,
    pub(crate) dropped: u64,
}

impl Pending {
    pub(crate) fn grant(&mut self, grant: Grant) {
        if self.grants.len() >= QUEUE_LIMIT {
            self.dropped += 1;
        } else {
            self.grants.push_back(grant);
        }
    }

    pub(crate) fn cleanup(&mut self, hash: String, generation: uuid::Uuid, result: Cleanup) {
        let key = (hash, generation);
        if matches!(result, Cleanup::Pending(_)) || self.cleanups.contains_key(&key) {
            return;
        }
        if self.cleanups.len() >= QUEUE_LIMIT {
            self.dropped += 1;
        } else {
            self.cleanups.insert(key, result);
        }
    }

    pub(crate) fn ungranted(&mut self, attempt: Attempt) {
        if let Some(earlier) = self.attempts.get_mut(&attempt.request.hash) {
            // A retry may have reached the queue after an earlier admission refusal.
            if !earlier.queued && attempt.queued {
                *earlier = attempt;
            }
        } else if self.attempts.len() < QUEUE_LIMIT {
            self.attempts.insert(attempt.request.hash.clone(), attempt);
        } else {
            self.dropped += 1;
        }
    }

    pub(crate) fn refusal(&mut self, hour: i64, token: Option<&str>, reason: &'static str) {
        let key = (hour, token.unwrap_or(NO_TOKEN).to_owned(), reason);
        if let Some(count) = self.refusals.get_mut(&key) {
            *count += 1;
        } else if self.refusals.len() < REFUSAL_KEYS {
            self.refusals.insert(key, 1);
        } else {
            self.dropped += 1;
        }
    }

    pub(crate) fn take(&mut self) -> Batch {
        Batch {
            grants: self.grants.drain(..).collect(),
            cleanups: std::mem::take(&mut self.cleanups),
            attempts: self.attempts.drain().map(|(_, value)| value).collect(),
            refusals: self.refusals.drain().collect(),
        }
    }

    /// Puts back what could not be written, within the bounds.
    pub(crate) fn restore(&mut self, batch: Batch) {
        let newer = std::mem::take(&mut self.grants);
        for grant in batch.grants.into_iter().chain(newer) {
            self.grant(grant);
        }
        let newer = std::mem::take(&mut self.cleanups);
        for ((hash, generation), result) in batch.cleanups.into_iter().chain(newer) {
            self.cleanup(hash, generation, result);
        }
        let newer = std::mem::take(&mut self.attempts);
        for attempt in batch.attempts.into_iter().chain(newer.into_values()) {
            self.ungranted(attempt);
        }
        for (key, count) in batch.refusals {
            if let Some(existing) = self.refusals.get_mut(&key) {
                *existing += count;
            } else if self.refusals.len() < REFUSAL_KEYS {
                self.refusals.insert(key, count);
            } else {
                self.dropped += count;
            }
        }
    }
}

pub(crate) struct Batch {
    pub grants: Vec<Grant>,
    cleanups: HashMap<(String, uuid::Uuid), Cleanup>,
    pub attempts: Vec<Attempt>,
    pub refusals: Vec<(Refusal, u64)>,
}

impl Batch {
    pub(crate) fn is_empty(&self) -> bool {
        self.grants.is_empty()
            && self.cleanups.is_empty()
            && self.attempts.is_empty()
            && self.refusals.is_empty()
    }

    pub(crate) fn insert(&self, transaction: &Connection) -> rusqlite::Result<()> {
        insert(transaction, &self.grants, &self.refusals)?;
        if !self.cleanups.is_empty() {
            let mut complete = transaction.prepare_cached(
                "UPDATE usage_grants SET cleanup_state=?3, cleanup_ms=?4, cleanup_generation=NULL
                 WHERE request_hash=?1 AND cleanup_generation=?2 AND cleanup_state='pending'",
            )?;
            for ((hash, generation), result) in &self.cleanups {
                complete.execute(params![
                    hash,
                    generation.to_string(),
                    result.state(),
                    result.ms()
                ])?;
            }
        }
        if self.attempts.is_empty() {
            return Ok(());
        }
        // The first terminal result wins. A queued outcome supersedes an earlier refusal,
        // and a finished grant always wins, even if a rejection was buffered later.
        let mut insert = transaction.prepare_cached(
            "INSERT INTO usage_ungranted (request_hash, ended, token_id, requested_pool,
                                          platform, outcome, reason, queued)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8
             WHERE NOT EXISTS (SELECT 1 FROM usage_grants WHERE request_hash = ?1)
             ON CONFLICT(request_hash) DO UPDATE SET
                ended=excluded.ended, token_id=excluded.token_id,
                requested_pool=excluded.requested_pool, platform=excluded.platform,
                outcome=excluded.outcome, reason=excluded.reason, queued=excluded.queued
             WHERE NOT usage_ungranted.queued AND excluded.queued",
        )?;
        for attempt in &self.attempts {
            let request = &attempt.request;
            insert.execute(params![
                request.hash,
                attempt.ended,
                attempt.token,
                request.pool,
                request.platform,
                attempt.outcome,
                attempt.reason,
                attempt.queued,
            ])?;
        }
        transaction.execute(
            "DELETE FROM usage_ungranted WHERE id <= (SELECT max(id) FROM usage_ungranted) - ?1",
            [MAX_GRANT_ROWS],
        )?;
        Ok(())
    }
}

fn number(value: Option<u64>) -> Option<i64> {
    value.map(|n| i64::try_from(n).unwrap_or(i64::MAX))
}

impl Cleanup {
    fn state(self) -> &'static str {
        match self {
            Self::Pending(_) => "pending",
            Self::Confirmed(_) => "confirmed",
            Self::Observed => "observed",
            Self::Unconfirmed => "unconfirmed",
        }
    }

    fn ms(self) -> Option<i64> {
        match self {
            Self::Confirmed(ms) => number(ms),
            _ => None,
        }
    }

    fn generation(self) -> Option<String> {
        match self {
            Self::Pending(id) => Some(id.to_string()),
            _ => None,
        }
    }
}

impl WorkerStart {
    fn code(self) -> &'static str {
        use tether_hub_link::protocol::WorkerBackend;
        match self {
            Self::Cold { started: false } => "cold",
            Self::Cold { started: true } => "cold_started",
            Self::Warm(WorkerBackend::Avd) => "warm_avd",
            Self::Warm(WorkerBackend::AndroidContainer) => "warm_container",
            Self::Warm(WorkerBackend::X86sim) => "warm_x86sim",
        }
    }
}

/// Writes finished grants and refusal counts. Call it inside the writer's transaction.
pub(crate) fn insert(
    transaction: &Connection,
    grants: &[Grant],
    refusals: &[((i64, String, &'static str), u64)],
) -> rusqlite::Result<()> {
    {
        // Ignore a second end, including a replay in a later batch. A skipped INSERT OR IGNORE
        // would still advance the sequence and evict an unrelated grant at the row limit.
        let mut insert = transaction.prepare_cached(
            "INSERT INTO usage_grants
                (started, ended, host_id, model, platform, token_id, member_id, run_id, outcome,
                 reason, queue_ms, attach_ms, ready_ms, first_reply_ms, boot_reply_ms,
                 first_frame_ms, granted_ms, kind, host_label, device_id, device_label,
                 requested_pool, request_reply_ms, request_hash, first_reply_failed,
                 request_success_ms, cleanup_state, cleanup_ms, cleanup_generation, worker_start)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                    ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30
             WHERE NOT EXISTS (SELECT 1 FROM usage_grants WHERE request_hash = ?24)",
        )?;
        let mut supersede =
            transaction.prepare_cached("DELETE FROM usage_ungranted WHERE request_hash = ?1")?;
        for grant in grants {
            let (facts, ending) = (&grant.facts, &grant.ending);
            let request = facts.request.as_ref();
            if let Some(request) = request {
                supersede.execute([&request.hash])?;
            }
            insert.execute(params![
                grant.started,
                grant.ended,
                facts.host,
                facts.model,
                facts.platform,
                facts.token,
                facts.member,
                facts.run,
                grant.outcome,
                grant.reason,
                number(ending.queue_ms),
                number(ending.attach_ms),
                number(ending.ready_ms),
                number(ending.first_reply_ms),
                number(ending.boot_reply_ms),
                number(ending.first_frame_ms),
                number(Some(grant.held_ms)),
                facts.kind.name(),
                facts.label,
                facts.device,
                facts.name,
                request.and_then(|r| r.pool.as_deref()),
                number(ending.request_reply_ms),
                request.map(|r| &r.hash),
                ending.first_reply_failed,
                number(ending.request_success_ms),
                ending.cleanup.map(Cleanup::state),
                ending.cleanup.and_then(Cleanup::ms),
                ending.cleanup.and_then(Cleanup::generation),
                ending.worker.map(WorkerStart::code),
            ])?;
        }
        let mut count = transaction.prepare_cached(
            "INSERT INTO usage_refusals (hour, token_id, reason, count) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (hour, token_id, reason) DO UPDATE SET count = count + excluded.count",
        )?;
        for ((hour, token, reason), n) in refusals {
            count.execute(params![
                hour,
                token,
                reason,
                i64::try_from(*n).unwrap_or(i64::MAX)
            ])?;
        }
        transaction.execute(
            "DELETE FROM usage_grants WHERE id <=
                (SELECT seq FROM sqlite_sequence WHERE name = 'usage_grants') - ?1",
            [MAX_GRANT_ROWS],
        )?;
    }
    Ok(())
}

/// Removes usage older than `days` at `now`.
pub(crate) fn prune(database: &Connection, now: i64, days: u32) -> rusqlite::Result<()> {
    let oldest = now - i64::from(days) * 86_400;
    database.execute("DELETE FROM usage_grants WHERE ended < ?1", [oldest])?;
    database.execute("DELETE FROM usage_ungranted WHERE ended < ?1", [oldest])?;
    database.execute(
        "DELETE FROM usage_refusals WHERE hour < ?1",
        [oldest.div_euclid(3600)],
    )?;
    Ok(())
}

/// Percentiles of `values`, `None` below [`MIN_SAMPLES`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Percentiles {
    pub samples: usize,
    pub p50: Option<u64>,
    pub p90: Option<u64>,
}

pub(crate) fn percentiles(mut values: Vec<u64>) -> Percentiles {
    values.sort_unstable();
    let n = values.len();
    let at = |p: usize| (n >= MIN_SAMPLES).then(|| values[(n * p).div_ceil(100) - 1]);
    Percentiles {
        samples: n,
        p50: at(50),
        p90: at(90),
    }
}

/// How `tether-hub usage` groups its figures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GroupBy {
    #[default]
    Mac,
    Member,
    Token,
    Model,
    Pool,
    Platform,
    Outcome,
}

impl GroupBy {
    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "mac" => Ok(Self::Mac),
            "member" => Ok(Self::Member),
            "token" => Ok(Self::Token),
            "model" => Ok(Self::Model),
            "pool" => Ok(Self::Pool),
            "platform" => Ok(Self::Platform),
            "outcome" => Ok(Self::Outcome),
            _ => Err("--by is mac, member, token, model, pool, platform or outcome.".into()),
        }
    }

    fn column(self) -> &'static str {
        match self {
            Self::Mac => "host_id",
            Self::Member => "member_id",
            Self::Token => "token_id",
            Self::Model => "model",
            Self::Pool => "requested_pool",
            // Use the booking filter's platform families, including iPads under iOS.
            Self::Platform => {
                "CASE lower(platform) WHEN 'ios' THEN 'ios' WHEN 'ipados' THEN 'ios'
                 WHEN 'android' THEN 'android' END"
            }
            Self::Outcome => "outcome",
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Mac => "mac",
            Self::Member => "member",
            Self::Token => "token",
            Self::Model => "model",
            Self::Pool => "pool",
            Self::Platform => "platform",
            Self::Outcome => "outcome",
        }
    }
}

/// The JSON fields and the column headings used by the command and CSV, in query order.
const TIMINGS: [(&str, &str); 10] = [
    ("queue_ms", "queue"),
    ("connect_ms", "connect"),
    ("attach_ms", "attach"),
    ("ready_ms", "ready"),
    ("boot_reply_ms", "boot reply"),
    ("first_reply_ms", "first reply"),
    ("request_reply_ms", "request to reply"),
    ("first_frame_ms", "first frame"),
    ("request_success_ms", "request success"),
    ("cleanup_ms", "cleanup"),
];

// Count the same evidence in the operations summary and a token's history.
const RESULTS: [(&str, &str); 12] = [
    ("failed_first_replies", "failedFirstReplies"),
    ("unknown_first_replies", "unknownFirstReplies"),
    ("cleanup_confirmed", "cleanupConfirmed"),
    ("release_observed", "releaseObserved"),
    ("cleanup_pending", "cleanupPending"),
    ("cleanup_unconfirmed", "cleanupUnconfirmed"),
    ("cold_grants", "coldGrants"),
    ("cold_starts", "coldStarts"),
    ("warm_avd_hits", "warmAvdHits"),
    ("warm_container_hits", "warmContainerHits"),
    ("warm_x86sim_hits", "warmX86simHits"),
    ("unknown_worker_starts", "unknownWorkerStarts"),
];

#[derive(Default)]
struct Results([u64; RESULTS.len()]);

impl Results {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<[bool; RESULTS.len()]> {
        use rusqlite::types::ValueRef::Text;
        let failed: Option<bool> = row.get("first_reply_failed")?;
        let cleanup = row.get_ref("cleanup_state")?;
        let worker = row.get_ref("worker_start")?;
        let started = worker == Text(b"cold_started");
        let cold = started || worker == Text(b"cold");
        let avd = worker == Text(b"warm_avd");
        let container = worker == Text(b"warm_container");
        let x86sim = worker == Text(b"warm_x86sim");
        Ok([
            failed == Some(true),
            failed.is_none() && row.get::<_, Option<i64>>("first_reply_ms")?.is_some(),
            cleanup == Text(b"confirmed"),
            cleanup == Text(b"observed"),
            cleanup == Text(b"pending"),
            cleanup == Text(b"unconfirmed"),
            cold,
            started,
            avd,
            container,
            x86sim,
            !(cold || avd || container || x86sim),
        ])
    }

    fn observe(&mut self, observed: [bool; RESULTS.len()]) {
        for (count, seen) in self.0.iter_mut().zip(observed) {
            *count += u64::from(seen);
        }
    }

    fn insert(self, target: &mut Value, token: bool) {
        for ((field, name), count) in RESULTS.into_iter().zip(self.0) {
            target[if token { name } else { field }] = json!(count);
        }
    }
}

#[derive(Default)]
struct Group {
    bookings: u64,
    ungranted: u64,
    device_ms: u64,
    refusals: u64,
    expired: u64,
    results: Results,
    timings: [Vec<u64>; TIMINGS.len()],
}

impl Group {
    fn finish(self, key: Option<String>) -> Value {
        let mut figures = json!({
            "key": key, "requests": self.bookings + self.ungranted,
            "bookings": self.bookings, "device_ms": self.device_ms,
            "refusals": self.refusals, "expired": self.expired,
        });
        for ((field, _), values) in TIMINGS.into_iter().zip(self.timings) {
            if field == "first_frame_ms" {
                figures["missing_frames"] = json!(self.bookings - values.len() as u64);
            }
            figures[field] = json!(percentiles(values));
        }
        self.results.insert(&mut figures, false);
        figures
    }
}

/// Count terminal requests only. A cancellation or shutdown is never a refusal.
/// The command and a device token's history share this classification.
fn ungranted(
    database: &Connection,
    since: i64,
    by: GroupBy,
    token: Option<&str>,
    reasons: &mut BTreeMap<String, u64>,
    mut add: impl FnMut(Option<String>, String, bool, u64),
) -> rusqlite::Result<()> {
    let key = match by {
        GroupBy::Mac | GroupBy::Model | GroupBy::Member => "NULL",
        _ => by.column(),
    };
    let mut query = database.prepare(&format!(
        "SELECT {key}, outcome, reason, count(*) FROM usage_ungranted
         WHERE ended >= ?1 AND (?2 IS NULL OR token_id = ?2) GROUP BY 1, 2, 3",
    ))?;
    let mut rows = query.query(params![since, token])?;
    while let Some(row) = rows.next()? {
        let outcome: String = row.get(1)?;
        let count = row.get::<_, i64>(3)? as u64;
        let refused = matches!(outcome.as_str(), "declined" | "queue-expired");
        if refused {
            *reasons.entry(row.get(2)?).or_default() += count;
        }
        add(row.get(0)?, outcome, refused, count);
    }
    Ok(())
}

/// An unused worker had no request. Its terminal event is kept once by origin
/// under event retention, and never attributed to any token or booking group.
fn idle(database: &Connection, since: i64, previous: bool) -> rusqlite::Result<Value> {
    let columns = if previous {
        "NULL, NULL"
    } else {
        "origin, more"
    };
    let mut query = database.prepare(&format!(
        "SELECT {columns} FROM ops_events WHERE event='device.deleted' AND at >= ?1"
    ))?;
    let mut rows = query.query([since])?;
    let mut retirements = 0u64;
    let mut unknown = 0u64;
    let mut unused = Vec::new();
    while let Some(row) = rows.next()? {
        retirements += 1;
        let origin: Option<String> = row.get(0)?;
        let more: Option<String> = row.get(1)?;
        let counts = origin
            .as_deref()
            .and_then(|id| id.strip_prefix(super::host_events::WORKER_ORIGIN))
            .and_then(super::host_events::worker_generation)
            .and_then(|_| serde_json::from_str::<crate::journal::More>(more.as_deref()?).ok())
            .map(|more| more.counts)
            .unwrap_or_default();
        match (counts.get("worker_claimed"), counts.get("unused_warm_ms")) {
            (Some(0), Some(&ms)) => unused.push(u64::from(ms)),
            (Some(0 | 1), None) => {}
            _ => unknown += 1,
        }
    }
    Ok(json!({
        "retirements": retirements,
        "unclassified": unknown,
        "unused_ms": (!unused.is_empty()).then(|| unused.iter().sum::<u64>()),
        "duration_ms": percentiles(unused),
    }))
}

/// Usage from `since` on. Only hourly counts without a request ID are limited to token groups.
pub(crate) fn summary(database: &Connection, since: i64, by: GroupBy) -> rusqlite::Result<Value> {
    // A later grant may replace a refusal. Read both from the same snapshot.
    let database = database.unchecked_transaction()?;
    let mut groups: BTreeMap<Option<String>, Group> = BTreeMap::new();
    let mut total = Group::default();
    // The offline command can read an earlier hub's database without migrating it.
    let (previous, prior_results, prior_workers): (bool, bool, bool) = database.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM pragma_table_info('usage_grants') WHERE name = 'requested_pool'),
                NOT EXISTS(SELECT 1 FROM pragma_table_info('usage_grants') WHERE name = 'first_reply_failed'),
                NOT EXISTS(SELECT 1 FROM pragma_table_info('usage_grants') WHERE name = 'worker_start')",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    let key = if by == GroupBy::Pool && previous {
        "NULL"
    } else {
        by.column()
    };
    let columns = TIMINGS
        .map(|(field, _)| match field {
            "connect_ms" => "coalesce(ready_ms, attach_ms)",
            "request_reply_ms" if previous => "NULL",
            "request_success_ms" | "cleanup_ms" if prior_results => "NULL",
            _ => field,
        })
        .join(", ");
    let results = if prior_results {
        "NULL AS first_reply_failed, NULL AS cleanup_state"
    } else {
        "first_reply_failed, cleanup_state"
    };
    let worker = if prior_workers {
        "NULL AS worker_start"
    } else {
        "worker_start"
    };
    let mut query = database.prepare(&format!(
        "SELECT {key}, granted_ms, outcome = 'expired', {columns}, {results}, {worker}
         FROM usage_grants WHERE ended >= ?1 AND kind = 'booking'",
    ))?;
    let mut rows = query.query([since])?;
    while let Some(row) = rows.next()? {
        let entry = groups.entry(row.get(0)?).or_default();
        let held = row.get::<_, Option<i64>>(1)?.unwrap_or_default().max(0) as u64;
        let expired = row.get::<_, bool>(2)?;
        let observed = Results::read(row)?;
        for group in [&mut *entry, &mut total] {
            group.bookings += 1;
            group.device_ms += held;
            group.expired += u64::from(expired);
            group.results.observe(observed);
        }
        for (index, (group, all)) in entry.timings.iter_mut().zip(&mut total.timings).enumerate() {
            if let Some(ms) = row.get::<_, Option<i64>>(index + 3)? {
                let ms = ms.max(0) as u64;
                group.push(ms);
                all.push(ms);
            }
        }
    }
    let mut refusals: BTreeMap<String, u64> = BTreeMap::new();
    let mut reasons: BTreeMap<String, u64> = BTreeMap::new();
    let mut query = database.prepare(
        "SELECT token_id, reason, sum(count) FROM usage_refusals WHERE hour >= ?1
         GROUP BY token_id, reason",
    )?;
    let rows = query.query_map([since.div_euclid(3600)], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
        ))
    })?;
    for row in rows {
        let (token, reason, count) = row?;
        let count = count.max(0) as u64;
        *refusals.entry(token).or_default() += count;
        *reasons.entry(reason).or_default() += count;
        total.refusals += count;
    }
    if by == GroupBy::Token {
        for (token, count) in &refusals {
            let key = (token != NO_TOKEN).then(|| token.clone());
            groups.entry(key).or_default().refusals += count;
        }
    }
    let unattributed = total.refusals;
    if !previous {
        ungranted(
            &database,
            since,
            by,
            None,
            &mut reasons,
            |key, outcome, refused, count| {
                for group in [groups.entry(key).or_default(), &mut total] {
                    group.ungranted += count;
                    if refused {
                        group.refusals += count;
                    }
                    if outcome == "queue-expired" {
                        group.expired += count;
                    }
                }
            },
        )?;
    }
    let mut summary = json!({
        "since": since,
        "by": by.name(),
        "minimumSamples": MIN_SAMPLES,
        "total": total.finish(None),
        "refusalReasons": reasons,
        "unattributedRefusals": unattributed,
    });
    summary["total"]["idle"] = idle(&database, since, prior_workers)?;
    summary["groups"] = Value::Array(
        groups
            .into_iter()
            .map(|(key, group)| group.finish(key))
            .collect(),
    );
    Ok(summary)
}

/// Connect times (ready, else attached, in milliseconds) of finished grants on Mac `host` for
/// devices of `model`, from `since` on: the samples' median and the last one.
pub(crate) fn connect_times(
    database: &Connection,
    host: &str,
    model: &str,
    since: i64,
) -> rusqlite::Result<(Vec<u64>, Option<u64>)> {
    let mut query = database.prepare_cached(
        "SELECT coalesce(ready_ms, attach_ms) FROM usage_grants
         WHERE host_id = ?1 AND model = ?2 AND ended >= ?3 AND kind = 'booking'
           AND coalesce(ready_ms, attach_ms) IS NOT NULL
         ORDER BY ended DESC, id DESC LIMIT 10000",
    )?;
    // The newest samples, newest first.
    let values = query
        .query_map(params![host, model, since], |row| row.get::<_, i64>(0))?
        .map(|value| value.map(|n| n.max(0) as u64))
        .collect::<rusqlite::Result<Vec<u64>>>()?;
    let last = values.first().copied();
    Ok((values, last))
}

/// One token's finished grants from `since` on, grouped like the in-memory booking stats.
pub(crate) fn token_history(
    database: &Connection,
    token: &str,
    since: i64,
) -> rusqlite::Result<Value> {
    let database = database.unchecked_transaction()?;
    let mut query = database.prepare_cached(
        "SELECT outcome, queue_ms, attach_ms, ready_ms, first_reply_ms, boot_reply_ms,
                first_frame_ms, granted_ms, request_reply_ms, request_success_ms, cleanup_ms,
                first_reply_failed, cleanup_state, worker_start
         FROM usage_grants WHERE token_id = ?1 AND ended >= ?2 AND kind = 'booking'
         ORDER BY ended DESC, id DESC LIMIT 100000",
    )?;
    let mut outcomes: BTreeMap<String, u64> = BTreeMap::new();
    let mut columns: [Vec<u64>; 10] = Default::default();
    let mut rows = query.query(params![token, since])?;
    let mut results = Results::default();
    let mut granted_total = 0u64;
    while let Some(row) = rows.next()? {
        results.observe(Results::read(row)?);
        let outcome: String = row.get(0)?;
        *outcomes.entry(outcome).or_default() += 1;
        for (index, column) in columns.iter_mut().enumerate() {
            let value: Option<i64> = row.get(index + 1)?;
            column.extend(value.map(|n| n.max(0) as u64));
        }
        granted_total += row.get::<_, Option<i64>>("granted_ms")?.unwrap_or(0).max(0) as u64;
    }
    let mut refusals: BTreeMap<String, u64> = BTreeMap::new();
    let mut query = database.prepare_cached(
        "SELECT reason, sum(count) FROM usage_refusals WHERE token_id = ?1 AND hour >= ?2
         GROUP BY reason",
    )?;
    for row in query.query_map(params![token, since.div_euclid(3600)], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    })? {
        let (reason, count) = row?;
        refusals.insert(reason, count.max(0) as u64);
    }
    let unattributed = refusals.values().sum::<u64>();
    let grants = outcomes.values().sum::<u64>();
    let mut attempts = BTreeMap::<String, u64>::new();
    ungranted(
        &database,
        since,
        GroupBy::Outcome,
        Some(token),
        &mut refusals,
        |_, outcome, _, count| {
            *attempts.entry(outcome).or_default() += count;
        },
    )?;
    let [
        queue,
        attach,
        ready,
        first_reply,
        boot_reply,
        first_frame,
        granted,
        request_reply,
        request_success,
        cleanup,
    ] = columns;
    let mut history = json!({
        "since": since,
        "minimumSamples": MIN_SAMPLES,
        "requests": grants + attempts.values().sum::<u64>(),
        "noGrantOutcomes": attempts,
        "unattributedRefusals": unattributed,
        "grants": grants,
        "outcomes": outcomes,
        "refusals": refusals,
        "totalGrantedMs": granted_total,
        "queueMs": percentiles(queue),
        "attachMs": percentiles(attach),
        "readyMs": percentiles(ready),
        "firstReplyMs": percentiles(first_reply),
        "requestReplyMs": percentiles(request_reply),
        "requestSuccessMs": percentiles(request_success),
        "cleanupMs": percentiles(cleanup),
        "bootReplyMs": percentiles(boot_reply),
        "firstFrameMs": percentiles(first_frame),
        "grantedMs": percentiles(granted),
    });
    results.insert(&mut history, true);
    Ok(history)
}

/// One finished session of a device, as the list of sessions shows it.
#[derive(Clone, Debug)]
pub(crate) struct Finished {
    pub id: i64,
    pub started: i64,
    pub ended: i64,
    pub reason: String,
    pub person: bool,
    pub host: String,
    pub host_label: Option<String>,
    pub device: Option<String>,
    pub device_label: Option<String>,
    pub model: Option<String>,
    pub platform: Option<String>,
    pub member: Option<String>,
    pub run: Option<String>,
}

/// Up to `limit` finished sessions recorded before row `before`, newest first: those of `member`,
/// or everyone's.
pub(crate) fn finished(
    database: &Connection,
    member: Option<&str>,
    before: i64,
    limit: usize,
) -> rusqlite::Result<Vec<Finished>> {
    let own = if member.is_some() {
        "member_id = ?3 AND"
    } else {
        "?3 IS NULL AND"
    };
    let mut query = database.prepare_cached(&format!(
        "SELECT id, ended, coalesce(granted_ms, 0), coalesce(reason, outcome), kind, host_id,
                host_label, device_id, device_label, model, platform, member_id, run_id
         FROM usage_grants WHERE {own} id < ?1 ORDER BY id DESC LIMIT ?2"
    ))?;
    query
        .query_map(params![before, limit as i64, member], |row| {
            let ended: i64 = row.get(1)?;
            Ok(Finished {
                id: row.get(0)?,
                started: ended - row.get::<_, i64>(2)?.max(0) / 1000,
                ended,
                reason: row.get(3)?,
                person: row.get::<_, String>(4)? == "person",
                host: row.get(5)?,
                host_label: row.get(6)?,
                device: row.get(7)?,
                device_label: row.get(8)?,
                model: row.get(9)?,
                platform: row.get(10)?,
                member: row.get(11)?,
                run: row.get(12)?,
            })
        })?
        .collect()
}

/// `usage` looks back this far unless `--since` says otherwise: 7 days.
pub const DEFAULT_SINCE: i64 = 7 * 86_400;

/// Reads `--since` as a duration back from now: `90m`, `24h` or `7d`, up to 400 days.
pub fn parse_since(text: &str) -> Result<i64, String> {
    tether_hub_link::since::seconds(text).ok_or_else(|| tether_hub_link::since::INVALID.to_owned())
}

/// The names `hub.json` has now for the ids in the usage rows: Macs, members and tokens. An id
/// whose owner was deleted has none, and its figures are shown under the id.
pub(crate) fn names(fleet: &crate::store::Fleet, by: GroupBy) -> HashMap<String, String> {
    match by {
        GroupBy::Mac => fleet
            .hosts
            .iter()
            .map(|host| (host.id.clone(), host.name.clone()))
            .collect(),
        GroupBy::Member => fleet
            .team
            .contributors()
            .into_iter()
            .map(|(id, name)| (id.to_owned(), name.to_owned()))
            .collect(),
        GroupBy::Token => fleet
            .team
            .token_owners()
            .into_iter()
            .map(|(id, (name, _))| (id, name))
            .collect(),
        GroupBy::Model | GroupBy::Pool | GroupBy::Platform | GroupBy::Outcome => HashMap::new(),
    }
}

/// `tether-hub usage`.
pub(crate) fn run(
    state: &crate::store::StateDir,
    since: i64,
    by: GroupBy,
    json: bool,
    csv: bool,
    out: &mut impl std::io::Write,
) -> Result<(), String> {
    let folder = state.path();
    let history = crate::history::History::open_to_read(folder)
        .map_err(|error| {
            crate::history::unopenable(&folder.join(crate::history::DATABASE_FILE), &error, false)
        })?
        .ok_or_else(|| {
            format!(
                "There is no hub database in {}: no hub has run with that folder.",
                folder.display()
            )
        })?;
    let database = history.database();
    let kept: bool = database
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('usage_grants') WHERE name = 'kind')",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if !kept {
        return Err(
            "This hub's database keeps no usage yet: run this version of the hub with the folder once."
                .into(),
        );
    }
    let mut summary = summary(&database, crate::fleet::now() - since, by)
        .map_err(|error| format!("Cannot read the usage: {error}."))?;
    drop(database);
    let names = state
        .load()
        .map(|fleet| names(&fleet, by))
        .unwrap_or_default();
    if let Some(groups) = summary["groups"].as_array_mut() {
        for group in groups {
            let name = group["key"]
                .as_str()
                .and_then(|key| names.get(key))
                .cloned();
            group["name"] = json!(name);
        }
    }
    let failed = |error: std::io::Error| error.to_string();
    if json {
        return writeln!(out, "{summary}").map_err(failed);
    }
    if csv {
        return write!(out, "{}", self::csv(&summary, by)).map_err(failed);
    }
    write_table(&summary, by, out).map_err(failed)
}

/// The usage as `usage` prints it.
pub(crate) fn write_table(
    summary: &Value,
    by: GroupBy,
    out: &mut impl std::io::Write,
) -> std::io::Result<()> {
    // Keep the summary readable in a terminal. The detailed timings go below it, one
    // stage per line, instead of another twenty columns across.
    let mut rows = vec![headings(by)];
    rows.extend(groups(summary).map(|(label, group)| cells(label, group)));
    let widths: Vec<usize> = (0..rows[0].len())
        .map(|column| {
            rows.iter()
                .map(|row| row[column].chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    for cells in &rows {
        let line: Vec<String> = cells
            .iter()
            .zip(&widths)
            .map(|(cell, width)| {
                let printable: String = cell
                    .chars()
                    .map(|c| if c.is_control() { '?' } else { c })
                    .collect();
                format!("{printable:<width$}")
            })
            .collect();
        writeln!(out, "{}", line.join("  ").trim_end())?;
    }
    if summary["total"]["bookings"].as_u64().unwrap_or(0) > 0 {
        writeln!(
            out,
            "\n{:<width$}  {:<16}  {:>7}  {:>9}  {:>9}",
            by.name(),
            "timing",
            "samples",
            "p50 ms",
            "p90 ms",
            width = widths[0]
        )?;
        for (label, group) in groups(summary) {
            if group["bookings"] == 0 {
                continue;
            }
            let mut label = label.replace(char::is_control, "?");
            for (field, title) in TIMINGS {
                let time = &group[field];
                writeln!(
                    out,
                    "{label:<width$}  {title:<16}  {:>7}  {:>9}  {:>9}",
                    figure(&time["samples"]),
                    figure(&time["p50"]),
                    figure(&time["p90"]),
                    width = widths[0]
                )?;
                label.clear();
            }
            for (field, _) in RESULTS {
                writeln!(
                    out,
                    "{label:<width$}  {}  {}",
                    field.replace('_', " "),
                    figure(&group[field]),
                    width = widths[0]
                )?;
            }
        }
    }
    let idle = &summary["total"]["idle"];
    if idle["retirements"].as_u64().unwrap_or_default() > 0 {
        let durations = &idle["duration_ms"];
        writeln!(
            out,
            "\nRetirement notices  {}  unclassified  {}",
            figure(&idle["retirements"]),
            figure(&idle["unclassified"])
        )?;
        writeln!(
            out,
            "Unused warm workers  {}  total ms  {}  p50 ms  {}  p90 ms  {}",
            figure(&durations["samples"]),
            figure(&idle["unused_ms"]),
            figure(&durations["p50"]),
            figure(&durations["p90"])
        )?;
    }
    Ok(())
}

fn groups(summary: &Value) -> impl Iterator<Item = (&str, &Value)> {
    summary["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|group| {
            let label = group["name"]
                .as_str()
                .or_else(|| group["key"].as_str())
                .unwrap_or("(none)");
            (label, group)
        })
        .chain(std::iter::once(("total", &summary["total"])))
}

fn figure(value: &Value) -> String {
    value.as_u64().map_or("-".to_owned(), |n| n.to_string())
}

// Preserve the first eight columns of existing exports.
fn headings(by: GroupBy) -> Vec<String> {
    [
        by.name(),
        "bookings",
        "device time",
        "refusals",
        "queue p50 ms",
        "queue p90 ms",
        "connect p50 ms",
        "connect p90 ms",
        "expired",
        "missing frames",
        "requests",
    ]
    .map(str::to_owned)
    .to_vec()
}

fn cells(label: &str, group: &Value) -> Vec<String> {
    let minutes = group["device_ms"].as_u64().unwrap_or(0) / 60_000;
    vec![
        label.to_owned(),
        figure(&group["bookings"]),
        format!("{}:{:02}", minutes / 60, minutes % 60),
        figure(&group["refusals"]),
        figure(&group["queue_ms"]["p50"]),
        figure(&group["queue_ms"]["p90"]),
        figure(&group["connect_ms"]["p50"]),
        figure(&group["connect_ms"]["p90"]),
        figure(&group["expired"]),
        figure(&group["missing_frames"]),
        figure(&group["requests"]),
    ]
}

/// The summary as comma-separated values, safe to open in a spreadsheet. A figure that is not
/// known is an empty cell.
pub(crate) fn csv(summary: &Value, by: GroupBy) -> String {
    let mut header = headings(by);
    let mut extra = vec![];
    for (field, title) in TIMINGS {
        header.push(format!("{title} samples"));
        extra.push((field, "samples"));
        if !matches!(field, "queue_ms" | "connect_ms") {
            for rank in ["p50", "p90"] {
                header.push(format!("{title} {rank} ms"));
                extra.push((field, rank));
            }
        }
    }
    header.extend(RESULTS.map(|(field, _)| field.replace('_', " ")));
    header.extend(
        [
            "retirement notices",
            "unclassified retirements",
            "unused warm ms",
            "unused warm samples",
            "unused warm p50 ms",
            "unused warm p90 ms",
        ]
        .map(str::to_owned),
    );
    let mut output = crate::journal::csv_line(&header) + "\n";
    for (label, group) in groups(summary) {
        let mut row = cells(label, group);
        row.extend(extra.iter().map(|&(field, key)| figure(&group[field][key])));
        row.extend(RESULTS.map(|(field, _)| figure(&group[field])));
        let idle = &group["idle"];
        row.extend(["retirements", "unclassified", "unused_ms"].map(|field| figure(&idle[field])));
        row.extend(["samples", "p50", "p90"].map(|field| figure(&idle["duration_ms"][field])));
        for cell in &mut row[1..] {
            if cell == "-" {
                cell.clear();
            }
        }
        output.push_str(&crate::journal::csv_line(&row));
        output.push('\n');
    }
    output
}

/// How long connect figures for one Mac and model are reused before they are read again.
const FIGURES_FRESH: i64 = 60;
/// The most Mac and model pairs whose figures are remembered.
const FIGURES_KEPT: usize = 1024;

/// Connect figures remembered per Mac and model.
#[derive(Default)]
pub(crate) struct Figures(HashMap<(String, String), (i64, Value)>);

/// Connect times on Mac `host` for devices of `model`, across every token, for `devices list`
/// and `devices explain`: the median and the last of the last 15 minutes, and the 7-day p50 and
/// p90, each only from [`MIN_SAMPLES`] samples on. No ids.
pub(crate) fn connect_figures(shared: &crate::fleet::Shared, host: &str, model: &str) -> Value {
    let now = crate::fleet::now();
    let key = (host.to_owned(), model.to_owned());
    {
        let figures = shared
            .operations
            .figures
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((at, value)) = figures.0.get(&key)
            && now - at < FIGURES_FRESH
        {
            return value.clone();
        }
    }
    let read = (|| {
        let database = shared.history.database();
        let week = connect_times(&database, host, model, now - 7 * 86_400)?.0;
        let (recent, last) = connect_times(&database, host, model, now - 15 * 60)?;
        Ok::<_, rusqlite::Error>((week, recent, last))
    })();
    let Ok((week, recent, last)) = read else {
        return Value::Null;
    };
    // Any device token reads these. Below the minimum not even the count is given: it would say
    // how many bookings others, perhaps of another pool, have finished on the Mac.
    let enough = recent.len() >= MIN_SAMPLES;
    let count = |samples: usize| (samples >= MIN_SAMPLES).then_some(samples);
    let samples = count(recent.len());
    let week = percentiles(week);
    let value = json!({
        "recent": {
            "samples": samples,
            "median": percentiles(recent).p50,
            "last": last.filter(|_| enough),
        },
        "week": {"samples": count(week.samples), "p50": week.p50, "p90": week.p90},
        "minimumSamples": MIN_SAMPLES,
    });
    let mut figures = shared
        .operations
        .figures
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if figures.0.len() >= FIGURES_KEPT {
        figures.0.retain(|_, (at, _)| now - *at < FIGURES_FRESH);
    }
    if figures.0.len() < FIGURES_KEPT {
        figures.0.insert(key, (now, value.clone()));
    }
    value
}

/// Device rows of `devices list` or `devices explain`, each with its Mac (the first of the pair)
/// and model's connect figures as `connectMs`. Reads the database for all of them in one blocking
/// task, off the async threads.
pub(crate) async fn with_connect_figures(
    shared: &std::sync::Arc<crate::fleet::Shared>,
    rows: Vec<(String, Value)>,
) -> Vec<Value> {
    let reader = shared.clone();
    let fallback: Vec<Value> = rows.iter().map(|(_, row)| row.clone()).collect();
    tokio::task::spawn_blocking(move || {
        rows.into_iter()
            .map(|(host, mut row)| {
                if let Some(model) = row["model"].as_str().map(str::to_owned) {
                    row["connectMs"] = connect_figures(&reader, &host, &model);
                }
                row
            })
            .collect()
    })
    .await
    .unwrap_or(fallback)
}

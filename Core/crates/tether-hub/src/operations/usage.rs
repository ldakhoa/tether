//! Usage: one row per finished booking and refusals counted per hour, token and reason, kept for
//! `--usage-days` (90 by default) and read by `tether-hub usage`, `GET /api/operations/usage`,
//! `tether-fleet bookings stats --since` and the connect times in `devices explain`.
//!
//! The same table holds the device sessions that were no booking, for the list of sessions
//! (`GET /api/account/sessions`). Every figure here counts bookings alone.
//!
//! The rows hold ids, model and platform names, codes and milliseconds. Deleting a member or a
//! token keeps the figures; the names are only ever looked up from `hub.json`, so they go with it.

use std::collections::{BTreeMap, HashMap, VecDeque};

use rusqlite::{Connection, params};
use serde::Serialize;
use serde_json::{Value, json};

use super::bookings::{Ending, Facts};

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

/// The hour, the token and the reason that refusals are counted by.
pub(crate) type Refusal = (i64, String, &'static str);

#[derive(Default)]
pub(crate) struct Pending {
    grants: VecDeque<Grant>,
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

    pub(crate) fn take(&mut self) -> (Vec<Grant>, Vec<(Refusal, u64)>) {
        (
            self.grants.drain(..).collect(),
            self.refusals.drain().collect(),
        )
    }

    /// Puts back what could not be written, within the bounds.
    pub(crate) fn restore(
        &mut self,
        grants: Vec<Grant>,
        refusals: Vec<((i64, String, &'static str), u64)>,
    ) {
        let newer = std::mem::take(&mut self.grants);
        for grant in grants.into_iter().chain(newer) {
            self.grant(grant);
        }
        for (key, count) in refusals {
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

fn number(value: Option<u64>) -> Option<i64> {
    value.map(|n| i64::try_from(n).unwrap_or(i64::MAX))
}

/// Writes finished grants and refusal counts. Call it inside the writer's transaction.
pub(crate) fn insert(
    transaction: &Connection,
    grants: &[Grant],
    refusals: &[((i64, String, &'static str), u64)],
) -> rusqlite::Result<()> {
    {
        let mut insert = transaction.prepare_cached(
            "INSERT INTO usage_grants
                (started, ended, host_id, model, platform, token_id, member_id, run_id, outcome,
                 reason, queue_ms, attach_ms, ready_ms, first_reply_ms, boot_reply_ms,
                 first_frame_ms, granted_ms, kind, host_label, device_id, device_label)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                     ?18, ?19, ?20, ?21)",
        )?;
        for grant in grants {
            let (facts, ending) = (&grant.facts, &grant.ending);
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
}

impl GroupBy {
    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "mac" => Ok(Self::Mac),
            "member" => Ok(Self::Member),
            "token" => Ok(Self::Token),
            "model" => Ok(Self::Model),
            _ => Err("--by is mac, member, token or model.".into()),
        }
    }

    fn column(self) -> &'static str {
        match self {
            Self::Mac => "host_id",
            Self::Member => "member_id",
            Self::Token => "token_id",
            Self::Model => "model",
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Mac => "mac",
            Self::Member => "member",
            Self::Token => "token",
            Self::Model => "model",
        }
    }
}

/// One group's figures.
#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct Group {
    pub key: Option<String>,
    pub bookings: u64,
    pub device_ms: u64,
    pub refusals: u64,
    pub queue_ms: Percentiles,
    pub connect_ms: Percentiles,
}

/// Usage from `since` on, grouped by `by`. Refusals are counted per token, so they appear only
/// when grouping by token (and in the totals).
pub(crate) fn summary(database: &Connection, since: i64, by: GroupBy) -> rusqlite::Result<Value> {
    let mut groups: BTreeMap<Option<String>, (Group, Vec<u64>, Vec<u64>)> = BTreeMap::new();
    let mut total = (Group::default(), Vec::new(), Vec::new());
    let mut query = database.prepare(&format!(
        "SELECT {}, granted_ms, queue_ms, coalesce(ready_ms, attach_ms)
         FROM usage_grants WHERE ended >= ?1 AND kind = 'booking'",
        by.column()
    ))?;
    let rows = query.query_map([since], |row| {
        Ok((
            row.get::<_, Option<String>>(0)?,
            row.get::<_, Option<i64>>(1)?,
            row.get::<_, Option<i64>>(2)?,
            row.get::<_, Option<i64>>(3)?,
        ))
    })?;
    for row in rows {
        let (key, held, queue, connect) = row?;
        let entry = groups.entry(key.clone()).or_default();
        entry.0.key = key;
        for (group, queues, connects) in [entry, &mut total] {
            group.bookings += 1;
            group.device_ms += held.unwrap_or(0).max(0) as u64;
            queues.extend(queue.map(|n| n.max(0) as u64));
            connects.extend(connect.map(|n| n.max(0) as u64));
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
        total.0.refusals += count;
    }
    if by == GroupBy::Token {
        for (token, count) in &refusals {
            let key = (token != NO_TOKEN).then(|| token.clone());
            let entry = groups.entry(key.clone()).or_default();
            entry.0.key = key;
            entry.0.refusals += count;
        }
    }
    let finish = |(mut group, queues, connects): (Group, Vec<u64>, Vec<u64>)| {
        group.queue_ms = percentiles(queues);
        group.connect_ms = percentiles(connects);
        group
    };
    let groups: Vec<Group> = groups.into_values().map(finish).collect();
    Ok(json!({
        "since": since,
        "by": by.name(),
        "minimumSamples": MIN_SAMPLES,
        "total": finish(total),
        "refusalReasons": reasons,
        "groups": groups,
    }))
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
    let mut query = database.prepare_cached(
        "SELECT outcome, queue_ms, attach_ms, ready_ms, first_reply_ms, boot_reply_ms,
                first_frame_ms, granted_ms
         FROM usage_grants WHERE token_id = ?1 AND ended >= ?2 AND kind = 'booking'
         ORDER BY ended DESC, id DESC LIMIT 100000",
    )?;
    let mut outcomes: BTreeMap<String, u64> = BTreeMap::new();
    let mut columns: [Vec<u64>; 7] = Default::default();
    let rows = query.query_map(params![token, since], |row| {
        let mut values = [None; 7];
        for (index, value) in values.iter_mut().enumerate() {
            *value = row.get::<_, Option<i64>>(index + 1)?;
        }
        Ok((row.get::<_, String>(0)?, values))
    })?;
    let mut granted_total = 0u64;
    for row in rows {
        let (outcome, values) = row?;
        *outcomes.entry(outcome).or_default() += 1;
        for (column, value) in columns.iter_mut().zip(values) {
            column.extend(value.map(|n| n.max(0) as u64));
        }
        granted_total += values[6].unwrap_or(0).max(0) as u64;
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
    let [
        queue,
        attach,
        ready,
        first_reply,
        boot_reply,
        first_frame,
        granted,
    ] = columns;
    Ok(json!({
        "since": since,
        "minimumSamples": MIN_SAMPLES,
        "grants": granted.len(),
        "outcomes": outcomes,
        "refusals": refusals,
        "totalGrantedMs": granted_total,
        "queueMs": percentiles(queue),
        "attachMs": percentiles(attach),
        "readyMs": percentiles(ready),
        "firstReplyMs": percentiles(first_reply),
        "bootReplyMs": percentiles(boot_reply),
        "firstFrameMs": percentiles(first_frame),
        "grantedMs": percentiles(granted),
    }))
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
    let invalid = || "--since needs a duration such as 90m, 24h or 7d, up to 400d.".to_owned();
    let text = text.trim();
    let (number, unit) = [("m", 60), ("h", 3600), ("d", 86_400)]
        .into_iter()
        .find_map(|(name, seconds)| Some((text.strip_suffix(name)?, seconds)))
        .ok_or_else(invalid)?;
    number
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
        .and_then(|n| n.checked_mul(unit))
        .filter(|seconds| *seconds <= 400 * 86_400)
        .ok_or_else(invalid)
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
        GroupBy::Model => HashMap::new(),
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
    let rows = rows(&summary, by);
    if csv {
        return write!(out, "{}", self::csv(&summary, by)).map_err(failed);
    }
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
        writeln!(out, "{}", line.join("  ").trim_end()).map_err(failed)?;
    }
    Ok(())
}

/// The summary as rows of text, a header first and the total last.
fn rows(summary: &Value, by: GroupBy) -> Vec<Vec<String>> {
    let duration = |ms: u64| {
        let minutes = ms / 60_000;
        format!("{}:{:02}", minutes / 60, minutes % 60)
    };
    let figure = |value: &Value| value.as_u64().map_or("-".to_owned(), |n| n.to_string());
    let row = |label: String, group: &Value| -> Vec<String> {
        vec![
            label,
            figure(&group["bookings"]),
            duration(group["device_ms"].as_u64().unwrap_or(0)),
            figure(&group["refusals"]),
            figure(&group["queue_ms"]["p50"]),
            figure(&group["queue_ms"]["p90"]),
            figure(&group["connect_ms"]["p50"]),
            figure(&group["connect_ms"]["p90"]),
        ]
    };
    let mut rows = vec![
        [
            by.name(),
            "bookings",
            "device time",
            "refusals",
            "queue p50 ms",
            "queue p90 ms",
            "connect p50 ms",
            "connect p90 ms",
        ]
        .map(str::to_owned)
        .to_vec(),
    ];
    for group in summary["groups"].as_array().into_iter().flatten() {
        let label = match (group["name"].as_str(), group["key"].as_str()) {
            (Some(name), _) => name.to_owned(),
            (None, Some(key)) => key.to_owned(),
            (None, None) => "(none)".to_owned(),
        };
        rows.push(row(label, group));
    }
    rows.push(row("total".to_owned(), &summary["total"]));
    rows
}

/// The summary as comma-separated values, safe to open in a spreadsheet. A figure that is not
/// known is an empty cell.
pub(crate) fn csv(summary: &Value, by: GroupBy) -> String {
    rows(summary, by)
        .iter()
        .map(|cells| {
            let cells: Vec<&str> = cells
                .iter()
                .map(|cell| if cell == "-" { "" } else { cell })
                .collect();
            crate::journal::csv_line(&cells) + "\n"
        })
        .collect()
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

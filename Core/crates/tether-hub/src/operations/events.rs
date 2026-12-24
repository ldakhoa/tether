//! The event history in `hub.sqlite3`: written from the journal's queue, read by
//! `tether-hub logs` and by `GET /api/operations/events`.
//!
//! A cursor is `<stream>:<id>`. The stream names this database's sequence, so a cursor from
//! another hub, or from the in-memory journal of an older hub, is refused with a clear message
//! rather than read as if it belonged here.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use crate::history::History;
use crate::journal::{
    Detail, EXPIRED_CURSOR, Entry, Event, FOREIGN_CURSOR, Options, Page, Record, valid_stream,
};

/// The most event rows kept, whatever their age.
pub const MAX_ROWS: i64 = 100_000;

/// Writes `records`, then removes the oldest rows beyond [`MAX_ROWS`]. Call it inside the
/// writer's transaction, so that the events and the usage rows are saved together or not at all.
pub(crate) fn insert(transaction: &Connection, records: &[Record]) -> rusqlite::Result<()> {
    {
        let mut insert = transaction.prepare_cached(
            "INSERT INTO ops_events
                (at, event, host_id, label, booking, device, actor, reason, number, repeated,
                 connection, more, origin)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT (origin) WHERE origin IS NOT NULL DO NOTHING",
        )?;
        for record in records {
            let detail = &record.detail;
            insert.execute(params![
                record.at,
                record.event.name(),
                detail.mac,
                detail.label,
                detail.booking,
                detail.device,
                detail.actor,
                detail.reason,
                detail.number,
                i64::try_from(record.repeated).unwrap_or(i64::MAX),
                record
                    .connection
                    .map(|n| i64::try_from(n).unwrap_or(i64::MAX)),
                (!detail.more.is_empty())
                    .then(|| serde_json::to_string(&detail.more).ok())
                    .flatten(),
                record.origin,
            ])?;
        }
        transaction.execute(
            "DELETE FROM ops_events WHERE id <=
                (SELECT seq FROM sqlite_sequence WHERE name = 'ops_events') - ?1",
            [MAX_ROWS],
        )?;
    }
    Ok(())
}

/// The ids of the newest events that have one, at most `most`: see [`Record::origin`].
pub(crate) fn origins(database: &Connection, most: usize) -> rusqlite::Result<Vec<String>> {
    database
        .prepare(
            "SELECT origin FROM ops_events WHERE origin IS NOT NULL ORDER BY id DESC LIMIT ?1",
        )?
        .query_map([most as i64], |row| row.get(0))?
        .collect()
}

/// Removes events older than `days` at `now`.
pub(crate) fn prune(database: &Connection, now: i64, days: u32) -> rusqlite::Result<()> {
    database.execute(
        "DELETE FROM ops_events WHERE at < ?1",
        [now - i64::from(days) * 86_400],
    )?;
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SelectError {
    /// The cursor is foreign or expired; the message says what to do.
    Cursor(&'static str),
    Database(String),
}

impl From<rusqlite::Error> for SelectError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error.to_string())
    }
}

impl From<SelectError> for String {
    fn from(error: SelectError) -> Self {
        match error {
            SelectError::Cursor(message) => message.to_owned(),
            SelectError::Database(error) => format!("Cannot read the event history: {error}."),
        }
    }
}

/// Whether the database holds the event history: a hub from before it has no such table.
fn has_history(database: &Connection) -> rusqlite::Result<bool> {
    database.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'ops_events')",
        [],
        |row| row.get(0),
    )
}

/// The page of events `query` asks for, and the stream its cursor belongs to.
pub(crate) fn select(
    database: &Connection,
    query: &Options,
) -> Result<(Page, String), SelectError> {
    // One read transaction: a row the hub writes between these statements must not land both in
    // this page and, through a cursor older than it, in the next.
    let database = database.unchecked_transaction()?;
    let stream: String =
        database.query_row("SELECT stream FROM ops_stream WHERE id = 1", [], |row| {
            row.get(0)
        })?;
    let latest: u64 = database
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name = 'ops_events'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .unwrap_or(0)
        .max(0) as u64;
    let oldest: u64 = database
        .query_row("SELECT min(id) FROM ops_events", [], |row| {
            row.get::<_, Option<i64>>(0)
        })?
        .map_or(latest + 1, |id| id.max(0) as u64);
    let lines = query.lines();
    let event = query.event().map(Event::name);
    let host = query.host();
    let since = query.since();
    // `tether-hub logs` may be newer than the running hub, whose table has no such column yet.
    let more: bool = database.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('ops_events') WHERE name = 'more')",
        [],
        |row| row.get(0),
    )?;
    let more = if more { "more" } else { "NULL" };
    let columns = format!(
        "SELECT id, at, event, host_id, label, booking, device, actor, reason, number, repeated,
                connection, {more} FROM ops_events
         WHERE (?1 IS NULL OR event = ?1)
           AND (?2 IS NULL OR host_id = ?2 OR (host_id IS NOT NULL AND label = ?2))
           AND (?3 IS NULL OR at >= ?3)"
    );
    let read = |row: &rusqlite::Row<'_>| -> rusqlite::Result<Entry> {
        let name: String = row.get(2)?;
        Ok(Entry::from_row(
            row.get::<_, i64>(0)?.max(0) as u64,
            row.get(1)?,
            Event::named(&name).unwrap_or(Event::Unknown),
            row.get::<_, Option<i64>>(11)?.map(|n| n.max(0) as u64),
            Detail {
                mac: row.get(3)?,
                label: row.get(4)?,
                booking: row.get(5)?,
                device: row.get(6)?,
                actor: row.get(7)?,
                reason: row.get(8)?,
                number: row.get(9)?,
                more: row
                    .get::<_, Option<String>>(12)?
                    .and_then(|text| serde_json::from_str(&text).ok())
                    .unwrap_or_default(),
            },
            row.get::<_, i64>(10)?.max(0) as u64,
        ))
    };
    let (entries, sequence, truncated, more) = if let Some((cursor, after)) = query.after() {
        if *cursor != stream || *after > latest {
            return Err(SelectError::Cursor(FOREIGN_CURSOR));
        }
        if *after < oldest.saturating_sub(1) {
            return Err(SelectError::Cursor(EXPIRED_CURSOR));
        }
        let mut statement =
            database.prepare_cached(&format!("{columns} AND id > ?4 ORDER BY id LIMIT ?5"))?;
        let mut entries = statement
            .query_map(
                params![event, host, since, *after as i64, lines as i64 + 1],
                read,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let more = entries.len() > lines;
        entries.truncate(lines);
        // With filters, a short page has looked at every row up to the latest.
        let next = if more {
            entries.last().map_or(*after, Entry::sequence)
        } else {
            latest
        };
        (entries, next, false, more)
    } else {
        let mut statement =
            database.prepare_cached(&format!("{columns} ORDER BY id DESC LIMIT ?4"))?;
        let mut entries = statement
            .query_map(params![event, host, since, lines as i64 + 1], read)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let skipped = entries.len() > lines;
        entries.truncate(lines);
        entries.reverse();
        (entries, latest, skipped || oldest > 1, false)
    };
    Ok((
        Page {
            entries,
            cursor: format!("{stream}:{sequence}"),
            sequence,
            truncated,
            more,
        },
        stream,
    ))
}

/// The event history of a state folder, opened read-only.
pub(crate) struct Reader(History);

impl Reader {
    /// None when the folder has no database, or one from a hub that kept no event history.
    pub(crate) fn open(folder: &Path) -> Result<Option<Self>, String> {
        let history = History::open_to_read(folder).map_err(|error| {
            crate::history::unopenable(&folder.join(crate::history::DATABASE_FILE), &error, false)
        })?;
        let Some(history) = history else {
            return Ok(None);
        };
        if !has_history(&history.database()).map_err(|error| error.to_string())? {
            return Ok(None);
        }
        let stream: Option<String> = history
            .database()
            .query_row("SELECT stream FROM ops_stream WHERE id = 1", [], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|error| error.to_string())?;
        if !stream.as_deref().is_some_and(valid_stream) {
            return Ok(None);
        }
        Ok(Some(Self(history)))
    }

    pub(crate) fn select(&self, query: &Options) -> Result<(Page, String), String> {
        select(&self.0.database(), query).map_err(String::from)
    }
}

//! The hub's database, `hub.sqlite3` in the state folder: what the hub records as it runs, kept
//! across restarts. This includes the build library, each Mac's load and when it was last
//! seen. `hub.json` stays the list of Macs and invites, because the `host` and
//! `invite` commands edit it while a hub runs and the hub reads it again when it changes.
//!
//! A Mac reports its load every few seconds. The hub adds the reports of the current minute up
//! in memory and writes a minute when it is over (and whatever it holds when it stops), as one
//! row: the average and the highest processor and memory use of the reports in it. A row written
//! for a minute that already has one (the hub stopped and started again within the minute) is
//! merged with it, weighted by the reports in each. Rows older than the `load-history` setting
//! are removed once an hour. SQLite reuses the freed pages, so shortening the history does not
//! shrink the file.
//!
//! The schema's version is SQLite's `user_version`; [`MIGRATIONS`] takes a database of any
//! earlier version to the current one, in order, all pending steps in one transaction.
//!
//! Every function takes the time as seconds since 1970, so that tests can set the clock.

use std::collections::{HashMap, HashSet};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::Serialize;
use tether_hub_link::protocol::LoadReport;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// The database's file name in the state folder.
pub const DATABASE_FILE: &str = "hub.sqlite3";
/// How long samples are kept when nothing sets `load-history`, in days.
pub const KEEP_DAYS: u64 = 30;
/// How often old samples are removed.
const PRUNE_EVERY: i64 = 60 * 60;

/// How long the database keeps a booking's request and a closed run's marker, in seconds,
/// whatever the `booking-records` setting says. The setting only decides how much of this a lookup
/// believes, so raising it later forgets nothing.
pub const BOOKING_ROWS_KEPT: i64 = 24 * 60 * 60;

/// The steps from one schema version to the next: step `n` takes version `n` to `n + 1`.
pub(crate) const MIGRATIONS: &[&str] = &[
    // 1: load samples and when each Mac was last seen.
    "CREATE TABLE load_samples (
        host_id TEXT NOT NULL,
        -- Minutes since 1970, UTC.
        minute INTEGER NOT NULL,
        -- How many reports the minute holds.
        reports INTEGER NOT NULL,
        -- Percentages: the average of the reports, and the highest.
        cpu REAL NOT NULL,
        cpu_max REAL NOT NULL,
        memory REAL NOT NULL,
        memory_max REAL NOT NULL,
        memory_total INTEGER NOT NULL,
        -- How many of the reports were sent while a device was starting.
        starting INTEGER NOT NULL,
        -- The Mac's devices, and how many were free, at the last report of the minute.
        devices INTEGER NOT NULL,
        free INTEGER NOT NULL,
        PRIMARY KEY (host_id, minute)
    ) WITHOUT ROWID;
    CREATE INDEX load_samples_by_minute ON load_samples (minute);
    CREATE TABLE hosts_seen (
        host_id TEXT PRIMARY KEY,
        -- Seconds since 1970.
        last_seen INTEGER NOT NULL
    ) WITHOUT ROWID;",
    include_str!("library.sql"),
    include_str!("runs.sql"),
    include_str!("webhooks.sql"),
    include_str!("run-screenshots.sql"),
    "ALTER TABLE flow_runs ADD COLUMN service_tier TEXT;",
    include_str!("run-videos.sql"),
    "ALTER TABLE builds ADD COLUMN process_name TEXT;",
    "ALTER TABLE builds ADD COLUMN package_sha256 TEXT;",
    "ALTER TABLE flow_runs ADD COLUMN report_deadline INTEGER;
     CREATE INDEX flow_runs_by_deadline ON flow_runs(report_deadline)
     WHERE status='running' AND report_deadline IS NOT NULL;",
    // The roster lives in hub.json. A legacy display name cannot establish
    // who contributed a particular file. Leave unknown IDs unset.
    "ALTER TABLE builds ADD COLUMN uploader_id TEXT;
     ALTER TABLE recordings ADD COLUMN author_id TEXT;",
    // Only enough to recognize a request after a hub restart. No grant or device state.
    "CREATE TABLE booking_requests (
        request_hash TEXT PRIMARY KEY,
        selection_hash TEXT NOT NULL,
        created INTEGER NOT NULL
     ) WITHOUT ROWID;
     CREATE INDEX booking_requests_by_time ON booking_requests(created);",
    // The upload pins the repacked file. The separate download digest
    // continues to identify packages actually sent to a browser.
    "ALTER TABLE builds ADD COLUMN archive_sha256 TEXT;
     UPDATE builds SET archive_sha256=package_sha256 WHERE package_sha256 IS NOT NULL;",
    include_str!("operations.sql"),
    // The device session a recording was made in, when whoever uploaded it named one.
    "ALTER TABLE recordings ADD COLUMN session_id TEXT;",
    // A review notification says which build it is about: its platform and version, as they were
    // when the review changed, so that a retry sends the same body.
    include_str!("webhooks-build.sql"),
    include_str!("builds-abis.sql"),
    // Device sessions that were no booking stand beside the finished bookings: an agent's hold
    // (`agent`) and a person's session in the browser (`person`). The names are those of the time.
    "ALTER TABLE usage_grants ADD COLUMN kind TEXT NOT NULL DEFAULT 'booking';
     ALTER TABLE usage_grants ADD COLUMN host_label TEXT;
     ALTER TABLE usage_grants ADD COLUMN device_id TEXT;
     ALTER TABLE usage_grants ADD COLUMN device_label TEXT;
     CREATE INDEX usage_grants_by_member ON usage_grants (member_id, id);",
    // When each token was used last, by its id. The row without an id says since when the hub
    // keeps this: before that, nothing is known of a token's use.
    "CREATE TABLE token_uses (
        token TEXT PRIMARY KEY,
        used INTEGER NOT NULL
     ) WITHOUT ROWID;
     INSERT INTO token_uses VALUES ('', CAST(strftime('%s', 'now') AS INTEGER));",
    include_str!("builds-target.sql"),
    // What only some events have (a pool, a slot, counts), as JSON, and the id a Mac gave an event
    // that waited in a file: the same event may come again, over another Mac too.
    "ALTER TABLE ops_events ADD COLUMN more TEXT;
     ALTER TABLE ops_events ADD COLUMN origin TEXT;
     CREATE UNIQUE INDEX ops_events_by_origin ON ops_events (origin) WHERE origin IS NOT NULL;",
    include_str!("unkept-devices.sql"),
    include_str!("booking-turns.sql"),
    include_str!("baseline-saves.sql"),
    include_str!("hosts-holding.sql"),
    // The requested pool and time from joining the queue to the first delivered reply.
    // Old rows and sessions outside a booking have no request to recognise again.
    "ALTER TABLE usage_grants ADD COLUMN requested_pool TEXT;
     ALTER TABLE usage_grants ADD COLUMN request_reply_ms INTEGER;
     ALTER TABLE usage_grants ADD COLUMN request_hash TEXT;
     CREATE UNIQUE INDEX usage_grants_by_request ON usage_grants (request_hash)
     WHERE request_hash IS NOT NULL;
     -- Keep refusals out of the cap on sessions. One token-scoped ID can be retried and
     -- later admitted. Only typed outcomes and requested dimensions accompany the hash.
     CREATE TABLE usage_ungranted (
        id INTEGER PRIMARY KEY,
        request_hash TEXT NOT NULL UNIQUE,
        ended INTEGER NOT NULL,
        token_id TEXT,
        requested_pool TEXT,
        platform TEXT,
        outcome TEXT NOT NULL,
        reason TEXT NOT NULL,
        queued INTEGER NOT NULL
     );
     CREATE INDEX usage_ungranted_by_end ON usage_ungranted (ended);
     CREATE INDEX usage_ungranted_by_token ON usage_ungranted (token_id, ended);",
    // An older reply need not be a success. A cleanup can finish after the grant row
    // was written. Only a pending confirmation has a temporary generation to match.
    "ALTER TABLE usage_grants ADD COLUMN first_reply_failed INTEGER;
     ALTER TABLE usage_grants ADD COLUMN request_success_ms INTEGER;
     ALTER TABLE usage_grants ADD COLUMN cleanup_state TEXT;
     ALTER TABLE usage_grants ADD COLUMN cleanup_ms INTEGER;
     ALTER TABLE usage_grants ADD COLUMN cleanup_generation TEXT;",
    // An earlier booking says nothing about the worker's actual preparation.
    "ALTER TABLE usage_grants ADD COLUMN worker_start TEXT;",
    include_str!("build-requests.sql"),
];

/// One report, as the hub records it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub load: LoadReport,
    /// The Mac's devices when the report came, and how many of them were free.
    pub devices: u32,
    pub free: u32,
}

/// The reports of one Mac in one minute, added up.
#[derive(Debug, Clone, Copy)]
struct Minute {
    minute: i64,
    reports: u32,
    cpu_sum: f64,
    cpu_max: f64,
    memory_sum: f64,
    memory_max: f64,
    memory_total: u64,
    starting: u32,
    devices: u32,
    free: u32,
    /// When the last report came.
    at: i64,
}

impl Minute {
    fn new(minute: i64) -> Self {
        Self {
            minute,
            reports: 0,
            cpu_sum: 0.0,
            cpu_max: 0.0,
            memory_sum: 0.0,
            memory_max: 0.0,
            memory_total: 0,
            starting: 0,
            devices: 0,
            free: 0,
            at: 0,
        }
    }

    fn add(&mut self, reading: &Reading, at: i64) {
        let load = reading.load.sanitized();
        self.reports += 1;
        self.cpu_sum += load.cpu_percent;
        self.cpu_max = self.cpu_max.max(load.cpu_percent);
        self.memory_sum += load.memory_percent;
        self.memory_max = self.memory_max.max(load.memory_percent);
        self.memory_total = load.memory_total_bytes;
        self.starting += u32::from(load.starting_device);
        self.devices = reading.devices;
        self.free = reading.free;
        self.at = at;
    }
}

/// Processor and memory use of one Mac over one stretch of time (one bucket of a range).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Bucket {
    /// When the bucket starts, in seconds since 1970.
    pub start: i64,
    /// Averages over the bucket, and the highest values in it, in percent.
    pub cpu: f64,
    pub cpu_max: f64,
    pub memory: f64,
    pub memory_max: f64,
    pub memory_total_bytes: u64,
    /// Whether a device was starting at some time in the bucket.
    pub starting: bool,
    /// The fewest free devices in the bucket, and the most devices.
    pub free: u32,
    pub devices: u32,
}

/// The latest minute recorded for a Mac, for `status` when no hub runs.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LatestSample {
    pub at: i64,
    pub cpu: f64,
    pub memory: f64,
    pub memory_total_bytes: u64,
}

struct Pending {
    /// The minute in progress, per Mac.
    current: HashMap<String, Minute>,
    /// Minutes that are over and not written yet.
    finished: Vec<(String, Minute)>,
    /// When each Mac was last seen, not written yet.
    seen: HashMap<String, i64>,
    /// When each Mac was last seen, written or not: read from the database when it opens and
    /// kept up to date, so the fleet page never waits for the database.
    last_seen: HashMap<String, i64>,
    /// The Macs somebody held a device of when they were last seen, written or not.
    holding: HashSet<String>,
    /// The Macs for which that changed, not written yet.
    held_changed: HashSet<String>,
}

impl Pending {
    fn new(last_seen: HashMap<String, i64>, holding: HashSet<String>) -> Self {
        Self {
            current: HashMap::new(),
            finished: Vec::new(),
            seen: HashMap::new(),
            last_seen,
            holding,
            held_changed: HashSet::new(),
        }
    }

    fn saw(&mut self, host: &str, at: i64) {
        let entry = self.last_seen.entry(host.to_owned()).or_insert(at);
        *entry = (*entry).max(at);
    }
}

/// The database. Its methods block on SQLite: call them from a blocking task, except
/// [`History::record`] and [`History::seen`], which only touch memory.
pub struct History {
    path: PathBuf,
    connection: Mutex<Connection>,
    pending: Mutex<Pending>,
    last_prune: Mutex<i64>,
    /// The days of samples pruning keeps: the `load-history` setting in force.
    keep_days: AtomicU64,
    /// Whether changes wait in a write-ahead file this reader could not read (see
    /// [`Self::open_to_read`]).
    unread_changes: bool,
    /// One more connection that only reads, opened when first needed, for long reads (see
    /// [`Self::reader`]).
    reader: Mutex<Option<Connection>>,
    /// Who may read through it next (see [`Self::turn`]).
    turns: Arc<Semaphore>,
}

/// The connection [`History::reader`] lends: its own read-only one, or the main one when that
/// could not be opened.
pub(crate) enum Reader<'a> {
    Own(MutexGuard<'a, Option<Connection>>),
    Main(MutexGuard<'a, Connection>),
}

impl std::ops::Deref for Reader<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        match self {
            Self::Own(slot) => slot
                .as_ref()
                .unwrap_or_else(|| unreachable!("opened before lent")),
            Self::Main(connection) => connection,
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl History {
    pub(crate) fn database(&self) -> MutexGuard<'_, Connection> {
        lock(&self.connection)
    }

    /// The turn of a request that reads through [`Self::reader`]. Requests wait here, where they
    /// cost nothing: waiting for the connection itself would take one of the threads that check
    /// passwords and store files. Keep it until the read ends, also when the client goes away.
    pub(crate) async fn turn(&self) -> Option<OwnedSemaphorePermit> {
        self.turns.clone().acquire_owned().await.ok()
    }

    /// A connection for a long read, such as a page of events or the usage figures over months:
    /// not the one bookings, events and samples are written through, so the read holds none of
    /// them up. In write-ahead mode the reader and the writer never wait for each other. There
    /// is one such connection, so long reads take turns. Falls back to the main connection if
    /// it cannot be opened.
    pub(crate) fn reader(&self) -> Reader<'_> {
        let mut slot = lock(&self.reader);
        if slot.is_none() {
            let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
            let opened = Connection::open_with_flags(&self.path, flags).and_then(|connection| {
                connection.busy_timeout(Duration::from_secs(5))?;
                Ok(connection)
            });
            match opened {
                Ok(connection) => *slot = Some(connection),
                Err(_) => {
                    drop(slot);
                    return Reader::Main(self.database());
                }
            }
        }
        Reader::Own(slot)
    }

    /// Opens (or creates) the database in `folder`, brings its schema up to date and removes
    /// samples older than [`KEEP_DAYS`].
    pub fn open(folder: &Path, now: i64) -> rusqlite::Result<Self> {
        Self::open_keeping(folder, now, KEEP_DAYS)
    }

    /// [`Self::open`] for a hub that keeps `keep_days` of samples: opening removes what is older,
    /// so a longer history has to be named before the first look.
    pub fn open_keeping(folder: &Path, now: i64, keep_days: u64) -> rusqlite::Result<Self> {
        let path = folder.join(DATABASE_FILE);
        database_files(&path)?;
        let mut connection = Connection::open(&path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        // Check this connection before changing any file permissions or journal settings.
        schema_version(&connection)?;
        // Only the owner may read the hub's records, like the rest of the state folder.
        // SQLite gives its journal files the database's permissions.
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        // Write-ahead logging: readers (`status`) never wait for the writer. NORMAL syncs at
        // checkpoints, not at every minute's write: a power cut can lose the last minutes, never
        // the database.
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        migrate(&mut connection)?;
        // A worker must poll again after a restart. Keep these short-lived
        // observations out of the durable request log and its backups.
        connection.execute_batch(
            "CREATE TEMP TABLE builder_polls (
                project TEXT NOT NULL, agent TEXT NOT NULL, revision TEXT,
                busy INTEGER NOT NULL, seen INTEGER NOT NULL,
                PRIMARY KEY (project, agent)
            ) WITHOUT ROWID;",
        )?;
        let last_seen = read_last_seen(&connection)?;
        let holding = read_holding(&connection)?;
        let history = Self {
            path,
            connection: Mutex::new(connection),
            pending: Mutex::new(Pending::new(last_seen, holding)),
            last_prune: Mutex::new(i64::MIN),
            keep_days: AtomicU64::new(keep_days),
            unread_changes: false,
            reader: Mutex::new(None),
            turns: Arc::new(Semaphore::new(1)),
        };
        history.prune(now)?;
        Ok(history)
    }

    /// Opens the database in `folder` to read it, as `status` does when no hub runs. None when
    /// there is no database.
    pub fn open_to_read(folder: &Path) -> rusqlite::Result<Option<Self>> {
        let path = folder.join(DATABASE_FILE);
        if database_files(&path)?.main.is_none() {
            return Ok(None);
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let read = |connection: Connection| -> rusqlite::Result<_> {
            connection.busy_timeout(Duration::from_secs(5))?;
            let version = schema_version(&connection)?;
            let last_seen = if version == 0 {
                HashMap::new()
            } else {
                read_last_seen(&connection)?
            };
            Ok((connection, last_seen))
        };
        let mut unread_changes = false;
        let (connection, last_seen) = match Connection::open_with_flags(&path, flags).and_then(read)
        {
            // A database in write-ahead mode needs its shared-memory file, which SQLite cannot
            // create in a folder it may not write to, such as a read-only copy. Such a database
            // is read as it is on disk: a hub that stopped has written everything to it. One
            // that did not stop cleanly, or a copy taken while it ran, may have left changes in
            // the write-ahead file, which this way of reading leaves out.
            Err(error) if needs_writable_folder(&error) => {
                unread_changes =
                    std::fs::metadata(write_ahead_file(&path)).is_ok_and(|file| file.len() > 0);
                Connection::open_with_flags(
                    immutable_uri(&path),
                    flags | OpenFlags::SQLITE_OPEN_URI,
                )
                .and_then(read)?
            }
            other => other?,
        };
        Ok(Some(Self {
            path,
            connection: Mutex::new(connection),
            // Only a running hub decides by this, and an older database does not have it.
            pending: Mutex::new(Pending::new(last_seen, HashSet::new())),
            last_prune: Mutex::new(i64::MAX),
            keep_days: AtomicU64::new(KEEP_DAYS),
            unread_changes,
            reader: Mutex::new(None),
            turns: Arc::new(Semaphore::new(1)),
        }))
    }

    /// Whether the database was read without its latest changes: they wait in the write-ahead
    /// file beside it, which SQLite reads only in a folder it may write to.
    pub fn unread_changes(&self) -> bool {
        self.unread_changes
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Adds a report from Mac `host`, received at `now`.
    pub fn record(&self, host: &str, reading: Reading, now: i64) {
        let minute = now.div_euclid(60);
        let mut pending = lock(&self.pending);
        let finished = match pending.current.get_mut(host) {
            Some(current) if current.minute == minute => None,
            Some(current) => Some(std::mem::replace(current, Minute::new(minute))),
            None => {
                pending.current.insert(host.to_owned(), Minute::new(minute));
                None
            }
        };
        if let Some(finished) = finished.filter(|minute| minute.reports > 0) {
            pending.finished.push((host.to_owned(), finished));
        }
        if let Some(current) = pending.current.get_mut(host) {
            current.add(&reading, now);
        }
        pending.saw(host, now);
    }

    /// Notes that Mac `host` was connected at `now`. A Mac that reports its load is seen with
    /// every report; the hub calls this when a Mac connects and goes, and once a minute for each
    /// Mac connected.
    pub fn seen(&self, host: &str, now: i64) {
        let mut pending = lock(&self.pending);
        let seen = pending.seen.entry(host.to_owned()).or_insert(now);
        *seen = (*seen).max(now);
        pending.saw(host, now);
    }

    /// Notes whether somebody holds a device of Mac `host`, which was just [seen](Self::seen).
    pub(crate) fn holds(&self, host: &str, holding: bool) {
        let mut pending = lock(&self.pending);
        let changed = if holding {
            pending.holding.insert(host.to_owned())
        } else {
            pending.holding.remove(host)
        };
        if changed {
            pending.held_changed.insert(host.to_owned());
        }
    }

    /// The Macs somebody held a device of when they were last seen. Reads no database.
    pub(crate) fn holding(&self) -> HashSet<String> {
        lock(&self.pending).holding.clone()
    }

    /// Writes the minutes that are over by `now`, and removes old samples once an hour.
    pub fn flush(&self, now: i64) -> rusqlite::Result<()> {
        self.write(Some(now.div_euclid(60)))?;
        let due = {
            let last = lock(&self.last_prune);
            now - *last >= PRUNE_EVERY
        };
        if due { self.prune(now) } else { Ok(()) }
    }

    /// Writes everything held in memory, the minute in progress too, as the hub stops.
    pub fn flush_all(&self) -> rusqlite::Result<()> {
        self.write(None)
    }

    /// Writes the minutes before `before` (all of them when None) and the last-seen times.
    fn write(&self, before: Option<i64>) -> rusqlite::Result<()> {
        let (minutes, seen, held) = {
            let mut pending = lock(&self.pending);
            let mut minutes = std::mem::take(&mut pending.finished);
            let over: Vec<String> = pending
                .current
                .iter()
                .filter(|(_, minute)| before.is_none_or(|before| minute.minute < before))
                .map(|(host, _)| host.clone())
                .collect();
            for host in over {
                if let Some(minute) = pending.current.remove(&host)
                    && minute.reports > 0
                {
                    minutes.push((host, minute));
                }
            }
            let mut seen = std::mem::take(&mut pending.seen);
            for (host, minute) in &minutes {
                let entry = seen.entry(host.clone()).or_insert(minute.at);
                *entry = (*entry).max(minute.at);
            }
            let held: Vec<(String, bool)> = std::mem::take(&mut pending.held_changed)
                .into_iter()
                .map(|host| {
                    let holding = pending.holding.contains(&host);
                    (host, holding)
                })
                .collect();
            (minutes, seen, held)
        };
        if minutes.is_empty() && seen.is_empty() && held.is_empty() {
            return Ok(());
        }
        let result = (|| {
            let mut connection = lock(&self.connection);
            let transaction = connection.transaction()?;
            {
                let mut insert = transaction.prepare_cached(
                    "INSERT INTO load_samples
                        (host_id, minute, reports, cpu, cpu_max, memory, memory_max, memory_total,
                         starting, devices, free)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                     ON CONFLICT (host_id, minute) DO UPDATE SET
                        cpu = (cpu * reports + excluded.cpu * excluded.reports)
                            / (reports + excluded.reports),
                        memory = (memory * reports + excluded.memory * excluded.reports)
                            / (reports + excluded.reports),
                        cpu_max = max(cpu_max, excluded.cpu_max),
                        memory_max = max(memory_max, excluded.memory_max),
                        memory_total = excluded.memory_total,
                        starting = starting + excluded.starting,
                        devices = excluded.devices,
                        free = excluded.free,
                        reports = reports + excluded.reports",
                )?;
                for (host, minute) in &minutes {
                    let reports = f64::from(minute.reports);
                    insert.execute(params![
                        host,
                        minute.minute,
                        minute.reports,
                        minute.cpu_sum / reports,
                        minute.cpu_max,
                        minute.memory_sum / reports,
                        minute.memory_max,
                        i64::try_from(minute.memory_total).unwrap_or(i64::MAX),
                        minute.starting,
                        minute.devices,
                        minute.free,
                    ])?;
                }
                let mut seen_at = transaction.prepare_cached(
                    "INSERT INTO hosts_seen (host_id, last_seen) VALUES (?1, ?2)
                     ON CONFLICT (host_id) DO UPDATE SET
                        last_seen = max(last_seen, excluded.last_seen)",
                )?;
                for (host, at) in &seen {
                    seen_at.execute(params![host, at])?;
                }
                let mut held_there = transaction
                    .prepare_cached("UPDATE hosts_seen SET holding = ?2 WHERE host_id = ?1")?;
                for (host, holding) in &held {
                    held_there.execute(params![host, holding])?;
                }
            }
            transaction.commit()
        })();
        if result.is_err() {
            // Keep what could not be written for the next try; a minute that is in progress
            // again by then is merged in the database instead.
            let mut pending = lock(&self.pending);
            pending.finished.extend(minutes);
            for (host, at) in seen {
                let entry = pending.seen.entry(host).or_insert(at);
                *entry = (*entry).max(at);
            }
            (pending.held_changed).extend(held.into_iter().map(|(host, _)| host));
        }
        result
    }

    /// Sets how many days of samples the next pruning keeps.
    pub fn set_keep_days(&self, days: u64) {
        self.keep_days.store(days, Ordering::Relaxed);
    }

    /// How long samples are kept, in seconds.
    pub fn keep_seconds(&self) -> i64 {
        self.keep_days.load(Ordering::Relaxed) as i64 * 86_400
    }

    /// Removes samples older than the history kept at `now`.
    pub fn prune(&self, now: i64) -> rusqlite::Result<()> {
        let oldest = (now - self.keep_seconds()).div_euclid(60);
        lock(&self.connection).execute(
            "DELETE FROM load_samples WHERE minute < ?1",
            params![oldest],
        )?;
        lock(&self.connection).execute(
            "DELETE FROM booking_requests WHERE created < ?1",
            params![now - BOOKING_ROWS_KEPT],
        )?;
        lock(&self.connection).execute(
            "DELETE FROM build_requests WHERE created <= ?1",
            params![now - 86_400],
        )?;
        crate::unkept::prune(&lock(&self.connection), now)?;
        crate::saves::prune(&lock(&self.connection), now)?;
        crate::library::prune(self, now)?;
        *lock(&self.last_prune) = now;
        Ok(())
    }

    /// The samples of each Mac from `from` (inclusive) to `to` (exclusive), seconds since 1970,
    /// in buckets of `step` seconds (a whole number of minutes) aligned to multiples of `step`.
    /// Buckets with no samples are left out.
    pub fn range(
        &self,
        from: i64,
        to: i64,
        step: i64,
    ) -> rusqlite::Result<HashMap<String, Vec<Bucket>>> {
        let step_minutes = (step / 60).max(1);
        let connection = self.reader();
        // One snapshot for all the Macs.
        let snapshot = connection.unchecked_transaction()?;
        let mut seen = snapshot.prepare_cached("SELECT host_id FROM hosts_seen")?;
        // A Mac at a time, along the primary key: grouping all of them at once sorts every sample
        // of the range, in temporary files once that outgrows the cache. Every Mac with samples
        // is in `hosts_seen`: both are written in one transaction.
        let mut query = snapshot.prepare_cached(
            "SELECT (minute / ?3) * ?3 AS bucket,
                    sum(cpu * reports) / sum(reports), max(cpu_max),
                    sum(memory * reports) / sum(reports), max(memory_max),
                    max(memory_total), sum(starting) > 0, min(free), max(devices)
             FROM load_samples
             WHERE host_id = ?4 AND minute >= ?1 AND minute < ?2
             GROUP BY bucket
             ORDER BY bucket",
        )?;
        let mut hosts: HashMap<String, Vec<Bucket>> = HashMap::new();
        for host in seen.query_map([], |row| row.get::<_, String>(0))? {
            let host = host?;
            let buckets = query
                .query_map(
                    params![from.div_euclid(60), to.div_euclid(60), step_minutes, host],
                    |row| {
                        Ok(Bucket {
                            start: row.get::<_, i64>(0)? * 60,
                            cpu: row.get(1)?,
                            cpu_max: row.get(2)?,
                            memory: row.get(3)?,
                            memory_max: row.get(4)?,
                            memory_total_bytes: row.get::<_, i64>(5)?.max(0) as u64,
                            starting: row.get(6)?,
                            free: row.get(7)?,
                            devices: row.get(8)?,
                        })
                    },
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if !buckets.is_empty() {
                hosts.insert(host, buckets);
            }
        }
        Ok(hosts)
    }

    /// When each Mac was last seen, written or not. Reads no database.
    pub fn last_seen(&self) -> HashMap<String, i64> {
        lock(&self.pending).last_seen.clone()
    }

    /// The Macs with samples from `from` on.
    pub fn hosts_since(&self, from: i64) -> rusqlite::Result<HashSet<String>> {
        let connection = self.reader();
        // One look into each Mac's samples, not a walk over all of them.
        let mut query = connection.prepare_cached(
            "SELECT host_id FROM hosts_seen AS h
             WHERE EXISTS (SELECT 1 FROM load_samples WHERE host_id = h.host_id AND minute >= ?1)",
        )?;
        query
            .query_map(params![from.div_euclid(60)], |row| row.get(0))?
            .collect()
    }

    /// The latest written minute of Mac `host`.
    pub fn latest(&self, host: &str) -> rusqlite::Result<Option<LatestSample>> {
        let connection = lock(&self.connection);
        connection
            .prepare_cached(
                "SELECT minute, cpu, memory, memory_total FROM load_samples
                 WHERE host_id = ?1 ORDER BY minute DESC LIMIT 1",
            )?
            .query_row(params![host], |row| {
                Ok(LatestSample {
                    at: row.get::<_, i64>(0)? * 60,
                    cpu: row.get(1)?,
                    memory: row.get(2)?,
                    memory_total_bytes: row.get::<_, i64>(3)?.max(0) as u64,
                })
            })
            .optional()
    }

    /// The database's size on disk, its write-ahead log included.
    pub fn size_bytes(&self) -> u64 {
        let wal = self.path.with_extension("sqlite3-wal");
        [&self.path, &wal]
            .iter()
            .filter_map(|path| std::fs::metadata(path).ok())
            .map(|metadata| metadata.len())
            .sum()
    }
}

fn read_last_seen(connection: &Connection) -> rusqlite::Result<HashMap<String, i64>> {
    let mut query = connection.prepare("SELECT host_id, last_seen FROM hosts_seen")?;
    query
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect()
}

fn read_holding(connection: &Connection) -> rusqlite::Result<HashSet<String>> {
    let mut query = connection.prepare("SELECT host_id FROM hosts_seen WHERE holding")?;
    query.query_map([], |row| row.get(0))?.collect()
}

/// Whether SQLite failed because it could not write beside the database.
fn needs_writable_folder(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::ReadOnly | rusqlite::ErrorCode::CannotOpen)
    )
}

/// The file beside the database at `path` that holds changes not yet written into it.
fn write_ahead_file(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push("-wal");
    PathBuf::from(name)
}

/// `path` as a URI that opens the database without its write-ahead files.
fn immutable_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file:");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri.push_str("?immutable=1");
    uri
}

/// What `serve` and `status` say about a database at `path` they could not open; `writing` when
/// the hub must write to it.
pub fn unopenable(path: &Path, error: &rusqlite::Error, writing: bool) -> String {
    let remedy = if is_newer(error) {
        " Run that version of the hub or a later one with this folder, or give this one another folder with --state-dir."
    } else if writing && needs_writable_folder(error) {
        " The hub needs to write to it and to its folder: run it as the user that owns them, or choose another folder with --state-dir."
    } else if writing && error.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull) {
        " The disk it is on is full: free some space on it and try again."
    } else {
        ""
    };
    format!(
        "Could not open the hub's database, {}: {error}.{remedy}",
        path.display()
    )
}

/// Whether `error` is the one [`newer`] makes.
fn is_newer(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(failure, Some(_))
            if failure.extended_code == rusqlite::ffi::SQLITE_MISMATCH
    )
}

/// What a hub says about a database that a later version has already changed.
fn newer(version: u32) -> rusqlite::Error {
    let latest = MIGRATIONS.len();
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_MISMATCH),
        Some(format!(
            "the database is from a newer version of the hub (schema {version}, this hub knows up to {latest})"
        )),
    )
}

/// Inserts that omit a column rely on its nullability and default as well as its type.
#[derive(PartialEq, Eq)]
struct Column {
    declared_type: String,
    primary_key: i64,
    hidden: i64,
    not_null: bool,
    default: Option<String>,
}

impl Column {
    fn needs_value(&self) -> bool {
        self.hidden == 0
            && self.not_null
            && self.default.as_deref().is_none_or(|value| {
                value
                    .trim_matches(['(', ')', ' ', '\t', '\n', '\r'])
                    .eq_ignore_ascii_case("NULL")
            })
    }
}

/// SQLite shares a case-insensitive namespace between tables, views and indexes.
/// A generated column occupies a name but cannot take the place of a writable one.
struct Schema {
    objects: HashSet<String>,
    columns: HashMap<(String, String), Column>,
    // Ordered writable columns of tables that still take INSERTs without a column list.
    positional: Vec<(String, String)>,
    // Triggers have their own namespace. A migration can also replace an older trigger.
    triggers: HashMap<String, String>,
    // Table, explicit name, partial flag and ordered key columns with their collations.
    unique: HashSet<(String, String, bool, String)>,
    // Prepared only, never executed. Derived exclusively from shipped migrations.
    conflicts: Vec<String>,
}

fn inspect_schema(connection: &Connection) -> rusqlite::Result<Schema> {
    let objects = connection
        .prepare(
            "SELECT lower(name) FROM main.sqlite_schema
             WHERE type IN ('table', 'view', 'index') AND name NOT GLOB 'sqlite_*'",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut positional = Vec::new();
    let columns = connection
        .prepare(
            "SELECT lower(t.name), lower(c.name), c.type, c.pk, c.hidden, c.[notnull], c.dflt_value
             FROM main.sqlite_schema AS t CROSS JOIN pragma_table_xinfo(t.name, 'main') AS c
             WHERE t.type='table' AND t.name NOT GLOB 'sqlite_*'
             ORDER BY lower(t.name), c.cid",
        )?
        .query_map([], |row| {
            let table: String = row.get(0)?;
            let name: String = row.get(1)?;
            let column = Column {
                declared_type: row.get(2)?,
                primary_key: row.get(3)?,
                hidden: row.get(4)?,
                not_null: row.get(5)?,
                default: row.get(6)?,
            };
            // The library triggers and the token-use writer supply values by position.
            // Generated columns do not take a value, even between two writable columns.
            if column.hidden == 0 && matches!(table.as_str(), "discarded_files" | "token_uses") {
                positional.push((table.clone(), name.clone()));
            }
            Ok(((table, name), column))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let triggers = connection
        .prepare(
            "SELECT lower(name), lower(tbl_name) FROM main.sqlite_schema WHERE type='trigger'",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    // Include UNIQUE constraints without depending on SQLite's generated index names.
    // The other columns of a WITHOUT ROWID index are not part of its unique key.
    let unique = connection
        .prepare(
            "SELECT lower(t.name), CASE WHEN i.origin='u' THEN '' ELSE lower(i.name) END,
                    i.partial, json_group_array(json_array(lower(k.name), lower(k.coll)) ORDER BY k.seqno)
             FROM main.sqlite_schema AS t
             CROSS JOIN pragma_index_list(t.name, 'main') AS i
             CROSS JOIN pragma_index_xinfo(i.name, 'main') AS k
             WHERE t.type='table' AND t.name NOT GLOB 'sqlite_*'
               AND i.[unique] AND i.origin <> 'pk' AND k.[key]
             GROUP BY t.name, i.name",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Schema {
        objects,
        columns,
        positional,
        triggers,
        unique,
        conflicts: Vec::new(),
    })
}

/// Derive each version's schema from shipped SQL alone. Cache only those
/// descriptions, never a connection or any operator data.
fn required_schema(version: usize) -> rusqlite::Result<&'static Schema> {
    static REQUIRED: [OnceLock<Schema>; MIGRATIONS.len()] =
        [const { OnceLock::new() }; MIGRATIONS.len()];
    let slot = &REQUIRED[version - 1];
    if let Some(schema) = slot.get() {
        return Ok(schema);
    }
    let db = Connection::open_in_memory()?;
    for step in &MIGRATIONS[..version] {
        db.execute_batch(step)?;
    }
    let mut schema = inspect_schema(&db)?;
    // The index pragmas say whether an index is partial, but omit its predicate.
    // Have SQLite match the conflict target, including WHERE, without comparing SQL text.
    // Only the in-memory schema supplies the table, column and parenthesized key here.
    schema.conflicts = db
        .prepare(
            "SELECT d.tbl_name, k.name, substr(d.sql, instr(d.sql, '('))
             FROM main.sqlite_schema AS d
             CROSS JOIN pragma_index_list(d.tbl_name, 'main') AS i
             CROSS JOIN pragma_index_info(d.name, 'main') AS k
             WHERE d.type='index' AND d.name=i.name AND i.[unique] AND i.partial AND k.seqno=0",
        )?
        .query_map([], |row| {
            let table: String = row.get(0)?;
            let column: String = row.get(1)?;
            let target: String = row.get(2)?;
            Ok(format!(
                "INSERT INTO main.{table} ({column}) VALUES (NULL) ON CONFLICT {target} DO NOTHING"
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(slot.get_or_init(|| schema))
}

fn schema_fits(version: usize, connection: &Connection) -> rusqlite::Result<bool> {
    let actual = inspect_schema(connection)?;
    let required = required_schema(version)?;
    if required
        .columns
        .iter()
        .any(|(key, column)| actual.columns.get(key) != Some(column))
        || actual.positional != required.positional
        || actual.columns.iter().any(|(key, column)| {
            !required.columns.contains_key(key)
                && column.needs_value()
                && required.columns.keys().any(|(table, _)| table == &key.0)
        })
        || !required.unique.is_subset(&actual.unique)
        || required
            .conflicts
            .iter()
            .any(|statement| connection.prepare(statement).is_err())
    {
        return Ok(false);
    }
    // Allow extensions unless a pending migration will need to create the same name.
    let latest = required_schema(MIGRATIONS.len())?;
    let object_conflict = latest
        .objects
        .difference(&required.objects)
        .any(|name| actual.objects.contains(name));
    let column_conflict = latest
        .columns
        .keys()
        .any(|name| !required.columns.contains_key(name) && actual.columns.contains_key(name));
    let trigger_conflict = latest
        .triggers
        .keys()
        .any(|name| required.triggers.get(name) != actual.triggers.get(name));
    Ok(!object_conflict && !column_conflict && !trigger_conflict)
}

/// A negative user_version is invalid too. Never cast it to a huge migration index.
fn schema_version(connection: &Connection) -> rusqlite::Result<u32> {
    let version: u32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version as usize > MIGRATIONS.len() {
        return Err(newer(version));
    }
    // SQLite gives every new database version zero. Only an empty one can start
    // there. For an older hub require its own columns, including those startup
    // reads or prunes, without requiring additions from later migrations.
    let recognized = if version == 0 {
        connection.query_row(
            "SELECT NOT EXISTS (SELECT 1 FROM sqlite_schema)",
            [],
            |row| row.get(0),
        )?
    } else {
        schema_fits(version as usize, connection)?
    };
    if !recognized {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_NOTADB),
            Some("this is not a recognizable hub database. Check the state folder or restore a verified backup".into()),
        ));
    }
    Ok(version)
}

#[derive(PartialEq, Eq)]
struct DatabaseFile {
    device: u64,
    inode: u64,
    size: u64,
    changed: (i64, i64),
}

#[derive(PartialEq, Eq)]
struct DatabaseFiles {
    main: Option<DatabaseFile>,
    wal: Option<DatabaseFile>,
}

/// SQLite may change its journals or shared memory as soon as it opens a database.
/// A hard link into a backup shares those writes despite a lock on a different folder.
fn database_files(path: &Path) -> rusqlite::Result<DatabaseFiles> {
    let present = |suffix: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        let file = Path::new(&name);
        let reason = match file.symlink_metadata() {
            Ok(metadata) if metadata.is_file() && metadata.nlink() == 1 => {
                return Ok(Some(DatabaseFile {
                    device: metadata.dev(),
                    inode: metadata.ino(),
                    size: metadata.len(),
                    changed: (metadata.ctime(), metadata.ctime_nsec()),
                }));
            }
            Ok(_) => "expected a regular file without links. Restore an independent copy of the stopped hub".to_owned(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => error.to_string(),
        };
        Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
            Some(format!("{}: {reason}", file.display())),
        ))
    };
    let main = present("")?;
    let mut wal = None;
    for suffix in ["-wal", "-shm", "-journal"] {
        let Some(file) = present(suffix)? else {
            continue;
        };
        if main.is_none() {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_NOTADB),
                Some(format!(
                    "found {DATABASE_FILE}{suffix} without {DATABASE_FILE}. Restore a complete copy of the stopped hub"
                )),
            ));
        }
        if suffix == "-wal" {
            wal = Some(file);
        }
    }
    Ok(DatabaseFiles { main, wal })
}

/// Even a read-only connection can create or change the WAL index (-shm).
/// Let SQLite rebuild that index in private from the two files that hold the data.
fn copy_for_check(path: &Path) -> std::io::Result<tempfile::TempDir> {
    let folder = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let copy = folder.path().join(DATABASE_FILE);
    std::fs::copy(path, &copy)?;
    std::fs::copy(write_ahead_file(path), write_ahead_file(&copy))?;
    Ok(folder)
}

/// Check an existing database before setup or service changes. Do not create, migrate or prune it.
pub(crate) fn check_schema(folder: &Path) -> Result<(), String> {
    let path = folder.join(DATABASE_FILE);
    let files = || database_files(&path).map_err(|error| unopenable(&path, &error, false));
    let inspect = |before: &DatabaseFiles| {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let scratch;
        let connection = if before.wal.as_ref().is_some_and(|wal| wal.size > 0) {
            // An immutable read of the main file alone would miss committed schema changes.
            scratch = copy_for_check(&path).map_err(|error| {
                format!(
                    "Could not make a temporary copy of {} to check its write-ahead log: {error}",
                    path.display()
                )
            })?;
            Connection::open_with_flags(scratch.path().join(DATABASE_FILE), flags)
        } else {
            Connection::open_with_flags(immutable_uri(&path), flags | OpenFlags::SQLITE_OPEN_URI)
        };
        connection
            .and_then(|connection| schema_version(&connection))
            .map(|_| ())
            .map_err(|error| unopenable(&path, &error, false))
    };
    // A service can still be running during preflight. Retry if a write or
    // checkpoint overlapped the copy, so we never rely on a mixed pair of files.
    for _ in 0..2 {
        let before = files()?;
        if before.main.is_none() {
            return Ok(());
        }
        let checked = inspect(&before);
        if files()? == before {
            return checked;
        }
    }
    Err(format!(
        "{} changed during the check. Retry when the hub is idle or stopped.",
        path.display()
    ))
}

/// Brings the schema to the latest version. A database from a newer hub is refused rather than
/// changed.
pub(crate) fn migrate(connection: &mut Connection) -> rusqlite::Result<()> {
    let version = schema_version(connection)?;
    apply_migrations(connection, version)
}

fn apply_migrations(connection: &mut Connection, version: u32) -> rusqlite::Result<()> {
    if version as usize == MIGRATIONS.len() {
        return Ok(());
    }
    // A later failure must leave all earlier steps of this upgrade retryable too.
    let transaction = connection.transaction()?;
    for step in &MIGRATIONS[version as usize..] {
        transaction.execute_batch(step)?;
    }
    transaction.pragma_update(None, "user_version", MIGRATIONS.len() as i64)?;
    transaction.commit()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_database_in_a_folder_it_may_not_write_to() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        // A name that needs escaping in a URI.
        let inner = folder.path().join("state ?#%");
        std::fs::create_dir(&inner).unwrap();
        drop(History::open(&inner, 1_000_000).unwrap());
        std::fs::set_permissions(&inner, std::fs::Permissions::from_mode(0o500)).unwrap();
        let read = History::open_to_read(&inner);
        std::fs::set_permissions(&inner, std::fs::Permissions::from_mode(0o700)).unwrap();
        // The hub stopped cleanly: everything is in the database itself.
        assert!(!read.unwrap().unwrap().unread_changes());
    }

    #[test]
    fn says_when_a_folder_it_may_not_write_to_holds_changes_it_cannot_read() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let inner = folder.path().join("copy");
        std::fs::create_dir(&inner).unwrap();
        let history = History::open(&inner, T0).unwrap();
        history.record("studio", reading(10.0, 50.0, false), T0);
        history.flush(T0 + 60).unwrap();
        // A copy taken while the hub runs: the database and its write-ahead file, in which the
        // minute just written still waits, but not the shared-memory file.
        let copy = folder.path().join("backup");
        std::fs::create_dir(&copy).unwrap();
        for name in [DATABASE_FILE.to_owned(), format!("{DATABASE_FILE}-wal")] {
            std::fs::copy(inner.join(&name), copy.join(&name)).unwrap();
        }
        assert!(
            std::fs::metadata(copy.join(format!("{DATABASE_FILE}-wal")))
                .unwrap()
                .len()
                > 0
        );
        std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o500)).unwrap();
        let read = History::open_to_read(&copy);
        std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(read.unwrap().unwrap().unread_changes());
        // In a folder it may write to, the same copy is read whole.
        let read = History::open_to_read(&copy).unwrap().unwrap();
        assert!(!read.unread_changes());
        assert_eq!(read.latest("studio").unwrap().unwrap().at, T0);
    }

    #[test]
    fn a_restored_older_schema_migrates_only_at_start_and_keeps_its_records() {
        let folder = tempfile::tempdir().unwrap();
        check_schema(folder.path()).unwrap();
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
        let path = folder.path().join(DATABASE_FILE);
        let db = Connection::open(&path).unwrap();
        db.execute_batch(MIGRATIONS[0]).unwrap();
        db.execute("INSERT INTO hosts_seen VALUES ('studio', ?1)", [T0])
            .unwrap();
        db.pragma_update(None, "user_version", 1).unwrap();
        drop(db);
        let saved = std::fs::read(&path).unwrap();
        check_schema(folder.path()).unwrap();
        assert!(std::fs::read(&path).unwrap() == saved);
        for _ in 0..2 {
            let history = History::open(folder.path(), T0).unwrap();
            assert_eq!(history.last_seen()["studio"], T0);
            assert_eq!(
                schema_version(&history.database()).unwrap() as usize,
                MIGRATIONS.len()
            );
        }
    }

    #[test]
    fn restore_preflight_accepts_copies_of_every_hub_version() {
        let snapshot = tempfile::tempdir().unwrap();
        let original = snapshot.path().join(DATABASE_FILE);
        for (index, migration) in MIGRATIONS.iter().enumerate() {
            let db = Connection::open(&original).unwrap();
            db.execute_batch(migration).unwrap();
            db.pragma_update(None, "user_version", index as i64 + 1)
                .unwrap();
            if index == 0 {
                db.execute(
                    "INSERT INTO hosts_seen (host_id, last_seen) VALUES ('studio', ?1)",
                    [T0],
                )
                .unwrap();
            }
            drop(db);

            let saved = std::fs::read(&original).unwrap();
            let restored = tempfile::tempdir().unwrap();
            let path = restored.path().join(DATABASE_FILE);
            std::fs::copy(&original, &path).unwrap();
            check_schema(restored.path()).unwrap();
            assert!(std::fs::read(&path).unwrap() == saved);
            let history = History::open(restored.path(), T0).unwrap();
            assert_eq!(history.last_seen()["studio"], T0);
            assert_eq!(
                schema_version(&history.database()).unwrap() as usize,
                MIGRATIONS.len()
            );
            assert!(std::fs::read(&original).unwrap() == saved);
        }
    }

    #[test]
    fn restore_preflight_reserves_trigger_names_in_their_own_namespace() {
        // Migration 4 installs queue_reviews and migration 16 replaces it.
        for (version, change) in [
            (
                3,
                "CREATE TRIGGER Queue_Reviews AFTER INSERT ON hosts_seen BEGIN SELECT 1; END;",
            ),
            (15, "DROP TRIGGER queue_reviews"),
            (
                15,
                "DROP TRIGGER queue_reviews;
                 CREATE TRIGGER queue_reviews AFTER INSERT ON hosts_seen BEGIN SELECT 1; END;",
            ),
            (MIGRATIONS.len(), "DROP TRIGGER cancel_reviews"),
        ] {
            refused_restore(version, change);
        }
    }

    #[test]
    fn restore_preflight_requires_the_unique_keys_used_by_the_hub() {
        for change in [
            "",
            "CREATE INDEX ops_events_by_origin ON ops_events(origin) WHERE origin IS NOT NULL",
            "CREATE UNIQUE INDEX ops_events_by_origin ON ops_events(device) WHERE device IS NOT NULL",
            "CREATE UNIQUE INDEX ops_events_by_origin ON ops_events(origin, id) WHERE origin IS NOT NULL",
            "CREATE UNIQUE INDEX ops_events_by_origin ON ops_events(origin COLLATE NOCASE) WHERE origin IS NOT NULL",
            "CREATE UNIQUE INDEX ops_events_by_origin ON ops_events(origin) WHERE origin IS NULL",
        ] {
            refused_restore(21, &format!("DROP INDEX ops_events_by_origin; {change}"));
        }
        refused_restore(
            MIGRATIONS.len(),
            "ALTER TABLE usage_ungranted RENAME COLUMN request_hash TO previous_hash;
             ALTER TABLE usage_ungranted ADD COLUMN request_hash TEXT",
        );
    }

    fn refused_restore(version: usize, change: &str) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(DATABASE_FILE);
        let db = Connection::open(&path).unwrap();
        for step in &MIGRATIONS[..version] {
            db.execute_batch(step).unwrap();
        }
        db.pragma_update(None, "user_version", version as i64)
            .unwrap();
        db.execute_batch(change).unwrap();
        drop(db);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        let saved = std::fs::read(&path).unwrap();
        let why = check_schema(folder.path()).err().unwrap_or_default();
        assert!(why.contains("recognizable hub database"), "{change}: {why}");
        assert!(History::open_to_read(folder.path()).is_err(), "{change}");
        assert!(History::open(folder.path(), T0).is_err(), "{change}");
        assert!(std::fs::read(&path).unwrap() == saved, "{change}");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn restore_preflight_requires_the_column_defaults_and_nullability_of_that_version() {
        // The first observation inserts just host_id and last_seen, then updates holding.
        for holding in [
            "INTEGER NOT NULL",
            "INTEGER NOT NULL DEFAULT 1",
            "INTEGER DEFAULT 0",
        ] {
            refused_restore(
                MIGRATIONS.len(),
                &format!(
                    "DROP TABLE hosts_seen;
                     CREATE TABLE hosts_seen (host_id TEXT PRIMARY KEY, last_seen INTEGER NOT NULL,
                         holding {holding}) WITHOUT ROWID"
                ),
            );
        }
    }

    #[test]
    fn restore_preflight_refuses_an_extension_that_requires_an_extra_value() {
        for extra in ["TEXT NOT NULL", "TEXT NOT NULL DEFAULT NULL"] {
            refused_restore(
                1,
                &format!(
                    "DROP TABLE hosts_seen;
                     CREATE TABLE hosts_seen (host_id TEXT PRIMARY KEY, last_seen INTEGER NOT NULL,
                         extra {extra}) WITHOUT ROWID"
                ),
            );
        }
    }

    #[test]
    fn restore_preflight_keeps_the_column_order_of_positional_writes() {
        for (version, change) in [
            (2, "ALTER TABLE discarded_files ADD COLUMN extra TEXT"),
            (19, "ALTER TABLE token_uses ADD COLUMN extra TEXT DEFAULT 'unused'"),
            (
                19,
                "DROP TABLE token_uses;
                 CREATE TABLE token_uses (used INTEGER NOT NULL, token TEXT PRIMARY KEY) WITHOUT ROWID",
            ),
        ] {
            refused_restore(version, change);
        }
    }

    #[test]
    fn restore_preflight_ignores_generated_columns_in_positional_writes() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(DATABASE_FILE);
        let mut db = Connection::open(&path).unwrap();
        migrate(&mut db).unwrap();
        db.execute_batch(
            "DROP TABLE token_uses;
             CREATE TABLE token_uses (token TEXT PRIMARY KEY, extra INTEGER AS (length(token)),
                 used INTEGER NOT NULL) WITHOUT ROWID",
        )
        .unwrap();
        drop(db);
        check_schema(folder.path()).unwrap();
        let history = History::open(folder.path(), T0).unwrap();
        let db = history.database();
        db.execute("INSERT INTO token_uses VALUES ('example', ?1)", [T0])
            .unwrap();
        let used: i64 = db
            .query_row(
                "SELECT used FROM token_uses WHERE token='example'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(used, T0);
    }

    #[test]
    fn restore_preflight_accepts_extensions_but_reserves_pending_migration_names() {
        for (change, valid) in [
            (
                "ALTER TABLE recordings ADD COLUMN extra TEXT;
                 CREATE TRIGGER booking_requests AFTER INSERT ON hosts_seen BEGIN SELECT 1; END;
                 CREATE INDEX queue_reviews ON builds(id);
                 DROP INDEX flow_screenshots;
                 CREATE UNIQUE INDEX Flow_Screenshots ON flow_cases(\"screenshot\")
                    WHERE (\"screenshot\" IS NOT NULL)",
                true,
            ),
            ("ALTER TABLE recordings ADD COLUMN extra TEXT", true),
            (
                "ALTER TABLE recordings ADD COLUMN extra TEXT NOT NULL DEFAULT 'older'",
                true,
            ),
            ("ALTER TABLE recordings ADD COLUMN author_id TEXT", false),
            ("ALTER TABLE recordings ADD COLUMN AUTHOR_ID INTEGER", false),
            ("CREATE TABLE Booking_Requests (extra TEXT)", false),
            (
                "CREATE VIEW Booking_Requests AS SELECT id FROM recordings",
                false,
            ),
            (
                "CREATE INDEX Booking_Requests_by_time ON recordings(id)",
                false,
            ),
            ("CREATE TABLE Booking_Requests_by_time (extra TEXT)", false),
            (
                "ALTER TABLE recordings ADD COLUMN author_id TEXT GENERATED ALWAYS AS (author) VIRTUAL",
                false,
            ),
            (
                "ALTER TABLE recordings ADD COLUMN extra TEXT; CREATE INDEX extra ON recordings(id)",
                true,
            ),
            (
                "ALTER TABLE recordings ADD COLUMN extra TEXT GENERATED ALWAYS AS (author) VIRTUAL",
                true,
            ),
        ] {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join(DATABASE_FILE);
            let db = Connection::open(&path).unwrap();
            for step in &MIGRATIONS[..10] {
                db.execute_batch(step).unwrap();
            }
            db.pragma_update(None, "user_version", 10).unwrap();
            db.execute_batch(change).unwrap();
            drop(db);
            let before = std::fs::read(&path).unwrap();
            assert_eq!(check_schema(folder.path()).is_ok(), valid, "{change}");
            assert!(std::fs::read(&path).unwrap() == before);
            if valid {
                let history = History::open(folder.path(), T0).unwrap();
                let db = history.database();
                assert!(
                    db.prepare("SELECT extra, author_id FROM recordings")
                        .is_ok()
                );
            } else {
                assert!(History::open(folder.path(), T0).is_err());
                assert!(std::fs::read(&path).unwrap() == before);
            }
        }
    }

    #[test]
    fn restore_preflight_refuses_a_missing_column_before_migration_or_pruning() {
        for (version, change) in [
            (2, "ALTER TABLE builds RENAME COLUMN delete_after TO lost"),
            (
                MIGRATIONS.len(),
                "ALTER TABLE hosts_seen RENAME COLUMN holding TO lost",
            ),
            (
                MIGRATIONS.len(),
                "ALTER TABLE booking_requests RENAME COLUMN selection_hash TO lost",
            ),
            (MIGRATIONS.len(), "DROP TABLE token_uses"),
            (
                MIGRATIONS.len(),
                "ALTER TABLE recordings DROP COLUMN author_id;
             ALTER TABLE recordings ADD COLUMN author_id TEXT GENERATED ALWAYS AS (author) VIRTUAL",
            ),
        ] {
            refused_restore(version, change);
        }
    }

    #[test]
    fn restore_preflight_keeps_orphaned_sqlite_files_without_creating_a_database() {
        for suffix in ["-wal", "-shm", "-journal"] {
            let folder = tempfile::tempdir().unwrap();
            let name = format!("{DATABASE_FILE}{suffix}");
            let file = folder.path().join(&name);
            std::fs::write(&file, b"keep").unwrap();
            let why = check_schema(folder.path()).unwrap_err();
            assert!(why.contains(&name), "{why}");
            assert!(History::open_to_read(folder.path()).is_err());
            assert!(History::open(folder.path(), T0).is_err());
            assert_eq!(std::fs::read(&file).unwrap(), b"keep");
            assert!(!folder.path().join(DATABASE_FILE).exists());
            assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn a_foreign_database_is_refused_before_any_hub_writes() {
        for version in [0, 1] {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join(DATABASE_FILE);
            let db = Connection::open(&path).unwrap();
            db.execute_batch(
                "CREATE TABLE other_app(data TEXT); INSERT INTO other_app VALUES('keep');",
            )
            .unwrap();
            db.pragma_update(None, "user_version", version).unwrap();
            drop(db);
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
            let saved = std::fs::read(&path).unwrap();
            let why = check_schema(folder.path()).unwrap_err();
            assert!(why.contains("hub.sqlite3"), "{why}");
            assert!(History::open(folder.path(), T0).is_err());
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o640
            );
            assert!(std::fs::read(&path).unwrap() == saved);
            assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn a_hard_link_is_not_a_restored_database() {
        let snapshot = tempfile::tempdir().unwrap();
        let original = snapshot.path().join(DATABASE_FILE);
        let db = Connection::open(&original).unwrap();
        db.execute_batch(MIGRATIONS[0]).unwrap();
        db.execute("INSERT INTO hosts_seen VALUES ('studio', ?1)", [T0])
            .unwrap();
        db.pragma_update(None, "user_version", 1).unwrap();
        drop(db);
        std::fs::set_permissions(&original, std::fs::Permissions::from_mode(0o640)).unwrap();
        let saved = std::fs::read(&original).unwrap();

        let restored = tempfile::tempdir().unwrap();
        let path = restored.path().join(DATABASE_FILE);
        std::fs::hard_link(&original, &path).unwrap();
        assert!(check_schema(restored.path()).is_err());
        assert!(History::open(restored.path(), T0).is_err());
        assert_eq!(std::fs::read_dir(restored.path()).unwrap().count(), 1);
        assert!(std::fs::read(&path).unwrap() == saved);

        std::fs::remove_file(&path).unwrap();
        std::fs::copy(&original, &path).unwrap();
        check_schema(restored.path()).unwrap();
        let history = History::open(restored.path(), T0).unwrap();
        assert_eq!(history.last_seen()["studio"], T0);
        assert_eq!(
            schema_version(&history.database()).unwrap() as usize,
            MIGRATIONS.len()
        );
        assert!(std::fs::read(&original).unwrap() == saved);
        assert_eq!(
            std::fs::metadata(&original).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }

    #[test]
    fn a_linked_journal_is_refused_before_sqlite_opens_it() {
        let snapshot = tempfile::tempdir().unwrap();
        let original = snapshot.path().join("keep");
        std::fs::write(&original, b"keep").unwrap();
        for suffix in ["-wal", "-shm", "-journal"] {
            for symbolic in [false, true] {
                let folder = tempfile::tempdir().unwrap();
                let path = folder.path().join(DATABASE_FILE);
                Connection::open(&path)
                    .unwrap()
                    .execute_batch("PRAGMA user_version=0")
                    .unwrap();
                let saved = std::fs::read(&path).unwrap();
                let sidecar = folder.path().join(format!("{DATABASE_FILE}{suffix}"));
                if symbolic {
                    std::os::unix::fs::symlink(&original, &sidecar).unwrap();
                } else {
                    std::fs::hard_link(&original, &sidecar).unwrap();
                }
                let why = check_schema(folder.path()).unwrap_err();
                assert!(why.contains(suffix), "{why}");
                assert!(History::open_to_read(folder.path()).is_err());
                assert!(History::open(folder.path(), T0).is_err());
                assert!(std::fs::read(&path).unwrap() == saved);
                assert_eq!(std::fs::read(&sidecar).unwrap(), b"keep");
                assert_eq!(std::fs::read(&original).unwrap(), b"keep");
                assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2);
            }
        }
    }

    #[test]
    fn matching_table_names_do_not_identify_a_hub_database() {
        for change in [
            "ALTER TABLE hosts_seen RENAME COLUMN last_seen TO other",
            "ALTER TABLE load_samples RENAME COLUMN reports TO other",
        ] {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join(DATABASE_FILE);
            let db = Connection::open(&path).unwrap();
            db.execute_batch(MIGRATIONS[0]).unwrap();
            db.execute_batch(change).unwrap();
            db.pragma_update(None, "user_version", 1).unwrap();
            drop(db);
            let saved = std::fs::read(&path).unwrap();
            assert!(
                check_schema(folder.path())
                    .unwrap_err()
                    .contains("recognizable hub database")
            );
            assert!(History::open(folder.path(), T0).is_err());
            assert!(std::fs::read(&path).unwrap() == saved);
            assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn an_empty_database_can_still_be_initialized() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(DATABASE_FILE);
        Connection::open(&path)
            .unwrap()
            .execute_batch("PRAGMA user_version=0")
            .unwrap();
        let saved = std::fs::read(&path).unwrap();
        check_schema(folder.path()).unwrap();
        assert!(std::fs::read(&path).unwrap() == saved);
        let history = History::open(folder.path(), T0).unwrap();
        assert_eq!(
            schema_version(&history.database()).unwrap() as usize,
            MIGRATIONS.len()
        );
    }

    #[test]
    fn an_unsupported_schema_is_refused_before_changing_the_journal() {
        for version in [9999, -1] {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join(DATABASE_FILE);
            let mut db = Connection::open(&path).unwrap();
            db.pragma_update(None, "journal_mode", "DELETE").unwrap();
            migrate(&mut db).unwrap();
            db.pragma_update(None, "user_version", version).unwrap();
            drop(db);
            let saved = std::fs::read(&path).unwrap();
            assert!(History::open(folder.path(), T0).is_err());
            assert!(History::open_to_read(folder.path()).is_err());
            assert!(std::fs::read(&path).unwrap() == saved);
            assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn says_the_same_about_a_newer_database_when_serving_and_reading() {
        let path = Path::new("/Users/someone/hub/hub.sqlite3");
        let serving = unopenable(path, &newer(99), true);
        assert_eq!(serving, unopenable(path, &newer(99), false));
        assert!(
            serving.starts_with("Could not open the hub's database, /Users/someone/hub/hub.sqlite3: the database is from a newer version of the hub (schema 99"),
            "{serving}"
        );
        assert!(serving.contains("--state-dir"), "{serving}");
    }

    #[test]
    fn process_migration_preserves_old_builds_without_guessing_an_executable() {
        let mut database = Connection::open_in_memory().unwrap();
        for migration in &MIGRATIONS[..7] {
            database.execute_batch(migration).unwrap();
        }
        database.pragma_update(None, "user_version", 7).unwrap();
        database
            .execute_batch(
                "INSERT INTO apps(name, created_at) VALUES('Renamed', 10);
            INSERT INTO builds(app_id, platform, bundle_id, uploader, uploaded_at, file, bytes)
            VALUES(1, 'ios', 'org.example.old', 'Tester', 11, 'old.ipa', 120),
                  (1, 'android', 'org.example.old', 'Tester', 12, 'old.apk', 120);",
            )
            .unwrap();
        migrate(&mut database).unwrap();
        migrate(&mut database).unwrap();
        let names = crate::library::Contributors::new();
        let android = crate::library::build(&database, 2, &names).unwrap();
        assert_eq!(android.get("target"), Some(&serde_json::Value::Null));
        let build = crate::library::build(&database, 1, &names).unwrap();
        // The hub took nothing but simulator builds until then.
        assert_eq!(build["target"], "simulator");
        assert_eq!(build.get("minimum_os"), Some(&serde_json::Value::Null));
        assert_eq!(build["bundle_id"], "org.example.old");
        assert_eq!(build.get("process_name"), Some(&serde_json::Value::Null));
    }

    #[test]
    fn a_later_migration_failure_rolls_back_the_whole_upgrade() {
        let mut db = Connection::open_in_memory().unwrap();
        for step in &MIGRATIONS[..10] {
            db.execute_batch(step).unwrap();
        }
        db.execute_batch(
            "PRAGMA user_version = 10;
             CREATE INDEX booking_requests_by_time ON recordings(id);",
        )
        .unwrap();
        // Bypass preflight to exercise a failure after the contributor columns were added.
        assert!(apply_migrations(&mut db, 10).is_err());
        let version: i64 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 10);
        assert!(db.prepare("SELECT uploader_id FROM builds").is_err());
        assert!(db.prepare("SELECT author_id FROM recordings").is_err());
        db.execute_batch("DROP INDEX booking_requests_by_time;")
            .unwrap();
        migrate(&mut db).unwrap();
        assert_eq!(schema_version(&db).unwrap() as usize, MIGRATIONS.len());
    }

    #[test]
    fn contributor_migration_is_atomic_and_never_infers_identity_from_a_label() {
        let mut db = Connection::open_in_memory().unwrap();
        for migration in &MIGRATIONS[..10] {
            db.execute_batch(migration).unwrap();
        }
        db.execute_batch(
            "PRAGMA user_version = 10;
             INSERT INTO apps(name, created_at) VALUES('Test', 10);
             INSERT INTO builds(app_id,platform,uploader,uploaded_at,file,bytes)
                  VALUES(1,'android','Alex',11,'old.apk',120);
             INSERT INTO recordings(build_id,author,created_at,expires_at,file,mime,bytes)
                  VALUES(1,'Alex',12,123,'old.webm','video/webm',45);
             INSERT INTO comments(build_id,author_id,author,body,created_at)
                  VALUES(1,'old-id','Alex','Check this',13);
             ALTER TABLE recordings ADD COLUMN author_id TEXT;",
        )
        .unwrap();
        // Preflight catches the collision before opening a migration transaction.
        assert!(migrate(&mut db).is_err());
        // Exercise the transaction itself too. The second ALTER fails after the first succeeds.
        assert!(apply_migrations(&mut db, 10).is_err());
        let version = |db: &Connection| {
            db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .unwrap()
        };
        assert_eq!(version(&db), 10);
        assert!(db.prepare("SELECT uploader_id FROM builds").is_err());
        db.execute_batch("ALTER TABLE recordings DROP COLUMN author_id;")
            .unwrap();
        migrate(&mut db).unwrap();
        migrate(&mut db).unwrap();
        assert_eq!(version(&db), MIGRATIONS.len() as i64);
        let names = crate::library::Contributors::from([("replacement", "Alex")]);
        let review = crate::library::preview(&db, 1, 99, &names, &Default::default()).unwrap();
        assert_eq!(review["build"]["uploader"], "");
        assert_eq!(review["build"]["bytes"], 120);
        assert_eq!(review["comments"][0]["author"], "Removed member");
        assert_eq!(review["comments"][0]["body"], "Check this");
        let videos = crate::library::recordings(&db, Some(1), 99, &names).unwrap();
        assert_eq!(videos[0]["author"], "");
        assert_eq!(videos[0]["fileSize"], 45);
        let names = crate::library::Contributors::from([("old-id", "Renamed")]);
        let review = crate::library::preview(&db, 1, 99, &names, &Default::default()).unwrap();
        assert_eq!(review["comments"][0]["author"], "Renamed");
        assert_eq!(review["build"]["uploader"], "");
        let old: (String, String) = db
            .query_row(
                "SELECT b.uploader,r.author FROM builds b JOIN recordings r ON b.id=r.build_id",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(old, ("Alex".into(), "Alex".into()));
    }

    #[test]
    fn tier_migration_preserves_runs_from_before_service_profiles() {
        let mut database = Connection::open_in_memory().unwrap();
        for migration in &MIGRATIONS[..5] {
            database.execute_batch(migration).unwrap();
        }
        database.pragma_update(None, "user_version", 5).unwrap();
        database.execute("INSERT INTO flow_runs(id,owner,author,client,reset_requested,created_at,updated_at) VALUES('old','member','Tester','local',1,11,12)", []).unwrap();
        migrate(&mut database).unwrap();
        migrate(&mut database).unwrap();
        let runs = crate::runs::list(&database, &serde_json::json!({})).unwrap();
        crate::runs::expire_reports(&database, 1000).unwrap();
        assert_eq!(
            crate::runs::detail(&database, "old").unwrap()["status"],
            "running"
        );
        assert_eq!(runs["items"][0]["id"], "old");
        assert_eq!(runs["items"][0]["resetRequested"], true);
        assert_eq!(
            runs["items"][0].get("serviceTier"),
            Some(&serde_json::Value::Null)
        );
    }

    fn reading(cpu: f64, memory: f64, starting: bool) -> Reading {
        Reading {
            load: LoadReport {
                cpu_percent: cpu,
                memory_percent: memory,
                memory_total_bytes: 32 << 30,
                starting_device: starting,
            },
            devices: 4,
            free: 2,
        }
    }

    /// 2026-12-13 10:00:00 UTC.
    const T0: i64 = 1_797_156_000;

    #[test]
    fn a_minute_collapses_to_one_sample() {
        let folder = tether_scratch::folder("minute");
        let history = History::open(&folder, T0).unwrap();
        history.record("studio", reading(10.0, 50.0, false), T0 + 5);
        history.record("studio", reading(30.0, 70.0, true), T0 + 10);
        history.record("studio", reading(20.0, 60.0, false), T0 + 55);
        // The minute is not over: nothing written yet.
        history.flush(T0 + 59).unwrap();
        assert!(history.range(T0 - 3600, T0 + 3600, 60).unwrap().is_empty());
        // A report in the next minute ends it.
        history.record("studio", reading(90.0, 90.0, false), T0 + 61);
        history.flush(T0 + 61).unwrap();
        let range = history.range(T0 - 3600, T0 + 3600, 60).unwrap();
        assert_eq!(
            range["studio"],
            vec![Bucket {
                start: T0,
                cpu: 20.0,
                cpu_max: 30.0,
                memory: 60.0,
                memory_max: 70.0,
                memory_total_bytes: 32 << 30,
                starting: true,
                free: 2,
                devices: 4,
            }]
        );
        // The minute in progress is written once it is over.
        history.flush(T0 + 120).unwrap();
        assert_eq!(history.range(T0, T0 + 3600, 60).unwrap()["studio"].len(), 2);
        assert_eq!(history.last_seen()["studio"], T0 + 61);
        let latest = history.latest("studio").unwrap().unwrap();
        assert_eq!((latest.at, latest.cpu), (T0 + 60, 90.0));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn ranges_group_minutes_into_buckets() {
        let folder = tether_scratch::folder("range");
        let history = History::open(&folder, T0).unwrap();
        // Two hours of one report a minute; processor use goes up a point a minute.
        for minute in 0..120 {
            history.record(
                "studio",
                reading(f64::from(minute) / 2.0, 40.0, minute == 30),
                T0 + i64::from(minute) * 60,
            );
            history.record(
                "lab",
                reading(5.0, 10.0, false),
                T0 + i64::from(minute) * 60,
            );
        }
        history.flush_all().unwrap();
        // The last hour, a minute at a time.
        let hour = history.range(T0 + 3600, T0 + 7200, 60).unwrap();
        assert_eq!(hour["studio"].len(), 60);
        assert_eq!(hour["studio"][0].start, T0 + 3600);
        assert_eq!(hour["studio"][0].cpu, 30.0);
        assert_eq!(hour["lab"].len(), 60);
        assert_eq!(history.hosts_since(T0 + 7140).unwrap().len(), 2);
        assert!(history.hosts_since(T0 + 7200).unwrap().is_empty());
        // Both hours, an hour at a time: the average and the highest of each.
        let hours = history.range(T0, T0 + 7200, 3600).unwrap();
        let studio = &hours["studio"];
        assert_eq!(studio.len(), 2);
        assert_eq!((studio[0].start, studio[1].start), (T0, T0 + 3600));
        assert!((studio[0].cpu - 14.75).abs() < 1e-9, "{}", studio[0].cpu);
        assert_eq!(studio[0].cpu_max, 29.5);
        assert!(studio[0].starting && !studio[1].starting);
        // Ten minutes at a time.
        assert_eq!(
            history.range(T0, T0 + 7200, 600).unwrap()["studio"].len(),
            12
        );
        // Outside the samples: nothing.
        assert!(history.range(T0 + 7200, T0 + 9000, 60).unwrap().is_empty());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn removes_samples_after_thirty_days() {
        let folder = tether_scratch::folder("prune");
        let history = History::open(&folder, T0).unwrap();
        history.record("studio", reading(10.0, 10.0, false), T0);
        history.record("studio", reading(20.0, 20.0, false), T0 + 86_400);
        history.flush_all().unwrap();
        let all = |history: &History| {
            history
                .range(T0 - 86_400, T0 + 90 * 86_400, 60)
                .unwrap()
                .get("studio")
                .map_or(0, Vec::len)
        };
        assert_eq!(all(&history), 2);
        // Thirty days later the first sample is just inside; a minute more and it is gone. The
        // hub removes once an hour, at its regular flush.
        history.flush(T0 + 30 * 86_400).unwrap();
        assert_eq!(all(&history), 2);
        history.flush(T0 + 30 * 86_400 + 60).unwrap();
        assert_eq!(all(&history), 2, "pruned before an hour passed");
        history.flush(T0 + 30 * 86_400 + 3600).unwrap();
        assert_eq!(all(&history), 1);
        drop(history);
        // Opening removes what is too old as well.
        let history = History::open(&folder, T0 + 40 * 86_400).unwrap();
        assert_eq!(all(&history), 0);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn keeps_as_many_days_as_set_and_pruning_keeps_up_with_what_arrives() {
        let folder = tether_scratch::folder("kept-days");
        let history = History::open_keeping(&folder, T0, 2).unwrap();
        assert_eq!(history.keep_seconds(), 2 * 86_400);
        let rows = |history: &History| {
            history
                .database()
                .query_row("SELECT count(*) FROM load_samples", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap()
        };
        // Three days of one report a minute, written as the hub writes them. After the second
        // day every hour's pruning removes what arrived in the hour before.
        for minute in 0..3 * 1440 {
            let at = T0 + i64::from(minute) * 60;
            history.record("studio", reading(1.0, 1.0, false), at);
            history.flush(at + 59).unwrap();
            assert!(rows(&history) <= 2 * 1440 + 61, "minute {minute}");
        }
        assert!(rows(&history) >= 2 * 1440);
        // A shorter history counts from the next pruning, and opening again with it removes
        // nothing more.
        history.set_keep_days(1);
        history.flush(T0 + 3 * 86_400 + 3600).unwrap();
        let kept = rows(&history);
        assert!(kept <= 1440, "{kept}");
        drop(history);
        let history = History::open_keeping(&folder, T0 + 3 * 86_400 + 3600, 365).unwrap();
        assert_eq!(rows(&history), kept);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn keeps_samples_across_a_restart_and_merges_a_minute_split_by_one() {
        let folder = tether_scratch::folder("restart");
        let history = History::open(&folder, T0).unwrap();
        history.record("studio", reading(10.0, 40.0, false), T0 + 1);
        history.record("studio", reading(20.0, 40.0, false), T0 + 6);
        history.seen("studio", T0 + 20);
        // The hub stops in the middle of the minute.
        history.flush_all().unwrap();
        drop(history);
        let mode = std::fs::metadata(folder.join(DATABASE_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);

        let history = History::open(&folder, T0 + 30).unwrap();
        assert_eq!(history.last_seen()["studio"], T0 + 20);
        // Back within the same minute: its reports join the ones written before.
        history.record("studio", reading(40.0, 70.0, false), T0 + 35);
        history.flush(T0 + 60).unwrap();
        let range = history.range(T0, T0 + 60, 60).unwrap();
        let bucket = &range["studio"][0];
        assert!((bucket.cpu - 70.0 / 3.0).abs() < 1e-9, "{}", bucket.cpu);
        assert_eq!((bucket.cpu_max, bucket.memory_max), (40.0, 70.0));
        assert_eq!(history.last_seen()["studio"], T0 + 35);

        // Read only, as `status` does with no hub running.
        drop(history);
        let reader = History::open_to_read(&folder).unwrap().unwrap();
        assert_eq!(reader.latest("studio").unwrap().unwrap().at, T0);
        assert!(reader.size_bytes() > 0);
        assert!(
            History::open_to_read(&tether_scratch::folder("none"))
                .unwrap()
                .is_none()
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_mac_without_samples_since_the_start_is_left_out() {
        let folder = tether_scratch::folder("since");
        let history = History::open(&folder, T0).unwrap();
        history.record("studio", reading(10.0, 10.0, false), T0 + 3600);
        history.record("old", reading(10.0, 10.0, false), T0);
        history.seen("idle", T0 + 3600);
        history.flush_all().unwrap();
        assert_eq!(history.last_seen().len(), 3);
        let range = history.range(T0 + 3600, T0 + 3660, 60).unwrap();
        assert_eq!(range.into_keys().collect::<Vec<_>>(), ["studio"]);
        assert_eq!(
            history.hosts_since(T0 + 3600).unwrap(),
            HashSet::from(["studio".to_owned()])
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn reading_the_load_history_does_not_wait_for_the_main_connection() {
        let folder = tether_scratch::folder("held");
        let history = History::open(&folder, T0).unwrap();
        history.record("studio", reading(10.0, 10.0, false), T0);
        history.flush_all().unwrap();
        let history = &history;
        std::thread::scope(|scope| {
            // Held in here, so that a failure lets go of it before the scope waits.
            let _held = history.database();
            let (done, finished) = std::sync::mpsc::channel();
            scope.spawn(move || {
                let range = history.range(T0, T0 + 60, 60).unwrap();
                let hosts = history.hosts_since(T0).unwrap();
                done.send((range.len(), hosts.len())).unwrap();
            });
            let read = finished
                .recv_timeout(Duration::from_secs(5))
                .expect("the read waited for the main connection");
            assert_eq!(read, (1, 1));
        });
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// How much room a month of one Mac takes, for docs/fleet-macs.md.
    #[test]
    #[ignore = "measures; run by hand"]
    fn measures_a_month() {
        let folder = tether_scratch::folder("size");
        let history = History::open(&folder, T0).unwrap();
        for minute in 0..30 * 24 * 60 {
            history.record("studio-mac", reading(42.5, 61.3, false), T0 + minute * 60);
            if minute % 1000 == 0 {
                history.flush(T0 + minute * 60).unwrap();
            }
        }
        history.flush_all().unwrap();
        lock(&history.connection)
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .unwrap();
        println!("{} bytes for 30 days of one Mac", history.size_bytes());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}

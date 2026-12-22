//! A recoverable reservation. The task owns the original lease from queue
//! admission through disconnect. Nothing is sent to a Mac before attachment.
use super::*;
use crate::fleet::away::{AwayDevice, ListedHold, RETRY_SECONDS, Return, Unknown};
use crate::fleet::{Release, now};
use http::Method;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// The refusal of a booking whose device is not what `require` asks for.
const REQUIREMENTS_UNMET: &str = "The device does not meet the booking's requirements.";
/// The refusal when nothing speaks against the device, but nobody said something `require` asks.
const REQUIREMENTS_UNREPORTED: &str =
    "The device's Mac did not report something the booking requires.";

#[derive(Deserialize, PartialEq, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Selection {
    session_id: String,
    revision: String,
    /// Left out, the hub's `lease-default` applies (see [`resolve`]).
    #[serde(default)]
    lease_seconds: Option<u64>,
    max_lease_seconds: Option<u64>,
    run_id: Option<String>,
    /// Left out, the hub's `queue-wait` applies (see [`resolve`]).
    #[serde(default)]
    wait_seconds: Option<u64>,
    /// What the device must be, as in `devices explain`: `tag=ci,gpu=metal`. The hub checks it
    /// when it makes the booking, for a device whose Mac was away when it is back, and again when
    /// the hub's tags change while the booking waits.
    #[serde(default)]
    require: Option<String>,
    /// For the operator's admission program only: never kept, compared, listed or logged.
    #[serde(default)]
    metadata: Metadata,
    /// The length and the wait the booking has once [`resolve`] ran: what the client sent, or
    /// the hub's `lease-default` and `queue-wait`. Never part of a comparison, so the same request
    /// sent again after a default changed is still the same request.
    #[serde(skip)]
    resolved: Resolved,
}

#[derive(Clone, Copy, Default)]
struct Resolved {
    lease: u64,
    wait: u64,
}

impl PartialEq for Resolved {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// What the client sent as `metadata`, until it was read. No comparison looks at it.
#[derive(Clone, Default, Deserialize)]
struct Metadata(Option<Value>);

impl PartialEq for Metadata {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

type Key = (String, String);
/// What a waiting booking is for, when it was made, and its place in the queue.
type WaitingBooking = (crate::operations::bookings::Facts, i64, Option<usize>);
pub(crate) struct Bookings {
    live: Mutex<HashMap<Key, Entry>>,
    /// The requests the admission program refused. The lock is a leaf.
    denied: Mutex<HashMap<Key, Denied>>,
    /// The requests that are being decided on now, so that one ID runs the program once.
    deciding: Mutex<HashMap<Key, std::sync::Weak<tokio::sync::Mutex<()>>>>,
    observers: tokio::sync::Semaphore,
    interrupted: HashMap<String, String>,
}

impl Bookings {
    pub(crate) fn load(history: &crate::history::History) -> io::Result<Self> {
        let database = history.database();
        let mut query = database
            .prepare("SELECT request_hash, selection_hash FROM booking_requests")
            .map_err(io::Error::other)?;
        let interrupted = query
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(io::Error::other)?
            .collect::<rusqlite::Result<_>>()
            .map_err(io::Error::other)?;
        Ok(Self {
            live: Mutex::default(),
            denied: Mutex::default(),
            deciding: Mutex::default(),
            observers: tokio::sync::Semaphore::new(128),
            interrupted,
        })
    }

    /// The request hash of an interrupted booking this hub still remembers (`booking-records`).
    fn previous(&self, key: &Key, created: i64, kept: u64) -> Option<&String> {
        if created < now() - kept as i64 {
            return None;
        }
        self.interrupted.get(&request_hash(key))
    }
}

/// A request the admission program refused. The same request again gets the same answer, without
/// another run. In memory, for an hour at most: its ID cannot make a booking for that long.
struct Denied {
    selection: Selection,
    sentence: String,
    at: i64,
}

/// The most refusals remembered; the oldest go first.
const DENIED_KEPT: usize = 4096;

impl Bookings {
    /// How many devices token `hash` holds through bookings, and for how many it waits.
    pub(super) fn slots(&self, hash: &str) -> (usize, usize) {
        let entries = self.live.lock().unwrap_or_else(|e| e.into_inner());
        let mine = entries
            .iter()
            .filter(|((owner, _), entry)| owner == hash && !entry.finished);
        mine.fold((0, 0), |(held, waiting), (_, entry)| {
            if entry.queue_ms.is_some() {
                (held + 1, waiting)
            } else {
                (held, waiting + 1)
            }
        })
    }

    /// The turn of the request `key`: whoever holds its lock is deciding on it.
    fn turn(&self, key: &Key) -> Arc<tokio::sync::Mutex<()>> {
        let mut deciding = self.deciding.lock().unwrap_or_else(|e| e.into_inner());
        deciding.retain(|_, turn| turn.strong_count() > 0);
        if let Some(turn) = deciding.get(key).and_then(std::sync::Weak::upgrade) {
            return turn;
        }
        let turn = Arc::new(tokio::sync::Mutex::new(()));
        deciding.insert(key.clone(), Arc::downgrade(&turn));
        turn
    }

    fn deny(&self, key: Key, selection: Selection, sentence: String) {
        let at = now();
        let mut denied = self.denied.lock().unwrap_or_else(|e| e.into_inner());
        denied.retain(|_, denial| denial.at >= at - 3600);
        if denied.len() >= DENIED_KEPT
            && let Some(oldest) = denied
                .iter()
                .min_by_key(|(_, denial)| denial.at)
                .map(|(key, _)| key.clone())
        {
            denied.remove(&oldest);
        }
        denied.insert(
            key,
            Denied {
                selection,
                sentence,
                at,
            },
        );
    }

    /// The sentence that refused the request `key`; None inside when it asks for something else
    /// now.
    fn denial(&self, key: &Key, selection: &Selection) -> Option<Option<String>> {
        let denied = self.denied.lock().unwrap_or_else(|e| e.into_inner());
        denied
            .get(key)
            .map(|denial| (denial.selection == *selection).then(|| denial.sentence.clone()))
    }

    /// Whether every booking has ended and said how.
    pub(crate) fn settled(&self) -> bool {
        let entries = self.live.lock().unwrap_or_else(|e| e.into_inner());
        entries.values().all(|entry| entry.finished)
    }

    /// The bookings that have a device now.
    pub(crate) fn held(&self) -> Vec<crate::sessions::Live> {
        let clock = Instant::now();
        let entries = self.live.lock().unwrap_or_else(|e| e.into_inner());
        entries
            .values()
            .filter(|entry| !entry.finished && entry.status != "pending")
            .filter_map(|entry| {
                Some(crate::sessions::Live {
                    facts: entry.facts.clone()?,
                    started: entry.created + (entry.queue_ms.unwrap_or(0) / 1000) as i64,
                    left: entry.lifetime.as_ref().map(|life| {
                        life.expires
                            .borrow()
                            .saturating_duration_since(clock)
                            .as_secs()
                    }),
                })
            })
            .collect()
    }

    /// The Mac of each booking that waits for a device now, and for how many seconds it has.
    pub(crate) fn waits(&self) -> Vec<(String, i64)> {
        let at = now();
        let entries = self.live.lock().unwrap_or_else(|e| e.into_inner());
        entries
            .values()
            .filter(|entry| !entry.finished && entry.status == "pending")
            .filter_map(|entry| {
                let facts = entry.facts.as_ref()?;
                Some((facts.host.clone(), (at - entry.created).max(0)))
            })
            .collect()
    }

    /// How many bookings wait for a device, and those of member `own`, oldest first, at most
    /// `limit`: their ids, their facts, when they were made and their place in the queue.
    pub(crate) fn waiting_of(
        &self,
        shared: &Shared,
        own: &str,
        limit: usize,
    ) -> (usize, Vec<WaitingBooking>) {
        let entries = self.live.lock().unwrap_or_else(|e| e.into_inner());
        let waiting = || {
            entries
                .values()
                .filter(|entry| !entry.finished && entry.status == "pending")
        };
        let mut mine: Vec<_> = waiting()
            .filter_map(|entry| Some((entry, entry.facts.as_ref()?)))
            .filter(|(_, facts)| facts.member.as_deref() == Some(own))
            .collect();
        mine.sort_by_key(|(entry, _)| entry.created);
        let mine = mine.into_iter().take(limit).map(|(entry, facts)| {
            let position = shared.queue_position(&entry.host, &entry.device, &entry.ticket);
            (facts.clone(), entry.created, position)
        });
        (waiting().count(), mine.collect())
    }

    /// The bookings that hold a device and those that wait for one, oldest first, at most
    /// `limit` of each, for whoever runs the hub. Ids and times only, no session content.
    pub(crate) fn overview(&self, shared: &Shared, limit: usize) -> Value {
        let at = now();
        let entries = self.live.lock().unwrap_or_else(|e| e.into_inner());
        let mut held = Vec::new();
        let mut waiting = Vec::new();
        for ((_, id), entry) in entries.iter() {
            let Some(facts) = entry.facts.as_ref().filter(|_| !entry.finished) else {
                continue;
            };
            let mut item = json!({
                "booking": id, "token": facts.token, "member": facts.member, "run": facts.run,
                "mac": facts.host, "device": facts.device, "model": facts.model,
                "platform": facts.platform, "status": entry.status, "created": entry.created,
                "priority": entry.priority,
            });
            if entry.status == "pending" {
                item["position"] =
                    json!(shared.queue_position(&entry.host, &entry.device, &entry.ticket));
                item["code"] = json!(entry.waits_for(shared).map(Code::word));
                item["waitingSeconds"] = json!((at - entry.created).max(0));
                waiting.push(item);
            } else {
                let since = entry
                    .lifetime
                    .as_ref()
                    .map_or(entry.created, |life| life.unix_start);
                item["heldSeconds"] = json!((at - since).max(0));
                item["leftSeconds"] = json!(
                    entry
                        .lifetime
                        .as_ref()
                        .map(|life| (life.unix_start + life.seconds() as i64 - at).max(0))
                );
                held.push(item);
            }
        }
        drop(entries);
        let bounded = |mut items: Vec<Value>| {
            items.sort_by_key(|item| item["created"].as_i64());
            let total = items.len();
            items.truncate(limit);
            json!({"total": total, "items": items})
        };
        json!({"held": bounded(held), "waiting": bounded(waiting)})
    }
}

fn request_hash(key: &Key) -> String {
    secrets::hash(&format!("booking:{}:{}", key.0, key.1))
}

/// How long a run ID may be used: as long as the longest booking can last, and an hour at least,
/// because a run may last as long as a booking does. `create` and `close_run` both ask this, so a
/// run that may still start a booking always gets its closing marker (or the 503).
fn run_may_be_used(limits: &crate::settings::Limits, stamp: i64, at: i64) -> bool {
    let window = limits.lease_max.max(3600) as i64;
    (at - window..=at + 30).contains(&stamp)
}

/// What a quota counts: a booking made in the last hour, or one that has not finished. The
/// `booking-records` setting decides how long a finished one is remembered, not how many a person
/// may make.
fn counts_toward_quota(entry: &Entry, at: i64) -> bool {
    !entry.finished || entry.created >= at - 3600
}

/// The most finished bookings kept in memory.
const FINISHED_KEPT: usize = 16384;

/// Forgets finished bookings older than `kept` seconds, and then, while more than
/// [`FINISHED_KEPT`] remain, the oldest of those more than an hour old.
fn forget_finished(entries: &mut HashMap<Key, Entry>, at: i64, kept: i64) {
    entries.retain(|_, e| !e.finished || e.created >= at - kept);
    let finished = entries.values().filter(|e| e.finished).count();
    if finished <= FINISHED_KEPT {
        return;
    }
    let mut old: Vec<(i64, Key)> = entries
        .iter()
        .filter(|(_, e)| e.finished && e.created < at - 3600)
        .map(|(key, e)| (e.created, key.clone()))
        .collect();
    old.sort();
    for (_, key) in old.into_iter().take(finished - FINISHED_KEPT) {
        entries.remove(&key);
    }
}

impl Selection {
    /// The length asked for; always set once [`resolve`] has run.
    fn lease(&self) -> u64 {
        self.resolved.lease
    }

    /// The seconds the booking waits for its device; zero without a wait. Set by [`resolve`].
    fn wait(&self) -> u64 {
        self.resolved.wait
    }

    /// Why the device `summary` describes is not what `require` asks for, if it is not: the code
    /// `devices explain` gives for the same. The text was read when the request came in; one that
    /// cannot be read now is met by nothing.
    fn unmet_by(&self, summary: &Value) -> Option<Code> {
        let text = self.require.as_deref()?;
        match tether_hub_link::device_filter::Requirements::parse(text) {
            Ok(asked) => explain::evaluate(summary, &asked).unmet().next(),
            Err(_) => Some(Code::Requirements),
        }
    }

    fn cap(&self, target: &Target) -> u64 {
        let requested = self.max_lease_seconds.unwrap_or(self.lease());
        target
            .lease_limit
            .map_or(requested, |cap| cap.as_secs().min(requested))
    }

    fn fingerprint(&self) -> String {
        let mut fields = format!(
            "selection:{}:{}:{}:{}",
            self.session_id,
            self.revision,
            // As the client sent it: a missing length stays missing.
            self.lease_seconds
                .map_or_else(|| "default".to_owned(), |seconds| seconds.to_string()),
            // As before the wait could be left out: no wait and a missing one read the same.
            self.wait_seconds.unwrap_or(0)
        );
        if let Some(cap) = self.max_lease_seconds {
            fields.push_str(&format!(":{cap}"));
        }
        if let Some(run) = &self.run_id {
            fields.push_str(&format!(":run:{run}"));
        }
        if let Some(require) = &self.require {
            fields.push_str(&format!(":require:{require}"));
        }
        secrets::hash(&fields)
    }
}

/// Fills in the length of the booking from `lease-default` when the client sent none, and checks
/// it and the cap against `lease-max`. The refusal says what the hub's longest booking is.
fn resolve(
    selection: &mut Selection,
    limits: &crate::settings::Limits,
) -> Result<(), (Code, String)> {
    let lease = selection
        .lease_seconds
        .or(limits.lease_default)
        .ok_or_else(|| {
            (
                Code::NoDefaultLength,
                "This hub has no default lease length. Ask for one with leaseSeconds.".to_owned(),
            )
        })?;
    let wait = waiting::booking_wait(limits, selection.wait_seconds)?;
    selection.resolved = Resolved { lease, wait };
    let ceiling = limits.lease_max;
    if lease == 0 || selection.max_lease_seconds.is_some_and(|cap| cap < lease) {
        return Err((
            Code::InvalidLength,
            "Check the booking ID and parameters.".to_owned(),
        ));
    }
    if lease > ceiling || selection.max_lease_seconds.is_some_and(|cap| cap > ceiling) {
        return Err((
            Code::LeaseTooLong,
            format!(
                "This hub books a device for {} at most. Ask for a shorter lease.",
                crate::settings::span_text(ceiling)
            ),
        ));
    }
    Ok(())
}

fn interrupted(shared: &Shared) -> Response<Body> {
    json_response(
        shared,
        StatusCode::OK,
        json!({"status":"interrupted","code":Code::Interrupted.word()}),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Renewal {
    lease_seconds: u64,
}

struct Lifetime {
    attached: Instant,
    unix_start: i64,
    expires: watch::Sender<Instant>,
}

impl Lifetime {
    fn seconds(&self) -> u64 {
        self.expires
            .borrow()
            .duration_since(self.attached)
            .as_secs()
    }

    fn over(&self) -> bool {
        Instant::now() >= *self.expires.borrow()
    }

    // Absolute from the original attachment. A duplicated request can
    // never buy another interval or revive an expired connection.
    fn renew(&self, seconds: u64) -> bool {
        let deadline = self.attached + Duration::from_secs(seconds);
        self.expires.send_if_modified(|current| {
            if Instant::now() >= *current || deadline < *current {
                return false;
            }
            *current = deadline;
            true
        })
    }
}

/// A booking as an administrator sees it.
pub(crate) struct Listed {
    /// The hash of its token and its id: what [`Bookings::end`] takes.
    pub key: (String, String),
    pub facts: crate::operations::bookings::Facts,
    pub created: i64,
    /// Since when it has its device; None while it waits.
    pub held: Option<i64>,
    /// Seconds until it ends unless it is renewed.
    pub left: Option<u64>,
    /// Whether it was told to end and has not yet.
    pub ending: bool,
}

/// How far the end of a booking is.
pub(crate) enum Ended {
    /// It still winds up at the hub.
    Not,
    /// It is over. The Mac's side is `pending`, `done` or `unconfirmed`; None when nothing was
    /// ever sent to the Mac.
    With(Option<&'static str>),
}

impl Bookings {
    /// Every booking that is not over.
    pub(crate) fn listed(&self) -> Vec<Listed> {
        let clock = Instant::now();
        let entries = self.live.lock().unwrap_or_else(|e| e.into_inner());
        (entries.iter())
            .filter(|(_, entry)| !entry.finished)
            .filter_map(|(key, entry)| {
                let granted = entry.queue_ms.is_some();
                Some(Listed {
                    key: key.clone(),
                    facts: entry.facts.clone()?,
                    created: entry.created,
                    held: granted
                        .then(|| entry.created + (entry.queue_ms.unwrap_or(0) / 1000) as i64),
                    left: entry.lifetime.as_ref().map(|life| {
                        let end = *life.expires.borrow();
                        end.saturating_duration_since(clock).as_secs()
                    }),
                    ending: entry.stop.is_cancelled(),
                })
            })
            .collect()
    }

    /// Ends a booking the way its own client's `cancel` does, with an administrator's words for
    /// the holder. False when it was over or ending before; the first reason stays.
    pub(crate) fn end(&self, key: &(String, String), reason: Option<&str>) -> bool {
        let mut entries = self.live.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = (entries.get_mut(key)).filter(|entry| !entry.finished) else {
            return false;
        };
        if entry.stop.is_cancelled() {
            return false;
        }
        entry.reason = Some(reason.map(str::to_owned));
        entry.stop.cancel();
        entry.status = "cancelling";
        true
    }

    /// How far the end of a booking is. One the hub no longer keeps ended long ago.
    pub(crate) fn ended(&self, key: &(String, String)) -> Ended {
        let entries = self.live.lock().unwrap_or_else(|e| e.into_inner());
        match entries.get(key) {
            Some(entry) if !entry.finished => Ended::Not,
            entry => Ended::With(
                entry
                    .and_then(|entry| entry.released)
                    .map(|(state, _)| state),
            ),
        }
    }
}

async fn expired(mut expires: watch::Receiver<Instant>) {
    loop {
        let deadline = *expires.borrow_and_update();
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                if Instant::now() >= *expires.borrow() { return; }
            },
            changed = expires.changed() => if changed.is_err() { return; }
        }
    }
}

// The relay records only completed writes. The original entry and circuit
// share these cells so a late reply can never land on a new booking.
pub(super) struct Measurements {
    pub(super) start: Instant,
    pub(super) stop: CancellationToken,
    pub(super) grant: OnceLock<(&'static str, u64)>,
    pub(super) first_reply: OnceLock<u64>,
    pub(super) boot_reply: OnceLock<u64>,
    pub(super) first_frame: OnceLock<u64>,
}

impl Measurements {
    pub(super) fn elapsed(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
}

impl Entry {
    fn new(
        selection: Selection,
        principal: String,
        created: i64,
        stop: CancellationToken,
        host: String,
        device: String,
        cap: u64,
    ) -> Self {
        Self {
            revision: selection.revision.clone(),
            selection,
            priority: 0,
            principal,
            status: "pending",
            code: None,
            created,
            attach: None,
            attach_by: None,
            stop,
            finished: false,
            granted_ms: None,
            host,
            device,
            ticket: Arc::new(tokio::sync::Notify::new()),
            observer: None,
            started: Instant::now(),
            queue_ms: None,
            attach_ms: None,
            cap,
            lifetime: None,
            measurements: None,
            facts: None,
            away: false,
            release: Default::default(),
            released: None,
            reason: None,
        }
    }
}

struct Entry {
    selection: Selection,
    /// What the admission program gave; 0 without one.
    priority: i32,
    principal: String,
    status: &'static str,
    /// Why the booking ended, once it has.
    code: Option<Code>,
    created: i64,
    attach_by: Option<i64>,
    attach: Option<oneshot::Sender<Request<Incoming>>>,
    stop: CancellationToken,
    finished: bool,
    granted_ms: Option<u64>,
    started: Instant,
    queue_ms: Option<u64>,
    attach_ms: Option<u64>,
    cap: u64,
    lifetime: Option<Lifetime>,
    measurements: Option<Arc<Measurements>>,
    host: String,
    device: String,
    ticket: Arc<tokio::sync::Notify>,
    observer: Option<oneshot::Sender<()>>,
    /// Ids and names for the event history; None only for entries made before it.
    facts: Option<crate::operations::bookings::Facts>,
    /// The device's revision now: another than the client's once a Mac that was away is back.
    revision: String,
    /// Whether the booking waits for a Mac or a platform to come back.
    away: bool,
    release: Arc<Release>,
    /// Whether the Mac let the device go: `pending`, `done` or `unconfirmed`, and since when.
    released: Option<(&'static str, i64)>,
    /// Set once an administrator ended the booking, with their words for its holder.
    reason: Option<Option<String>>,
}

impl Entry {
    fn ending(&self, outcome: &'static str) -> crate::operations::bookings::Ending {
        let sample = self.measurements.as_deref();
        let grant = sample.and_then(|m| m.grant.get());
        crate::operations::bookings::Ending {
            outcome,
            created: self.created,
            queue_ms: self.queue_ms,
            attach_ms: self.attach_ms,
            ready_ms: grant.filter(|g| g.0 == "ready").map(|g| g.1),
            first_reply_ms: sample.and_then(|m| m.first_reply.get().copied()),
            boot_reply_ms: sample.and_then(|m| m.boot_reply.get().copied()),
            first_frame_ms: sample.and_then(|m| m.first_frame.get().copied()),
            granted_ms: self.granted_ms,
        }
    }

    /// What a booking that has no device yet waits for: the first reason its claim would meet.
    fn waits_for(&self, shared: &Shared) -> Option<Code> {
        if self.status == "pending" && self.away {
            return Some(shared.away_code(&self.host));
        }
        (self.status == "pending")
            .then(|| {
                shared.blockers(
                    &self.host,
                    &self.device,
                    &self.revision,
                    Some(&self.principal),
                    Some(&self.ticket),
                )
            })?
            .first()
            .copied()
    }

    /// Why nobody can attach to or renew the booking any more; None while it goes on. A booking
    /// that ended before it had a device says so in its receipt.
    fn over(&self) -> Option<Code> {
        match self.code {
            Some(code @ (Code::Cancelled | Code::EndedByOperator | Code::AttachExpired)) => {
                Some(code)
            }
            _ if self.finished => Some(Code::HoldEnded),
            _ if self.stop.is_cancelled() => Some(self.stopped()),
            _ => None,
        }
    }

    /// The code of a booking that was stopped before its end.
    fn stopped(&self) -> Code {
        match self.reason {
            Some(_) => Code::EndedByOperator,
            None => Code::Cancelled,
        }
    }

    fn receipt(&self, shared: &Shared) -> Value {
        let position = (self.status == "pending")
            .then(|| shared.queue_position(&self.host, &self.device, &self.ticket))
            .flatten();
        let sample = self.measurements.as_deref();
        let grant = sample.and_then(|m| m.grant.get());
        let mut receipt = json!({"status":self.status,
            "code":self.code.or_else(|| self.waits_for(shared)).map(Code::word),
            "grant":grant.map(|g|g.0),
            "readyMs":grant.filter(|g|g.0=="ready").map(|g|g.1),
            "grantedMs":self.granted_ms,
            "firstFrameMs":sample.and_then(|m|m.first_frame.get()),
            "firstReplyMs":sample.and_then(|m|m.first_reply.get()),
            "bootReplyMs":sample.and_then(|m|m.boot_reply.get()), "sessionId":self.selection.session_id,
            "queuePosition":position,"priority":self.priority,"queueMs":self.queue_ms, "attachMs":self.attach_ms, "maxLeaseSeconds":self.cap,
            "leaseSeconds":self.lifetime.as_ref().map(Lifetime::seconds),
            "expiresAt":self.lifetime.as_ref().map(|l| l.unix_start+l.seconds() as i64),
            "revision":self.selection.revision,"attachBy":self.attach_by,"reason":self.reason.clone().flatten(),
            "release":self.released.map(|(state, at)| json!({"state":state,"at":at}))});
        // Only for a booking that named no wait and got the hub's, so that its holder knows how
        // long it may stay pending.
        if self.selection.wait_seconds.is_none() && self.selection.wait() > 0 {
            receipt["waitSeconds"] = self.selection.wait().into();
        }
        receipt
    }
}

// Report one token's retained requests only. Session revisions identify
// different connectors even when their display names and device IDs agree.
const MIN_SAMPLES: usize = 5;

#[derive(Default)]
struct Samples(Vec<(Instant, u64)>);

impl Samples {
    fn push(&mut self, start: Instant, ms: Option<u64>) {
        if let Some(value) = ms {
            self.0.push((start, value));
        }
    }

    fn report(mut self) -> Value {
        let n = self.0.len();
        let last = self.0.iter().max_by_key(|r| r.0).map(|r| r.1);
        self.0.sort_unstable_by_key(|r| r.1);
        let percentile = |p: usize| (n >= MIN_SAMPLES).then(|| self.0[(n * p).div_ceil(100) - 1].1);
        json!({"samples":n,"last":last,"p50":percentile(50),"p90":percentile(90)})
    }
}

#[derive(Default)]
struct Summary {
    attempts: usize,
    statuses: std::collections::BTreeMap<&'static str, usize>,
    grants: std::collections::BTreeMap<&'static str, usize>,
    queue: Samples,
    attach: Samples,
    ready: Samples,
    first: Samples,
    boot: Samples,
    granted: Samples,
    frames: Samples,
}

impl Summary {
    fn record(&mut self, e: &Entry) {
        self.attempts += 1;
        *self.statuses.entry(e.status).or_default() += 1;
        self.granted.push(e.started, e.granted_ms);
        self.queue.push(e.started, e.queue_ms);
        self.attach.push(e.started, e.attach_ms);
        if let Some(m) = &e.measurements {
            if let Some(&(outcome, elapsed)) = m.grant.get() {
                *self.grants.entry(outcome).or_default() += 1;
                if outcome == "ready" {
                    self.ready.push(e.started, Some(elapsed));
                }
            }
            self.frames.push(e.started, m.first_frame.get().copied());
            self.first.push(e.started, m.first_reply.get().copied());
            self.boot.push(e.started, m.boot_reply.get().copied());
        }
    }

    fn report(self, session: String, revision: String) -> Value {
        let total = (!self.granted.0.is_empty())
            .then(|| self.granted.0.iter().map(|(_, ms)| ms).sum::<u64>());
        let known = self.grants.values().sum::<usize>();
        let ready = self.grants.get("ready").copied().unwrap_or_default();
        let rate = (known >= MIN_SAMPLES).then(|| (100 * ready + known / 2) / known);
        json!({"sessionId":session,"revision":revision,
            "totalGrantedMs":total, "grantedMs":self.granted.report(), "firstFrameMs":self.frames.report(),
            "attempts":self.attempts,"statuses":self.statuses,"grants":self.grants,
            "grantPercent":rate,"queueMs":self.queue.report(),"attachMs":self.attach.report(),
            "readyMs":self.ready.report(),"firstReplyMs":self.first.report(),"bootReplyMs":self.boot.report()})
    }
}

/// Rank only validated targets. The queue still rechecks the revision, host
/// pressure and earlier tickets. Never reorder an in-flight reservation.
pub(super) fn prefer_warm(shared: &Shared, hash: &str, targets: &mut [Target]) {
    let at = now();
    let mut waits = HashMap::<&str, (&str, Vec<u64>)>::new();
    for target in targets.iter() {
        waits.insert(
            target.summary["sessionId"].as_str().unwrap(),
            (&target.revision, Vec::new()),
        );
    }
    {
        let entries = shared
            .bookings
            .live
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for ((owner, _), entry) in entries.iter() {
            if owner == hash
                && entry.created >= at - 3600
                && let Some(ms) = entry.queue_ms
                && let Some((revision, samples)) =
                    waits.get_mut(entry.selection.session_id.as_str())
                && *revision == entry.selection.revision
            {
                samples.push(ms);
            }
        }
    }
    // Unknown is not zero. Compare waits only with enough observations
    // for every choice. Keep the caller's order for tied scores.
    let medians = wait_medians(waits);
    targets.sort_by_key(|t| route_score(&t.summary, &medians));
}

fn wait_medians(waits: HashMap<&str, (&str, Vec<u64>)>) -> HashMap<String, u64> {
    waits
        .into_iter()
        .map(|(id, (_, mut samples))| {
            if samples.len() < MIN_SAMPLES {
                return None;
            }
            let mid = (samples.len() - 1) / 2;
            Some((id.to_owned(), *samples.select_nth_unstable(mid).1))
        })
        .collect::<Option<HashMap<_, _>>>()
        .unwrap_or_default()
}

fn route_score(row: &Value, medians: &HashMap<String, u64>) -> (bool, bool, u8, bool, u64) {
    let load = match row["hostLoad"].as_str() {
        Some("calm") => 0,
        Some("busy") => 1,
        None | Some("unknown") => 2,
        _ => 3,
    };
    (
        row["hostOverLimit"] == true || row["busy"] == true,
        row["state"] != "booted",
        load,
        row["hostStarting"] == true,
        medians
            .get(row["sessionId"].as_str().unwrap_or_default())
            .copied()
            .unwrap_or_default(),
    )
}

// Active tasks survive the statistics window. Include cancellation in
// progress until the relay has actually stopped, even if its run is closed.
fn active(shared: &Shared, hash: &str, run: Option<&str>) -> Response<Body> {
    let entries = shared
        .bookings
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut items = std::collections::BTreeMap::new();
    for ((owner, id), entry) in entries.iter() {
        if owner != hash
            || entry.finished
            || (run.is_some() && entry.selection.run_id.as_deref() != run)
        {
            continue;
        }
        let mut item = entry.receipt(shared);
        item["requestId"] = json!(id);
        item["runId"] = json!(entry.selection.run_id);
        items.insert(id.clone(), item);
    }
    drop(entries);
    json_response(
        shared,
        StatusCode::OK,
        json!({"items":items.into_values().collect::<Vec<_>>() }),
    )
}

fn stats(shared: &Shared, hash: &str) -> Response<Body> {
    let mut groups = std::collections::BTreeMap::<(String, String), Summary>::new();
    let entries = shared
        .bookings
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let at = now();
    for ((owner, _), e) in entries.iter() {
        if owner != hash || e.created < at - 3600 {
            continue;
        }
        groups
            .entry((e.selection.session_id.clone(), e.selection.revision.clone()))
            .or_default()
            .record(e);
    }
    drop(entries);
    let items: Vec<_> = groups
        .into_iter()
        .map(|((session, rev), group)| group.report(session, rev))
        .collect();
    json_response(
        shared,
        StatusCode::OK,
        json!({"items":items,"minimumSamples":MIN_SAMPLES,"windowSeconds":3600}),
    )
}

pub(super) async fn handle(
    shared: Arc<Shared>,
    hash: String,
    request: Request<Incoming>,
) -> Response<Body> {
    let rest = request
        .uri()
        .path()
        .strip_prefix("/api/v1/bookings/")
        .unwrap();
    let (id, action) = rest.split_once('/').unwrap_or((rest, ""));
    let invalid = || {
        error(
            &shared,
            StatusCode::BAD_REQUEST,
            "Check the booking ID and parameters.",
        )
    };
    if rest == "active" && request.method() == Method::GET {
        let run = match request.uri().query() {
            None => None,
            Some(query) => {
                let Some(id) = query.strip_prefix("runId=") else {
                    return invalid();
                };
                if tether_hub_link::dial::booking_timestamp(id).is_none() {
                    return invalid();
                }
                Some(id)
            }
        };
        return active(&shared, &hash, run);
    }
    if rest == "stats" && request.method() == Method::GET && request.uri().query().is_none() {
        return stats(&shared, &hash);
    }
    // This token's finished grants from the usage history, across restarts.
    if rest == "stats"
        && request.method() == Method::GET
        && let Some(since) = request.uri().query().and_then(|q| q.strip_prefix("since="))
    {
        let Ok(seconds) = crate::operations::usage::parse_since(since) else {
            return error(
                &shared,
                StatusCode::BAD_REQUEST,
                "Give --since as a duration such as 90m, 24h or 7d, up to 400d.",
            );
        };
        let Some(token) = shared.device_token(&hash) else {
            return not_allowed(&shared, &hash);
        };
        let reader = shared.clone();
        let from = now() - seconds;
        let turn = shared.history.turn().await;
        let history = tokio::task::spawn_blocking(move || {
            let _turn = turn;
            crate::operations::usage::token_history(&reader.history.reader(), &token, from)
        })
        .await;
        return match history {
            Ok(Ok(mut history)) => {
                history["windowSeconds"] = json!(seconds);
                json_response(&shared, StatusCode::OK, history)
            }
            _ => error(
                &shared,
                StatusCode::SERVICE_UNAVAILABLE,
                "The booking history cannot be read now.",
            ),
        };
    }
    let Some(created) = tether_hub_link::dial::booking_timestamp(id) else {
        return invalid();
    };
    if rest.ends_with('/') {
        return invalid();
    }
    let key = (hash.clone(), id.to_owned());
    let wait = match request.uri().query() {
        None => None,
        Some(_) if action == "attach" => None,
        Some(query) if action.is_empty() && request.method() == Method::GET => {
            let Some(raw) = query.strip_prefix("wait=") else {
                return invalid();
            };
            let Ok(seconds @ 1..=5) = raw.parse::<u64>() else {
                return invalid();
            };
            if raw.len() != 1 {
                return invalid();
            }
            Some(Duration::from_secs(seconds))
        }
        _ => return invalid(),
    };
    if action == "close-run" && *request.method() == Method::POST {
        if created > now() + 30 {
            return invalid();
        }
        let hub = shared.clone();
        return tokio::task::spawn_blocking(move || close_run(hub, key, created))
            .await
            .unwrap_or_else(|_| unavailable(&shared));
    }
    if action.is_empty() && *request.method() == Method::POST {
        if let Some(refusal) = super::super::not_json(&shared, &request) {
            return refusal;
        }
        let Some(mut selection) =
            super::super::read_typed_json::<Selection>(request, MAX_BOOKING_BODY).await
        else {
            return invalid();
        };
        if selection
            .wait_seconds
            .is_some_and(|wait| wait > crate::settings::QUEUE_WAIT_MAX.1)
            || selection.require.as_deref().is_some_and(|text| {
                tether_hub_link::device_filter::Requirements::parse(text).is_err()
            })
            || selection
                .run_id
                .as_deref()
                .is_some_and(|id| tether_hub_link::dial::booking_timestamp(id).is_none())
            || ![&selection.session_id, &selection.revision]
                .iter()
                .all(|s| s.len() == 43 && secrets::well_formed(s))
        {
            return invalid();
        }
        if let Some(previous) =
            shared
                .bookings
                .previous(&key, created, shared.limits().booking_records)
        {
            return if previous == &selection.fingerprint() {
                interrupted(&shared)
            } else {
                changed(&shared)
            };
        }
        let metadata = match selection.metadata.0.take() {
            None => None,
            Some(value) => match tether_hub_link::metadata::check(&value) {
                Ok(pairs) => Some(pairs),
                Err(sentence) => return error(&shared, StatusCode::BAD_REQUEST, sentence),
            },
        };
        return book(shared, key, created, selection, metadata).await;
    }
    if shared
        .bookings
        .previous(&key, created, shared.limits().booking_records)
        .is_some()
    {
        return match (request.method(), action) {
            (&Method::GET, "") | (&Method::POST, "cancel") => interrupted(&shared),
            (&Method::GET, "attach") | (&Method::POST, "renew") => refuse(
                &shared,
                StatusCode::CONFLICT,
                Code::Interrupted,
                "Booking interrupted.",
                None,
            ),
            _ => invalid(),
        };
    }
    if let Some(limit) = wait {
        // Subscribe under the same lock as admission. A dropped HTTP
        // request relinquishes its slot without touching the queue.
        let observer = {
            let mut entries = shared
                .bookings
                .live
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = entries.get_mut(&key).filter(|e| e.status == "pending") {
                let Ok(permit) = shared.bookings.observers.try_acquire() else {
                    return error(
                        &shared,
                        StatusCode::TOO_MANY_REQUESTS,
                        "Check booking status without waiting.",
                    );
                };
                if entry
                    .observer
                    .as_ref()
                    .is_some_and(|sender| !sender.is_closed())
                {
                    return error(
                        &shared,
                        StatusCode::TOO_MANY_REQUESTS,
                        "Already waiting for this booking.",
                    );
                }
                let (sender, receiver) = oneshot::channel();
                entry.observer = Some(sender);
                Some((receiver, permit))
            } else {
                None
            }
        };
        if let Some((receiver, _permit)) = observer {
            let _ = tokio::time::timeout(limit, receiver).await;
            if !shared.allows_device_agent(&hash) {
                return not_allowed(&shared, &hash);
            }
        }
    }
    if action == "renew" && *request.method() == Method::POST {
        if let Some(refusal) = super::super::not_json(&shared, &request) {
            return refusal;
        }
        let Some(renewal) = super::super::read_typed_json::<Renewal>(request, 1024).await else {
            return invalid();
        };
        // The hub's ceiling is for new bookings. A booking that exists is held to its own cap,
        // which the receipt promised, so lowering `lease-max` never ends one that runs.
        if renewal.lease_seconds == 0 {
            return refuse(
                &shared,
                StatusCode::BAD_REQUEST,
                Code::InvalidLength,
                "Check the booking ID and parameters.",
                None,
            );
        }
        if !shared.allows_device_agent(&hash) {
            return not_allowed(&shared, &hash);
        }
        let entries = shared
            .bookings
            .live
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(entry) = entries.get(&key) else {
            return no_such_booking(&shared);
        };
        let refusal = match (entry.over(), &entry.lifetime) {
            (Some(code), _) => Some(code),
            (None, Some(_)) if renewal.lease_seconds > entry.cap => Some(Code::LeaseTooLong),
            (None, Some(lifetime)) if entry.status == "attached" => {
                match lifetime.renew(renewal.lease_seconds) {
                    true => None,
                    false if lifetime.over() => Some(Code::HoldEnded),
                    false => Some(Code::InvalidLength),
                }
            }
            _ => Some(Code::NotReady),
        };
        if let Some(code) = refusal {
            return refuse(
                &shared,
                StatusCode::CONFLICT,
                code,
                "Booking cannot be renewed.",
                None,
            );
        }
        if let Some(facts) = &entry.facts {
            crate::operations::bookings::renewed(&shared, facts, renewal.lease_seconds);
        }
        return json_response(&shared, StatusCode::OK, entry.receipt(&shared));
    }
    let mut entries = shared
        .bookings
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(entry) = entries.get_mut(&key) else {
        return no_such_booking(&shared);
    };
    match (request.method(), action) {
        (&Method::GET, "") => {}
        (&Method::POST, "cancel") => {
            if !entry.finished {
                entry.stop.cancel();
                entry.status = "cancelling";
            }
        }
        (&Method::GET, "attach") => {
            let Some(accept) = websocket_accept(request.headers()) else {
                return invalid();
            };
            let expected = format!(
                "sessionId={}&revision={}",
                entry.selection.session_id, entry.selection.revision
            );
            let refused = |code| {
                refuse(
                    &shared,
                    StatusCode::CONFLICT,
                    code,
                    "Booking cannot be attached.",
                    None,
                )
            };
            if request.uri().query() != Some(&expected) {
                return refused(Code::Changed);
            }
            if let Some(code) = entry.over() {
                return refused(code);
            }
            let Some(attach) = entry.attach.take() else {
                return refused(if entry.status == "pending" {
                    Code::NotReady
                } else {
                    Code::AlreadyAttached
                });
            };
            if attach.send(request).is_err() {
                return refuse(
                    &shared,
                    StatusCode::CONFLICT,
                    Code::AttachExpired,
                    "Booking expired.",
                    None,
                );
            }
            entry.status = "attaching";
            return switching(accept);
        }
        _ => return invalid(),
    }
    json_response(&shared, StatusCode::OK, entry.receipt(&shared))
}

/// The booking could not be written down, so nothing was reserved and the same request can be
/// sent again.
fn unrecorded(shared: &Shared) -> Response<Body> {
    refuse(
        shared,
        StatusCode::SERVICE_UNAVAILABLE,
        Code::HubUnavailable,
        "Could not record the booking. Check its status.",
        None,
    )
}

/// The longest booking request: the metadata at its longest, with every character escaped.
const MAX_BOOKING_BODY: usize = 64 * 1024;

/// What the operator's program has to do with a request.
#[derive(Clone, Copy)]
struct Decided {
    /// Whether it ran, and the priority it gave.
    priority: Option<i32>,
    /// The hub's word on the metadata the client sent, for the answer.
    metadata: Option<&'static str>,
}

/// What [`create`] did.
enum Step {
    Answer(Response<Body>),
    /// Every check passed: the operator's program decides now, on this device.
    Ask(Box<Wanted>),
}

/// Makes a booking. With an admission program the checks run twice: before it, so that it only
/// hears of requests the hub would take, and after it, since everything may have changed while it
/// ran. No lock is held in between.
async fn book(
    shared: Arc<Shared>,
    key: Key,
    created: i64,
    selection: Selection,
    metadata: Option<serde_json::Map<String, Value>>,
) -> Response<Body> {
    let program = shared.admission_program();
    let mut decided = Decided {
        priority: None,
        metadata: metadata.as_ref().map(|_| match program {
            Some(_) => tether_hub_link::metadata::USED,
            None => tether_hub_link::metadata::IGNORED,
        }),
    };
    // One at a time for one ID: a request sent again while the program runs waits for it, and
    // then finds the booking or the refusal.
    let mut turn = match program {
        Some(_) => Some(shared.bookings.turn(&key).lock_owned().await),
        None => None,
    };
    let asks = program.is_some();
    // The turn goes with the work: the database may still be writing when the client has gone.
    let step = |decided: Decided, turn: Option<tokio::sync::OwnedMutexGuard<()>>| {
        let (hub, key, selection) = (shared.clone(), key.clone(), selection.clone());
        tokio::task::spawn_blocking(move || {
            let step = create(hub, key, created, selection, decided, asks);
            (step, turn)
        })
    };
    let target = match step(decided, turn.take()).await {
        Ok((Step::Answer(answer), _)) => return answer,
        Ok((Step::Ask(target), kept)) => {
            turn = kept;
            target
        }
        Err(_) => return unavailable(&shared),
    };
    let Some(program) = program else {
        return unavailable(&shared);
    };
    let mut requirements = json!({
        "sessionId": selection.session_id,
        "revision": selection.revision,
        "waitSeconds": selection.wait_seconds.or(shared.limits().queue_wait).unwrap_or(0),
    });
    for (name, seconds) in [
        ("leaseSeconds", selection.lease_seconds),
        ("maxLeaseSeconds", selection.max_lease_seconds),
    ] {
        if let Some(seconds) = seconds {
            requirements[name] = seconds.into();
        }
    }
    if let Some(require) = &selection.require {
        requirements["require"] = require.as_str().into();
    }
    let question = admitting::Question {
        request: &key.1,
        kind: admitting::Kind::Booking,
        run: selection.run_id.as_deref(),
        requirements,
        candidates: &[target.candidate(&selection.session_id)],
        metadata: metadata.as_ref(),
    };
    match admitting::decide(&shared, &key.0, &program, &question).await {
        Ok(priority) => decided.priority = Some(priority),
        Err(stop) => {
            if let admitting::Stop::Denied(sentence) = &stop {
                crate::operations::bookings::rejected(&shared, &key.0, &key.1, "admission-denied");
                shared
                    .bookings
                    .deny(key.clone(), selection.clone(), sentence.clone());
            }
            return admitting::respond(&shared, &stop);
        }
    }
    match step(decided, turn.take()).await {
        Ok((Step::Answer(answer), _)) => answer,
        Ok((Step::Ask(_), _)) | Err(_) => unavailable(&shared),
    }
}

/// The hub cannot say how far the request came.
fn unavailable(shared: &Shared) -> Response<Body> {
    error(
        shared,
        StatusCode::SERVICE_UNAVAILABLE,
        "Could not record the booking. Check its status.",
    )
}

fn changed(shared: &Shared) -> Response<Body> {
    refuse(
        shared,
        StatusCode::CONFLICT,
        Code::Changed,
        "Booking parameters changed.",
        None,
    )
}

fn no_such_booking(shared: &Shared) -> Response<Body> {
    refuse(
        shared,
        StatusCode::NOT_FOUND,
        Code::NoSuchBooking,
        "No such booking.",
        None,
    )
}

// Serialize the close marker and admission using the same database lock.
// A delayed create either precedes this scan or sees the marker, including
// after a restart. Never persist a raw run ID or use it across tokens.
fn run_key(hash: &str, run: &str) -> String {
    secrets::hash(&format!("closed-run:{hash}:{run}"))
}

fn close_run(shared: Arc<Shared>, key: Key, created: i64) -> Response<Body> {
    let Some(principal) = shared.device_principal(&key.0) else {
        return not_allowed(&shared, &key.0);
    };
    let db = shared.history.database();
    let owner = secrets::hash(&format!("closed-runs:{principal}"));
    let marker = run_key(&key.0, &key.1);
    // A run `create` would accept always gets a marker (or the 503). One it would refuse now, but
    // accept after the operator raised `lease-max`, gets one when there is room. The marker
    // carries the time of closing, so that the limits count what was closed in the last hour and
    // it is kept for a day from now, which is longer than any run may be used.
    let at = now();
    let usable = run_may_be_used(&shared.limits(), created, at);
    let recorded = created < at - crate::settings::LEASE_MAX.1 as i64
        || db
            .execute(
                "INSERT OR IGNORE INTO booking_requests(request_hash,selection_hash,created)
         SELECT ?1,?2,?3 WHERE
         (SELECT COUNT(*) FROM booking_requests WHERE selection_hash=?2 AND created>=?4)<512
         AND (SELECT COUNT(*) FROM booking_requests WHERE created>=?4)<16384",
                rusqlite::params![marker, owner, at, at - 3600],
            )
            .is_ok()
            && matches!(closed(&db, &marker), Ok(true))
        || !usable;
    let mut entries = shared
        .bookings
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut matched = 0;
    for ((hash, _), entry) in entries.iter_mut() {
        if hash == &key.0 && entry.selection.run_id.as_ref() == Some(&key.1) {
            matched += 1;
            if !entry.finished {
                entry.stop.cancel();
                entry.status = "cancelling";
            }
        }
    }
    drop(entries);
    drop(db);
    if !recorded {
        return error(
            &shared,
            StatusCode::SERVICE_UNAVAILABLE,
            "Cancellation requested. Could not close the run to new bookings.",
        );
    }
    json_response(
        &shared,
        StatusCode::OK,
        json!({"status":"closed","matched":matched}),
    )
}

fn closed(db: &rusqlite::Connection, marker: &str) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM booking_requests WHERE request_hash=?1)",
        [marker],
        |r| r.get(0),
    )
}

/// Checks a request and books the device. With `asks`, a request that passed every check and was
/// not decided on yet is handed back for the operator's program instead.
fn create(
    shared: Arc<Shared>,
    key: Key,
    created: i64,
    selection: Selection,
    decided: Decided,
    asks: bool,
) -> Step {
    match checked(&shared, &key, created, selection, decided, asks) {
        Ok(target) => Step::Ask(Box::new(target)),
        Err(answer) => Step::Answer(*answer),
    }
}

/// [`create`], with the answer as the error so that each check can end it.
fn checked(
    shared: &Arc<Shared>,
    key: &Key,
    created: i64,
    mut selection: Selection,
    decided: Decided,
    asks: bool,
) -> Result<Wanted, Box<Response<Body>>> {
    let refused =
        |status, code, sentence: &str| Err(Box::new(refuse(shared, status, code, sentence, None)));
    let booked = |mut receipt: Value| {
        if let Some(word) = decided.metadata {
            receipt["metadata"] = word.into();
        }
        Err(Box::new(json_response(shared, StatusCode::OK, receipt)))
    };
    let hash = &key.0;
    // Recording a refusal takes the journal's and the pending usage's own locks, and reads the
    // registry. This function takes the database, then the live bookings, then the registry;
    // that order is safe only while nothing takes the database or the live bookings while it
    // holds the registry. Keep it that way.
    let rejected = |code| crate::operations::bookings::rejected(shared, hash, &key.1, code);
    let Some(principal) = shared.device_principal(hash) else {
        rejected("not-allowed");
        return Err(Box::new(not_allowed(shared, hash)));
    };
    let target = visible(shared, hash, false)
        .unwrap_or_default()
        .into_iter()
        .find(|t| {
            t.summary["sessionId"] == selection.session_id && t.revision == selection.revision
        });
    // The same device as listed earlier, while its Mac or its platform is away.
    let target = match target {
        Some(target) => Some(Wanted::Here(target)),
        None => shared
            .away_device(hash, &selection.session_id, Some(&selection.revision))
            .map(|device| Wanted::Away(Box::new(device))),
    };
    let facts = target.as_ref().map(|wanted| {
        let away;
        let device = match wanted {
            Wanted::Here(t) => (t.host.as_str(), t.device.as_str(), &t.summary),
            Wanted::Away(device) => {
                away = json!({"model": device.row.model, "platform": device.row.platform});
                (device.host.as_str(), device.row.id.as_str(), &away)
            }
        };
        crate::operations::bookings::Facts::new(
            shared,
            hash,
            &key.1,
            device,
            selection.run_id.as_deref(),
        )
    });
    let db = shared.history.database();
    let mut entries = shared
        .bookings
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // Retain terminal receipts beyond the creation window. Never evict
    // an active task or accept an old ID as a new reservation.
    let at = now();
    let limits = shared.limits();
    forget_finished(&mut entries, at, limits.booking_records as i64);
    if let Some(entry) = entries.get(key) {
        if entry.selection != selection {
            rejected("changed");
            return Err(Box::new(changed(shared)));
        }
        return booked(entry.receipt(shared));
    }
    match shared.bookings.denial(key, &selection) {
        Some(Some(sentence)) => {
            return Err(Box::new(admitting::respond(
                shared,
                &admitting::Stop::Denied(sentence),
            )));
        }
        Some(None) => {
            rejected("changed");
            return Err(Box::new(changed(shared)));
        }
        None => {}
    }
    // Only a new booking is held to the limits of this moment. One sent again above got its
    // receipt, also after the operator lowered `lease-max`.
    if let Err((code, sentence)) = resolve(&mut selection, &limits) {
        rejected(if code == Code::WaitTooLong {
            "wait-too-long"
        } else {
            "invalid-length"
        });
        return refused(StatusCode::BAD_REQUEST, code, &sentence);
    }
    if !(at - 300..=at + 30).contains(&created) {
        rejected("stale-id");
        return refused(
            StatusCode::BAD_REQUEST,
            Code::StaleId,
            "Check the booking ID and parameters.",
        );
    }
    if let Some(run) = selection.run_id.as_deref() {
        let Some(stamp) = tether_hub_link::dial::booking_timestamp(run) else {
            unreachable!()
        };
        if !run_may_be_used(&limits, stamp, at) {
            rejected("stale-run");
            return refused(
                StatusCode::BAD_REQUEST,
                Code::StaleRun,
                "Use a fresh run ID.",
            );
        }
        match closed(&db, &run_key(hash, run)) {
            Ok(false) => {}
            Ok(true) => {
                rejected("run-closed");
                return refused(StatusCode::CONFLICT, Code::RunClosed, "Run closed.");
            }
            Err(_) => {
                rejected("hub-unavailable");
                return Err(Box::new(unrecorded(shared)));
            }
        }
    }
    let (Some(target), Some(facts)) = (target, facts) else {
        rejected("no-such-device");
        return refused(
            StatusCode::NOT_FOUND,
            Code::StaleRevision,
            "No such device revision.",
        );
    };
    if target.excluded() {
        rejected("mac-not-for-agents");
        return Err(Box::new(admitting::not_for_agents(shared)));
    }
    if selection.wait() == 0
        && let Wanted::Away(device) = &target
    {
        let (word, sentence) = if device.code == Code::HostOffline {
            (
                "host-offline",
                "The device's Mac is not connected. Nothing was reserved.",
            )
        } else {
            (
                "platform-unavailable",
                "The device's Mac cannot run this platform now. Nothing was reserved.",
            )
        };
        rejected(word);
        return Err(Box::new(refuse(
            shared,
            StatusCode::SERVICE_UNAVAILABLE,
            device.code,
            sentence,
            Some(RETRY_SECONDS),
        )));
    }
    // A device that is away is judged when it is back, by what its Mac says then.
    if let Wanted::Here(target) = &target
        && let Some(code) = selection.unmet_by(&target.summary)
    {
        let sentence = if code == Code::Unreported {
            REQUIREMENTS_UNREPORTED
        } else {
            REQUIREMENTS_UNMET
        };
        rejected(code.word());
        return refused(StatusCode::CONFLICT, code, sentence);
    }
    if entries
        .values()
        .filter(|e| counts_toward_quota(e, at))
        .count()
        >= 8192
        || entries
            .values()
            .filter(|e| e.principal == principal && counts_toward_quota(e, at))
            .count()
            >= 512
    {
        rejected("limit-reached");
        return refused(
            StatusCode::TOO_MANY_REQUESTS,
            Code::LimitReached,
            "Booking limit reached.",
        );
    }
    let Some(token) = shared.device_token(hash) else {
        rejected("not-allowed");
        return Err(Box::new(not_allowed(shared, hash)));
    };
    let limit = shared.max_held(&token);
    let full = |full| {
        rejected("holder-limit");
        Box::new(admitting::holder_limit(shared, full))
    };
    if asks && decided.priority.is_none() {
        shared.holders.check(&token, limit).map_err(full)?;
        return Ok(target);
    }
    // Counted from here until the booking ends; dropped again if it cannot be recorded.
    let holding = shared
        .holders
        .claim(
            crate::fleet::holders::NewClaim {
                token,
                principal: principal.clone(),
                id: key.1.clone(),
                device: target.name(),
                run: selection.run_id.clone(),
                booking: true,
                flow: false,
            },
            limit,
        )
        .map_err(full)?;
    // Commit the idempotency key before queue admission. A failed write
    // must never create a lease, even if the HTTP caller has gone away.
    if db
        .execute(
            "INSERT INTO booking_requests(request_hash, selection_hash, created) VALUES(?1,?2,?3)",
            rusqlite::params![request_hash(key), selection.fingerprint(), created],
        )
        .is_err()
    {
        rejected("hub-unavailable");
        return Err(Box::new(unrecorded(shared)));
    }
    drop(db);
    let stop = CancellationToken::new();
    let mut entry = Entry::new(
        selection.clone(),
        principal.clone(),
        created,
        stop.clone(),
        facts.host.clone(),
        facts.device.clone(),
        match &target {
            Wanted::Here(target) => selection.cap(target),
            Wanted::Away(_) => selection.max_lease_seconds.unwrap_or(selection.lease()),
        },
    );
    entry.away = matches!(target, Wanted::Away(_));
    entry.priority = decided.priority.unwrap_or(0);
    entry.facts = Some(facts.clone());
    let receipt = entry.receipt(shared);
    entries.insert(key.clone(), entry);
    drop(entries);
    crate::operations::bookings::requested(shared, &facts);
    let (hub, key) = (shared.clone(), key.clone());
    tokio::spawn(async move {
        let (end, code) = tokio::select! {
            biased;
            _ = stop.cancelled() => ("cancelled", Code::Cancelled),
            _ = hub.shutdown.cancelled() => ("ended", Code::HoldEnded),
            _ = revoked(&hub,&key.0) => ("revoked", Code::TokenRevoked),
            result = fulfil(&hub,&key,&principal,selection,target,&holding) => result,
        };
        // The device is free again: whoever sees the booking end may book the next one.
        drop(holding);
        // Measure until the original relay ends, before waiting on the
        // ledger lock. Cancellation and transport loss still consumed time.
        let ended = Instant::now();
        let mut opened = None;
        if let Some(entry) = (hub.bookings.live.lock())
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&key)
        {
            // A Mac that answered that it does not give the device holds nothing.
            let granted = (entry.measurements.as_deref())
                .and_then(|sample| sample.grant.get())
                .is_none_or(|grant| grant.0 == "ready");
            if granted && let Some(&connection) = entry.release.connection.get() {
                let done = entry
                    .release
                    .confirmed
                    .load(std::sync::atomic::Ordering::Acquire);
                entry.released = Some((if done { "done" } else { "pending" }, now()));
                opened = (!done).then(|| (connection, entry.release.hold.get().cloned()));
            }
            if let Some(sample) = entry.measurements.as_deref()
                && let Some(&("ready", ready)) = sample.grant.get()
            {
                let duration = ended.duration_since(sample.start).as_millis() as u64;
                entry.granted_ms = Some(duration.saturating_sub(ready));
            }
            entry.status = end;
            entry.code = Some(match code {
                Code::Cancelled => entry.stopped(),
                code => code,
            });
            entry.observer.take();
            entry.finished = true;
            entry.attach = None;
            // Under the lock, so that a finished booking has always been recorded.
            crate::operations::bookings::ended(&hub, &facts, entry.ending(end));
        }
        if let Some((connection, hold)) = opened {
            let state = tokio::select! {
                state = released(&hub, (&facts.host, &facts.device), connection, hold) => state,
                _ = hub.shutdown.cancelled() => "unconfirmed",
            };
            let mut entries = hub.bookings.live.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = entries.get_mut(&key) {
                entry.released = Some((state, now()));
            }
        }
    });
    booked(receipt)
}

/// How long the hub watches the Mac's reports for the end of a hold the Mac did not confirm.
const RELEASE_WATCH: Duration = Duration::from_secs(30);

/// Whether the Mac let the device go after a hold that ended without its answer, from what it
/// lists: `done` once the hold it listed is gone, also when the next one has the device already.
/// Without having seen the hold, or without the Mac, nobody can say.
pub(crate) async fn released(
    shared: &Shared,
    (host, device): (&str, &str),
    connection: u64,
    mut hold: Option<Option<String>>,
) -> &'static str {
    let until = Instant::now() + RELEASE_WATCH;
    while Instant::now() < until {
        match (shared.listed_hold(host, connection, device), &hold) {
            (Err(Unknown), _) | (Ok(ListedHold::Given), None) => return "unconfirmed",
            (Ok(ListedHold::Free | ListedHold::Given), Some(_)) => return "done",
            (Ok(ListedHold::Held(Some(now))), Some(Some(ours))) if now != *ours => return "done",
            (Ok(ListedHold::Held(now)), None) => hold = Some(now),
            _ => {}
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    "unconfirmed"
}

/// The device a booking asks for: listed now, or away.
enum Wanted {
    Here(Target),
    Away(Box<AwayDevice>),
}

impl Wanted {
    /// Whether its Mac also serves people while `agents-only-macs` is on.
    fn excluded(&self) -> bool {
        match self {
            Self::Here(target) => target.excluded,
            Self::Away(device) => device.code == Code::MacNotForAgents,
        }
    }

    fn name(&self) -> Option<String> {
        match self {
            Self::Here(target) => target.summary["name"].as_str().map(str::to_owned),
            Self::Away(device) => Some(device.row.name.clone()),
        }
    }

    /// The device as the operator's program is told about it.
    fn candidate(&self, session: &str) -> admitting::Candidate<'_> {
        match self {
            Self::Here(target) => target.into(),
            Self::Away(device) => admitting::Candidate {
                host: &device.host,
                device: &device.row.id,
                summary: std::borrow::Cow::Owned(json!({
                    "sessionId": session, "host": device.label,
                    "platform": device.row.platform, "model": device.row.model,
                })),
            },
        }
    }
}

/// Waits for the device if it is away, and runs the booking.
async fn fulfil(
    shared: &Arc<Shared>,
    key: &Key,
    principal: &str,
    selection: Selection,
    wanted: Wanted,
    holding: &crate::fleet::holders::Holding,
) -> End {
    let deadline = Instant::now() + Duration::from_secs(selection.wait());
    let target = match wanted {
        Wanted::Here(target) => target,
        Wanted::Away(device) => {
            match back(shared, key, principal, &selection, *device, deadline).await {
                Ok(target) => target,
                Err(end) => return end,
            }
        }
    };
    run(shared, key, principal, selection, target, deadline, holding).await
}

/// Waits until the same device is listed again. It has a new revision then, which the hub uses
/// from there on; the client keeps the one it sent.
async fn back(
    shared: &Arc<Shared>,
    key: &Key,
    principal: &str,
    selection: &Selection,
    device: AwayDevice,
    deadline: Instant,
) -> Result<Target, End> {
    // There is no queue on a Mac that is away, so its limits are applied here.
    let priority = {
        let limits = shared.limits();
        let entries = (shared.bookings.live)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let away = || entries.values().filter(|e| e.away && !e.finished);
        if away().filter(|e| e.host == device.host).count() > limits.queue_per_mac {
            return Err(("busy", Code::QueueFull));
        }
        if away().filter(|e| e.principal == principal).count() > limits.queue_per_account {
            return Err(("busy", Code::AccountQueueFull));
        }
        entries.get(key).map_or(0, |entry| entry.priority)
    };
    if let Some(facts) = booking_facts(shared, key) {
        crate::operations::bookings::queued(shared, &facts, None, priority);
    }
    loop {
        match shared.returned(&device) {
            Return::NotYet => {}
            Return::Changed => return Err(("unavailable", Code::StaleRevision)),
            Return::Back => {
                let target = visible(shared, &key.0, false)
                    .unwrap_or_default()
                    .into_iter()
                    .find(|target| target.summary["sessionId"] == selection.session_id);
                if let Some(target) = target {
                    if target.excluded {
                        return Err(("unavailable", Code::MacNotForAgents));
                    }
                    if let Some(code) = selection.unmet_by(&target.summary) {
                        return Err(("unavailable", code));
                    }
                    let mut entries = (shared.bookings.live)
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if let Some(entry) = entries.get_mut(key) {
                        entry.away = false;
                        entry.revision = target.revision.clone();
                        entry.cap = selection.cap(&target);
                    }
                    return Ok(target);
                }
            }
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(("expired", Code::QueueExpired));
        }
        tokio::time::sleep_until(deadline.min(now + Duration::from_secs(1))).await;
    }
}

fn booking_facts(shared: &Shared, key: &Key) -> Option<crate::operations::bookings::Facts> {
    shared
        .bookings
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(key)
        .and_then(|entry| entry.facts.clone())
}

/// How a booking ended: the receipt's status, and its code, which tells apart what one status
/// covers.
type End = (&'static str, Code);

async fn run(
    shared: &Arc<Shared>,
    key: &Key,
    principal: &str,
    selection: Selection,
    target: Target,
    deadline: Instant,
    holding: &crate::fleet::holders::Holding,
) -> End {
    let (host, device, revision) = target.identity();
    let hash = &key.0;
    let result = if selection.wait() == 0 {
        shared.reserve_agent_for(host, device, revision, Some(principal))
    } else {
        let (ticket, priority) = {
            let entries = shared
                .bookings
                .live
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let entry = entries.get(key).unwrap();
            (entry.ticket.clone(), entry.priority)
        };
        let wait = shared.wait_with_ticket(
            host,
            device,
            revision,
            principal,
            deadline,
            ticket.clone(),
            crate::fleet::Rank::new(priority),
        );
        tokio::pin!(wait);
        // Recorded as queued only when the device is not free at once.
        tokio::select! {
            biased;
            result = &mut wait => result,
            () = std::future::ready(()) => {
                let unmet = |summary: &Value| selection.unmet_by(summary);
                if let Some(facts) = booking_facts(shared, key) {
                    let position = shared.queue_position(host, device, &ticket);
                    crate::operations::bookings::queued(shared, &facts, position, priority);
                }
                tokio::select! {
                    biased;
                    result = &mut wait => result,
                    code = retagged::no_longer(shared, hash, false, &target, unmet) => {
                        return ("unavailable", code);
                    }
                }
            }
        }
    };
    let mut lease = match result {
        Ok(lease) => lease,
        Err(CircuitError::QueueExpired) => return ("expired", Code::QueueExpired),
        Err(CircuitError::Overloaded) => return ("busy", Code::HostPressure),
        Err(CircuitError::Limit(limit)) => return ("busy", limit.code()),
        Err(CircuitError::AccountFull) => return ("busy", Code::AccountFull),
        Err(CircuitError::QueueFull) => return ("busy", Code::QueueFull),
        Err(CircuitError::AccountQueueFull) => return ("busy", Code::AccountQueueFull),
        Err(CircuitError::Busy) => {
            // Looked up after the refusal; when it passed in between, the plain reason stays.
            let reason = shared
                .blockers(host, device, revision, Some(principal), None)
                .into_iter()
                .find(|code| code.retryable() && *code != Code::LoadUnknown);
            return ("busy", reason.unwrap_or(Code::DeviceBusy));
        }
        Err(_) => return ("unavailable", shared.gone(host)),
    };
    // The device's tags may have changed since it was listed. The Mac knows nothing of this yet.
    let unmet = |summary: &Value| selection.unmet_by(summary);
    if let Some(code) = retagged::check(shared, hash, false, &target, unmet) {
        return ("unavailable", code);
    }
    holding.granted(target.summary["name"].as_str());
    let (sender, receiver) = oneshot::channel();
    let deadline = Instant::now() + Duration::from_secs(15);
    {
        let mut entries = shared
            .bookings
            .live
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let entry = entries.get_mut(key).unwrap();
        entry.queue_ms = Some(entry.started.elapsed().as_millis() as u64);
        entry.status = "reserved";
        entry.observer.take();
        entry.attach_by = Some(now() + 15);
        entry.attach = Some(sender);
    }
    if let Some(facts) = booking_facts(shared, key) {
        let queue_ms = shared
            .bookings
            .live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .and_then(|entry| entry.queue_ms)
            .unwrap_or(0);
        crate::operations::bookings::granted(shared, &facts, queue_ms);
    }
    let attach = async {
        let mut request = receiver.await.ok()?;
        let permit = request.extensions().get::<ConnectionPermit>().cloned();
        let knows_limits = super::knows_limits(request.headers());
        let upgraded = hyper::upgrade::on(&mut request).await.ok()?;
        let socket = WebSocketStream::from_raw_socket(
            TokioIo::new(upgraded),
            Role::Server,
            Some(websocket_config()),
        )
        .await;
        Some((permit, knows_limits, Circuit::new(socket)))
    };
    let (_permit, knows_limits, mut client) = tokio::select! {
        biased;
        _ = lease.disconnected.cancelled() => return ("unavailable", shared.gone(host)),
        result = tokio::time::timeout_at(deadline,attach) => match result {
            Ok(Some(attached)) if Instant::now()<deadline => attached,
            _ => return ("expired", Code::AttachExpired),
        }
    };
    if !shared.allows_device_agent(hash) {
        return ("revoked", Code::TokenRevoked);
    }
    let attach_start = Instant::now();
    let cap = selection.cap(&target);
    let initial = selection.lease().min(cap);
    let (sender, expires) = watch::channel(attach_start + Duration::from_secs(initial));
    let lifetime = Lifetime {
        attached: attach_start,
        unix_start: now(),
        expires: sender,
    };
    lease.expires_at = Some(attach_start + Duration::from_secs(cap));
    lease.booking_deadline = Some(expires.clone());
    lease.release = (shared.bookings.live)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(key)
        .map(|entry| entry.release.clone());
    lease.opening();
    let attached = async {
        let circuit = tokio::select! {
            biased;
            _ = client.read_u8() => return ("ended", Code::HoldEnded),
            result = lease.open() => match result {
                Ok(c) => c,
                Err(_) => return ("unconfirmed", Code::OutcomeUnknown),
            },
        };
        let _host_permit = circuit.permit;
        let measurements;
        {
            let mut entries = shared
                .bookings
                .live
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let entry = entries.get_mut(key).unwrap();
            if entry.stop.is_cancelled() {
                return ("cancelled", Code::Cancelled);
            }
            measurements = Arc::new(Measurements {
                start: attach_start,
                stop: entry.stop.clone(),
                grant: OnceLock::new(),
                first_reply: OnceLock::new(),
                boot_reply: OnceLock::new(),
                first_frame: OnceLock::new(),
            });
            entry.measurements = Some(measurements.clone());
            entry.lifetime = Some(lifetime);
            entry.status = "attached";
            entry.attach_ms = Some(attach_start.elapsed().as_millis() as u64);
        }
        let _ = relay(
            shared,
            hash,
            &target,
            RelayMode::Booking(&measurements, knows_limits),
            &lease,
            client,
            Circuit::new(circuit.socket),
        )
        .await;
        ("ended", Code::HoldEnded)
    };
    tokio::select! {
        biased;
        _ = lease.disconnected.cancelled() => ("unavailable", shared.gone(host)),
        _ = expired(expires) => ("expired", Code::HoldEnded),
        result = attached => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warm_routing_ignores_sparse_history_and_uses_waits_only_to_break_ties() {
        let mut waits =
            HashMap::from([("a", ("r", vec![50, 2, 8, 3, 9])), ("b", ("r", vec![4; 4]))]);
        assert!(wait_medians(waits.clone()).is_empty());
        waits.get_mut("b").unwrap().1.push(3);
        let history = wait_medians(waits);
        let a = json!({"sessionId":"a","state":"booted","hostLoad":"calm"});
        let mut b = json!({"sessionId":"b","state":"booted","hostLoad":"calm"});
        let score = |row: &Value| route_score(row, &history);
        assert_eq!(score(&a).4, 8);
        assert!(score(&b) < score(&a));
        for (field, value) in [
            ("hostStarting", json!(true)),
            ("hostLoad", json!("busy")),
            ("state", json!("shutdown")),
            ("busy", json!(true)),
            ("hostOverLimit", json!(true)),
        ] {
            b[field] = value;
            assert!(score(&b) > score(&a));
            b[field] = a[field].clone();
        }
    }

    #[test]
    fn summary_hides_sparse_percentiles_and_orders_last_by_admission() {
        let mut values = Samples::default();
        let start = Instant::now();
        for (index, ms) in [Some(19), None, Some(2), Some(5), Some(4), Some(0)]
            .into_iter()
            .enumerate()
            .rev()
        {
            values.push(start + Duration::from_secs(index as u64), ms);
        }
        assert_eq!(
            values.report(),
            json!({"samples":5,"last":0,"p50":4,"p90":19})
        );
        let mut group = Summary::default();
        group.grants.insert("ready", 4);
        group.grants.insert("refused", 1);
        group.statuses.insert("unavailable", 10);
        assert_eq!(group.report("s".into(), "r".into())["grantPercent"], 80);
    }

    fn selection(lease: Option<u64>, cap: Option<u64>) -> Selection {
        let mut value = json!({"sessionId": "a", "revision": "r", "maxLeaseSeconds": cap});
        if let Some(lease) = lease {
            value["leaseSeconds"] = json!(lease);
        }
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn a_booking_may_last_exactly_the_longest_the_hub_allows_and_no_longer() {
        let limits = crate::settings::Limits {
            lease_max: 7200,
            ..Default::default()
        };
        let mut exact = selection(Some(7200), Some(7200));
        resolve(&mut exact, &limits).unwrap();
        assert_eq!(exact.lease(), 7200);
        let wrong = resolve(&mut selection(Some(7201), None), &limits).unwrap_err();
        assert_eq!(
            wrong,
            (
                Code::LeaseTooLong,
                "This hub books a device for 2h at most. Ask for a shorter lease.".to_owned()
            )
        );
        let wrong = resolve(&mut selection(Some(60), Some(7201)), &limits).unwrap_err();
        assert!(wrong.1.contains("2h at most"), "{}", wrong.1);
        // Nonsense stays the usual sentence.
        for (lease, cap) in [(Some(0), None), (Some(100), Some(99))] {
            assert_eq!(
                resolve(&mut selection(lease, cap), &limits).unwrap_err(),
                (
                    Code::InvalidLength,
                    "Check the booking ID and parameters.".to_owned()
                )
            );
        }
    }

    #[test]
    fn a_booking_without_a_length_takes_the_hubs_default_or_is_refused() {
        let mut none = selection(None, None);
        assert_eq!(
            resolve(&mut none, &crate::settings::Limits::default()).unwrap_err(),
            (
                Code::NoDefaultLength,
                "This hub has no default lease length. Ask for one with leaseSeconds.".to_owned()
            )
        );
        let limits = crate::settings::Limits {
            lease_default: Some(600),
            ..Default::default()
        };
        resolve(&mut none, &limits).unwrap();
        assert_eq!(none.lease(), 600);
        // A client's own length is never replaced.
        let mut own = selection(Some(90), None);
        resolve(&mut own, &limits).unwrap();
        assert_eq!(own.lease(), 90);
    }

    #[test]
    fn an_ended_booking_is_remembered_for_the_time_the_operator_chose() {
        let key = ("run".to_owned(), "booking".to_owned());
        let bookings = Bookings {
            live: Mutex::default(),
            denied: Mutex::default(),
            deciding: Mutex::default(),
            observers: tokio::sync::Semaphore::new(1),
            interrupted: HashMap::from([(request_hash(&key), "selection".to_owned())]),
        };
        let at = |ago: i64| now() - ago;
        assert!(bookings.previous(&key, at(0), 3600).is_some());
        assert!(bookings.previous(&key, at(3500), 3600).is_some());
        assert!(bookings.previous(&key, at(3700), 3600).is_none());
        assert!(
            bookings.previous(&key, at(3700), 7200).is_some(),
            "a longer record keeps it"
        );
        assert!(
            bookings.previous(&key, at(700), 600).is_none(),
            "a shorter one forgets sooner"
        );
    }

    fn entry(finished: bool, created: i64, principal: &str) -> Entry {
        let mut entry = Entry::new(
            selection(Some(60), None),
            principal.into(),
            created,
            CancellationToken::new(),
            "host".into(),
            "device".into(),
            60,
        );
        entry.finished = finished;
        entry
    }

    #[test]
    fn a_run_id_may_be_used_for_as_long_as_the_longest_booking_and_an_hour_at_least() {
        let at = 1_800_000_000;
        let hour = crate::settings::Limits::default();
        assert!(run_may_be_used(&hour, at - 3600, at));
        assert!(!run_may_be_used(&hour, at - 3601, at));
        assert!(!run_may_be_used(&hour, at + 31, at));
        let long = crate::settings::Limits {
            lease_max: 7200,
            ..hour
        };
        assert!(
            run_may_be_used(&long, at - 7200, at),
            "a run may last as long as a booking"
        );
        assert!(!run_may_be_used(&long, at - 7201, at));
        // Lowering the ceiling below an hour never shortens it below an hour.
        let short = crate::settings::Limits {
            lease_max: 60,
            ..hour
        };
        assert!(run_may_be_used(&short, at - 3600, at));
    }

    #[test]
    fn the_quotas_count_the_last_hour_and_unfinished_bookings_whatever_the_records_setting() {
        let at = 1_800_000_000;
        assert!(
            counts_toward_quota(&entry(false, at - 50_000, "a"), at),
            "unfinished"
        );
        assert!(counts_toward_quota(&entry(true, at - 3600, "a"), at));
        assert!(
            !counts_toward_quota(&entry(true, at - 3601, "a"), at),
            "a daily record is no hourly use"
        );
    }

    #[test]
    fn finished_bookings_are_forgotten_by_age_and_then_oldest_first_beyond_the_bound() {
        let at = 1_800_000_000;
        let key = |n: usize| (format!("t{n}"), format!("r{n}"));
        let mut entries = HashMap::new();
        entries.insert(key(0), entry(true, at - 5000, "a"));
        entries.insert(key(1), entry(true, at - 90_000, "a"));
        entries.insert(key(2), entry(false, at - 90_000, "a"));
        forget_finished(&mut entries, at, 7200);
        assert!(entries.contains_key(&key(0)));
        assert!(
            !entries.contains_key(&key(1)),
            "older than the records setting"
        );
        assert!(entries.contains_key(&key(2)), "never an unfinished one");
        // Past the bound the oldest of those over an hour old go first; newer ones stay.
        let mut entries = HashMap::new();
        for n in 0..FINISHED_KEPT + 10 {
            entries.insert(key(n), entry(true, at - 4000 - n as i64, "a"));
        }
        entries.insert(key(99_999), entry(true, at - 10, "a"));
        forget_finished(&mut entries, at, 86_400);
        assert_eq!(entries.len(), FINISHED_KEPT);
        assert!(entries.contains_key(&key(99_999)));
        assert!(entries.contains_key(&key(0)));
        assert!(
            !entries.contains_key(&key(FINISHED_KEPT + 9)),
            "the oldest went"
        );
    }

    #[test]
    fn a_booking_that_names_no_wait_gets_the_hubs_and_stays_the_same_request() {
        let with = |wait| crate::settings::Limits {
            queue_wait: wait,
            ..Default::default()
        };
        let (mut first, mut again) = (selection(Some(60), None), selection(Some(60), None));
        resolve(&mut first, &with(Some(120))).unwrap();
        resolve(&mut again, &with(None)).unwrap();
        assert_eq!((first.wait(), again.wait()), (120, 0));
        assert!(first == again, "compared as sent");
        assert_eq!(first.fingerprint(), again.fingerprint());
        // Zero asks for no wait, also where the hub has one.
        let mut none = selection(Some(60), None);
        none.wait_seconds = Some(0);
        resolve(&mut none, &with(Some(120))).unwrap();
        assert_eq!(none.wait(), 0);
        assert_eq!(none.fingerprint(), first.fingerprint(), "as stored before");
        let mut long = selection(Some(60), None);
        long.wait_seconds = Some(301);
        assert_eq!(
            resolve(&mut long, &with(None)).unwrap_err().0,
            Code::WaitTooLong
        );
    }

    #[test]
    fn the_same_request_sent_again_after_the_default_changed_is_still_the_same_request() {
        let with = |default| crate::settings::Limits {
            lease_default: Some(default),
            ..Default::default()
        };
        let (mut first, mut again) = (selection(None, None), selection(None, None));
        resolve(&mut first, &with(600)).unwrap();
        resolve(&mut again, &with(900)).unwrap();
        assert!(first == again, "compared as sent");
        assert_eq!(first.fingerprint(), again.fingerprint());
        assert_eq!(
            (first.lease(), again.lease()),
            (600, 900),
            "each keeps its resolved length"
        );
        // A length the client states is part of the request.
        let mut stated = selection(Some(600), None);
        resolve(&mut stated, &with(900)).unwrap();
        assert!(stated != first);
        assert_ne!(stated.fingerprint(), first.fingerprint());
    }
}

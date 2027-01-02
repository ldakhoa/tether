//! A recoverable reservation. The task owns the original lease from queue
//! admission through disconnect. Nothing is sent to a Mac before attachment.
use super::*;
use crate::fleet::away::{AwayDevice, ListedHold, RETRY_SECONDS, Return, Unknown};
use crate::fleet::{Release, now};
use crate::operations::bookings::{Cleanup, WorkerStart};
use crate::operations::host_events::ReleaseEvidence;
use http::Method;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use tether_hub_link::agent::services::ServiceTier;
use tether_hub_link::agent_label;
use tether_hub_link::baseline::report::Summary as BaselineSummary;
use tether_hub_link::choice::{self, Candidate, Match};
use tether_hub_link::dial::CI_RUN_STAMP;
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

mod browser;
pub(in crate::http) use browser::page_screen;
mod choosing;
mod events;
mod handover;
mod installing;
pub(super) mod metro;
mod preparing;
mod room;
mod saving;
mod turns;
pub(in crate::http) use handover::{ADMINISTERED, administer};
pub(super) use handover::{GUEST_PREFIX, Guest, serve as guest};
pub(super) use saving::save;
pub(crate) use saving::saves_ended;

/// The refusal of a booking whose device is not what `require` asks for.
const REQUIREMENTS_UNMET: &str = "The device does not meet the booking's requirements.";
/// The refusal of a booking that lets the hub choose, when no device is what it asks for.
const NOTHING_FITS: &str = "No device this token may use is what the booking asks for.";
/// The refusal when nothing speaks against the device, but nobody said something `require` asks.
const REQUIREMENTS_UNREPORTED: &str =
    "The device's Mac did not report something the booking requires.";

/// How long the hub waits after a hold with retention `none` for the Mac to say that it deleted the
/// device. A simulator is shut down and removed within seconds; an emulator takes longer.
const DELETION_WATCH: Duration = Duration::from_secs(120);

/// What a booking asks for: one device (`session_id` and `revision`), one of a few the caller
/// chose (`candidates`), or any device that is what `criteria` say.
#[derive(Default, Deserialize, PartialEq, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Selection {
    session_id: Option<String>,
    revision: Option<String>,
    /// Check the exact library build for this pin. Installing it takes a separate request.
    #[serde(default, deserialize_with = "build_id")]
    preload_build_id: Option<i64>,
    candidates: Option<Vec<Candidate>>,
    /// Filters from the device list that must still hold for a named device at grant.
    #[serde(default, deserialize_with = "read_filters")]
    filters: serde_json::Map<String, Value>,
    #[serde(rename = "match")]
    criteria: Option<Match>,
    /// The services the device has to run with, as [`ServiceTier::asked`] reads them.
    service_tier: Option<Value>,
    /// What the booking is for, in the caller's words. Shown to its owner and to administrators;
    /// never in a log, the event history or the admission program's input.
    label: Option<String>,
    /// `none`: only a device that is deleted after the hold, and nothing of the hold is stored
    /// or shared (see [`crate::unkept`]).
    #[serde(default)]
    retention: Option<String>,
    /// The caller's own short pairs, such as a ticket. Shown where `label` is, but never to
    /// somebody the booking was handed to.
    #[serde(default)]
    meta: std::collections::BTreeMap<String, String>,
    /// Left out, the hub's `lease-default` applies (see [`resolve`]).
    #[serde(default)]
    lease_seconds: Option<u64>,
    max_lease_seconds: Option<u64>,
    run_id: Option<String>,
    /// Left out, the hub's `queue-wait` applies (see [`resolve`]).
    #[serde(default)]
    wait_seconds: Option<u64>,
    /// Instead of a wait with an end: the booking stands in line for as long as its owner asks for
    /// its status now and then ([`turns`]). Only with `match`.
    #[serde(default)]
    until_my_turn: bool,
    /// The ID of this token's booking that waited until its turn when the hub restarted. This one
    /// has its place in line.
    #[serde(default)]
    follows: Option<String>,
    /// What the device must be, as in `devices explain`: `tag=ci,gpu=metal`. The hub checks it
    /// when it makes the booking, for a device whose Mac was away when it is back, and again when
    /// the hub's tags change while the booking waits.
    #[serde(default)]
    require: Option<String>,
    /// For the operator's admission program only: never kept, compared, listed or logged.
    #[serde(default)]
    metadata: Metadata,
    /// The name the caller's agent gave itself in the request's [`agent_label::HEADER`] header.
    /// Shown where `label` is, never compared and never logged.
    #[serde(skip)]
    agent: Agent,
    /// The length and the wait the booking has once [`resolve`] ran: what the client sent, or
    /// the hub's `lease-default` and `queue-wait`. Never part of a comparison, so the same request
    /// sent again after a default changed is still the same request.
    #[serde(skip)]
    resolved: Resolved,
}

/// Check names before a JSON map can replace an earlier condition.
fn read_filters<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<serde_json::Map<String, Value>, D::Error> {
    struct Filters;
    impl<'de> serde::de::Visitor<'de> for Filters {
        type Value = serde_json::Map<String, serde_json::Value>;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a device filter object")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            let mut filters = serde_json::Map::new();
            while let Some((name, value)) = map.next_entry()? {
                if filters.insert(name, value).is_some() {
                    return Err(serde::de::Error::custom("Repeated device filter."));
                }
            }
            Ok(filters)
        }
    }
    d.deserialize_map(Filters)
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

/// Who asked. The same request sent again by the same token is the same request whoever it names.
#[derive(Clone, Default)]
struct Agent(Option<String>);

impl PartialEq for Agent {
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
    /// The bookings somebody else may finish, by the hash of the secret. The lock is a leaf.
    handed: Mutex<HashMap<String, Key>>,
    /// How many listeners follow the bookings of each token.
    listeners: super::super::listening::Listeners,
    /// The order of what happened to all bookings.
    order: events::Order,
    /// The requests that are being decided on now, so that one ID runs the program once.
    deciding: Mutex<HashMap<Key, std::sync::Weak<tokio::sync::Mutex<()>>>>,
    observers: tokio::sync::Semaphore,
    turns: turns::Turns,
    shorts: room::Shorts,
    interrupted: HashMap<String, String>,
    /// The devices holders asked to save.
    saves: crate::saves::Saves,
}

impl Bookings {
    pub(crate) fn load(history: &crate::history::History) -> io::Result<Self> {
        let database = history.database();
        crate::unkept::settle(&database, now()).map_err(io::Error::other)?;
        let saves = crate::saves::Saves::load(&database, now()).map_err(io::Error::other)?;
        let mut query = database
            .prepare("SELECT request_hash, selection_hash FROM booking_requests")
            .map_err(io::Error::other)?;
        let interrupted = query
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(io::Error::other)?
            .collect::<rusqlite::Result<_>>()
            .map_err(io::Error::other)?;
        let turns = turns::Turns::load(&database).map_err(io::Error::other)?;
        Ok(Self {
            live: Mutex::default(),
            denied: Mutex::default(),
            handed: Mutex::default(),
            listeners: Default::default(),
            order: Default::default(),
            deciding: Mutex::default(),
            observers: tokio::sync::Semaphore::new(128),
            turns,
            shorts: Default::default(),
            interrupted,
            saves,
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
            .filter(|entry| !entry.finished && !entry.waits())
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
            .filter(|entry| !entry.finished && entry.waits())
            .filter_map(|entry| {
                // One that waits for any of several devices waits on the Mac of the first.
                let host = match entry.places.first() {
                    Some(place) => &place.host,
                    None => &entry.facts.as_ref()?.host,
                };
                (!host.is_empty()).then(|| (host.clone(), (at - entry.created).max(0)))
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
                .filter(|entry| !entry.finished && entry.waits())
        };
        let mut mine: Vec<_> = waiting()
            .filter_map(|entry| Some((entry, entry.facts.as_ref()?)))
            .filter(|(_, facts)| facts.member.as_deref() == Some(own))
            .collect();
        mine.sort_by_key(|(entry, _)| entry.created);
        let mine = mine
            .into_iter()
            .take(limit)
            .map(|(entry, facts)| (facts.clone(), entry.created, entry.position(shared)));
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
                "mac": facts.mac(), "device": facts.held(), "model": facts.model,
                "platform": facts.platform, "status": entry.status, "created": entry.created,
                "priority": entry.priority, "label": facts.purpose,
                "handover": entry.handover.as_ref().map(handover::Handover::state),
            });
            if let Some(agent) = &facts.agent {
                item["agentLabel"] = agent.as_str().into();
            }
            if !facts.meta.is_empty() {
                item["meta"] = json!(facts.meta);
            }
            if entry.waits() {
                item["position"] = json!(entry.position(shared));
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
/// because a run may last as long as a booking does. An ID made from a CI service's own IDs says
/// no time ([`CI_RUN_STAMP`]) and may always be used. `create` and `close_run` both ask this, so a
/// run that may still start a booking always gets its closing marker (or the 503).
fn run_may_be_used(limits: &crate::settings::Limits, stamp: i64, at: i64) -> bool {
    let window = limits.lease_max.max(3600) as i64;
    stamp == CI_RUN_STAMP || (at - window..=at + 30).contains(&stamp)
}

/// What a quota counts: a booking made in the last hour, or one that has not finished. The
/// `booking-records` setting decides how long a finished one is remembered, not how many a person
/// may make.
fn counts_toward_quota(entry: &Entry, at: i64) -> bool {
    !entry.finished || entry.created >= at - 3600
}

/// Forgets finished bookings older than `kept` seconds, and then, while more than `most` remain
/// (the `booking-records-max` setting), the oldest of those more than an hour old. Of the others
/// it forgets the early events.
fn forget_finished(entries: &mut HashMap<Key, Entry>, at: i64, kept: i64, most: usize) {
    entries.retain(|_, e| !e.finished || e.created >= at - kept);
    let now = Instant::now();
    entries.values_mut().for_each(|e| e.log.thin_out(now));
    let finished = entries.values().filter(|e| e.finished).count();
    if finished <= most {
        return;
    }
    let mut old: Vec<(i64, Key)> = entries
        .iter()
        .filter(|(_, e)| e.finished && e.created < at - 3600)
        .map(|(key, e)| (e.created, key.clone()))
        .collect();
    old.sort();
    for (_, key) in old.into_iter().take(finished - most) {
        entries.remove(&key);
    }
}

fn build_id<'de, D: serde::Deserializer<'de>>(value: D) -> Result<Option<i64>, D::Error> {
    i64::deserialize(value).map(Some)
}

/// Use the install checks of `devices explain` before admission and again at grant.
fn preload_fits(build: &LibraryFile, summary: &Value) -> Result<(), &'static str> {
    if summary["state"] != "booted" {
        return Err("Choose a booted device for preloadBuildId.");
    }
    match build.mismatch(Runs::of(summary).as_ref()) {
        Some(code) => Err(code.meaning()),
        None => Ok(()),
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

    /// Whether a Mac may make the device.
    fn creates(&self) -> bool {
        (self.criteria.as_ref()).is_some_and(|criteria| criteria.create)
    }

    /// Whether that Mac may first install the system the booking names.
    fn downloads(&self) -> bool {
        (self.criteria.as_ref()).is_some_and(|criteria| criteria.allow_download)
    }

    /// Whether a lab's real devices are meant.
    fn real(&self) -> bool {
        (self.criteria.as_ref())
            .is_some_and(|criteria| criteria.kind.as_deref() == Some(choice::REAL_DEVICE))
    }

    fn requested(&self, shared: &Shared, key: &Key) -> crate::operations::bookings::Requested {
        let terms = self.criteria.as_ref().filter(|_| !self.keeps_nothing());
        crate::operations::bookings::Requested {
            hash: request_hash(key),
            // A refusal may name a pool that never existed. Keep only operator-defined names.
            pool: terms
                .and_then(|m| m.pool.as_ref())
                .filter(|pool| !shared.macs_of_pool(pool).is_empty())
                .cloned(),
            platform: terms
                .and_then(|m| m.platform.as_deref())
                .filter(|platform| matches!(*platform, "ios" | "android"))
                .map(str::to_owned),
        }
    }

    fn facts(
        &self,
        shared: &Shared,
        key: &Key,
        device: (&str, &str, &Value),
    ) -> crate::operations::bookings::Facts {
        let mut facts = crate::operations::bookings::Facts::new(
            shared,
            &key.0,
            &key.1,
            device,
            // One that keeps nothing leaves only what the hub counts for everyone.
            self.run_id.as_deref().filter(|_| !self.keeps_nothing()),
        );
        // Neither the history nor the lists of such a booking say what it was for.
        if !self.keeps_nothing() {
            facts.purpose = self.label.clone();
            facts.meta = self.meta.clone();
            facts.agent = self.agent.0.clone();
        }
        facts
    }

    /// Whether the booking asked for retention `none`, the only one a request can name.
    fn keeps_nothing(&self) -> bool {
        self.retention.is_some()
    }

    /// The device the caller named, when it named one.
    fn named(&self) -> Option<(&str, &str)> {
        Some((self.session_id.as_deref()?, self.revision.as_deref()?))
    }

    fn tier(&self) -> Option<ServiceTier> {
        ServiceTier::asked(self.service_tier.as_ref()?).ok()
    }

    /// Whether the request can be read. An error is the sentence for the caller.
    fn check(&self) -> Result<(), &'static str> {
        const INVALID: &str = "Check the booking ID and parameters.";
        let id = |text: &Option<String>| {
            text.as_deref()
                .is_some_and(|text| text.len() == 43 && secrets::well_formed(text))
        };
        match (&self.candidates, &self.criteria) {
            (None, None) if id(&self.session_id) && id(&self.revision) => {}
            (Some(list), None) if self.names_none() => {
                if !choice::valid_candidates(list) {
                    return Err(
                        "Name 1 to 15 different candidates, each with sessionId and revision.",
                    );
                }
            }
            (None, Some(criteria)) if self.names_none() => {
                criteria.read()?;
            }
            (None, None) => return Err(INVALID),
            _ => {
                return Err("Send sessionId with revision, candidates or match, one of the three.");
            }
        }
        if self
            .preload_build_id
            .is_some_and(|id| id <= 0 || self.named().is_none())
        {
            return Err(
                "Use a positive preloadBuildId from the library with sessionId and revision.",
            );
        }
        if !self.filters.is_empty() {
            if self.criteria.is_some() {
                return Err(
                    "Use filters with sessionId and revision or candidates, without match.",
                );
            }
            DeviceFilter::parse_grant(&self.filters)?;
        }
        if let Some(tier) = &self.service_tier {
            ServiceTier::asked(tier)?;
        }
        if self
            .label
            .as_deref()
            .is_some_and(|label| !choice::valid_label(label))
        {
            return Err(choice::LABEL_RULE);
        }
        if (self.retention.as_deref()).is_some_and(|word| word != choice::KEEP_NOTHING) {
            return Err(choice::RETENTION_RULE);
        }
        if !choice::valid_meta(&self.meta) {
            return Err(choice::META_RULE);
        }
        if self.until_my_turn && (self.criteria.is_none() || self.wait_seconds.is_some()) {
            return Err("untilMyTurn goes with match and without waitSeconds.");
        }
        if let Some(earlier) = &self.follows
            && !(self.until_my_turn && tether_hub_link::dial::booking_timestamp(earlier).is_some())
        {
            return Err("follows is the ID of an earlier booking, and goes with untilMyTurn.");
        }
        if (self.wait_seconds).is_some_and(|wait| wait > crate::settings::QUEUE_WAIT_MAX.1)
            || self.require.as_deref().is_some_and(|text| {
                tether_hub_link::device_filter::Requirements::parse(text).is_err()
            })
            || self
                .run_id
                .as_deref()
                .is_some_and(|id| tether_hub_link::dial::booking_timestamp(id).is_none())
        {
            return Err(INVALID);
        }
        Ok(())
    }

    fn names_none(&self) -> bool {
        self.session_id.is_none() && self.revision.is_none()
    }

    /// The kind of device this booking asks for, if that is all it asks for and a pool that the
    /// token `hash` may use learns kinds.
    fn missing_kind(&self, shared: &Shared, hash: &str) -> Option<crate::fleet::kinds::Missing> {
        if self.require.is_some() || self.service_tier.is_some() {
            return None;
        }
        shared.missing_kind(hash, self.criteria.as_ref()?)
    }

    /// Why the current device summary fails the booking's conditions, if it does.
    /// The request was validated on arrival. If it cannot be read now, nothing matches.
    fn unmet_by(&self, summary: &Value) -> Option<Code> {
        if !self.filters.is_empty()
            && !DeviceFilter::parse_grant(&self.filters).is_ok_and(|filter| filter.matches(summary))
        {
            return Some(Code::Requirements);
        }
        if self.service_tier.is_some()
            && !self
                .tier()
                .is_some_and(|tier| choice::takes_service_tier(summary, &tier))
        {
            return Some(Code::Requirements);
        }
        if self.keeps_nothing() {
            // The Mac's own word, never the operator's: what is promised is that it is deleted.
            match summary["traits"]["retention"].as_str() {
                Some("discarded") if summary["keepsNothing"] == true => {}
                Some("discarded") | None => return Some(Code::Unreported),
                Some(_) => return Some(Code::Requirements),
            }
        }
        let text = self.require.as_deref()?;
        match tether_hub_link::device_filter::Requirements::parse(text) {
            Ok(asked) => explain::evaluate(summary, &asked).unmet().next(),
            Err(_) => Some(Code::Requirements),
        }
    }

    /// Commit the reservation against the same statement and lease limit. A later change
    /// leaves the grant intact, including while the client is attaching.
    fn grant(
        &self,
        hash: &str,
        target: &Target,
        lease: &crate::fleet::AgentLease<'_>,
        holding: &crate::fleet::holders::Holding,
        preload: Option<&LibraryFile>,
    ) -> Result<(u64, Option<String>), Code> {
        if preload.is_some() != self.preload_build_id.is_some() {
            return Err(Code::Requirements);
        }
        let name = target.summary["name"].as_str();
        // A revision pins the model label and OS, but the model key that the chooser
        // resolved for a device name can disappear or change at that same revision.
        let named_model = self
            .criteria
            .as_ref()
            .is_some_and(|asked| asked.device.is_some());
        let conditions = self
            .criteria
            .as_ref()
            .map(|asked| Match {
                pool: asked.pool.clone(),
                capabilities: asked.capabilities.clone(),
                model: asked.model.clone(),
                baseline: asked.baseline.clone(),
                image_tag: asked.image_tag.clone(),
                image: asked.image.clone(),
                form: asked.form.clone(),
                require: asked.require.clone(),
                ..Match::default()
            })
            .unwrap_or_default();
        // Even a booking without filters must take its lease duration and channel
        // permissions from one policy. The earlier reservation was provisional.
        let wanted = conditions.read().map_err(|_| Code::Requirements)?;
        let mut row = target.summary.clone();
        lease.commit_grant(hash, |statement, limit| {
            // Replace absent measurements too. The statement and the holder's leaf lock
            // are all we use here, without another lookup in the fleet.
            for field in [
                "tags",
                "lab",
                "declared",
                "traits",
                "pools",
                "workerImage",
                "state",
                "serviceTier",
                "keepsNothing",
                "baseline",
                "capabilities",
                "revision",
            ] {
                row[field] = statement[field].clone();
            }
            // A name without a version was resolved against the full inventory.
            // A new report cannot substitute another version after that choice.
            let changed_baseline =
                conditions.baseline.is_some() && row["baseline"] != target.summary["baseline"];
            let changed_model =
                named_model && row["traits"]["modelKey"] != target.summary["traits"]["modelKey"];
            let unmet = (changed_baseline
                || changed_model
                || preload.is_some_and(|build| preload_fits(build, &row).is_err())
                || !wanted.matches(&row))
            .then_some(Code::Requirements)
            .or_else(|| explain::evaluate(&row, &wanted.requirements).unmet().next())
            .or_else(|| self.unmet_by(&row));
            if let Some(code) = unmet {
                return Err(code);
            }
            // The worker's bounded report was checked above under the grant locks.
            // A later report can change at the same revision. Keep only its ID,
            // and only for an owner who selected by baseline.
            let baseline_id =
                if conditions.baseline.is_some() || self.filters.contains_key("baseline") {
                    let measured = BaselineSummary::deserialize(&row["baseline"])
                        .map_err(|_| Code::Requirements)?;
                    Some(measured.id())
                } else {
                    None
                };
            holding.granted(name);
            Ok((self.cap(limit), baseline_id))
        })
    }

    /// What the operator's program is told was asked for, without the label. `queue_wait` is the
    /// hub's own wait, for a request that named none.
    fn told(&self, queue_wait: Option<u64>) -> Value {
        let wait = match self.until_my_turn {
            // A number too, so that a program that refuses long waits refuses this one.
            true => turns::UNTIL,
            false => self.wait_seconds.or(queue_wait).unwrap_or(0),
        };
        let mut told = json!({"waitSeconds": wait});
        if self.until_my_turn {
            told["untilMyTurn"] = true.into();
        }
        if let Some((session, revision)) = self.named() {
            told["sessionId"] = session.into();
            told["revision"] = revision.into();
        }
        if let Some(list) = &self.candidates {
            told["candidates"] = json!(list);
        }
        if !self.filters.is_empty() {
            told["filters"] = json!(self.filters);
        }
        if let Some(criteria) = &self.criteria {
            told["match"] = json!(criteria);
        }
        if let Some(tier) = self.tier() {
            told["serviceTier"] = json!(tier);
        }
        for (name, seconds) in [
            ("leaseSeconds", self.lease_seconds),
            ("maxLeaseSeconds", self.max_lease_seconds),
        ] {
            if let Some(seconds) = seconds {
                told[name] = seconds.into();
            }
        }
        if let Some(require) = &self.require {
            told["require"] = require.as_str().into();
        }
        if let Some(retention) = &self.retention {
            told["retention"] = retention.as_str().into();
        }
        told
    }

    /// The longest this booking may last on a Mac whose pool allows `limit`.
    fn cap(&self, limit: Option<Duration>) -> u64 {
        let requested = self.max_lease_seconds.unwrap_or(self.lease());
        limit.map_or(requested, |cap| cap.as_secs().min(requested))
    }

    fn fingerprint(&self) -> String {
        let (session, revision) = self.named().unwrap_or_default();
        let mut fields = format!(
            "selection:{session}:{revision}:{}:{}",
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
        // Only what was given, so that a booking from before these fields keeps its fingerprint.
        let more = [
            ("candidates", self.candidates.as_ref().map(|it| json!(it))),
            (
                "filters",
                (!self.filters.is_empty()).then(|| json!(self.filters)),
            ),
            ("match", self.criteria.as_ref().map(|it| json!(it))),
            ("serviceTier", self.tier().map(|it| json!(it))),
            ("label", self.label.as_ref().map(|it| json!(it))),
            ("retention", self.retention.as_ref().map(|it| json!(it))),
            ("untilMyTurn", self.until_my_turn.then_some(json!(true))),
            ("follows", self.follows.as_ref().map(|it| json!(it))),
            ("preloadBuildId", self.preload_build_id.map(|id| json!(id))),
        ];
        for (name, value) in more {
            if let Some(value) = value {
                fields.push_str(&format!(":{name}:{value}"));
            }
        }
        if !self.meta.is_empty() {
            fields.push_str(&format!(":meta:{}", json!(self.meta)));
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
    let wait = match selection.until_my_turn {
        true => turns::UNTIL,
        false => waiting::booking_wait(limits, selection.wait_seconds)?,
    };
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

fn interrupted(shared: &Shared, key: &Key) -> Response<Body> {
    let baseline = shared.bookings.saves.shown_of(&request_hash(key), now());
    short_receipt(shared, baseline)
}

/// Only the owner's status reads can reach a save after its booking was forgotten.
/// No booking can be evicted while its ID is fresh enough for another submission.
fn after_expiry(shared: &Shared, key: &Key, created: i64) -> Response<Body> {
    let at = now();
    if created < at - crate::settings::BOOKING_RECORDS.0 as i64
        && let Some(baseline) = shared.bookings.saves.shown_of(&request_hash(key), at)
    {
        return short_receipt(shared, Some(baseline));
    }
    no_such_booking(shared)
}

fn short_receipt(shared: &Shared, baseline: Option<Value>) -> Response<Body> {
    let mut receipt = json!({"status":"interrupted","code":Code::Interrupted.word()});
    if let Some(baseline) = baseline {
        receipt["baseline"] = baseline;
    }
    json_response(shared, StatusCode::OK, receipt)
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
    pub(crate) fn end(
        &self,
        shared: &Shared,
        key: &(String, String),
        reason: Option<&str>,
    ) -> bool {
        let mut entries = self.live.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = (entries.get_mut(key)).filter(|entry| !entry.finished) else {
            return false;
        };
        if entry.stop.is_cancelled() {
            return false;
        }
        entry.reason = Some(reason.map(str::to_owned));
        entry.cancel(shared);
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

#[derive(Default)]
pub(super) struct Replies {
    first: OnceLock<(u64, outbound::ReplyResult)>,
    // An unclassified reply might already be a success. Seeing a later success
    // cannot tell us which was first.
    success: OnceLock<Option<u64>>,
}

impl Replies {
    pub(super) fn need_result(&self) -> bool {
        self.success.get().is_none()
    }

    pub(super) fn record(&self, result: outbound::ReplyResult, elapsed: u64) {
        use outbound::ReplyResult::{Done, Failed, Success, Unknown};
        let _ = self.first.set((elapsed, result));
        let _ = self.success.set(match result {
            Failed => return,
            Done | Success => Some(elapsed),
            Unknown => None,
        });
    }

    fn first_ms(&self) -> Option<u64> {
        self.first.get().map(|&(ms, _)| ms)
    }

    fn first_failed(&self) -> Option<bool> {
        match self.first.get()?.1 {
            outbound::ReplyResult::Done | outbound::ReplyResult::Success => Some(false),
            outbound::ReplyResult::Failed => Some(true),
            outbound::ReplyResult::Unknown => None,
        }
    }
}

// The relay records only completed writes. The original entry and circuit
// share these cells so a late reply can never land on a new booking.
pub(super) struct Measurements {
    pub(super) start: Instant,
    pub(super) stop: CancellationToken,
    pub(super) grant: OnceLock<(&'static str, u64)>,
    pub(super) replies: Replies,
    pub(super) release_started: OnceLock<Instant>,
    pub(super) cleanup_ms: OnceLock<u64>,
    pub(super) boot_reply: OnceLock<u64>,
    pub(super) boot_done: OnceLock<()>,
    pub(super) first_frame: OnceLock<u64>,
    /// The services of the last start in this booking that the Mac carried out as asked.
    pub(super) tier: Mutex<Option<ServiceTier>>,
    /// Who holds the device in place of the booking's owner, if anybody.
    pub(super) guest: Option<Guest>,
    /// Where the device's screen is reached, once the Mac gave the device out.
    pub(super) screen: tokio::sync::SetOnce<Arc<screen::Doorway>>,
    /// The booking itself.
    key: Key,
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
            revision: selection.revision.clone().unwrap_or_default(),
            choosing: selection.named().is_none(),
            places: Vec::new(),
            openings: Vec::new(),
            looked: None,
            line: None,
            turn: turns::now(),
            seen: Instant::now(),
            preparing: None,
            download: None,
            none: None,
            chosen: None,
            about: None,
            baseline_id: None,
            handover: None,
            log: Default::default(),
            selection,
            priority: 0,
            principal,
            status: "pending",
            code: None,
            created,
            attach: None,
            browser: false,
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
            deletion: None,
            deleted: None,
            saving: None,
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
    /// Made on the dashboard and, once reserved, eligible for a screen there.
    browser: bool,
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
    /// Whether the booking still waits for any of several devices. `host`, `device` and
    /// `revision` are empty until it has one, and `places` says where it stands in line.
    choosing: bool,
    places: Vec<Place>,
    /// The Macs that could make a device for the booking while it waits.
    openings: Vec<String>,
    /// When the booking last checked the fleet for slots. Borrowers record their first
    /// look at admission. Other bookings record it only if they wait for a slot.
    looked: Option<Instant>,
    /// Its place among the bookings that wait for the slot of any of these Macs, from 1.
    line: Option<usize>,
    /// When the booking got in line, in milliseconds since 1970: when it was made, or the one it
    /// follows was.
    turn: i64,
    /// When its owner last asked about it.
    seen: Instant,
    /// How far the device is that a Mac makes for the booking, or made.
    preparing: Option<preparing::Preparing>,
    /// The system a Mac installs because the booking asks for it, or installed.
    download: Option<Value>,
    /// Why no device is what the booking asks for now, while `places` is empty.
    none: Option<Code>,
    /// The session and revision the hub chose, for a booking that named no device.
    chosen: Option<(String, String)>,
    /// What the device is, once the booking has one.
    about: Option<Value>,
    /// Starting version for the owner's receipt only. Guests can read `about` in events.
    baseline_id: Option<String>,
    handover: Option<handover::Handover>,
    log: events::Log,
    /// Whether the booking waits for a Mac or a platform to come back.
    away: bool,
    release: Arc<Release>,
    /// Whether the Mac let the device go: `pending`, `done` or `unconfirmed`, and since when.
    released: Option<(&'static str, i64)>,
    /// Where the Mac's word about the device's deletion arrives, for retention `none`.
    deletion: Option<watch::Receiver<Option<ReleaseEvidence>>>,
    /// Whether the device was deleted: `yes` or `unconfirmed`, once the hub knows.
    deleted: Option<&'static str>,
    /// The hub's id of the save its holder asked for, once the Mac was asked.
    saving: Option<String>,
    /// Set once an administrator ended the booking, with their words for its holder.
    reason: Option<Option<String>>,
}

/// A place in line for one device.
#[derive(Clone)]
struct Place {
    host: String,
    device: String,
    revision: String,
    ticket: Arc<tokio::sync::Notify>,
}

/// What a client needs to know of the device it got, without its ids on the Mac.
fn about(summary: &Value, lease: &crate::fleet::AgentLease<'_>) -> Value {
    let mut device = json!({
        "name": summary["displayName"], "host": summary["host"], "platform": summary["platform"],
        "kind": summary["kind"], "osVersion": summary["osVersion"], "model": summary["model"],
        "metro": metro::offer(summary, lease.reserved_metro()),
    });
    // A caller may have selected this device by its key. The display name
    // alone cannot confirm that choice across Macs or languages.
    if let Some(key) = summary["traits"]["modelKey"].as_str() {
        device["modelKey"] = key.into();
    }
    device
}

impl Entry {
    /// The session and revision a client attaches with: what it sent, or what the hub chose.
    fn names(&self) -> Option<(&str, &str)> {
        self.selection.named().or_else(|| {
            let (session, revision) = self.chosen.as_ref()?;
            Some((session.as_str(), revision.as_str()))
        })
    }

    /// Whether the booking has no device yet: it waits for one, or one is made for it.
    fn waits(&self) -> bool {
        matches!(self.status, "pending" | "preparing")
    }

    /// Asks the booking's task to end it. The receipt says `cancelling` until it has.
    fn cancel(&mut self, shared: &Shared) {
        if !self.finished {
            self.stop.cancel();
            self.status = "cancelling";
            self.note(shared);
        }
    }

    /// The best place the waiting booking has in any queue.
    fn position(&self, shared: &Shared) -> Option<usize> {
        if self.status != "pending" {
            return None;
        }
        if !self.choosing {
            return shared.queue_position(&self.host, &self.device, &self.ticket);
        }
        self.places
            .iter()
            .filter_map(|place| shared.queue_position(&place.host, &place.device, &place.ticket))
            .chain(self.line)
            .min()
    }

    fn ending(&self, outcome: &'static str) -> crate::operations::bookings::Ending {
        let sample = self.measurements.as_deref();
        let grant = sample.and_then(|m| m.grant.get());
        // The queue can exclude preparation. Use the two monotonic starts instead.
        let from_request = |elapsed| {
            let before_attach = sample?.start.duration_since(self.started).as_millis() as u64;
            before_attach.checked_add(elapsed)
        };
        let first_reply_ms = sample.and_then(|m| m.replies.first_ms());
        crate::operations::bookings::Ending {
            outcome,
            created: self.created,
            queue_ms: self.queue_ms,
            attach_ms: self.attach_ms,
            ready_ms: grant.filter(|g| g.0 == "ready").map(|g| g.1),
            first_reply_ms,
            first_reply_failed: sample.and_then(|m| m.replies.first_failed()),
            request_reply_ms: first_reply_ms.and_then(from_request),
            request_success_ms: sample
                .and_then(|m| *m.replies.success.get()?)
                .and_then(from_request),
            cleanup: None,
            worker: self
                .release
                .worker
                .get()
                .filter(|_| grant.is_some_and(|g| g.0 == "ready"))
                .map(|worker| {
                    if worker.prestarted {
                        WorkerStart::Warm(worker.backend)
                    } else {
                        WorkerStart::Cold {
                            started: sample.is_some_and(|m| m.boot_done.get().is_some()),
                        }
                    }
                }),
            boot_reply_ms: sample.and_then(|m| m.boot_reply.get().copied()),
            first_frame_ms: sample.and_then(|m| m.first_frame.get().copied()),
            granted_ms: self.granted_ms,
            by_administrator: self.code == Some(Code::EndedByOperator),
        }
    }

    /// What a booking that has no device yet waits for: the first reason its claim would meet.
    fn waits_for(&self, shared: &Shared) -> Option<Code> {
        if self.status != "pending" {
            return None;
        }
        if self.away {
            return Some(shared.away_code(&self.host));
        }
        let (host, device, revision, ticket) = match self.places.first() {
            Some(place) => (&place.host, &place.device, &place.revision, &place.ticket),
            None if self.choosing => return self.none,
            None => (&self.host, &self.device, &self.revision, &self.ticket),
        };
        shared
            .blockers(host, device, revision, Some(&self.principal), Some(ticket))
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
        let position = self.position(shared);
        let sample = self.measurements.as_deref();
        let grant = sample.and_then(|m| m.grant.get());
        let (session, revision) = self.names().unzip();
        // The services count for the device this booking has, not for whoever has it later.
        let reported = (self.about.is_some() && !self.finished)
            .then(|| shared.device_now(&self.host, &self.device)?.service_tier)
            .flatten();
        let confirmed =
            sample.and_then(|m| m.tier.lock().unwrap_or_else(|e| e.into_inner()).clone());
        let mut receipt = json!({"kind":"booking","status":self.status,
            "label":self.selection.label,
            "device":self.about,
            "serviceTier":{"asked":self.selection.tier(),"reported":reported,"confirmed":confirmed},
            "handover":self.handover.as_ref().map(handover::Handover::state),
            "code":self.code.or_else(|| self.waits_for(shared)).map(Code::word),
            "grant":grant.map(|g|g.0),
            "readyMs":grant.filter(|g|g.0=="ready").map(|g|g.1),
            "grantedMs":self.granted_ms,
            "firstFrameMs":sample.and_then(|m|m.first_frame.get()),
            "firstReplyMs":sample.and_then(|m|m.replies.first_ms()),
            "bootReplyMs":sample.and_then(|m|m.boot_reply.get()), "sessionId":session,
            "queuePosition":position,"priority":self.priority,"queueMs":self.queue_ms, "attachMs":self.attach_ms, "maxLeaseSeconds":self.cap,
            "leaseSeconds":self.lifetime.as_ref().map(Lifetime::seconds),
            "expiresAt":self.lifetime.as_ref().map(|l| l.unix_start+l.seconds() as i64),
            "revision":revision,"attachBy":self.attach_by,"reason":self.reason.clone().flatten(),
            "release":self.released.map(|(state, at)| json!({"state":state,"at":at}))});
        if self.about.is_some() {
            metro::update(&mut receipt["device"]["metro"], self.status, self.finished);
        }
        if let Some(id) = self.selection.preload_build_id {
            receipt["preloadBuildId"] = id.into();
        }
        receipt["browserScreen"] = (self.browser
            && self.status == "reserved"
            && self.handover.is_none()
            && self.over().is_none())
        .into();
        // Only for a booking that named no wait and got the hub's, so that its holder knows how
        // long it may stay pending.
        if self.selection.until_my_turn {
            receipt["untilMyTurn"] = true.into();
        } else if self.selection.wait_seconds.is_none() && self.selection.wait() > 0 {
            receipt["waitSeconds"] = self.selection.wait().into();
        }
        if self.selection.keeps_nothing() {
            receipt["retention"] = json!(self.selection.retention);
            receipt["deviceDeleted"] = json!(self.deleted);
        }
        if let Some(preparing) = &self.preparing {
            receipt["creation"] = preparing.shown();
        }
        if let Some(download) = &self.download {
            receipt["download"] = download.clone();
        }
        if let Some(baseline) =
            (self.saving.as_ref()).and_then(|save| shared.bookings.saves.shown(save, now()))
        {
            receipt["baseline"] = baseline;
        }
        if let Some(agent) = &self.selection.agent.0 {
            receipt["agentLabel"] = agent.as_str().into();
        }
        if !self.selection.meta.is_empty() {
            receipt["meta"] = json!(self.selection.meta);
        }
        receipt
    }

    /// The receipt for the owner or a guest. The starting version is private to the
    /// owner, separate from the result of any save made during the booking.
    fn receipt_for(&self, shared: &Shared, guest: Option<&Guest>) -> Value {
        let mut receipt = self.receipt(shared);
        if guest.is_none()
            && let Some(id) = &self.baseline_id
        {
            receipt["device"]["baselineId"] = json!(id);
        }
        if let Some(guest) = guest
            && let Some(fields) = receipt.as_object_mut()
        {
            fields.remove("meta");
            fields.remove("agentLabel");
            fields.remove("preloadBuildId");
            if self.about.is_some() && !guest.allow.contains(&Feature::Ports) {
                receipt["device"]["metro"] = metro::unavailable();
            }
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
            self.first.push(e.started, m.replies.first_ms());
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
                && let Some((session, own)) = entry.names()
                && let Some((revision, samples)) = waits.get_mut(session)
                && *revision == own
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
    let (items, held) = active_rows(shared, hash, run);
    json_response(shared, StatusCode::OK, json!({"items":items,"direct":held}))
}

/// The bookings of token `hash` that are not over, and the devices it holds without one.
pub(super) fn active_rows(
    shared: &Shared,
    hash: &str,
    run: Option<&str>,
) -> (Vec<Value>, Vec<Value>) {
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
        let mut item = entry.receipt_for(shared, None);
        item["requestId"] = json!(id);
        item["runId"] = json!(entry.selection.run_id);
        items.insert(id.clone(), item);
    }
    drop(entries);
    let items: Vec<_> = items.into_values().collect();
    // A device taken without a booking belongs to no run. In a list of its own, because a client
    // from before expects an ID of every item.
    let held: Vec<_> = shared
        .device_token(hash)
        .filter(|_| run.is_none())
        .map(|token| {
            shared
                .device_sessions
                .taken_by(&token)
                .iter()
                .map(direct)
                .collect()
        })
        .unwrap_or_default();
    (items, held)
}

/// Whether the hub knows booking `id` of token `hash`, also one that ended a short while ago.
pub(super) fn knows(shared: &Shared, hash: &str, id: &str) -> bool {
    (shared.bookings.live.lock())
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(&(hash.to_owned(), id.to_owned()))
}

/// A page may follow a booking through its end without sending a heartbeat on behalf of
/// the terminal that controls the device.
pub(super) fn receipt(shared: &Shared, hash: String, id: &str) -> Response<Body> {
    let Some(created) = tether_hub_link::dial::booking_timestamp(id) else {
        return no_such_booking(shared);
    };
    let key = (hash, id.to_owned());
    if shared
        .bookings
        .previous(&key, created, shared.limits().booking_records)
        .is_some()
    {
        return interrupted(shared, &key);
    }
    let entries = shared
        .bookings
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(entry) = entries.get(&key) else {
        drop(entries);
        return after_expiry(shared, &key, created);
    };
    json_response(shared, StatusCode::OK, entry.receipt_for(shared, None))
}

/// The member's page can hand over this booking, without extra lease channel permissions.
pub(super) fn page_handover(shared: &Shared, key: Key, revoke: bool) -> Response<Body> {
    if revoke {
        handover::revoke(shared, &key)
    } else {
        handover::give(
            shared,
            &key,
            handover::Asked::default(),
            handover::By::Owner,
        )
    }
}

/// Ends booking `id` of token `hash`, as its own `cancel` does, and answers its receipt.
pub(super) fn cancel(shared: &Shared, hash: &str, id: &str) -> Response<Body> {
    let mut entries = (shared.bookings.live)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(entry) = entries.get_mut(&(hash.to_owned(), id.to_owned())) else {
        return no_such_booking(shared);
    };
    entry.cancel(shared);
    json_response(shared, StatusCode::OK, entry.receipt_for(shared, None))
}

/// A device held without a booking, with the fields of a booking's receipt it can have.
fn direct(live: &crate::sessions::Live) -> Value {
    let facts = &live.facts;
    let session = secrets::hash(&format!("fleet-device:{}/{}", facts.host, facts.device));
    let mut item = json!({
        "kind": "direct", "status": "attached",
        "sessionId": session,
        "device": {
            "name": facts.name, "host": facts.label, "platform": facts.platform,
            "model": facts.model,
        },
        "startedAt": live.started,
        "expiresAt": live.left.map(|left| now() + left as i64),
    });
    if let Some(agent) = &facts.agent {
        item["agentLabel"] = json!(agent);
    }
    item
}

pub(super) fn stats(shared: &Shared, hash: &str) -> Response<Body> {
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
        // One that asked for any of several devices and got none says nothing about a device.
        let Some((session, revision)) = e.names() else {
            continue;
        };
        groups
            .entry((session.to_owned(), revision.to_owned()))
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

/// The page chooses a virtual device by description. There is no device kind, attachment,
/// run id, operator metadata or indefinite wait in this request.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PageBooking {
    pub(super) token_id: String,
    platform: String,
    device: Option<String>,
    baseline: Option<String>,
    capabilities: Option<String>,
    require: Option<String>,
    image_tag: Option<String>,
    service_tier: Option<Value>,
    retention: Option<String>,
    os: Option<String>,
    pool: Option<String>,
    label: Option<String>,
    lease_seconds: u64,
    max_lease_seconds: Option<u64>,
    wait_seconds: u64,
    create: bool,
    allow_download: bool,
}

impl PageBooking {
    pub(super) async fn reserve(
        self,
        shared: Arc<Shared>,
        hash: String,
        owner: String,
        id: String,
    ) -> Response<Body> {
        let Some(created) = tether_hub_link::dial::booking_timestamp(&id) else {
            return error(&shared, StatusCode::BAD_REQUEST, "Check the booking ID.");
        };
        if self.device.is_none() && self.baseline.is_none() {
            return error(
                &shared,
                StatusCode::BAD_REQUEST,
                "Choose a device model or a saved device.",
            );
        }
        let selection = Selection {
            criteria: Some(Match {
                platform: Some(self.platform),
                device: self.device,
                baseline: self.baseline,
                capabilities: self.capabilities,
                require: self.require,
                image_tag: self.image_tag,
                os: self.os,
                pool: self.pool,
                create: self.create,
                allow_download: self.allow_download,
                ..Match::default()
            }),
            service_tier: self.service_tier,
            retention: self.retention,
            label: self.label,
            lease_seconds: Some(self.lease_seconds),
            max_lease_seconds: self.max_lease_seconds,
            wait_seconds: Some(self.wait_seconds),
            ..Selection::default()
        };
        submit(shared, (hash, id), created, selection, Some(owner)).await
    }
}

async fn submit(
    shared: Arc<Shared>,
    key: Key,
    created: i64,
    mut selection: Selection,
    owner: Option<String>,
) -> Response<Body> {
    if let Err(sentence) = selection.check() {
        return error(&shared, StatusCode::BAD_REQUEST, sentence);
    }
    if selection.real() && !shared.has_device_pools() {
        return refuse(
            &shared,
            StatusCode::FORBIDDEN,
            Code::PoolRefused,
            REAL_NEEDS_POOL,
            None,
        );
    }
    if let Some(previous) = shared
        .bookings
        .previous(&key, created, shared.limits().booking_records)
    {
        return if previous == &selection.fingerprint() {
            interrupted(&shared, &key)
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
    book(shared, key, created, selection, metadata, owner).await
}

/// Answers a request of token `hash`, or of the `guest` its owner handed one booking to.
pub(super) async fn handle(
    shared: Arc<Shared>,
    hash: String,
    request: Request<Incoming>,
    guest: Option<Guest>,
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
    // What happens to every booking of the token.
    if rest == "events" && request.method() == Method::GET && request.uri().query().is_none() {
        return events::follow_all(&shared, hash, request.headers());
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
        Some(_) if matches!(action, "attach" | "screen") => None,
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
        let agent = (request.headers().get(agent_label::HEADER))
            .and_then(|value| agent_label::from_header(value.as_bytes()));
        let Some(mut selection) =
            super::super::read_typed_json::<Selection>(request, MAX_BOOKING_BODY).await
        else {
            return invalid();
        };
        selection.agent = Agent(agent);
        return submit(shared, key, created, selection, None).await;
    }
    if shared
        .bookings
        .previous(&key, created, shared.limits().booking_records)
        .is_some()
    {
        return match (request.method(), action) {
            (&Method::GET, "") | (&Method::POST, "cancel") => interrupted(&shared, &key),
            (&Method::GET, "attach" | "events" | "screen")
            | (&Method::POST, "renew" | "handover" | "handover/revoke") => refuse(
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
            if let Some(entry) = entries.get_mut(&key).filter(|e| e.waits()) {
                if guest.is_none() {
                    entry.seen();
                }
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
        return renew(&shared, &key, renewal.lease_seconds, guest.as_ref());
    }
    if action == "events" && *request.method() == Method::GET {
        return events::follow(&shared, key, guest, request.headers());
    }
    if action == "screen" && *request.method() == Method::GET {
        let options = match screen::options(request.uri().query()) {
            Ok(options) => options,
            Err(sentence) => return error(&shared, StatusCode::BAD_REQUEST, sentence),
        };
        if !shared.allows_device_agent(&hash) {
            return not_allowed(&shared, &hash);
        }
        let measurements = {
            let entries = (shared.bookings.live)
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let Some(entry) = entries.get(&key) else {
                return no_such_booking(&shared);
            };
            if let Some(refusal) = handover::lapsed(&shared, entry, guest.as_ref()) {
                return refusal;
            }
            if let Some(code) = entry.over() {
                return refuse(
                    &shared,
                    StatusCode::CONFLICT,
                    code,
                    "The booking ended, and its screen with it.",
                    None,
                );
            }
            (entry.measurements.clone()).filter(|_| entry.status == "attached")
        };
        return screen::open(shared, measurements, hash, guest, options, request).await;
    }
    if action == "handover" && *request.method() == Method::POST {
        if let Some(refusal) = super::super::not_json(&shared, &request) {
            return refusal;
        }
        let Some(asked) = super::super::read_typed_json::<handover::Asked>(request, 1024).await
        else {
            return invalid();
        };
        if !shared.allows_device_agent(&hash) {
            return not_allowed(&shared, &hash);
        }
        return handover::give(&shared, &key, asked, handover::By::Owner);
    }
    if action == "handover/revoke" && *request.method() == Method::POST {
        return handover::revoke(&shared, &key);
    }
    let mut entries = shared
        .bookings
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(entry) = entries.get_mut(&key) else {
        drop(entries);
        if guest.is_none() && *request.method() == Method::GET && action.is_empty() {
            return after_expiry(&shared, &key, created);
        }
        return no_such_booking(&shared);
    };
    if let Some(refusal) = handover::lapsed(&shared, entry, guest.as_ref()) {
        return refusal;
    }
    match (request.method(), action) {
        (&Method::GET, "") => {
            if guest.is_none() {
                entry.seen();
            }
        }
        (&Method::POST, "cancel") => {
            entry.cancel(&shared);
        }
        (&Method::GET, "attach") => {
            let Some(accept) = websocket_accept(request.headers()) else {
                return invalid();
            };
            let expected = entry
                .names()
                .map(|(session, revision)| format!("sessionId={session}&revision={revision}"));
            let refused = |code| {
                refuse(
                    &shared,
                    StatusCode::CONFLICT,
                    code,
                    "Booking cannot be attached.",
                    None,
                )
            };
            // One without a device yet has nothing to compare with: `not_ready` below.
            if expected.is_some() && request.uri().query() != expected.as_deref() {
                return refused(Code::Changed);
            }
            if let Some(code) = entry.over() {
                return refused(code);
            }
            let Some(attach) = entry.attach.take() else {
                return refused(if entry.waits() {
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
            handover::attached(&shared, entry, guest);
            entry.note(&shared);
            return switching(accept);
        }
        _ => return invalid(),
    }
    let receipt = entry.receipt_for(&shared, guest.as_ref());
    json_response(&shared, StatusCode::OK, receipt)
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

/// What the operator's program is told about a request, kept with a booking that chooses among
/// devices until it has one: the program is asked again then.
struct Asking {
    /// The signed-in member, checked again if the admission program took time.
    owner: Option<String>,
    requirements: Value,
    metadata: Option<serde_json::Map<String, Value>>,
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
    owner: Option<String>,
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
    let asking = Arc::new(Asking {
        owner,
        requirements: selection.told(shared.limits().queue_wait),
        metadata,
    });
    // The turn goes with the work: the database may still be writing when the client has gone.
    let step = |decided: Decided, turn: Option<tokio::sync::OwnedMutexGuard<()>>| {
        let (hub, key, selection) = (shared.clone(), key.clone(), selection.clone());
        let asking = asking.clone();
        tokio::task::spawn_blocking(move || {
            let step = create(hub, key, created, selection, decided, asks, asking);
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
    let question = admitting::Question {
        request: &key.1,
        kind: admitting::Kind::Booking,
        run: selection.run_id.as_deref(),
        requirements: asking.requirements.clone(),
        candidates: &target.candidates(),
        device: selection.session_id.as_deref(),
        metadata: asking.metadata.as_ref(),
    };
    match admitting::decide(&shared, &key.0, &program, &question).await {
        Ok(priority) => decided.priority = Some(priority),
        Err(stop) => {
            if let admitting::Stop::Denied(sentence) = &stop {
                crate::operations::bookings::rejected(
                    &shared,
                    &key.0,
                    &key.1,
                    &selection.requested(&shared, &key),
                    "admission-denied",
                );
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

pub(super) fn no_such_booking(shared: &Shared) -> Response<Body> {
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

/// The page closes a run from one of its active bookings. The token and run
/// identify the group, even when another token has the same run ID.
pub(super) async fn page_close_run(
    shared: Arc<Shared>,
    booking: Key,
    run: String,
    created: i64,
) -> Response<Body> {
    let hub = shared.clone();
    tokio::task::spawn_blocking(move || {
        let matches = hub
            .bookings
            .live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&booking)
            .is_some_and(|entry| !entry.finished && entry.selection.run_id.as_ref() == Some(&run));
        if !matches {
            return no_such_booking(&hub);
        }
        close_run(hub, (booking.0, run), created)
    })
    .await
    .unwrap_or_else(|_| unavailable(&shared))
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
    let limits = shared.limits();
    let usable = run_may_be_used(&limits, created, at);
    let recorded = (created != CI_RUN_STAMP && created < at - crate::settings::LEASE_MAX.1 as i64)
        || mark_closed(&db, &marker, &owner, at, limits.booking_records_max)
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
            entry.cancel(&shared);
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

/// Writes down that a run is closed, and says whether it now is. There is no room beside 512
/// records of the same account in the last hour, or `most` of everyone's.
fn mark_closed(db: &rusqlite::Connection, marker: &str, owner: &str, at: i64, most: usize) -> bool {
    db.execute(
        "INSERT OR IGNORE INTO booking_requests(request_hash,selection_hash,created)
         SELECT ?1,?2,?3 WHERE
         (SELECT COUNT(*) FROM booking_requests WHERE selection_hash=?2 AND created>=?4)<512
         AND (SELECT COUNT(*) FROM booking_requests WHERE created>=?4)<?5",
        rusqlite::params![marker, owner, at, at - 3600, most as i64],
    )
    .is_ok()
        && matches!(closed(db, marker), Ok(true))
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
    asking: Arc<Asking>,
) -> Step {
    match checked(&shared, &key, created, selection, decided, asks, asking) {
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
    asking: Arc<Asking>,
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
    let request = selection.requested(shared, key);
    let rejected =
        |code| crate::operations::bookings::rejected(shared, hash, &key.1, &request, code);
    let Some(principal) = shared.device_principal(hash) else {
        rejected("not-allowed");
        return Err(Box::new(not_allowed(shared, hash)));
    };
    if asking
        .owner
        .as_ref()
        .is_some_and(|owner| *owner != principal)
    {
        return Err(Box::new(no_such_booking(shared)));
    }
    let from_page = asking.owner.is_some();
    let target = match selection.named() {
        Some((session, revision)) => {
            let here = visible(shared, hash, false)
                .unwrap_or_default()
                .into_iter()
                .find(|t| t.summary["sessionId"] == session && t.revision == revision);
            // The same device as listed earlier, while its Mac or its platform is away.
            match here {
                Some(target) => Some(Wanted::Here(target)),
                None => shared
                    .away_device(hash, session, Some(revision))
                    .map(|device| Wanted::Away(Box::new(device))),
            }
        }
        None => Some(Wanted::Any(Box::new(choosing::Choice::new(
            shared, hash, &selection, asking,
        )))),
    };
    let facts = target.as_ref().map(|wanted| {
        let summary;
        let device = match wanted {
            Wanted::Here(t) => (t.host.as_str(), t.device.as_str(), &t.summary),
            Wanted::Away(device) => {
                summary = json!({"model": device.row.model, "platform": device.row.platform});
                (device.host.as_str(), device.row.id.as_str(), &summary)
            }
            Wanted::Any(_) => ("", "", &Value::Null),
        };
        let mut facts = selection.facts(shared, key, device);
        facts.request = Some(request.clone());
        facts
    });
    // Reads the registry, which must not wait for the locks below.
    let missing = match &target {
        Some(Wanted::Any(choice)) if !choice.offered() => selection.missing_kind(shared, hash),
        _ => None,
    };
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
    forget_finished(
        &mut entries,
        at,
        limits.booking_records as i64,
        limits.booking_records_max,
    );
    if let Some(entry) = entries.get_mut(key) {
        if entry.selection != selection {
            rejected("changed");
            return Err(Box::new(changed(shared)));
        }
        entry.seen();
        return booked(entry.receipt_for(shared, None));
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
    let (Some(mut target), Some(facts)) = (target, facts) else {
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
    if let Some(id) = selection.preload_build_id {
        let result = match &target {
            Wanted::Here(target) => {
                stored_file_in(&db, id).and_then(|build| preload_fits(&build, &target.summary))
            }
            _ => Err("Choose a connected device for preloadBuildId."),
        };
        if let Err(reason) = result {
            rejected("requirements");
            return refused(StatusCode::CONFLICT, Code::Requirements, reason);
        }
    }
    if let Wanted::Any(choice) = &target
        && choice.over()
    {
        rejected("no-such-device");
        return refused(
            StatusCode::NOT_FOUND,
            Code::StaleRevision,
            "No such device revision.",
        );
    }
    // Whether the booking now waits or ends, a pool may learn what nobody offers.
    if let Some(missing) = &missing {
        shared.asked_in_vain(missing, &request_hash(key));
    }
    let follows = (selection.follows.clone()).map(|earlier| (hash.clone(), earlier));
    // Right after a start the Macs are still coming back, and nothing is known of what they have.
    let returning = follows.is_some() && !shared.bookings.turns.settled();
    if let Wanted::Any(choice) = &mut target {
        if returning {
            choice.settles(shared.bookings.turns.settles());
        } else if let Some(switch) = choice.switched_off() {
            rejected("installs-off");
            let sentence = format!(
                "No Mac your token may use has that system, and none may install it for this \
                 booking. {}",
                switch.sentence()
            );
            return refused(StatusCode::CONFLICT, Code::InstallsOff, &sentence);
        } else if choice.loads() && selection.wait() == 0 {
            rejected("system-not-installed");
            return refused(
                StatusCode::CONFLICT,
                Code::SystemNotInstalled,
                "No Mac your token may use has that system. One can install it, which takes a \
                 while: book with a wait.",
            );
        } else if let Some((code, sentence)) = choice.unfound(shared, hash) {
            rejected(match code {
                Code::UnknownModel => "unknown-model",
                Code::AmbiguousModel => "ambiguous-model",
                _ => "system-not-installed",
            });
            return refused(StatusCode::CONFLICT, code, &sentence);
        }
    }
    if selection.wait() == 0
        && let Some(code) = target.away()
    {
        let (word, sentence) = match (code == Code::HostOffline, &target) {
            (true, Wanted::Any(_)) => (
                "host-offline",
                "No connected Mac has what the booking asks for, and a Mac is not connected. Nothing was reserved.",
            ),
            (true, _) => (
                "host-offline",
                "The device's Mac is not connected. Nothing was reserved.",
            ),
            (false, Wanted::Any(_)) => (
                "platform-unavailable",
                "No Mac has what the booking asks for, and one cannot run its platform now. Nothing was reserved.",
            ),
            (false, _) => (
                "platform-unavailable",
                "The device's Mac cannot run this platform now. Nothing was reserved.",
            ),
        };
        rejected(word);
        return Err(Box::new(refuse(
            shared,
            StatusCode::SERVICE_UNAVAILABLE,
            code,
            sentence,
            Some(RETRY_SECONDS),
        )));
    }
    // A device that is away is judged when it is back, by what its Mac says then.
    let unmet = match &target {
        Wanted::Here(target) => selection.unmet_by(&target.summary),
        Wanted::Away(_) => None,
        Wanted::Any(_) if returning => None,
        Wanted::Any(choice) => choice.unmet(),
    };
    if let Some(code) = unmet {
        let sentence = match (code == Code::Unreported, &target) {
            (true, _) => REQUIREMENTS_UNREPORTED,
            (false, Wanted::Any(_)) => NOTHING_FITS,
            (false, _) => REQUIREMENTS_UNMET,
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
                run: facts.run.clone(),
                booking: true,
                flow: false,
                agent: None,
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
    let turn = shared.bookings.turns.assign(follows.as_ref(), turns::now());
    if selection.until_my_turn {
        // Without it a restart costs the booking its place, and nothing else.
        let _ = turns::keep(&db, key, turn, follows.as_ref());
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
            Wanted::Here(target) => selection.cap(target.lease_limit),
            Wanted::Away(_) | Wanted::Any(_) => {
                selection.max_lease_seconds.unwrap_or(selection.lease())
            }
        },
    );
    entry.browser = from_page && !selection.keeps_nothing();
    if let Wanted::Any(choice) = &target {
        entry.none = choice.none();
        // Claiming a saved turn lets later bookings compete immediately. They must see
        // this waiter's slots even if its task has not yet run.
        if selection.until_my_turn && selection.creates() {
            choice.note_openings(&mut entry);
        }
    }
    entry.away = matches!(target, Wanted::Away(_));
    entry.priority = decided.priority.unwrap_or(0);
    entry.turn = turn;
    entry.facts = Some(facts.clone());
    entry.note(shared);
    let receipt = entry.receipt_for(shared, None);
    entries.insert(key.clone(), entry);
    drop(entries);
    crate::operations::bookings::requested(shared, &facts);
    let (hub, key) = (shared.clone(), key.clone());
    let unkept = selection.keeps_nothing();
    let stands_in_line = selection.until_my_turn;
    tokio::spawn(async move {
        let (end, code) = tokio::select! {
            biased;
            _ = stop.cancelled() => ("cancelled", Code::Cancelled),
            _ = hub.shutdown.cancelled() => ("ended", Code::HoldEnded),
            _ = revoked(&hub,&key.0) => ("revoked", Code::TokenRevoked),
            _ = turns::gone(&hub.bookings, &key) => ("expired", Code::ClientGone),
            result = fulfil(&hub,&key,&principal,selection,target,&holding) => result,
        };
        // The device is free again: whoever sees the booking end may book the next one.
        drop(holding);
        // Measure until the original relay ends, before waiting on the
        // ledger lock. Cancellation and transport loss still consumed time.
        let ended = Instant::now();
        let mut opened = None;
        let mut cleanup = None;
        let mut deletion = None;
        let mut used = false;
        let mut facts = facts;
        if let Some(entry) = (hub.bookings.live.lock())
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&key)
        {
            // A Mac that answered that it does not give the device holds nothing.
            let granted = (entry.measurements.as_deref())
                .and_then(|sample| sample.grant.get())
                .is_none_or(|grant| grant.0 == "ready");
            if granted && let Some(&connection) = entry.release.connection.get() {
                used = true;
                deletion = entry.deletion.take();
                // The release of a device that must be gone is its deletion.
                let done = deletion.is_none()
                    && entry
                        .release
                        .confirmed
                        .load(std::sync::atomic::Ordering::Acquire);
                entry.released = Some((if done { "done" } else { "pending" }, now()));
                let sample = entry.measurements.as_deref();
                cleanup = Some(if done {
                    Cleanup::Confirmed(sample.and_then(|m| m.cleanup_ms.get().copied()))
                } else {
                    let generation = uuid::Uuid::new_v4();
                    let start = sample
                        .filter(|m| m.grant.get().is_some_and(|g| g.0 == "ready"))
                        .map(|m| m.release_started.get().copied().unwrap_or(ended));
                    opened = Some((connection, entry.release.clone(), generation, start));
                    Cleanup::Pending(generation)
                });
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
            entry.places.clear();
            entry.openings.clear();
            entry.line = None;
            if let Some(preparing) = &mut entry.preparing {
                preparing.over();
            }
            handover::end(&hub, entry);
            // A booking that chose among devices learned which one after it was made.
            if let Some(known) = &entry.facts {
                facts = known.clone();
            }
            // Under the lock, so that a finished booking has always been recorded.
            let mut ending = entry.ending(end);
            ending.cleanup = cleanup;
            crate::operations::bookings::ended(&hub, &facts, ending);
            entry.note(&hub);
        }
        // One that waits when the hub stops keeps its turn for the next start.
        if stands_in_line && !(code == Code::HoldEnded && hub.shutdown.is_cancelled()) {
            turns::over(&hub, &key);
        }
        if unkept {
            let (hub, hold) = (hub.clone(), request_hash(&key));
            let _ = tokio::task::spawn_blocking(move || {
                crate::unkept::ended(&hub.history.database(), &hold, used, now())
            })
            .await;
        }
        if let Some((connection, release, generation, start)) = opened {
            let gone = deletion.is_some();
            let hold = release.hold.get().cloned();
            let ended = async {
                match deletion {
                    Some(deletion) => worker_cleanup(deleted(deletion).await, &release, start),
                    None => {
                        match released(&hub, (&facts.host, &facts.device), connection, hold).await {
                            "done" => Cleanup::Observed,
                            _ => Cleanup::Unconfirmed,
                        }
                    }
                }
            };
            let result = tokio::select! {
                state = ended => state,
                _ = hub.shutdown.cancelled() => Cleanup::Unconfirmed,
            };
            let state = match result {
                Cleanup::Observed | Cleanup::Confirmed(_) => "done",
                _ => "unconfirmed",
            };
            // The original grant may already have been written. Complete only that
            // row, even if a new booking now has the same device or request key.
            if let Some(request) = &facts.request {
                hub.operations.cleanup(request, generation, result);
            }
            let mut entries = hub.bookings.live.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = entries.get_mut(&key)
                && Arc::ptr_eq(&entry.release, &release)
            {
                entry.released = Some((state, now()));
                if gone {
                    entry.deleted = Some(if state == "done" {
                        "yes"
                    } else {
                        "unconfirmed"
                    });
                }
                entry.note(&hub);
            }
        }
    });
    booked(receipt)
}

/// A device ID alone cannot distinguish two lifetimes of a disposable worker.
fn worker_cleanup(evidence: ReleaseEvidence, release: &Release, start: Option<Instant>) -> Cleanup {
    match evidence {
        ReleaseEvidence::Deleted {
            connection,
            generation,
            received,
        } if release.connection.get() == Some(&connection)
            && release
                .worker
                .get()
                .is_some_and(|w| w.generation == generation.to_string()) =>
        {
            match start {
                Some(start) if received >= start => {
                    Cleanup::Confirmed(Some(received.duration_since(start).as_millis() as u64))
                }
                _ => Cleanup::Observed,
            }
        }
        ReleaseEvidence::Observed if release.worker.get().is_none() => Cleanup::Observed,
        _ => Cleanup::Unconfirmed,
    }
}

async fn deleted(mut deletion: watch::Receiver<Option<ReleaseEvidence>>) -> ReleaseEvidence {
    let word = tokio::time::timeout(DELETION_WATCH, deletion.wait_for(Option::is_some)).await;
    match word {
        Ok(Ok(word)) => word.unwrap_or(ReleaseEvidence::Unconfirmed),
        _ => ReleaseEvidence::Unconfirmed,
    }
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

/// The device a booking asks for: listed now, or away, or any of several.
enum Wanted {
    Here(Target),
    Away(Box<AwayDevice>),
    Any(Box<choosing::Choice>),
}

impl Wanted {
    /// Whether its Mac also serves people while `agents-only-macs` is on.
    fn excluded(&self) -> bool {
        match self {
            Self::Here(target) => target.excluded,
            Self::Away(device) => device.code == Code::MacNotForAgents,
            Self::Any(choice) => choice.none() == Some(Code::MacNotForAgents),
        }
    }

    /// Why the booking can only wait for a Mac or a platform to come back, if so.
    fn away(&self) -> Option<Code> {
        match self {
            Self::Here(_) => None,
            Self::Away(device) => Some(device.code),
            Self::Any(choice) => choice.away(),
        }
    }

    fn name(&self) -> Option<String> {
        match self {
            Self::Here(target) => target.summary["name"].as_str().map(str::to_owned),
            Self::Away(device) => Some(device.row.name.clone()),
            Self::Any(_) => None,
        }
    }

    /// The devices as the operator's program is told about them.
    fn candidates(&self) -> Vec<admitting::Candidate<'_>> {
        match self {
            Self::Here(target) => vec![target.into()],
            Self::Away(device) => vec![admitting::Candidate {
                host: &device.host,
                device: &device.row.id,
                summary: std::borrow::Cow::Owned(json!({
                    "sessionId": secrets::hash(&format!(
                        "fleet-device:{}/{}", device.host, device.row.id
                    )),
                    "host": device.label,
                    "platform": device.row.platform, "model": device.row.model,
                })),
            }],
            Self::Any(choice) => choice.candidates(),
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
        Wanted::Any(mut choice) => {
            // The lease borrows the names, so they stay until the hold is over.
            let names = choosing::Names::default();
            let mut refusals = 0;
            let mut refused: Option<preparing::NoRoom> = None;
            let (target, lease) = loop {
                let got = choice
                    .wait(shared, &names, key, principal, &selection, deadline)
                    .await;
                let slot = match got {
                    Ok(choosing::Got::Device(target, lease)) => break (target, lease),
                    Ok(choosing::Got::Slot(slot)) => slot,
                    // One that does not wait has now asked every Mac.
                    Err(end) => {
                        return match refused.filter(|_| selection.wait() == 0) {
                            Some(refused) => refused.give_up(shared, key),
                            None => end,
                        };
                    }
                };
                let Some(wanted) = choice.wanted() else {
                    return ("unavailable", Code::Requirements);
                };
                match preparing::prepare(shared, &names, key, &selection, slot, wanted).await {
                    Ok(made) => break made,
                    Err(preparing::Unmade::End(end)) => return end,
                    Err(preparing::Unmade::NoRoom(reason)) => {
                        refusals += 1;
                        if refusals >= room::MOST {
                            return reason.give_up(shared, key);
                        }
                        refused = Some(reason);
                    }
                }
            };
            return hold(shared, key, selection, &target, lease, holding, None).await;
        }
    };
    let lease = match reserve(shared, key, principal, &selection, &target, deadline).await {
        Ok(lease) => lease,
        Err(end) => return end,
    };
    // The device's tags may have changed since it was listed, and while the booking waited its
    // Mac's mode as well, both without a new revision. The Mac knows nothing of this yet.
    let unmet = |summary: &Value| selection.unmet_by(summary);
    if let Some(code) = retagged::check(shared, &key.0, false, &target, unmet) {
        return ("unavailable", code);
    }
    let preload = if let Some(id) = selection.preload_build_id {
        match stored_file(shared, id).await {
            Ok(build) => Some(build),
            Err(_) => return ("unavailable", Code::Requirements),
        }
    } else {
        None
    };
    // While waiting, the device or the pool's port list can change without a new revision.
    // Describe the actual grant, including the route the booking may use.
    let current;
    let granted = if selection.wait() > 0
        || !selection.filters.is_empty()
        || preload.is_some()
        || target.rules != shared.pool_rules()
    {
        current = match still(shared, &key.0, &selection, &target) {
            Ok(row) => row,
            Err(code) => return ("unavailable", code),
        };
        &current
    } else {
        &target
    };
    hold(
        shared,
        key,
        selection,
        granted,
        lease,
        holding,
        preload.as_ref(),
    )
    .await
}

/// Whether `target` is still what the booking asks for at grant.
fn still(
    shared: &Shared,
    hash: &str,
    selection: &Selection,
    target: &Target,
) -> Result<Target, Code> {
    let row = visible(shared, hash, false)
        .unwrap_or_default()
        .into_iter()
        .find(|row| row.identity() == target.identity())
        .ok_or_else(|| shared.gone(&target.host))?;
    if row.excluded {
        return Err(Code::MacNotForAgents);
    }
    selection.unmet_by(&row.summary).map_or(Ok(row), Err)
}

/// Checking a returning device's identity and reading its listing take separate locks.
/// A different revision in either order means we must look again on the next poll.
/// Don't list the fleet for a single device while its Mac is still away.
fn returning_target(
    shared: &Shared,
    away: &AwayDevice,
    listed: impl FnOnce() -> Option<Target>,
) -> Result<Option<Target>, Code> {
    match shared.returned(away) {
        Return::NotYet => Ok(None),
        Return::Changed => Err(Code::StaleRevision),
        Return::Back(revision) => Ok(listed().filter(|row| {
            row.identity() == (away.host.as_str(), away.row.id.as_str(), revision.as_str())
        })),
    }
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
        let listed = || {
            visible(shared, &key.0, false)?
                .into_iter()
                .find(|target| Some(target.session()) == selection.session_id.as_deref())
        };
        if let Some(target) =
            returning_target(shared, &device, listed).map_err(|code| ("unavailable", code))?
        {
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
                entry.cap = selection.cap(target.lease_limit);
            }
            return Ok(target);
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(("expired", Code::QueueExpired));
        }
        tokio::time::sleep_until(deadline.min(now + Duration::from_secs(1))).await;
    }
}

/// Gives the booking a new end, `seconds` from when its client attached. The hub's ceiling is for
/// new bookings: one that exists is held to its own cap, which the receipt promised, so lowering
/// `lease-max` never ends one that runs. A pool that allows less now keeps it from getting more
/// than that, and the end it has already stays.
pub(super) fn renew(
    shared: &Shared,
    key: &Key,
    seconds: u64,
    guest: Option<&Guest>,
) -> Response<Body> {
    let refused = |code| {
        refuse(
            shared,
            StatusCode::CONFLICT,
            code,
            "Booking cannot be renewed.",
            None,
        )
    };
    let place = {
        let entries = (shared.bookings.live)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match entries.get(key) {
            Some(entry) => entry.host.clone(),
            None => return no_such_booking(shared),
        }
    };
    // Asked before the bookings are locked again: it looks at the Macs.
    let pool = shared.pool_limit(&place).map(|limit| limit.as_secs());
    let mut entries = (shared.bookings.live)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(entry) = entries.get_mut(key) else {
        return no_such_booking(shared);
    };
    if let Some(refusal) = handover::lapsed(shared, entry, guest) {
        return refusal;
    }
    let most = pool.map_or(entry.cap, |pool| pool.min(entry.cap));
    let refusal = match (entry.over(), &entry.lifetime) {
        (Some(code), _) => Some(code),
        (None, Some(_)) if seconds > most => Some(Code::LeaseTooLong),
        (None, Some(lifetime)) if entry.status == "attached" => match lifetime.renew(seconds) {
            true => None,
            false if lifetime.over() => Some(Code::HoldEnded),
            false => Some(Code::InvalidLength),
        },
        _ => Some(Code::NotReady),
    };
    if let Some(code) = refusal {
        return refused(code);
    }
    if let Some(facts) = &entry.facts {
        crate::operations::bookings::renewed(shared, facts, seconds);
    }
    entry.note(shared);
    let receipt = entry.receipt_for(shared, guest);
    json_response(shared, StatusCode::OK, receipt)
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

/// Why a claim of `target` did not succeed, as the end of its booking.
fn unclaimed(shared: &Shared, target: &Target, principal: &str, reason: CircuitError) -> End {
    let (host, device, revision) = target.identity();
    match reason {
        CircuitError::QueueExpired => ("expired", Code::QueueExpired),
        CircuitError::Overloaded => ("busy", Code::HostPressure),
        CircuitError::Limit(limit) => ("busy", limit.code()),
        CircuitError::AccountFull => ("busy", Code::AccountFull),
        CircuitError::QueueFull => ("busy", Code::QueueFull),
        CircuitError::AccountQueueFull => ("busy", Code::AccountQueueFull),
        CircuitError::Busy => {
            // Looked up after the refusal; when it passed in between, the plain reason stays.
            let reason = shared
                .blockers(host, device, revision, Some(principal), None)
                .into_iter()
                .find(|code| code.retryable() && *code != Code::LoadUnknown);
            ("busy", reason.unwrap_or(Code::DeviceBusy))
        }
        _ => ("unavailable", shared.gone(host)),
    }
}

/// Takes the one device the booking names, or waits for it.
async fn reserve<'a>(
    shared: &'a Arc<Shared>,
    key: &Key,
    principal: &str,
    selection: &Selection,
    target: &'a Target,
    deadline: Instant,
) -> Result<crate::fleet::AgentLease<'a>, End> {
    let (host, device, revision) = target.identity();
    let hash = &key.0;
    let result = if selection.wait() == 0 {
        shared.reserve_agent_for(host, device, revision, Some(principal))
    } else {
        let (ticket, priority, turn) = {
            let entries = shared
                .bookings
                .live
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let entry = entries.get(key).unwrap();
            (entry.ticket.clone(), entry.priority, entry.turn)
        };
        let wait = shared.wait_with_ticket(
            host,
            device,
            revision,
            principal,
            deadline,
            ticket.clone(),
            turns::rank(priority, turn),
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
                noted(shared, key);
                tokio::select! {
                    biased;
                    result = &mut wait => result,
                    code = retagged::no_longer(shared, hash, false, target, unmet) => {
                        return Err(("unavailable", code));
                    }
                }
            }
        }
    };
    result.map_err(|reason| unclaimed(shared, target, principal, reason))
}

/// Writes down for the listeners what changed about the booking.
fn noted(shared: &Shared, key: &Key) {
    let mut entries = (shared.bookings.live)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = entries.get_mut(key) {
        entry.note(shared);
    }
}

/// The booking has its device: waits for its client, and keeps the device until the hold ends.
async fn hold(
    shared: &Arc<Shared>,
    key: &Key,
    selection: Selection,
    target: &Target,
    mut lease: crate::fleet::AgentLease<'_>,
    holding: &crate::fleet::holders::Holding,
    preload: Option<&LibraryFile>,
) -> End {
    let host = target.host.as_str();
    let hash = &key.0;
    let mut facts = selection.facts(shared, key, (host, &target.device, &target.summary));
    let (cap, baseline_id) = match selection.grant(hash, target, &lease, holding, preload) {
        Ok(grant) => grant,
        Err(Code::HostPressure) => return ("busy", Code::HostPressure),
        Err(code) => return ("unavailable", code),
    };
    let device = about(&target.summary, &lease);
    let (sender, receiver) = oneshot::channel();
    let deadline = Instant::now() + Duration::from_secs(15);
    {
        let mut entries = shared
            .bookings
            .live
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let entry = entries.get_mut(key).unwrap();
        // The time in which the device was made is not one it was waited for in line.
        entry.queue_ms = Some(match &entry.preparing {
            Some(preparing) => preparing.waited_ms,
            None => entry.started.elapsed().as_millis() as u64,
        });
        entry.status = "reserved";
        entry.observer.take();
        entry.attach_by = Some(now() + 15);
        entry.attach = Some(sender);
        entry.about = Some(device);
        entry.baseline_id = baseline_id;
        entry.browser &= browser::offered(shared, target);
        if entry.choosing {
            entry.choosing = false;
            entry.places.clear();
            entry.openings.clear();
            entry.line = None;
            entry.chosen = Some((target.session().to_owned(), target.revision.clone()));
            entry.host = target.host.clone();
            entry.device = target.device.clone();
            entry.revision = target.revision.clone();
            // Keep the requested pool as it was at admission, even if its Macs changed.
            facts.request = entry.facts.as_mut().and_then(|f| f.request.take());
            entry.facts = Some(facts);
        }
        entry.cap = cap;
        entry.note(shared);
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
    if selection.until_my_turn {
        turns::over(shared, key);
    }
    let attach = async {
        let mut request = receiver.await.ok()?;
        let permit = request.extensions().get::<ConnectionPermit>().cloned();
        let knows_limits = super::knows_limits(request.headers());
        let page = request.extensions_mut().remove::<browser::Page>();
        let upgraded = hyper::upgrade::on(&mut request).await.ok()?;
        let socket = WebSocketStream::from_raw_socket(
            TokioIo::new(upgraded),
            Role::Server,
            Some(if page.is_some() {
                tether_hub_link::lease::screen::socket_config()
            } else {
                websocket_config()
            }),
        )
        .await;
        Some((permit, knows_limits, socket, page))
    };
    let (_permit, knows_limits, mut client, page) = tokio::select! {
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
    let initial = selection.lease().min(cap);
    let (sender, expires) = watch::channel(attach_start + Duration::from_secs(initial));
    let lifetime = Lifetime {
        attached: attach_start,
        unix_start: now(),
        expires: sender,
    };
    if selection.keeps_nothing() {
        // Written down before the device is opened, so that no request about it is taken from
        // its first moment on.
        let (hub, hold) = (shared.clone(), request_hash(key));
        let session = target.session().to_owned();
        let owner = shared.device_owner(hash).unwrap_or_default();
        let written = tokio::task::spawn_blocking(move || {
            crate::unkept::began(&hub.history.database(), &hold, &session, &owner, now())
        })
        .await;
        if !matches!(written, Ok(Ok(()))) {
            return ("unavailable", Code::HubUnavailable);
        }
        let deletion =
            shared
                .operations
                .reports
                .deletion(host, &target.device, lease.deletion_scope());
        if let Some(entry) = (shared.bookings.live.lock())
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(key)
        {
            entry.deletion = Some(deletion);
        }
        lease.keep_nothing = true;
    }
    lease.expires_at = Some(attach_start + Duration::from_secs(cap));
    lease.booking_deadline = Some(expires.clone());
    lease.release = (shared.bookings.live)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(key)
        .map(|entry| entry.release.clone());
    let attached = async {
        let circuit = tokio::select! {
            biased;
            () = browser::left(&mut client) => return ("ended", Code::HoldEnded),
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
                replies: Replies::default(),
                release_started: OnceLock::new(),
                cleanup_ms: OnceLock::new(),
                boot_reply: OnceLock::new(),
                boot_done: OnceLock::new(),
                first_frame: OnceLock::new(),
                tier: Mutex::default(),
                guest: entry.handover.as_ref().and_then(handover::Handover::guest),
                screen: Default::default(),
                key: key.clone(),
            });
            entry.measurements = Some(measurements.clone());
            entry.lifetime = Some(lifetime);
            entry.status = "attached";
            entry.attach_ms = Some(attach_start.elapsed().as_millis() as u64);
            entry.note(shared);
        }
        let host = Circuit::new(circuit.socket);
        if let Some(page) = page {
            browser::show(shared, page, &measurements, &lease, client, host).await;
        } else {
            let _ = relay(
                shared,
                hash,
                target,
                RelayMode::Booking(&measurements, knows_limits),
                &lease,
                Circuit::new(client),
                host,
            )
            .await;
        }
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

    #[tokio::test]
    async fn returning_pin_cannot_adopt_a_replacement_after_the_identity_check() {
        use crate::fleet::lab_tests::{connect_with_id, lab_features, lab_hub, row};

        let hub = lab_hub(None);
        let shared = &hub.shared;
        let current = || visible(shared, &hub.hash, false).unwrap().pop().unwrap();
        let mut device = row("sim", "simulator", None);
        let (_first, connection) = connect_with_id(&hub, lab_features(), vec![device.clone()]);
        let pin = current();
        shared.disconnect_host(&hub.mac, connection);
        let away = shared
            .away_device(&hub.hash, pin.session(), Some(&pin.revision))
            .unwrap();
        let (_second, connection) = connect_with_id(&hub, lab_features(), vec![device.clone()]);
        let returned = returning_target(shared, &away, || Some(current()))
            .unwrap()
            .unwrap();
        assert_eq!(returned.session(), pin.session());
        assert_ne!(returned.revision, pin.revision);

        let mixed = returning_target(shared, &away, || {
            device.model = Some("iPhone 18 Pro".into());
            shared.set_devices(&hub.mac, connection, vec![device]);
            let other = current();
            assert_eq!(other.session(), pin.session());
            assert_ne!(other.revision, returned.revision);
            Some(other)
        })
        .unwrap();
        assert!(mixed.is_none());
        // On the next poll the replacement itself is seen, so the wait ends.
        let selection = asked(json!({"sessionId":pin.session(),"revision":pin.revision}));
        let key = (hub.hash.clone(), "request".into());
        assert!(matches!(
            back(shared, &key, "requester", &selection, away, Instant::now()).await,
            Err(("unavailable", Code::StaleRevision))
        ));
    }

    #[tokio::test]
    async fn the_reserved_metro_route_stays_with_its_grant_across_pool_changes() {
        use crate::fleet::lab_tests::{connect, lab_features, lab_hub, row};

        let hub = lab_hub(Some(
            &|mac, token| json!([{"mac":mac,"mode":"agents_only","tokens":[token],"limits":{"ports":[3000]}}]),
        ));
        let mut features = lab_features();
        features.lease_ports = true;
        features.lease_port_list = true;
        features.lease_metro = true;
        let mut mac = connect(&hub, features, vec![row("SIM", "simulator", None)]);
        let path = hub._folder.path().join("device-pools.json");
        let mut pool: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        for (next_port, reserved) in [(8081, false), (3000, true)] {
            let original = visible(&hub.shared, hub.hash.as_str(), false)
                .unwrap()
                .remove(0);
            let pin = asked(json!({"sessionId":original.session(),"revision":original.revision}));
            let lease = hub
                .shared
                .reserve_agent(&original.host, &original.device, &original.revision)
                .unwrap();
            let route = &original.summary["metro"];
            assert_eq!(route["mechanism"] == "reverse", reserved);
            assert_eq!(&about(&original.summary, &lease)["metro"], route);

            // The pool changes after reserve, while a build is checked, before the receipt.
            pool[0]["limits"]["ports"] = json!([next_port]);
            let new = path.with_extension("new");
            std::fs::write(&new, pool.to_string()).unwrap();
            std::fs::rename(new, &path).unwrap();
            hub.shared.follow_pools();
            let current = still(&hub.shared, &hub.hash, &pin, &original).unwrap();
            assert_ne!(current.summary["metro"]["mechanism"], route["mechanism"]);
            assert_eq!(&about(&current.summary, &lease)["metro"], route);
            assert!(lease.channel_target().is_none());

            // Only dispatch makes a channel possible. It retains the same pool as the receipt.
            let mut open = Box::pin(lease.open());
            tokio::select! {
                _ = &mut open => panic!("the synthetic Mac has not answered"),
                message = mac.recv() => {
                    assert!(matches!(message, Some(tether_hub_link::HubMessage::OpenAgentCircuit { .. })));
                }
            }
            let target = lease.channel_target().unwrap();
            let (allow, metro) = hub.shared.lease_permissions(&target, false);
            assert!(allow.contains(&Feature::Ports));
            assert_eq!(metro, reserved);
            assert!(!lease.reserved_metro());
        }
    }

    #[tokio::test]
    async fn booking_grant_uses_one_pool_for_the_limit_and_channels_even_without_filters() {
        use crate::fleet::lab_tests::{connect, lab_features, lab_hub, row};

        let hub = lab_hub(Some(
            &|mac, token| json!([{"mac":mac,"mode":"agents_only","tokens":[token],"limits":{"ports":[3000]}}]),
        ));
        let shared = &hub.shared;
        let mut features = lab_features();
        features.lease_ports = true;
        features.lease_port_list = true;
        features.lease_metro = true;
        let mut mac = connect(&hub, features, vec![row("SIM", "simulator", None)]);
        let token = shared.device_token(&hub.hash).unwrap();
        let principal = shared.device_principal(&hub.hash).unwrap();
        let path = shared.state.path().join(crate::fleet::pools::FILE);
        let mut policy: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();

        for (port, seconds) in [(8081, 30), (3000, 40)] {
            let target = visible(shared, &hub.hash, false).unwrap().remove(0);
            let mut pin = asked(json!({"sessionId":target.session(),"revision":target.revision}));
            pin.check().unwrap();
            resolve(&mut pin, &shared.limits()).unwrap();
            let lease = shared
                .reserve_agent_for(
                    &target.host,
                    &target.device,
                    &target.revision,
                    Some(&principal),
                )
                .unwrap();
            let holding = shared
                .holders
                .claim(
                    crate::fleet::holders::NewClaim {
                        token: token.clone(),
                        principal: principal.clone(),
                        id: "booking".into(),
                        device: None,
                        run: None,
                        booking: true,
                        flow: false,
                        agent: None,
                    },
                    None,
                )
                .unwrap();
            assert_eq!(lease.reserved_metro(), port != 8081);
            policy[0]["limits"]["ports"] = json!([port]);
            policy[0]["max_lease_seconds"] = json!(seconds);
            let new = path.with_extension("new");
            std::fs::write(&new, policy.to_string()).unwrap();
            std::fs::rename(new, &path).unwrap();
            shared.follow_pools();
            assert_eq!(
                pin.grant(&hub.hash, &target, &lease, &holding, None),
                Ok((seconds, None))
            );
            assert_eq!(lease.reserved_metro(), port == 8081);
            assert_eq!(
                about(&target.summary, &lease)["metro"]["mechanism"] == "reverse",
                port == 8081
            );
            assert!(mac.try_recv().is_err());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn booking_grant_rechecks_pressure_after_reserving_before_marking_a_hold() {
        use crate::fleet::lab_tests::{connect_with_id, lab_features, lab_hub, row};
        use futures_util::FutureExt;
        use tether_hub_link::protocol::LoadReport;

        let hub = lab_hub(None);
        let shared = &hub.shared;
        let (mut mac, connection) =
            connect_with_id(&hub, lab_features(), vec![row("SIM", "simulator", None)]);
        let report = |memory_percent| {
            shared.set_load(
                &hub.mac,
                connection,
                LoadReport {
                    cpu_percent: 20.0,
                    memory_percent,
                    memory_total_bytes: 1024,
                    starting_device: false,
                },
            );
        };
        report(20.0);
        let target = visible(shared, &hub.hash, false).unwrap().remove(0);
        let mut pin = asked(json!({"sessionId":target.session(),"revision":target.revision}));
        pin.check().unwrap();
        resolve(&mut pin, &shared.limits()).unwrap();
        let token = shared.device_token(&hub.hash).unwrap();
        let principal = shared.device_principal(&hub.hash).unwrap();
        let key = (hub.hash.clone(), "booking".to_owned());
        let holding = shared
            .holders
            .claim(
                crate::fleet::holders::NewClaim {
                    token: token.clone(),
                    principal: principal.clone(),
                    id: key.1.clone(),
                    device: None,
                    run: None,
                    booking: true,
                    flow: false,
                    agent: None,
                },
                None,
            )
            .unwrap();
        let pending = Entry::new(
            pin.clone(),
            principal.clone(),
            now(),
            CancellationToken::new(),
            target.host.clone(),
            target.device.clone(),
            60,
        );
        shared
            .bookings
            .live
            .lock()
            .unwrap()
            .insert(key.clone(), pending);
        let reserve = || {
            shared
                .reserve_agent_for(
                    &target.host,
                    &target.device,
                    &target.revision,
                    Some(&principal),
                )
                .unwrap()
        };
        let lease = reserve();
        report(100.0);
        let refused = hold(shared, &key, pin.clone(), &target, lease, &holding, None);
        assert_eq!(refused.now_or_never(), Some(("busy", Code::HostPressure)));
        assert_eq!(shared.holders.holding(&token, &principal), (0, 0));
        assert_eq!(shared.bookings.live.lock().unwrap()[&key].status, "pending");

        // The refusal returned the slot. Once granted, new pressure leaves the reservation intact.
        report(20.0);
        let mut held = Box::pin(hold(shared, &key, pin, &target, reserve(), &holding, None));
        assert!(held.as_mut().now_or_never().is_none());
        report(100.0);
        assert!(held.as_mut().now_or_never().is_none());
        assert_eq!(shared.holders.holding(&token, &principal), (1, 1));
        assert_eq!(
            shared.bookings.live.lock().unwrap()[&key].status,
            "reserved"
        );
        assert!(mac.try_recv().is_err());
    }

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

    /// A request with the members of `value` and a length.
    fn asked(mut value: Value) -> Selection {
        value["leaseSeconds"] = json!(60);
        serde_json::from_value(value).unwrap()
    }

    #[tokio::test]
    async fn booking_grant_checks_the_current_location_with_or_without_a_profile() {
        use crate::fleet::lab_tests::{connect, lab_features, lab_hub, row};

        let hub = lab_hub(Some(
            &|mac, token| json!([{"mac":mac,"mode":"agents_only","tokens":[token],"device_location":"eu"}]),
        ));
        let shared = &hub.shared;
        let mut mac = connect(&hub, lab_features(), vec![row("sim-1", "simulator", None)]);
        let current = || visible(shared, &hub.hash, false).unwrap().pop().unwrap();
        let token = shared.device_token(&hub.hash).unwrap();
        let principal = shared.device_principal(&hub.hash).unwrap();
        let check = |target: &Target, require: &str, expected: Result<u64, Code>| {
            assert_eq!(current().identity(), target.identity());
            for request in [
                json!({"sessionId":target.session(),"revision":target.revision,"require":require}),
                json!({"match":{"require":require}}),
            ] {
                let mut selection = asked(request.clone());
                selection.check().unwrap();
                resolve(&mut selection, &shared.limits()).unwrap();
                let lease = shared
                    .reserve_agent_for(
                        &target.host,
                        &target.device,
                        &target.revision,
                        Some(&principal),
                    )
                    .unwrap();
                let holding = shared
                    .holders
                    .claim(
                        crate::fleet::holders::NewClaim {
                            token: token.clone(),
                            principal: principal.clone(),
                            id: "booking".into(),
                            device: None,
                            run: None,
                            booking: true,
                            flow: false,
                            agent: None,
                        },
                        None,
                    )
                    .unwrap();
                assert_eq!(
                    selection.grant(&hub.hash, target, &lease, &holding, None),
                    expected.map(|cap| (cap, None)),
                    "{request}"
                );
                let held = usize::from(expected.is_ok());
                assert_eq!(shared.holders.holding(&token, &principal), (held, held));
            }
        };

        let first = current();
        assert_eq!(first.summary["declared"], json!({"device_location":"eu"}));
        check(&first, "device_location=eu", Ok(60));

        let path = shared.state.path().join(crate::fleet::pools::FILE);
        let mut rules: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let apply = |rules: &Value| {
            let new = path.with_extension("new");
            std::fs::write(&new, rules.to_string()).unwrap();
            std::fs::rename(new, &path).unwrap();
            shared.follow_pools();
        };
        rules[0]["profiles"] = json!([{
            "session_id":first.session(),"model":first.summary["model"],
            "os_version":first.summary["osVersion"],"traits":"network=private"
        }]);
        apply(&rules);
        let target = current();
        assert_eq!(
            target.summary["declared"],
            json!({"device_location":"eu","network":"private"})
        );
        let require = "device_location=eu,network=private";
        check(&target, require, Ok(60));

        // The last list read is still the EU offer. Only the live pool changes.
        rules[0]["device_location"] = json!("us");
        apply(&rules);
        check(&target, require, Err(Code::Requirements));
        check(&current(), "device_location=us,network=private", Ok(60));
        rules[0].as_object_mut().unwrap().remove("device_location");
        apply(&rules);
        check(&target, require, Err(Code::Unreported));
        check(&current(), "network=private", Ok(60));
        assert!(mac.try_recv().is_err());
    }

    #[tokio::test]
    async fn booking_grant_requires_the_same_retention_promise() {
        verify_worker_grant(json!({"retention":"none"}), Code::Unreported);
    }

    #[tokio::test]
    async fn booking_grant_requires_a_booted_preload_target() {
        verify_worker_grant(json!({"preloadBuildId":1}), Code::Requirements);
    }

    #[tokio::test]
    async fn booking_grant_checks_the_saved_service_tier() {
        verify_worker_grant(json!({"serviceTier":{"name":"stock"}}), Code::Requirements);
    }

    #[tokio::test]
    async fn booking_grant_checks_the_current_worker_baseline() {
        verify_worker_grant(json!({"match":{"baseline":"empty"}}), Code::Requirements);
        verify_worker_grant(json!({"match":{"baseline":"empty@1"}}), Code::Requirements);
        verify_worker_grant(
            json!({"filters":{"baseline":"empty@1"}}),
            Code::Requirements,
        );
    }

    // These promises can disappear without a change of device revision. An unchanged
    // statement must grant the same request, so a broken fixture cannot pass on refusal.
    fn verify_worker_grant(terms: Value, refusal: Code) {
        use crate::fleet::lab_tests::{connect_with_id, lab_features, lab_hub, row};
        use tether_hub_link::baseline::report::{Report, Summary};

        let hub = lab_hub(Some(
            &|mac, token| json!([{"mac":mac,"mode":"single_use","tokens":[token]}]),
        ));
        let shared = &hub.shared;
        let mut features = lab_features();
        features.traits = true;
        features.lab_devices = false;
        features.single_use = true;
        features.baselines = true;
        features.events = true;
        features.keeps_nothing = true;
        let mut listed = row("sim-1", "simulator", None);
        listed.traits.retention = Some("discarded".into());
        let (mut mac, connection) = connect_with_id(&hub, features, vec![listed.clone()]);
        shared.set_baselines(
            &hub.mac,
            connection,
            Report {
                device: Some(Summary {
                    name: "empty".into(),
                    version: 1,
                    kind: "image".into(),
                    platform: "ios".into(),
                    digest: "a".repeat(64),
                    stale: None,
                }),
                ..Report::default()
            },
        );
        let current = || visible(shared, &hub.hash, false).unwrap().pop().unwrap();
        let target = current();
        assert_eq!(target.summary["baseline"]["name"], "empty");
        let mut request = terms;
        let baseline = (request["match"]["baseline"].is_string()
            || request["filters"]["baseline"].is_string())
        .then(|| "empty@1".to_owned());
        if request.get("match").is_none() {
            request["sessionId"] = json!(target.session());
            request["revision"] = json!(target.revision);
        }
        let mut selection = asked(request);
        selection.check().unwrap();
        resolve(&mut selection, &shared.limits()).unwrap();
        assert_eq!(selection.unmet_by(&target.summary), None);
        if let Some(criteria) = &selection.criteria {
            assert!(criteria.read().unwrap().matches(&target.summary));
        }
        let build = selection.preload_build_id.map(|_| LibraryFile {
            name: "test.zip".into(),
            bytes: 1,
            bundle: None,
            digest: None,
            abis: None,
            platform: Platform::Ios,
            for_devices: false,
            minimum_os: None,
        });
        let token = shared.device_token(&hub.hash).unwrap();
        let principal = shared.device_principal(&hub.hash).unwrap();
        let mut reserved = Entry::new(
            selection.clone(),
            principal.clone(),
            now(),
            CancellationToken::new(),
            target.host.clone(),
            target.device.clone(),
            60,
        );
        for changed in [false, true] {
            let lease = shared
                .reserve_agent_for(
                    &target.host,
                    &target.device,
                    &target.revision,
                    Some(&principal),
                )
                .unwrap();
            let holding = shared
                .holders
                .claim(
                    crate::fleet::holders::NewClaim {
                        token: token.clone(),
                        principal: principal.clone(),
                        id: "booking".into(),
                        device: None,
                        run: None,
                        booking: true,
                        flow: false,
                        agent: None,
                    },
                    None,
                )
                .unwrap();
            if changed {
                if selection.keeps_nothing() {
                    listed.traits.retention = None;
                } else if build.is_some() {
                    listed.state = "shutdown".into();
                } else if selection.service_tier.is_some() {
                    listed.service_tier = Some("lean".into());
                } else {
                    shared.set_baselines(&hub.mac, connection, Report::default());
                }
                shared.set_devices(&hub.mac, connection, vec![listed.clone()]);
                assert_eq!(current().identity(), target.identity());
            }
            if let Some(build) = &build {
                preload_fits(build, &target.summary).unwrap();
            }
            let grant = selection.grant(&hub.hash, &target, &lease, &holding, build.as_ref());
            if changed {
                assert_eq!(grant, Err(refusal));
                // The earlier grant keeps its original evidence even if a worker's
                // new report would prevent another grant at the same revision.
                let receipt = reserved.receipt_for(shared, None);
                assert_eq!(
                    receipt["device"]["baselineId"].as_str(),
                    baseline.as_deref()
                );
                assert!(
                    reserved.receipt(shared)["device"]
                        .get("baselineId")
                        .is_none()
                );
            } else {
                assert_eq!(grant, Ok((60, baseline.clone())));
                reserved.status = "reserved";
                reserved.about = Some(about(&target.summary, &lease));
                reserved.baseline_id = grant.unwrap().1;
            }
            assert_eq!(
                shared.holders.holding(&token, &principal),
                if changed { (0, 0) } else { (1, 1) }
            );
            assert!(mac.try_recv().is_err());
        }
    }

    #[tokio::test]
    async fn booking_grant_and_routing_require_the_measured_model_key() {
        use crate::fleet::lab_tests::{connect_with_id, lab_features, lab_hub, row};

        let hub = lab_hub(Some(
            &|mac, token| json!([{"mac":mac,"mode":"agents_only","tokens":[token]}]),
        ));
        let shared = &hub.shared;
        let mut features = lab_features();
        features.traits = true;
        let key = "apple/iphone-18";
        let mut matching = row("sim-1", "simulator", None);
        matching.traits.model_key = Some(key.into());
        let mut listed = row("sim-2", "simulator", None);
        listed.model = Some(key.into());
        listed.traits.model_key = Some(key.into());
        let rows = |listed| vec![matching.clone(), listed];
        let (mut mac, connection) = connect_with_id(&hub, features, rows(listed.clone()));
        let current = || {
            visible(shared, &hub.hash, false)
                .unwrap()
                .into_iter()
                .find(|row| row.summary["model"] == key)
                .unwrap()
        };
        let target = current();
        let path = shared.state.path().join(crate::fleet::pools::FILE);
        let mut rules: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        rules[0]["profiles"] = json!([{
            "session_id":target.session(),"model":key,"os_version":target.summary["osVersion"],
            "traits":format!("modelKey={key}")
        }]);
        std::fs::write(path, rules.to_string()).unwrap();
        shared.follow_pools();
        let token = shared.device_token(&hub.hash).unwrap();
        let principal = shared.device_principal(&hub.hash).unwrap();
        let mut selection = asked(json!({"match":{"model":key}}));
        selection.check().unwrap();
        resolve(&mut selection, &shared.limits()).unwrap();
        let asking = Arc::new(Asking {
            owner: None,
            requirements: selection.told(shared.limits().queue_wait),
            metadata: None,
        });
        // A withdrawal followed by a correction keeps the same device revision.
        for measured in [Some(key), None, Some("apple/iphone-18-pro")] {
            listed.traits.model_key = measured.map(str::to_owned);
            shared.set_devices(&hub.mac, connection, rows(listed.clone()));
            let now = current();
            assert_eq!(now.identity(), target.identity());
            assert_eq!(now.summary["declared"]["modelKey"], key);
            let accepted = measured == Some(key);
            let choice = choosing::Choice::new(shared, &hub.hash, &selection, asking.clone());
            assert_eq!(choice.targets().len(), 1 + usize::from(accepted));
            assert_eq!(
                choice
                    .targets()
                    .iter()
                    .any(|row| row.identity() == target.identity()),
                accepted
            );

            // The chooser saw the original measurement. A change before commit must
            // refuse this reservation even though another eligible device is free.
            let lease = shared
                .reserve_agent_for(
                    &target.host,
                    &target.device,
                    &target.revision,
                    Some(&principal),
                )
                .unwrap();
            let holding = shared
                .holders
                .claim(
                    crate::fleet::holders::NewClaim {
                        token: token.clone(),
                        principal: principal.clone(),
                        id: "booking".into(),
                        device: None,
                        run: None,
                        booking: true,
                        flow: false,
                        agent: None,
                    },
                    None,
                )
                .unwrap();
            assert_eq!(
                selection.grant(&hub.hash, &target, &lease, &holding, None),
                if accepted {
                    Ok((60, None))
                } else {
                    Err(Code::Requirements)
                },
            );
            let held = usize::from(accepted);
            assert_eq!(shared.holders.holding(&token, &principal), (held, held));
            assert!(mac.try_recv().is_err());
        }
    }

    #[tokio::test]
    async fn booking_grant_keeps_the_model_resolved_by_the_chooser() {
        use crate::fleet::lab_tests::{connect_with_id, lab_features, lab_hub, row};
        use tether_hub_link::names::Model;

        let hub = lab_hub(None);
        let shared = &hub.shared;
        let mut features = lab_features();
        features.traits = true;
        let mut listed = row("sim-1", "simulator", None);
        let key = "apple/iphone-18";
        listed.traits.model_key = Some(key.into());
        let (mut mac, connection) = connect_with_id(&hub, features, vec![listed.clone()]);
        let current = || visible(shared, &hub.hash, false).unwrap().pop().unwrap();
        let token = shared.device_token(&hub.hash).unwrap();
        let principal = shared.device_principal(&hub.hash).unwrap();
        let check = |target: &Target, criteria: Value, expected: Result<u64, Code>| {
            let mut selection = asked(json!({"match":criteria}));
            selection.check().unwrap();
            resolve(&mut selection, &shared.limits()).unwrap();
            let mut wanted = selection.criteria.as_ref().unwrap().read().unwrap();
            let model = Model::of(&target.summary).unwrap();
            wanted.names.as_mut().unwrap().find(&[model], None).unwrap();
            assert!(wanted.matches(&target.summary));
            let now = current();
            assert_eq!(now.identity(), target.identity());
            assert_eq!(wanted.matches(&now.summary), expected.is_ok());
            let lease = shared
                .reserve_agent_for(
                    &target.host,
                    &target.device,
                    &target.revision,
                    Some(&principal),
                )
                .unwrap();
            let holding = shared
                .holders
                .claim(
                    crate::fleet::holders::NewClaim {
                        token: token.clone(),
                        principal: principal.clone(),
                        id: "booking".into(),
                        device: None,
                        run: None,
                        booking: true,
                        flow: false,
                        agent: None,
                    },
                    None,
                )
                .unwrap();
            assert_eq!(
                selection.grant(&hub.hash, target, &lease, &holding, None),
                expected.map(|cap| (cap, None)),
                "{criteria}"
            );
            let held = usize::from(expected.is_ok());
            assert_eq!(shared.holders.holding(&token, &principal), (held, held));
        };

        let target = current();
        let exact = json!({"device":key});
        let family = json!({"device":"iPhone","capabilities":"agents_only"});
        check(&target, exact.clone(), Ok(60));
        check(&target, family.clone(), Ok(60));
        // A missing measurement preserves the revision. The next report can then
        // supply a different key while the display label and revision stay the same.
        listed.traits.model_key = None;
        shared.set_devices(&hub.mac, connection, vec![listed.clone()]);
        let older = current();
        check(&older, json!({"device":"iPhone 18"}), Ok(60));
        check(&target, exact.clone(), Err(Code::Requirements));
        check(&target, family.clone(), Err(Code::Requirements));
        listed.traits.model_key = Some("apple/iphone-18-pro".into());
        shared.set_devices(&hub.mac, connection, vec![listed]);
        check(&target, exact, Err(Code::Requirements));
        check(&target, family, Err(Code::Requirements));
        assert!(mac.try_recv().is_err());
    }

    #[tokio::test]
    async fn booking_grant_checks_the_current_statement_and_keeps_its_commitment() {
        use crate::fleet::lab_tests::{connect_with_id, lab_features, lab_hub, row};
        use futures_util::FutureExt;

        let hub = lab_hub(Some(&|mac, token| {
            json!({"pools":[{"mac":mac,"mode":"agents_only","tokens":[token]}],
                   "names":{"mobile":[mac]}})
        }));
        let shared = &hub.shared;
        let mut features = lab_features();
        features.traits = true;
        features.lease_screen = true;
        let mut listed = row("sim-1", "simulator", None);
        listed.tags = vec!["ci".into(), "common".into()];
        listed.traits.form = Some("phone".into());
        listed.traits.model_key = Some("apple/iphone-17-pro".into());
        let (mut mac, connection) = connect_with_id(&hub, features, vec![listed.clone()]);
        let current = || visible(shared, &hub.hash, false).unwrap().pop().unwrap();
        let target = current();
        assert_eq!(target.summary["pools"], json!(["mobile"]));
        let screen = |row: &Target| {
            row.summary["capabilities"]
                .as_array()
                .unwrap()
                .contains(&json!("screen"))
        };
        assert!(screen(&target));
        assert_eq!(target.summary["traits"]["modelKey"], "apple/iphone-17-pro");
        let pin = json!({"sessionId":target.session(),"revision":target.revision});
        let named = |filters: Value| {
            let mut request = pin.clone();
            request["filters"] = filters;
            request
        };
        let token = shared.device_token(&hub.hash).unwrap();
        let principal = shared.device_principal(&hub.hash).unwrap();
        let key = (hub.hash.clone(), "booking".to_owned());

        // After the final list read, the operator removes a group and lowers the limit.
        // The Mac also withdraws a tag and a measurement without changing the revision.
        let path = shared.state.path().join(crate::fleet::pools::FILE);
        let mut rules: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        rules["names"] = json!({});
        rules["pools"][0]["max_lease_seconds"] = json!(30);
        rules["pools"][0]["allow"] = json!([]);
        std::fs::write(path, rules.to_string()).unwrap();
        shared.follow_pools();
        assert!(!screen(&current()));
        let mut changed = listed;
        changed.tags = vec!["common".into()];
        changed.traits.form = None;
        changed.traits.model_key = None;
        for (request, refusal) in [
            (pin.clone(), None),
            (named(json!({"tag":"common"})), None),
            (json!({"match":{"require":"tag=common"}}), None),
            (json!({"match":{"capabilities":"agents_only"}}), None),
            (
                json!({"match":{"capabilities":"screen"}}),
                Some(Code::Requirements),
            ),
            (
                named(json!({"capabilities":"screen"})),
                Some(Code::Requirements),
            ),
            (named(json!({"tag":"ci"})), Some(Code::Requirements)),
            (named(json!({"form":"phone"})), Some(Code::Requirements)),
            (
                json!({"match":{"model":"apple/iphone-17-pro"}}),
                Some(Code::Requirements),
            ),
            (json!({"match":{"model":"iPhone 18"}}), None),
            (
                named(json!({"model":"apple/iphone-17-pro"})),
                Some(Code::Requirements),
            ),
            (
                json!({"candidates":[pin],"filters":{"pool":"mobile"}}),
                Some(Code::Requirements),
            ),
            (json!({"match":{"pool":"mobile"}}), Some(Code::Requirements)),
            (
                json!({"match":{"require":"tag=ci"}}),
                Some(Code::Requirements),
            ),
            (json!({"match":{"form":"phone"}}), Some(Code::Unreported)),
            (
                json!({"candidates":[pin],"require":"tag=ci"}),
                Some(Code::Requirements),
            ),
        ] {
            let mut selection = asked(request.clone());
            selection.check().unwrap();
            resolve(&mut selection, &shared.limits()).unwrap();
            assert_eq!(selection.unmet_by(&target.summary), None);
            let lease = shared
                .reserve_agent_for(
                    &target.host,
                    &target.device,
                    &target.revision,
                    Some(&principal),
                )
                .unwrap();
            let holding = shared
                .holders
                .claim(
                    crate::fleet::holders::NewClaim {
                        token: token.clone(),
                        principal: principal.clone(),
                        id: key.1.clone(),
                        device: None,
                        run: None,
                        booking: true,
                        flow: false,
                        agent: None,
                    },
                    None,
                )
                .unwrap();
            let pending = Entry::new(
                selection.clone(),
                principal.clone(),
                now(),
                CancellationToken::new(),
                target.host.clone(),
                target.device.clone(),
                60,
            );
            shared
                .bookings
                .live
                .lock()
                .unwrap()
                .insert(key.clone(), pending);
            shared.set_devices(&hub.mac, connection, vec![changed.clone()]);
            assert_eq!(current().identity(), target.identity());
            let mut reservation = Box::pin(hold(
                shared, &key, selection, &target, lease, &holding, None,
            ));
            assert_eq!(
                reservation.as_mut().now_or_never(),
                refusal.map(|code| ("unavailable", code)),
                "{request}"
            );
            let held = shared.holders.holding(&token, &principal);
            if refusal.is_some() {
                assert_eq!(held, (0, 0));
                assert_eq!(shared.bookings.live.lock().unwrap()[&key].status, "pending");
            } else {
                assert_eq!(held, (1, 1));
                // Once granted, a later inventory change does not revoke the hold.
                let mut later = changed.clone();
                later.tags.clear();
                shared.set_devices(&hub.mac, connection, vec![later]);
                assert!(reservation.as_mut().now_or_never().is_none());
                let entries = shared.bookings.live.lock().unwrap();
                assert_eq!(entries[&key].status, "reserved");
                assert_eq!(entries[&key].cap, 30);
            }
            assert!(mac.try_recv().is_err());
        }
    }

    #[test]
    fn a_request_names_a_device_or_a_few_or_what_it_must_be_and_only_one_of_the_three() {
        let (one, two) = ("A".repeat(43), "B".repeat(43));
        let pair = |id: &str| json!({"sessionId": id, "revision": one});
        let earlier = "1800000000-00000000-0000-4000-8000-00000000a001";
        for good in [
            json!({"sessionId": one, "revision": two}),
            json!({"candidates": [pair(&one), pair(&two)]}),
            json!({"match": {}}),
            json!({"match": {"kind": "device", "require": "tag=ci"}, "label": "Nightly"}),
            json!({"match": {}, "serviceTier": {"name": "lean", "keep": ["push"]}}),
            json!({"match": {}, "serviceTier": {"name": "lean", "except": ["photos"]}}),
            json!({"match": {}, "retention": "none"}),
            json!({"match": {"device": "iPhone 17 Pro", "os": "27.1"}, "untilMyTurn": true}),
            json!({"match": {}, "untilMyTurn": true, "follows": earlier}),
        ] {
            assert_eq!(asked(good.clone()).check(), Ok(()), "{good}");
        }
        for (bad, sentence) in [
            (json!({}), "Check the booking ID"),
            (json!({"sessionId": one}), "Check the booking ID"),
            (json!({"candidates": []}), "Name 1 to 15"),
            (
                json!({"candidates": [pair(&one), pair(&one)]}),
                "Name 1 to 15",
            ),
            (
                json!({"match": {}, "candidates": [pair(&one)]}),
                "one of the three",
            ),
            (
                json!({"match": {}, "sessionId": one, "revision": two}),
                "one of the three",
            ),
            (json!({"match": {}, "revision": two}), "one of the three"),
            (json!({"match": {}, "label": "a\nb"}), choice::LABEL_RULE),
            (
                json!({"match": {}, "retention": "kept"}),
                choice::RETENTION_RULE,
            ),
            // Only a booking that chooses can wait until it is its turn, and it has no other wait.
            (
                json!({"sessionId": one, "revision": two, "untilMyTurn": true}),
                "goes with match",
            ),
            (
                json!({"match": {}, "untilMyTurn": true, "waitSeconds": 5}),
                "without waitSeconds",
            ),
            (
                json!({"match": {}, "follows": earlier}),
                "an earlier booking",
            ),
            (
                json!({"match": {}, "untilMyTurn": true, "follows": "mine"}),
                "an earlier booking",
            ),
        ] {
            let said = asked(bad.clone()).check().unwrap_err();
            assert!(said.contains(sentence), "{bad}: {said}");
        }
        let both = json!({"name": "lean", "keep": ["push"], "except": ["photos"]});
        assert!(
            asked(json!({"match": {}, "serviceTier": both}))
                .check()
                .is_err()
        );
    }

    #[test]
    fn every_part_of_a_request_belongs_to_its_booking_id() {
        let id = "A".repeat(43);
        let requests = [
            json!({"match": {}}),
            json!({"match": {"platform": "ios"}}),
            json!({"match": {"pool": "mobile"}}),
            json!({"match": {}, "label": "Nightly"}),
            json!({"match": {}, "retention": "none"}),
            json!({"match": {}, "serviceTier": {"name": "lean"}}),
            json!({"match": {}, "serviceTier": {"name": "lean", "keep": ["push"]}}),
            json!({"match": {}, "serviceTier": {"name": "lean", "except": ["push"]}}),
            json!({"candidates": [{"sessionId": id, "revision": id}]}),
            json!({"sessionId": id, "revision": id}),
            json!({"sessionId": id, "revision": id, "filters": {"pool": "mobile"}}),
            json!({"sessionId": id, "revision": id, "filters": {"pool": "nightly"}}),
            json!({"match": {"device": "iPhone 17 Pro"}}),
            json!({"match": {"device": "iPhone 17 Pro", "os": "newest"}}),
            json!({"match": {}, "untilMyTurn": true}),
            json!({"match": {}, "untilMyTurn": true, "follows": "one"}),
        ];
        let prints: std::collections::HashSet<_> = requests
            .iter()
            .map(|request| asked(request.clone()).fingerprint())
            .collect();
        assert_eq!(prints.len(), requests.len());
        // One from before these fields keeps the fingerprint it was stored with.
        let empty = asked(json!({"sessionId": "a", "revision": "r", "filters": {}}));
        assert_eq!(empty.fingerprint(), selection(Some(60), None).fingerprint());
        assert_eq!(
            selection(Some(60), None).fingerprint(),
            secrets::hash("selection:a:r:60:0")
        );
    }

    #[test]
    fn the_operators_program_is_told_what_was_asked_and_never_the_label() {
        let told = asked(json!({
            "match": {"platform": "ios", "pool": "mobile"}, "label": "Nightly",
            "serviceTier": {"name": "lean"}, "waitSeconds": 5, "retention": "none",
        }))
        .told(Some(120));
        assert_eq!(told["match"], json!({"platform": "ios", "pool": "mobile"}));
        assert_eq!(told["serviceTier"]["name"], "lean");
        assert_eq!(told["waitSeconds"], 5);
        assert_eq!(told["retention"], "none");
        assert!(!told.to_string().contains("Nightly"), "{told}");
        assert!(told.get("filters").is_none());
        let filters = json!({"pool": "mobile", "form": "phone"});
        let named = asked(json!({"sessionId": "a", "revision": "r", "filters": filters}));
        assert_eq!(named.told(None)["filters"], filters);
        // One that named no wait has the hub's.
        let told = asked(json!({"match": {"platform": "ios"}})).told(Some(120));
        assert_eq!(told["waitSeconds"], 120);
        assert_eq!(told["untilMyTurn"], Value::Null);
        // One without an end is the longest wait of all.
        let told = asked(json!({"match": {}, "untilMyTurn": true})).told(Some(120));
        assert_eq!(told["waitSeconds"], turns::UNTIL);
        assert_eq!(told["untilMyTurn"], true);
    }

    #[test]
    fn only_a_device_that_is_deleted_afterwards_is_booked_with_retention_none() {
        let booking = asked(json!({"match": {}, "retention": "none"}));
        let unmet = |device: Value| booking.unmet_by(&device);
        let gone = json!({"retention": "discarded"});
        assert_eq!(unmet(json!({"traits": gone, "keepsNothing": true})), None);
        assert_eq!(
            unmet(json!({"traits": {"retention": "kept"}, "keepsNothing": true})),
            Some(Code::Requirements)
        );
        // A Mac from before the field, one that measures nothing, and an operator's word alone.
        for device in [
            json!({"traits": gone}),
            json!({"keepsNothing": true}),
            json!({"declared": gone, "keepsNothing": true}),
        ] {
            assert_eq!(unmet(device.clone()), Some(Code::Unreported), "{device}");
        }
        assert_eq!(asked(json!({"match": {}})).unmet_by(&json!({})), None);
    }

    #[tokio::test(start_paused = true)]
    async fn worker_cleanup_verifies_the_connection_and_generation_before_timing_deletion() {
        use tether_hub_link::protocol::{WorkerBackend, WorkerPreparation};
        let start = Instant::now();
        let release = Release::default();
        let generation = uuid::Uuid::new_v4();
        release.connection.set(7).unwrap();
        release
            .worker
            .set(WorkerPreparation {
                generation: generation.to_string(),
                device: "one".into(),
                backend: WorkerBackend::X86sim,
                prestarted: true,
            })
            .unwrap();
        tokio::time::advance(Duration::from_millis(320)).await;
        let received = Instant::now();
        let same = ReleaseEvidence::Deleted {
            connection: 7,
            generation,
            received,
        };
        // Time waiting for the ledger after the notice arrived is not cleanup.
        tokio::time::advance(Duration::from_millis(55)).await;
        assert_eq!(
            worker_cleanup(same, &release, Some(start)),
            Cleanup::Confirmed(Some(320))
        );
        assert_eq!(worker_cleanup(same, &release, None), Cleanup::Observed);
        assert_eq!(
            worker_cleanup(same, &release, Some(Instant::now())),
            Cleanup::Observed
        );
        for stale in [
            ReleaseEvidence::Deleted {
                connection: 8,
                generation,
                received,
            },
            ReleaseEvidence::Deleted {
                connection: 7,
                generation: uuid::Uuid::new_v4(),
                received,
            },
            ReleaseEvidence::Observed,
        ] {
            assert_eq!(
                worker_cleanup(stale, &release, Some(start)),
                Cleanup::Unconfirmed
            );
        }
        let legacy = Release::default();
        assert_eq!(
            worker_cleanup(ReleaseEvidence::Observed, &legacy, Some(start)),
            Cleanup::Observed
        );
        assert_eq!(
            worker_cleanup(same, &legacy, Some(start)),
            Cleanup::Unconfirmed
        );
        assert_eq!(
            worker_cleanup(ReleaseEvidence::Unconfirmed, &release, Some(start)),
            Cleanup::Unconfirmed
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_deletion_is_confirmed_only_by_the_macs_word() {
        use crate::operations::host_events::{DeletionScope, Reports, Sender};
        use tether_hub_link::protocol::{
            HostEvent, HostEventKind, WorkerBackend, WorkerPreparation,
        };

        let generation = uuid::Uuid::new_v4();
        let reports = Reports::default();
        let unmatched = reports.deletion("mac", "one", DeletionScope::Worker(7, generation));
        let source = Sender {
            mac: "mac",
            label: "Test",
            connection: 7,
            previous_end: None,
            worker: Some(WorkerPreparation {
                generation: generation.to_string(),
                device: "one".into(),
                backend: WorkerBackend::Avd,
                prestarted: true,
            }),
        };
        // A legacy notice for the same device does not end the wait.
        let mut stale = HostEvent::new(HostEventKind::Retired, now());
        stale.device = Some("one".into());
        let start = Instant::now();
        reports.receive(
            &crate::journal::Journal::default(),
            &source,
            vec![stale],
            0,
            start,
        );
        assert_eq!(deleted(unmatched).await, ReleaseEvidence::Unconfirmed);
        assert_eq!(start.elapsed(), DELETION_WATCH);
        let uncertain = reports.deletion("mac", "one", DeletionScope::Uncertain);
        assert_eq!(deleted(uncertain).await, ReleaseEvidence::Unconfirmed);
        assert_eq!(start.elapsed(), DELETION_WATCH);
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
        let folder = tempfile::tempdir().unwrap();
        let history = crate::history::History::open(folder.path(), now()).unwrap();
        let bookings = Bookings {
            interrupted: HashMap::from([(request_hash(&key), "selection".to_owned())]),
            ..Bookings::load(&history).unwrap()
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
    fn usage_distinguishes_tokens_and_keeps_only_known_request_dimensions() {
        let folder = tempfile::tempdir().unwrap();
        let mac = "0123456789012345678901";
        let pools = json!({
            "pools": [{"mac": mac, "mode": "shared", "tokens": []}],
            "names": {"mobile": [mac]}
        });
        std::fs::write(folder.path().join("device-pools.json"), pools.to_string()).unwrap();
        let shared = Shared::new(
            crate::store::StateDir::open(folder.path()).unwrap(),
            crate::history::History::open(folder.path(), now()).unwrap(),
            crate::origin::OriginPolicy::new(None),
            Default::default(),
            None,
            crate::fleet::FleetRules::default(),
        )
        .unwrap();
        let key = ("first".to_owned(), "same-id".to_owned());
        let terms = json!({"pool":"mobile","platform":"ios"});
        let selection = asked(json!({"match": terms}));
        let request = selection.requested(&shared, &key);
        assert_eq!(request.pool.as_deref(), Some("mobile"));
        assert_eq!(request.platform.as_deref(), Some("ios"));
        assert_eq!(request.hash, request_hash(&key));
        assert_ne!(
            request.hash,
            selection
                .requested(&shared, &("second".into(), key.1.clone()))
                .hash
        );
        for selection in [
            asked(json!({"match": terms, "retention":"none"})),
            asked(json!({"match": {"pool":"not-configured"}})),
        ] {
            let limited = selection.requested(&shared, &key);
            assert_eq!(limited.hash, request.hash);
            assert_eq!((limited.pool, limited.platform), (None, None));
        }
    }

    #[test]
    fn usage_times_only_the_first_delivered_reply_from_the_start_of_the_request() {
        let mut entry = entry(false, 1_800_000_000, "agent");
        entry.queue_ms = Some(25);
        assert_eq!(entry.ending("expired").request_reply_ms, None);
        let sample = Arc::new(Measurements {
            start: entry.started + Duration::from_millis(420),
            stop: entry.stop.clone(),
            grant: OnceLock::new(),
            replies: Replies::default(),
            release_started: OnceLock::new(),
            cleanup_ms: OnceLock::new(),
            boot_reply: OnceLock::new(),
            boot_done: OnceLock::new(),
            first_frame: OnceLock::new(),
            tier: Mutex::default(),
            guest: None,
            screen: Default::default(),
            key: ("agent".into(), "booking".into()),
        });
        entry.measurements = Some(sample.clone());
        assert_eq!(entry.ending("cancelled").request_reply_ms, None);
        use outbound::ReplyResult::{Failed, Success, Unknown};
        sample.replies.record(Failed, 80);
        assert_eq!(entry.ending("ended").request_success_ms, None);
        sample.replies.record(Success, 95);
        sample.replies.record(Success, 110);
        let end = entry.ending("ended");
        assert_eq!(end.first_reply_ms, Some(80));
        assert_eq!(end.request_reply_ms, Some(500));
        assert_eq!(end.first_reply_failed, Some(true));
        assert_eq!(end.request_success_ms, Some(515));
        assert_eq!(end.first_frame_ms, None);
        let other = Replies::default();
        other.record(Unknown, 20);
        other.record(Success, 21);
        assert_eq!(other.first_ms(), Some(20));
        assert_eq!(other.first_failed(), None);
        assert_eq!(other.success.get(), Some(&None));
        use tether_hub_link::protocol::{WorkerBackend, WorkerPreparation};
        entry
            .release
            .worker
            .set(WorkerPreparation {
                generation: uuid::Uuid::new_v4().to_string(),
                device: "one".into(),
                backend: WorkerBackend::AndroidContainer,
                prestarted: false,
            })
            .unwrap();
        assert_eq!(entry.ending("expired").worker, None);
        sample.grant.set(("ready", 10)).unwrap();
        sample.boot_reply.set(25).unwrap();
        assert_eq!(
            entry.ending("ended").worker,
            Some(WorkerStart::Cold { started: false })
        );
        sample.boot_done.set(()).unwrap();
        assert_eq!(
            entry.ending("ended").worker,
            Some(WorkerStart::Cold { started: true })
        );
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
        // An ID made from a CI service's own IDs says no time, and no other old one passes.
        assert!(run_may_be_used(&hour, CI_RUN_STAMP, at));
        assert!(!run_may_be_used(&hour, CI_RUN_STAMP + 1, at));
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
        forget_finished(&mut entries, at, 7200, 1000);
        assert!(entries.contains_key(&key(0)));
        assert!(
            !entries.contains_key(&key(1)),
            "older than the records setting"
        );
        assert!(entries.contains_key(&key(2)), "never an unfinished one");
        // Past the bound the oldest of those over an hour old go first; newer ones stay.
        let mut entries = HashMap::new();
        for n in 0..1010 {
            entries.insert(key(n), entry(true, at - 4000 - n as i64, "a"));
        }
        entries.insert(key(99_999), entry(true, at - 10, "a"));
        forget_finished(&mut entries, at, 86_400, 1000);
        assert_eq!(entries.len(), 1000);
        assert!(entries.contains_key(&key(99_999)));
        assert!(entries.contains_key(&key(0)));
        assert!(!entries.contains_key(&key(1009)), "the oldest went");
    }

    #[test]
    fn a_run_is_marked_closed_only_while_the_hours_records_have_room() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE booking_requests (
                 request_hash TEXT PRIMARY KEY, selection_hash TEXT NOT NULL,
                 created INTEGER NOT NULL);",
        )
        .unwrap();
        let at = 1_800_000_000;
        assert!(mark_closed(&db, "one", "a", at, 2));
        assert!(mark_closed(&db, "two", "b", at, 2));
        assert!(!mark_closed(&db, "three", "c", at, 2), "no room left");
        // A run already marked stays closed, and a larger bound makes room.
        assert!(mark_closed(&db, "one", "a", at, 2));
        assert!(mark_closed(&db, "three", "c", at, 3));
        // Records of more than an hour ago do not count.
        assert!(mark_closed(&db, "four", "d", at + 3601, 1));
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

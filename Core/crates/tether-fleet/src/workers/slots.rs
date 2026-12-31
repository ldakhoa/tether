//! One record per slot: what its worker process said, what the supervisor asked of it and what
//! happens to the slot when the process ends. Pure functions, so the rules are tested alone.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tether_fleet_client::worker::Platform;
use tether_hub_link::device_events::{REFUSED_DEVICE_SET, REFUSED_FOLDER};

use super::learn::Phase;
use super::sandbox;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum State {
    #[default]
    Free,
    Provisioning,
    /// Its worker waits without a device, to make one for a booking.
    Open,
    Starting,
    Ready,
    Held,
    Retiring,
    Parked,
    Unknown,
}

impl State {
    pub fn busy(self) -> bool {
        !matches!(self, State::Free)
    }
}

/// How the worker's link to the hub stands, as its last hub event said. A device whose worker the
/// hub refused, or could not reach, exists on this Mac but nobody can book it.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum HubLink {
    Connecting,
    Connected,
    Reconnecting,
    Refused,
    Failed,
}

/// Why an unclaimed device left, as the worker said.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Cause {
    Released,
    Crashed,
    Pressure,
    Drained,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct Seen {
    pub supervision: bool,
    pub reserved: bool,
    pub provisioned: bool,
    /// A followed worker has no exit status. Keep its confirmed creation failure for backoff.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub creation_failed: bool,
    pub started: bool,
    pub claimed: bool,
    pub retired: bool,
    pub stopped: bool,
    pub unconfirmed: bool,
    pub cause: Option<Cause>,
    /// Lines that were not a worker event: not JSON, not an object or too long.
    pub garbage: u32,
}

/// Something that happened to a slot while no worker had a link to tell the hub about it.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PastEvent {
    /// The Mac restarted, and what the last worker left was removed.
    Recovered,
    RecoveryFailed,
    /// `worker recover` or `worker empty` removed the slot's device.
    Purged,
    PurgeFailed,
    /// A worker's device took much longer to start than usual, before the worker had a link.
    BootStalled,
    /// Written by a later version.
    #[serde(other)]
    Unknown,
}

impl PastEvent {
    fn name(self) -> Option<&'static str> {
        Some(match self {
            Self::Recovered => "recovered",
            Self::RecoveryFailed => "recovery_failed",
            Self::Purged => "purged",
            Self::PurgeFailed => "purge_failed",
            Self::BootStalled => "boot_stalled",
            Self::Unknown => return None,
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Past {
    pub event: PastEvent,
    /// Seconds since 1970.
    pub at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The most of them a slot keeps; the oldest go first.
pub const PAST_LIMIT: usize = 8;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct SlotRecord {
    pub version: u32,
    pub state: State,
    /// Milliseconds since 1970 when `state` began.
    pub since: u64,
    /// The last typed reason, such as `cleanup_unconfirmed`. Never a message from the worker.
    pub reason: Option<String>,
    pub baseline: Option<String>,
    pub platform: Option<Platform>,
    pub warm: bool,
    /// Its worker makes a device once a booking asks for one.
    pub creates: bool,
    pub pid: Option<i32>,
    pub generation: Option<String>,
    pub device: Option<String>,
    pub pool_slot: Option<String>,
    /// How far the supervisor has read the current log.
    pub offset: u64,
    pub seen: Seen,
    pub spawned_at: Option<u64>,
    pub provisioned_at: Option<u64>,
    pub started_at: Option<u64>,
    pub retiring_at: Option<u64>,
    pub release_at: Option<u64>,
    pub term_at: Option<u64>,
    /// This slot's worker state already holds a private simulator set, so it serves iOS only.
    pub ios_storage: bool,
    /// The baseline exactly as the workers file named it when this worker started, digest
    /// included. A device whose recipe the file no longer names is surplus.
    pub recipe: Option<String>,
    /// macOS's boot session when this worker started. A different one at startup means the
    /// Mac restarted and nothing of this generation can still run.
    pub boot: Option<String>,
    /// The worker's link to the hub; `None` until it says.
    pub hub: Option<HubLink>,
    /// What the hub has not heard yet. The slot's next worker tells it, as only a worker has the
    /// slot's link.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub past: Vec<Past>,
    /// Whether the started device became quiet: `None` until its worker says.
    pub quiet: Option<bool>,
    /// Why this worker's simulator was not offered, or not any more, when that was about its
    /// sandbox (see [`super::sandbox::reason`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
    /// What a worker of this slot did not trust and no later one has found in order, as the
    /// hub's reason for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}

impl SlotRecord {
    /// A started device, or an open slot, whose worker the hub accepted, so someone can book it
    /// now.
    pub fn bookable(&self) -> bool {
        matches!(self.state, State::Ready | State::Open) && self.hub == Some(HubLink::Connected)
    }

    /// When the worker began to make its device: an open slot waits for a booking first.
    pub fn making_since(&self) -> Option<u64> {
        if self.creates {
            self.seen.reserved.then_some(self.since)
        } else {
            self.spawned_at
        }
    }

    /// Keeps `event` for the slot's next worker. The same event about the same device again only
    /// moves its time, so asking again and again fills nothing.
    pub fn note(
        &mut self,
        event: PastEvent,
        now: u64,
        device: Option<String>,
        reason: Option<String>,
    ) {
        self.past
            .retain(|past| past.event != event || past.device != device);
        if self.past.len() >= PAST_LIMIT {
            self.past.remove(0);
        }
        self.past.push(Past {
            event,
            at: now / 1000,
            device,
            reason,
        });
    }

    /// What [`Self::past`] is for a new worker: `event:seconds:device:reason`, separated by
    /// commas. Every part is a word or a number, checked when it was read.
    pub fn past_text(&self) -> Option<String> {
        let words: Vec<_> = self
            .past
            .iter()
            .filter_map(|past| {
                let name = past.event.name()?;
                let device = past.device.as_deref().unwrap_or_default();
                let reason = past.reason.as_deref().unwrap_or_default();
                Some(format!("{name}:{}:{device}:{reason}", past.at))
            })
            .collect();
        (!words.is_empty()).then(|| words.join(","))
    }
}

/// What a new worker on a slot runs.
pub struct Start<'a> {
    pub id: &'a str,
    pub recipe: &'a str,
    /// `None` for a worker that serves either platform.
    pub platform: Option<Platform>,
    pub warm: bool,
    pub creates: bool,
    pub boot: Option<&'a str>,
}

/// What the supervisor does next with one slot while it drains or empties the pool.
#[derive(Debug, PartialEq, Eq)]
pub enum DrainStep {
    Wait,
    /// Ask an unused device to retire (SIGUSR1).
    Release,
    /// End the worker and any lease it holds (SIGTERM).
    Stop,
    /// Stop waiting for it and report it as still running. Nothing is signalled.
    Abandon,
}

/// How long a worker may take to finish after SIGTERM, or a retirement after the grace time,
/// before a drain stops waiting for it.
pub const ABANDON_MS: u64 = 5 * 60_000;
pub const RELEASE_AGAIN_MS: u64 = 10_000;

/// What a drain that began at `began`, with `grace` for held devices, does with this slot now.
/// Every path ends: an unused device is asked to retire and is stopped at the end of the grace
/// time if it ignores that; a retirement in progress is never interrupted, only abandoned.
pub fn drain_step(record: &SlotRecord, began: u64, grace: u64, now: u64) -> DrainStep {
    if let Some(term_at) = record.term_at {
        return if now.saturating_sub(term_at) > ABANDON_MS {
            DrainStep::Abandon
        } else {
            DrainStep::Wait
        };
    }
    if record.state == State::Retiring {
        return if now.saturating_sub(began) > grace.saturating_add(ABANDON_MS) {
            DrainStep::Abandon
        } else {
            DrainStep::Wait
        };
    }
    let unstarted =
        !record.seen.started && matches!(record.state, State::Provisioning | State::Starting);
    if unstarted || now.saturating_sub(began) >= grace {
        return DrainStep::Stop;
    }
    let releasable = matches!(record.state, State::Ready | State::Open) && record.seen.supervision;
    if releasable
        && record
            .release_at
            .is_none_or(|at| now.saturating_sub(at) >= RELEASE_AGAIN_MS)
    {
        DrainStep::Release
    } else {
        DrainStep::Wait
    }
}

/// How long a worker may take from its start until it holds its state lock.
const START_WINDOW_MS: u64 = 60_000;

/// True while a slot in `unknown` may hide a worker that just started and holds no lock yet, so
/// finding nothing there proves nothing. A drain does not wait for a slot that was only in use by
/// another process: no worker starts there once that process has ended.
pub fn may_be_starting(record: &SlotRecord, draining: bool, now: u64) -> bool {
    record.state == State::Unknown
        && !(draining && record.reason.as_deref() == Some("state_in_use"))
        && now.abs_diff(record.since) < START_WINDOW_MS
}

/// What a worker event means beyond the slot itself.
#[derive(Debug, PartialEq, Eq)]
pub enum Note {
    Claimed,
    /// A checked boot or the first failure, with the Mac's uptime when reported, if known.
    SandboxChecked(Option<u64>),
    Took(Phase, u64),
    /// The hub link changed to this.
    Hub(HubLink),
}

/// How a slot ends up when its worker process is gone.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Retirement was confirmed, or the worker stopped before it reserved anything.
    Freed {
        used: bool,
        failed: bool,
        crashed: bool,
        idle: bool,
    },
    Parked(&'static str),
}

fn token(value: Option<&Value>, max: usize, allowed: impl Fn(u8) -> bool) -> Option<String> {
    let text = value?.as_str()?;
    (!text.is_empty() && text.len() <= max && text.bytes().all(allowed)).then(|| text.to_owned())
}

impl SlotRecord {
    pub fn set(&mut self, state: State, now: u64, reason: Option<&str>) {
        if self.state != state {
            self.since = now;
        }
        self.state = state;
        if let Some(reason) = reason {
            self.reason = Some(reason.to_owned());
        }
    }

    /// A fresh record for a new worker on this slot, written before the process starts; its
    /// process id is added once it runs. Storage facts carry over.
    pub fn spawn(&mut self, start: Start<'_>, now: u64) {
        // A worker that may make a simulator has storage for one from its start.
        let ios_storage = self.ios_storage || start.platform != Some(Platform::Android);
        let past = std::mem::take(&mut self.past);
        let refused = self.refused.take();
        *self = Self {
            version: 1,
            baseline: Some(start.id.to_owned()),
            recipe: Some(start.recipe.to_owned()),
            platform: start.platform,
            warm: start.warm,
            creates: start.creates,
            boot: start.boot.map(str::to_owned),
            spawned_at: Some(now),
            ios_storage,
            past,
            refused,
            ..Self::default()
        };
        self.set(State::Provisioning, now, None);
        self.since = now;
    }

    /// Reads one line of worker output. Unknown events are ignored, so newer workers can add them.
    pub fn apply(&mut self, line: &[u8], now: u64) -> Option<Note> {
        let Ok(Value::Object(fields)) = serde_json::from_slice::<Value>(line) else {
            self.seen.garbage = self.seen.garbage.saturating_add(1);
            return None;
        };
        let Some(event) = fields.get("event").and_then(Value::as_str) else {
            self.seen.garbage = self.seen.garbage.saturating_add(1);
            return None;
        };
        self.event(event, &fields, now)
    }

    // Older workers omitted identity fields. An explicit mismatch cannot
    // authorize removal, either live or while recovering from the log.
    fn same_place(&self, fields: &Map<String, Value>) -> bool {
        let matches = |key: &str, expected: Option<&str>| {
            fields.get(key).is_none_or(|value| {
                value
                    .as_str()
                    .zip(expected)
                    .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
            })
        };
        matches("worker_generation", self.generation.as_deref())
            && matches("pool_slot", self.pool_slot.as_deref())
            && fields.get("platform").is_none_or(|value| {
                matches!(
                    (value.as_str(), self.platform),
                    (Some("ios"), Some(Platform::Ios)) | (Some("android"), Some(Platform::Android))
                )
            })
    }

    pub(super) fn same_device(&self, known: &str, asked: &str) -> bool {
        if self.platform == Some(Platform::Ios) {
            known.eq_ignore_ascii_case(asked)
        } else {
            known == asked
        }
    }

    pub(super) fn matches_identity(&self, fields: &Map<String, Value>) -> bool {
        self.same_place(fields)
            && fields.get("device").is_none_or(|value| {
                value
                    .as_str()
                    .zip(self.device.as_deref())
                    .is_some_and(|(a, b)| self.same_device(a, b))
            })
    }

    fn has_provisioned(&self) -> bool {
        self.seen.provisioned || self.device.is_some() || self.provisioned_at.is_some()
    }

    // Keep the reservation, but never take a later line as proof of which device
    // it made. The same rule applies when following this record after a restart.
    fn disown_device(&mut self) {
        self.device = None;
        self.seen.provisioned = true;
        self.seen.retired = false;
        self.seen.unconfirmed = true;
    }

    pub(super) fn conflicting_provisioning(&self) -> bool {
        self.seen.provisioned && self.seen.unconfirmed && self.device.is_none()
    }

    fn valid_slot(name: &str) -> bool {
        (1..=super::marker::POOL_SLOTS).any(|n| n.to_string() == name)
    }

    // Open workers can withdraw before taking a place. A baseline worker only
    // closes an unused place after reserving it, with both identity fields.
    fn may_close(&self, fields: &Map<String, Value>) -> bool {
        !self.seen.provisioned
            && self.provisioned_at.is_none()
            && self.device.is_none()
            && !self.seen.claimed
            && (self.creates
                || (self.seen.reserved
                    && self
                        .generation
                        .as_deref()
                        .is_some_and(super::recover::is_uuid)
                    && self.pool_slot.as_deref().is_some_and(Self::valid_slot)
                    && fields.contains_key("worker_generation")
                    && fields.contains_key("pool_slot")))
    }

    // A request for a device can go away before the order arrives. Swift then
    // gives back its unused place and takes another, with a new generation.
    // Use the target saved at spawn, even if the workers file has changed.
    fn may_switch_platform(&self, generation: Option<&str>, slot: Option<&str>) -> bool {
        let Some(id) = self.baseline.as_deref() else {
            return false;
        };
        self.creates
            && self.seen.reserved
            && !self.seen.claimed
            && !self.seen.retired
            && !self.seen.unconfirmed
            && id.strip_prefix("create-any-").is_some_and(|digest| {
                digest.len() == 8
                    && digest
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
            && self
                .recipe
                .as_deref()
                .is_none_or(|recipe| sandbox::baseline(recipe) == id)
            && self.pool_slot.as_deref().is_some_and(Self::valid_slot)
            && slot.is_some_and(Self::valid_slot)
            && self
                .generation
                .as_deref()
                .zip(generation)
                .is_some_and(|(old, new)| {
                    super::recover::is_uuid(old)
                        && super::recover::is_uuid(new)
                        && !old.eq_ignore_ascii_case(new)
                })
    }

    fn event(&mut self, event: &str, fields: &Map<String, Value>, now: u64) -> Option<Note> {
        let reported = || fields.get("reported_uptime_ns")?.as_str()?.parse().ok();
        let settled = matches!(self.state, State::Held | State::Retiring);
        match event {
            "supervision" => self.seen.supervision = true,
            "pool_reserved" => {
                // A worker makes at most one device. Another reservation
                // after that cannot transfer its ownership to a new place.
                if self.has_provisioned() {
                    self.disown_device();
                    return None;
                }
                let generation = token(fields.get("worker_generation"), 64, |b| {
                    b.is_ascii_hexdigit() || b == b'-'
                });
                let pool_slot = token(fields.get("pool_slot"), 2, |b| b.is_ascii_digit());
                if self.platform.is_none()
                    || self.may_switch_platform(generation.as_deref(), pool_slot.as_deref())
                {
                    self.platform = match fields.get("platform").and_then(Value::as_str) {
                        Some("ios") => Some(Platform::Ios),
                        Some("android") => Some(Platform::Android),
                        _ => self.platform,
                    };
                }
                self.seen.retired = false;
                self.seen.reserved = true;
                self.generation = generation;
                self.pool_slot = pool_slot;
                if self.state == State::Open {
                    self.set(State::Provisioning, now, None);
                }
            }
            "provisioned" => {
                // An identical repeat neither starts another timer nor changes
                // the slot's state. Two different devices cannot both be ours.
                if self.has_provisioned() {
                    if !fields.contains_key("device") || !self.matches_identity(fields) {
                        self.disown_device();
                    }
                    return None;
                }
                if !self.same_place(fields) {
                    self.disown_device();
                    return None;
                }
                self.seen.provisioned = true;
                self.seen.retired = false;
                // It checks its folders and the place for its device before it makes one.
                self.refused = None;
                self.device = token(fields.get("device"), 128, |b| {
                    b.is_ascii_alphanumeric() || b == b'-'
                });
                self.provisioned_at = Some(now);
                let began = self.making_since();
                if !settled {
                    self.set(State::Starting, now, None);
                }
                return Some(Note::Took(Phase::Provisioning, now.saturating_sub(began?)));
            }
            // This worker has no device yet. What it makes later is for one booking alone, so it
            // is never ready for anyone: it starts until that booking holds it.
            "started" if self.creates => {
                self.seen.started = true;
                // Where its device would be is looked at once it makes one.
                if self.refused.as_deref() == Some(REFUSED_FOLDER) {
                    self.refused = None;
                }
                if self.state == State::Provisioning && !self.seen.reserved {
                    self.set(State::Open, now, None);
                }
            }
            "warmed" if self.creates => {
                self.started_at = Some(now);
                let provisioned = self.provisioned_at?;
                return Some(Note::Took(Phase::Starting, now.saturating_sub(provisioned)));
            }
            "started" => {
                self.seen.started = true;
                self.started_at = Some(now);
                if !settled {
                    self.set(State::Ready, now, None);
                }
                let provisioned = self.provisioned_at?;
                return Some(Note::Took(Phase::Starting, now.saturating_sub(provisioned)));
            }
            "claimed" => {
                self.seen.claimed = true;
                // A release asked for at the moment of the claim no longer applies: the device
                // is in use, and its end must not read as a requested stop.
                self.release_at = None;
                if self.state != State::Retiring {
                    self.set(State::Held, now, None);
                }
                return Some(Note::Claimed);
            }
            "worker_released" | "worker_crashed" | "worker_pressure" | "worker_drained" => {
                self.seen.cause = Some(match event {
                    "worker_released" => Cause::Released,
                    "worker_crashed" => Cause::Crashed,
                    "worker_pressure" => Cause::Pressure,
                    _ => Cause::Drained,
                });
                self.retiring(now, event.trim_start_matches("worker_"));
            }
            "retiring" => self.retiring(now, "retiring"),
            "retired" | "slot_closed" => {
                // An open worker can close before taking a place. The Swift
                // worker includes its initial UUID even in that case.
                let closed = event == "slot_closed";
                let unused = closed
                    && !self.seen.reserved
                    && !self.seen.provisioned
                    && self.generation.is_none()
                    && self.pool_slot.is_none()
                    && !fields.contains_key("pool_slot")
                    && !fields.contains_key("device")
                    && !fields.contains_key("platform")
                    && fields
                        .get("worker_generation")
                        .and_then(Value::as_str)
                        .is_some_and(super::recover::is_uuid);
                if self.seen.unconfirmed
                    || (!unused && !self.matches_identity(fields))
                    || (closed && !self.may_close(fields))
                {
                    self.seen.retired = false;
                    self.seen.unconfirmed = true;
                    return None;
                }
                self.seen.retired = true;
                if closed {
                    if !self.creates
                        && fields.get("rule").and_then(Value::as_str) == Some("creation_failed")
                    {
                        self.seen.creation_failed = true;
                    }
                    return None;
                }
                let began = self.retiring_at?;
                return Some(Note::Took(Phase::Retiring, now.saturating_sub(began)));
            }
            "hub_connecting" | "hub_connected" | "hub_reconnecting" | "hub_refused"
            | "hub_failed" => {
                let link = match event {
                    "hub_connecting" => HubLink::Connecting,
                    "hub_connected" => HubLink::Connected,
                    "hub_reconnecting" => HubLink::Reconnecting,
                    "hub_refused" => HubLink::Refused,
                    _ => HubLink::Failed,
                };
                if link == HubLink::Connected {
                    // This worker was given all of it, and says now what it saw itself.
                    self.past.clear();
                }
                if self.hub != Some(link) {
                    self.hub = Some(link);
                    return Some(Note::Hub(link));
                }
            }
            // A worker with a link tells the hub itself. One without may end before it has one.
            "boot_stalled" if self.hub != Some(HubLink::Connected) => {
                let stage = token(fields.get("stage"), 32, |b| {
                    b.is_ascii_alphanumeric() || b == b'_'
                });
                self.note(PastEvent::BootStalled, now, self.device.clone(), stage);
            }
            "settle_ended" => {
                self.quiet = match fields.get("quiet").and_then(Value::as_str) {
                    Some("true") => Some(true),
                    Some("false") => Some(false),
                    _ => None,
                }
            }
            "simulator_sandbox_passed"
                if self.platform == Some(Platform::Ios)
                    && self.sandbox.is_none()
                    && self.device.is_some()
                    && self.device.as_deref() == fields.get("device").and_then(Value::as_str) =>
            {
                return Some(Note::SandboxChecked(reported()));
            }
            "simulator_sandbox_failed" if self.sandbox.is_none() => {
                let reason = sandbox::reason(fields.get("problem").and_then(Value::as_str))?;
                self.sandbox = Some(reason);
                return Some(Note::SandboxChecked(reported()));
            }
            "root_rejected" => self.refused = Some(REFUSED_FOLDER.into()),
            "sandbox_rejected" => self.refused = Some(REFUSED_DEVICE_SET.into()),
            "cleanup_unconfirmed" => {
                self.seen.retired = false;
                self.seen.unconfirmed = true;
            }
            "stopped" => self.seen.stopped = true,
            "error" => self.reason = Some("worker_error".into()),
            _ => {}
        }
        None
    }

    fn retiring(&mut self, now: u64, reason: &str) {
        if self.retiring_at.is_none() {
            self.retiring_at = Some(now);
        }
        if self.state != State::Retiring {
            self.set(State::Retiring, now, Some(reason));
        }
    }

    /// Decides the slot once its worker is gone. `exit` is the status when this supervisor
    /// started the process, and `None` for a process it only followed after a restart.
    /// `marker_left` is true when the pool still holds an occupancy record for this slot's state.
    pub fn finish(
        &mut self,
        exit: Option<i32>,
        marker_left: bool,
        stop_requested: bool,
        now: u64,
    ) -> Outcome {
        let failed = self.seen.creation_failed || exit.is_some_and(|code| code != 0);
        let outcome = if marker_left || self.seen.unconfirmed {
            Outcome::Parked(if self.seen.unconfirmed {
                "cleanup_unconfirmed"
            } else {
                "occupancy_record_left"
            })
        } else if self.seen.retired {
            Outcome::Freed {
                used: self.seen.claimed,
                failed,
                crashed: self.seen.cause == Some(Cause::Crashed),
                idle: !self.seen.creation_failed
                    && !self.seen.claimed
                    && self.seen.cause.is_none()
                    && !stop_requested,
            }
        } else if !self.seen.reserved
            && !self.seen.provisioned
            && (exit.is_some() || self.seen.stopped)
        {
            // A worker reserves its pool slot before it changes anything for a guest. One that
            // stopped earlier left nothing to clean up.
            Outcome::Freed {
                used: false,
                failed,
                crashed: false,
                idle: false,
            }
        } else if exit.is_none() {
            Outcome::Parked("lost_without_retirement")
        } else {
            Outcome::Parked("exited_without_retirement")
        };
        self.pid = None;
        let sandbox = self.sandbox.clone();
        match &outcome {
            Outcome::Freed { failed, .. } => {
                let reason = if let Some(reason) = &sandbox {
                    reason
                } else if *failed {
                    "worker_failed"
                } else if self.seen.retired {
                    "retired"
                } else {
                    "stopped_before_reserving"
                };
                self.set(State::Free, now, Some(reason));
            }
            Outcome::Parked(reason) => self.set(State::Parked, now, Some(reason)),
        }
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_hub_has_not_heard_waits_for_a_worker_with_a_link() {
        let mut rec = record();
        assert_eq!(rec.past_text(), None);
        let device = r#""device":"00000000-0000-0000-0000-00000000A001""#;
        let provisioned = format!(r#"{{"event":"provisioned",{device}}}"#);
        rec.apply(provisioned.as_bytes(), 2_000);
        rec.apply(br#"{"event":"boot_stalled","stage":"bootstatus"}"#, 122_000);
        assert_eq!(
            rec.past_text().as_deref(),
            Some("boot_stalled:122:00000000-0000-0000-0000-00000000A001:bootstatus")
        );
        // It ends without a link; the slot's next worker is told, and so is the one after.
        rec.note(PastEvent::Recovered, 200_000, None, None);
        rec.spawn(
            Start {
                id: "phone@1",
                recipe: "phone@1",
                platform: Some(Platform::Ios),
                warm: true,
                creates: false,
                boot: None,
            },
            201_000,
        );
        assert!(rec.past_text().unwrap().ends_with(",recovered:200::"));
        rec.apply(br#"{"event":"hub_connecting"}"#, 202_000);
        assert_eq!(rec.past.len(), 2);
        rec.apply(br#"{"event":"hub_connected"}"#, 203_000);
        assert_eq!(rec.past_text(), None);
        // With a link the worker tells the hub itself.
        rec.apply(br#"{"event":"boot_stalled","stage":"state"}"#, 400_000);
        assert_eq!(rec.past_text(), None);
    }

    #[test]
    fn only_the_slots_own_checked_simulator_reports_a_sandbox_pass() {
        let mut rec = record();
        let passed = br#"{"event":"simulator_sandbox_passed","device":"test"}"#;
        assert_eq!(rec.apply(passed, 1_500), None);
        rec.apply(br#"{"event":"provisioned","device":"test"}"#, 2_000);
        let starting = Some(Note::Took(Phase::Starting, 1_000));
        assert_eq!(rec.apply(br#"{"event":"started"}"#, 3_000), starting);
        rec.creates = true;
        rec.platform = Some(Platform::Android);
        assert_eq!(rec.apply(br#"{"event":"warmed"}"#, 3_000), starting);
        assert_eq!(rec.apply(passed, 3_100), None);
        rec.platform = Some(Platform::Ios);
        let other = br#"{"event":"simulator_sandbox_passed","device":"other"}"#;
        assert_eq!(rec.apply(other, 3_200), None);
        assert_eq!(rec.apply(passed, 3_300), Some(Note::SandboxChecked(None)));
        let timed =
            br#"{"event":"simulator_sandbox_passed","device":"test","reported_uptime_ns":"123"}"#;
        assert_eq!(
            rec.apply(timed, 3_350),
            Some(Note::SandboxChecked(Some(123)))
        );
        rec.apply(
            br#"{"event":"simulator_sandbox_failed","problem":"sandbox_test_reached"}"#,
            3_400,
        );
        assert_eq!(rec.apply(passed, 3_500), None);
    }

    #[test]
    fn a_slot_says_that_its_simulator_was_not_in_its_sandbox() {
        let failed = br#"{"event":"simulator_sandbox_failed","problem":"sandbox_test_reached","reported_uptime_ns":"456"}"#;
        let mut rec = record();
        assert!(!serde_json::to_string(&rec).unwrap().contains("sandbox"));
        assert_eq!(
            rec.apply(failed, 2_000),
            Some(Note::SandboxChecked(Some(456)))
        );
        assert_eq!(rec.apply(failed, 2_050), None);
        rec.apply(br#"{"event":"error","message":"x"}"#, 2_100);
        assert_eq!(rec.reason.as_deref(), Some("worker_error"));
        rec.apply(br#"{"event":"retired"}"#, 2_200);
        let outcome = rec.finish(Some(1), false, false, 2_300);
        assert!(matches!(outcome, Outcome::Freed { failed: true, .. }));
        assert_eq!(rec.state, State::Free);
        assert_eq!(rec.reason.as_deref(), Some("sandbox_test_reached"));
        // A device that has to be looked at says that first, and keeps the other.
        let mut left = record();
        left.apply(failed, 2_000);
        left.finish(Some(1), true, false, 2_300);
        assert_eq!(left.reason.as_deref(), Some("occupancy_record_left"));
        assert_eq!(left.sandbox.as_deref(), Some("sandbox_test_reached"));
        // The next worker of the slot starts without it, and nothing else a worker writes stays.
        left.spawn(
            Start {
                id: "phone@1",
                recipe: "phone@1",
                platform: Some(Platform::Ios),
                warm: true,
                creates: false,
                boot: None,
            },
            3_000,
        );
        assert_eq!(left.sandbox, None);
        left.apply(
            br#"{"event":"simulator_sandbox_failed","problem":"/Users/someone"}"#,
            3_100,
        );
        assert_eq!(left.sandbox, None);
    }

    #[test]
    fn a_slot_keeps_few_past_events_and_reads_those_of_a_later_version() {
        let mut rec = SlotRecord::default();
        for n in 0..20 {
            rec.note(PastEvent::PurgeFailed, 1_000 * n, None, None);
        }
        assert_eq!(rec.past.len(), 1);
        assert_eq!(rec.past[0].at, 19);
        for n in 0..20 {
            rec.note(PastEvent::Purged, 1_000, Some(format!("Test-{n}")), None);
        }
        assert_eq!(rec.past.len(), PAST_LIMIT);
        assert_eq!(rec.past[7].device.as_deref(), Some("Test-19"));
        let later: SlotRecord =
            serde_json::from_str(r#"{"past":[{"event":"moved","at":5}]}"#).unwrap();
        assert_eq!(later.past[0].event, PastEvent::Unknown);
        assert_eq!(later.past_text(), None);
        let earlier = serde_json::to_string(&SlotRecord::default()).unwrap();
        assert!(!earlier.contains("past") && !earlier.contains("refused"));
    }

    #[test]
    fn what_a_worker_refused_stands_until_a_later_one_finds_it_in_order() {
        let spawn = |rec: &mut SlotRecord, creates| {
            let start = Start {
                id: "phone@1",
                recipe: "phone@1",
                platform: Some(Platform::Ios),
                warm: true,
                creates,
                boot: None,
            };
            rec.spawn(start, 1_000);
        };
        let mut rec = record();
        rec.apply(br#"{"event":"root_rejected"}"#, 2_000);
        assert_eq!(rec.refused.as_deref(), Some("folder-open"));
        spawn(&mut rec, false);
        assert_eq!(rec.refused.as_deref(), Some("folder-open"));
        rec.apply(br#"{"event":"provisioned","device":"Test-1"}"#, 3_000);
        assert_eq!(rec.refused, None);

        // An open slot has looked at its folders, and not yet at the place for a device.
        for (line, left) in [
            ("root_rejected", None),
            ("sandbox_rejected", Some("device-set")),
        ] {
            rec.apply(format!(r#"{{"event":"{line}"}}"#).as_bytes(), 4_000);
            spawn(&mut rec, true);
            rec.apply(br#"{"event":"started"}"#, 5_000);
            assert_eq!(rec.refused.as_deref(), left);
        }
    }

    fn record() -> SlotRecord {
        let mut rec = SlotRecord::default();
        rec.spawn(
            Start {
                id: "phone@1",
                recipe: "phone@1",
                platform: Some(Platform::Ios),
                warm: true,
                creates: false,
                boot: None,
            },
            1_000,
        );
        rec.pid = Some(42);
        rec
    }

    #[test]
    fn a_worker_for_either_platform_is_one_of_them_from_its_place_in_the_pool_on() {
        let start = || Start {
            id: "create-any-0a1b2c3d",
            recipe: "create-any-0a1b2c3d",
            platform: None,
            warm: false,
            creates: true,
            boot: None,
        };
        let reserved = |rec: &mut SlotRecord, platform: &str| {
            let line = format!(r#"{{"event":"pool_reserved","platform":"{platform}"}}"#);
            rec.apply(line.as_bytes(), 2_000);
        };
        let mut rec = SlotRecord::default();
        rec.spawn(start(), 1_000);
        assert!(rec.ios_storage && rec.platform.is_none());
        reserved(&mut rec, "android");
        assert_eq!(rec.platform, Some(Platform::Android));
        // The next one is either again.
        rec.spawn(start(), 3_000);
        assert_eq!(rec.platform, None);
        reserved(&mut rec, "toaster");
        assert_eq!(rec.platform, None);
        // One for a single platform stays what it is.
        let mut rec = record();
        reserved(&mut rec, "android");
        assert_eq!(rec.platform, Some(Platform::Ios));
    }

    const ANDROID_PLACE: &str = r#"{"event":"pool_reserved","platform":"android","worker_generation":"00000000-0000-4000-8000-00000000B001","pool_slot":"1"}"#;
    const ANDROID_CLOSED: &str = r#"{"event":"slot_closed","platform":"android","worker_generation":"00000000-0000-4000-8000-00000000B001","pool_slot":"1"}"#;

    fn waiting_for_an_order() -> SlotRecord {
        // A stored slot from before the supervisor restarted. Swift took a
        // place for an iOS order but has not made a device for it.
        serde_json::from_str(
            r#"{
            "version":1,"state":"provisioning","creates":true,
            "baseline":"create-any-0a1b2c3d","recipe":"create-any-0a1b2c3d",
            "platform":"ios","generation":"00000000-0000-4000-8000-00000000A001",
            "pool_slot":"1","seen":{"started":true,"reserved":true}
        }"#,
        )
        .unwrap()
    }

    #[test]
    fn a_waiting_worker_can_reserve_again_for_the_other_platform() {
        let mut rec = waiting_for_an_order();
        rec.apply(ANDROID_PLACE.as_bytes(), 3_000);
        assert_eq!(rec.platform, Some(Platform::Android));
        let mut unused = rec.clone();
        unused.apply(ANDROID_CLOSED.as_bytes(), 4_000);
        assert!(matches!(
            unused.finish(None, false, false, 5_000),
            Outcome::Freed { .. }
        ));

        let made = r#"{"event":"provisioned","platform":"android","worker_generation":"00000000-0000-4000-8000-00000000B001","pool_slot":"1","device":"Fleet-CI-00000000-0000-4000-8000-00000000B002"}"#;
        let retired = made.replace("provisioned", "retired");
        feed(&mut rec, &[made, &retired], 4_000);
        assert!(matches!(
            rec.finish(None, false, false, 5_000),
            Outcome::Freed { .. }
        ));
    }

    #[test]
    fn only_a_new_place_for_a_flexible_unused_worker_can_change_platform() {
        let mut fixed = open();
        fixed.apply(RESERVED.as_bytes(), 2_000);
        let mut invalid = waiting_for_an_order();
        invalid.baseline = Some("create-any-0a1b2c3d@1".into());
        let mut made = waiting_for_an_order();
        made.apply(PROVISIONED.as_bytes(), 2_000);
        for mut rec in [fixed, invalid, made] {
            feed(&mut rec, &[ANDROID_PLACE, ANDROID_CLOSED], 3_000);
            assert_eq!(rec.platform, Some(Platform::Ios));
            assert_eq!(
                rec.finish(None, false, false, 4_000),
                Outcome::Parked("cleanup_unconfirmed")
            );
        }

        // Neither a close alone nor a conflicting platform for the same
        // generation proves that Swift gave back and took another place.
        for reserve in [false, true] {
            let mut rec = waiting_for_an_order();
            if reserve {
                rec.apply(ANDROID_PLACE.replace("B001", "a001").as_bytes(), 3_000);
            }
            rec.apply(ANDROID_CLOSED.replace("B001", "a001").as_bytes(), 3_000);
            assert_eq!(rec.platform, Some(Platform::Ios));
            assert_eq!(
                rec.finish(None, false, false, 4_000),
                Outcome::Parked("cleanup_unconfirmed")
            );
        }
    }

    fn feed(rec: &mut SlotRecord, lines: &[&str], now: u64) -> Vec<Note> {
        lines
            .iter()
            .filter_map(|line| rec.apply(line.as_bytes(), now))
            .collect()
    }

    #[test]
    fn a_device_that_did_not_become_quiet_is_marked_and_stays_usable() {
        for (line, quiet) in [
            (
                r#"{"event":"settle_ended","seconds":"41","quiet":"true"}"#,
                Some(true),
            ),
            (
                r#"{"event":"settle_ended","seconds":"300","quiet":"false"}"#,
                Some(false),
            ),
            (r#"{"event":"settle_ended"}"#, None),
        ] {
            let mut rec = record();
            feed(
                &mut rec,
                &[r#"{"event":"provisioned"}"#, r#"{"event":"started"}"#, line],
                4_000,
            );
            assert_eq!(rec.quiet, quiet, "{line}");
            assert_eq!(rec.state, State::Ready);
        }
    }

    /// A slot whose worker waits to make a device.
    fn open() -> SlotRecord {
        let mut rec = SlotRecord::default();
        rec.spawn(
            Start {
                id: "create-ios-0a1b2c3d",
                recipe: "create-ios-0a1b2c3d",
                platform: Some(Platform::Ios),
                warm: false,
                creates: true,
                boot: None,
            },
            1_000,
        );
        let lines = [
            r#"{"event":"supervision","version":"1"}"#,
            r#"{"event":"started"}"#,
        ];
        assert_eq!(feed(&mut rec, &lines, 2_000), vec![]);
        rec
    }

    const RESERVED: &str = r#"{"event":"pool_reserved","worker_generation":"00000000-0000-0000-0000-00000000A001","pool_slot":"2"}"#;
    const PROVISIONED: &str =
        r#"{"event":"provisioned","device":"00000000-0000-0000-0000-00000000A002"}"#;

    #[test]
    fn an_open_slot_waits_and_makes_a_device_that_is_ready_for_one_booking_alone() {
        let mut rec = open();
        assert_eq!(rec.state, State::Open);
        assert!(!rec.bookable());
        feed(&mut rec, &[r#"{"event":"hub_connected"}"#], 3_000);
        assert!(rec.bookable());
        // It waited an hour. That is no part of the time a device takes.
        let hour = 3_600_000;
        assert_eq!(feed(&mut rec, &[RESERVED], hour), vec![]);
        assert_eq!((rec.state, rec.bookable()), (State::Provisioning, false));
        assert_eq!(
            feed(&mut rec, &[PROVISIONED], hour + 4_000),
            vec![Note::Took(Phase::Provisioning, 4_000)]
        );
        assert_eq!(
            feed(&mut rec, &[r#"{"event":"warmed"}"#], hour + 34_000),
            vec![Note::Took(Phase::Starting, 30_000)]
        );
        assert_eq!((rec.state, rec.bookable()), (State::Starting, false));
        feed(&mut rec, &[r#"{"event":"claimed"}"#], hour + 35_000);
        assert_eq!(rec.state, State::Held);
        let end = [r#"{"event":"retiring"}"#, r#"{"event":"retired"}"#];
        feed(&mut rec, &end, hour + 60_000);
        assert!(matches!(
            rec.finish(Some(0), false, false, hour + 61_000),
            Outcome::Freed {
                used: true,
                failed: false,
                ..
            }
        ));
    }

    #[test]
    fn an_open_slot_that_made_nothing_is_free_and_one_that_cannot_say_so_is_parked() {
        let closed = r#"{"event":"slot_closed"}"#;
        // Ended while it waited, while a supervisor followed it that cannot see how it ended.
        let mut rec = open();
        feed(&mut rec, &[closed], 5_000);
        assert!(matches!(
            rec.finish(None, false, true, 6_000),
            Outcome::Freed { used: false, .. }
        ));
        // A cancelled booking: the place was taken and given back.
        let mut rec = open();
        feed(&mut rec, &[RESERVED, closed], 5_000);
        assert!(matches!(
            rec.finish(Some(0), false, false, 6_000),
            Outcome::Freed {
                used: false,
                failed: false,
                ..
            }
        ));
        assert_eq!(rec.state, State::Free);
        // Killed while it made one, and an end that says so while the pool still has its record.
        let mut rec = open();
        feed(&mut rec, &[RESERVED], 5_000);
        assert_eq!(
            rec.finish(Some(137), true, false, 6_000),
            Outcome::Parked("occupancy_record_left")
        );
        let mut rec = open();
        feed(&mut rec, &[RESERVED, PROVISIONED, closed], 5_000);
        assert!(matches!(
            rec.finish(Some(0), true, false, 6_000),
            Outcome::Parked(_)
        ));
        let mut rec = open();
        feed(&mut rec, &[RESERVED, PROVISIONED], 5_000);
        assert_eq!(
            rec.finish(Some(137), false, false, 6_000),
            Outcome::Parked("exited_without_retirement")
        );
    }

    #[test]
    fn a_close_cannot_contradict_provisioning_even_without_a_readable_device_id() {
        let close = RESERVED.replace("pool_reserved", "slot_closed");
        for made in [
            PROVISIONED,
            r#"{"event":"provisioned"}"#,
            r#"{"event":"provisioned","device":"other","pool_slot":"1"}"#,
            r#"{"event":"claimed"}"#,
        ] {
            let mut rec = open();
            feed(&mut rec, &[RESERVED, made, &close], 2_000);
            assert_eq!(
                rec.finish(None, false, false, 3_000),
                Outcome::Parked("cleanup_unconfirmed"),
                "{made}"
            );
        }
    }

    #[test]
    fn a_restart_does_not_turn_a_stop_or_a_withdrawal_into_a_creation_failure() {
        let close = RESERVED.replace("pool_reserved", "slot_closed");
        for (mut rec, stop) in [(record(), true), (open(), false)] {
            feed(
                &mut rec,
                &[RESERVED, &close, r#"{"event":"stopped"}"#],
                2_000,
            );
            let saved = serde_json::to_vec(&rec).unwrap();
            let mut followed: SlotRecord = serde_json::from_slice(&saved).unwrap();
            assert!(matches!(
                followed.finish(None, false, stop, 3_000),
                Outcome::Freed {
                    failed: false,
                    crashed: false,
                    ..
                }
            ));
        }
    }

    #[test]
    fn closing_a_failed_baseline_requires_the_original_reservation() {
        let close = RESERVED.replace("pool_reserved", "slot_closed");
        for line in [
            r#"{"event":"slot_closed"}"#.to_owned(),
            r#"{"event":"slot_closed","pool_slot":"2"}"#.to_owned(),
            close.replace("A001", "A002"),
            close.replace(r#""pool_slot":"2""#, r#""pool_slot":"1""#),
        ] {
            let mut rec = record();
            feed(&mut rec, &[RESERVED, &line], 2_000);
            assert_eq!(
                rec.finish(Some(1), false, false, 3_000),
                Outcome::Parked("cleanup_unconfirmed"),
                "{line}"
            );
        }
    }

    #[test]
    fn a_drain_asks_an_open_slot_to_close_and_lets_a_device_for_a_booking_be_finished() {
        let mut rec = open();
        assert_eq!(drain_step(&rec, 3_000, 60_000, 3_000), DrainStep::Release);
        feed(&mut rec, &[RESERVED, PROVISIONED], 3_000);
        assert_eq!(drain_step(&rec, 3_000, 60_000, 4_000), DrainStep::Wait);
        assert_eq!(drain_step(&rec, 3_000, 60_000, 63_000), DrainStep::Stop);
    }

    #[test]
    fn events_walk_a_slot_from_provisioning_to_free() {
        let mut rec = record();
        let notes = feed(
            &mut rec,
            &[
                r#"{"event":"supervision","version":"1"}"#,
                RESERVED,
                r#"{"event":"provisioned","device":"00000000-0000-0000-0000-00000000A002","worker_generation":"00000000-0000-0000-0000-00000000a001","pool_slot":"2","platform":"ios"}"#,
            ],
            4_000,
        );
        assert_eq!(notes, vec![Note::Took(Phase::Provisioning, 3_000)]);
        assert_eq!(rec.state, State::Starting);
        assert_eq!(rec.pool_slot.as_deref(), Some("2"));
        feed(&mut rec, &[r#"{"event":"started"}"#], 9_000);
        assert_eq!(rec.state, State::Ready);
        assert_eq!(
            feed(&mut rec, &[r#"{"event":"claimed"}"#], 10_000),
            vec![Note::Claimed]
        );
        assert_eq!(rec.state, State::Held);
        feed(
            &mut rec,
            &[
                r#"{"event":"retiring"}"#,
                r#"{"event":"retired"}"#,
                r#"{"event":"stopped"}"#,
            ],
            12_000,
        );
        assert_eq!(rec.state, State::Retiring);
        let outcome = rec.finish(Some(0), false, false, 13_000);
        assert_eq!(
            outcome,
            Outcome::Freed {
                used: true,
                failed: false,
                crashed: false,
                idle: false
            }
        );
        assert_eq!(rec.state, State::Free);
    }

    #[test]
    fn first_provisioning_cannot_change_the_reservation() {
        for conflict in [
            PROVISIONED.replace('}', r#","pool_slot":"1"}"#),
            PROVISIONED.replace('}', r#","worker_generation":"x"}"#),
            PROVISIONED.replace('}', r#","platform":"android"}"#),
        ] {
            let mut rec = record();
            feed(&mut rec, &[RESERVED], 2_000);
            assert_eq!(rec.apply(conflict.as_bytes(), 3_000), None, "{conflict}");
            assert!(rec.conflicting_provisioning(), "{conflict}");
            feed(&mut rec, &[PROVISIONED, r#"{"event":"retired"}"#], 4_000);
            assert_eq!(
                rec.finish(None, false, false, 5_000),
                Outcome::Parked("cleanup_unconfirmed"),
                "{conflict}"
            );
        }
    }

    #[test]
    fn repeated_provisioning_keeps_the_original_device_and_start_time() {
        let mut rec = record();
        feed(&mut rec, &[RESERVED, PROVISIONED], 2_000);
        feed(&mut rec, &[r#"{"event":"started"}"#], 3_000);
        let original = rec.clone();
        let same = PROVISIONED.replace("A002", "a002");
        assert!(feed(&mut rec, &[PROVISIONED, &same], 4_000).is_empty());
        assert_eq!(rec, original);
        feed(&mut rec, &[r#"{"event":"claimed"}"#], 4_100);
        let held = rec.clone();
        assert!(feed(&mut rec, &[PROVISIONED, &same], 4_500).is_empty());
        assert_eq!(rec, held);
        feed(&mut rec, &[r#"{"event":"retired"}"#], 5_000);
        assert!(matches!(
            rec.finish(None, false, false, 6_000),
            Outcome::Freed { .. }
        ));
    }

    #[test]
    fn repeated_provisioning_cannot_transfer_ownership_after_a_restart() {
        for conflict in [
            PROVISIONED.replace("A002", "B002"),
            PROVISIONED.replace('}', r#","pool_slot":"1"}"#),
            PROVISIONED.replace('}', r#","worker_generation":"other"}"#),
            PROVISIONED.replace('}', r#","platform":"android"}"#),
            r#"{"event":"provisioned"}"#.to_owned(),
            RESERVED.replace("A001", "B001"),
        ] {
            let mut rec = record();
            feed(&mut rec, &[RESERVED, PROVISIONED, &conflict], 2_000);
            assert_eq!(rec.device, None, "{conflict}");
            let saved = serde_json::to_vec(&rec).unwrap();
            let mut followed: SlotRecord = serde_json::from_slice(&saved).unwrap();
            feed(
                &mut followed,
                &[PROVISIONED, r#"{"event":"retired"}"#],
                3_000,
            );
            assert_eq!(followed.device, None, "{conflict}");
            assert_eq!(
                followed.finish(None, false, false, 4_000),
                Outcome::Parked("cleanup_unconfirmed"),
                "{conflict}"
            );
        }
    }

    #[test]
    fn retirement_cannot_free_another_reservation_or_device() {
        let legacy = r#"{"event":"retired"}"#;
        for line in [
            r#"{"event":"retired","worker_generation":"00000000-0000-0000-0000-00000000b001"}"#,
            r#"{"event":"retired","pool_slot":"1"}"#,
            r#"{"event":"retired","pool_slot":2}"#,
            r#"{"event":"retired","device":"00000000-0000-0000-0000-00000000a003"}"#,
            r#"{"event":"retired","platform":"android"}"#,
            r#"{"event":"slot_closed","worker_generation":null}"#,
            r#"{"event":"slot_closed"}"#,
        ] {
            let mut rec = record();
            feed(&mut rec, &[RESERVED, PROVISIONED, line, legacy], 2_000);
            assert!(!rec.seen.retired, "{line}");
            assert_eq!(
                rec.finish(Some(0), false, false, 3_000),
                Outcome::Parked("cleanup_unconfirmed"),
                "{line}"
            );
        }
        let mut rec = record();
        rec.platform = Some(Platform::Android);
        feed(&mut rec, &[RESERVED, PROVISIONED], 2_000);
        rec.device = Some("Fleet-CI-00000000-0000-4000-8000-00000000A002".into());
        rec.apply(
            br#"{"event":"retired","device":"Fleet-CI-00000000-0000-4000-8000-00000000a002"}"#,
            2_500,
        );
        assert!(!rec.seen.retired);
        assert!(matches!(
            rec.finish(None, false, false, 3_000),
            Outcome::Parked(_)
        ));

        let mut rec = record();
        feed(&mut rec, &[RESERVED, PROVISIONED, legacy, RESERVED], 2_000);
        assert!(!rec.seen.retired);
        assert!(matches!(
            rec.finish(None, false, false, 3_000),
            Outcome::Parked(_)
        ));
    }

    #[test]
    fn a_conflicting_retirement_is_not_an_exit_before_reserving() {
        for exit in [None, Some(0)] {
            let mut rec = open();
            rec.apply(br#"{"event":"retired","pool_slot":"2"}"#, 2_000);
            rec.apply(br#"{"event":"stopped"}"#, 2_100);
            assert_eq!(
                rec.finish(exit, false, false, 3_000),
                Outcome::Parked("cleanup_unconfirmed")
            );
        }
    }

    #[test]
    fn legacy_and_matching_retirements_still_free_their_slot() {
        for line in [
            r#"{"event":"retired"}"#,
            r#"{"event":"retired","worker_generation":"00000000-0000-0000-0000-00000000a001","pool_slot":"2","platform":"ios","device":"00000000-0000-0000-0000-00000000a002"}"#,
        ] {
            let mut rec = record();
            feed(&mut rec, &[RESERVED, PROVISIONED, line], 2_000);
            assert!(rec.seen.retired, "{line}");
            assert!(matches!(
                rec.finish(None, false, false, 3_000),
                Outcome::Freed { .. }
            ));
        }
        let mut rec = open();
        rec.apply(
            br#"{"event":"slot_closed","worker_generation":"00000000-0000-4000-8000-00000000a001"}"#,
            2_000,
        );
        assert!(matches!(
            rec.finish(None, false, false, 3_000),
            Outcome::Freed { .. }
        ));
    }

    #[test]
    fn only_a_confirmed_retirement_frees_a_slot_that_reserved_capacity() {
        let reserved = r#"{"event":"pool_reserved","worker_generation":"ab","pool_slot":"1"}"#;
        for (exit, lines, marker, expected) in [
            (
                Some(0),
                vec![reserved],
                false,
                Outcome::Parked("exited_without_retirement"),
            ),
            (
                Some(1),
                vec![reserved, r#"{"event":"cleanup_unconfirmed"}"#],
                false,
                Outcome::Parked("cleanup_unconfirmed"),
            ),
            (
                None,
                vec![reserved],
                false,
                Outcome::Parked("lost_without_retirement"),
            ),
            (
                Some(0),
                vec![reserved, r#"{"event":"retired"}"#],
                true,
                Outcome::Parked("occupancy_record_left"),
            ),
            (
                Some(1),
                vec![r#"{"event":"stopped"}"#],
                false,
                Outcome::Freed {
                    used: false,
                    failed: true,
                    crashed: false,
                    idle: false,
                },
            ),
            (
                Some(0),
                vec![
                    reserved,
                    r#"{"event":"worker_crashed"}"#,
                    r#"{"event":"retired"}"#,
                ],
                false,
                Outcome::Freed {
                    used: false,
                    failed: false,
                    crashed: true,
                    idle: false,
                },
            ),
            (
                Some(0),
                vec![reserved, r#"{"event":"retired"}"#],
                false,
                Outcome::Freed {
                    used: false,
                    failed: false,
                    crashed: false,
                    idle: true,
                },
            ),
        ] {
            let mut rec = record();
            feed(&mut rec, &lines, 2_000);
            assert_eq!(
                rec.finish(exit, marker, false, 3_000),
                expected,
                "{lines:?}"
            );
        }
    }

    #[test]
    fn garbage_and_foreign_values_are_counted_not_trusted() {
        let mut rec = record();
        let long = format!(
            r#"{{"event":"pool_reserved","worker_generation":"{}","pool_slot":"1/../2"}}"#,
            "a".repeat(200)
        );
        feed(
            &mut rec,
            &[
                "not json",
                "[1,2]",
                r#"{"no":"event"}"#,
                &long,
                r#"{"event":"surprise"}"#,
            ],
            2_000,
        );
        assert_eq!(rec.seen.garbage, 3);
        assert!(rec.seen.reserved);
        assert_eq!(rec.generation, None);
        assert_eq!(rec.pool_slot, None);
        assert_eq!(rec.state, State::Provisioning);
    }

    #[test]
    fn a_claim_cancels_a_pending_release() {
        let mut rec = record();
        feed(&mut rec, &[r#"{"event":"started"}"#], 2_000);
        rec.release_at = Some(2_500);
        feed(&mut rec, &[r#"{"event":"claimed"}"#], 3_000);
        assert_eq!(rec.release_at, None);
        assert_eq!(rec.state, State::Held);
    }

    #[test]
    fn a_drain_waits_a_minute_for_a_worker_that_may_have_just_started() {
        let mut slot = record();
        assert!(!may_be_starting(&slot, true, 1_000), "not unknown");
        slot.set(State::Unknown, 1_000, Some("worker_unknown"));
        for draining in [false, true] {
            assert!(may_be_starting(&slot, draining, 60_999));
            assert!(!may_be_starting(&slot, draining, 61_000));
        }
        // A clock that jumps back does not hold a drain up for as long as it jumped.
        slot.since = 10_000_000;
        assert!(!may_be_starting(&slot, true, 1_000));
        // Another process held the state and ended: nothing starts there.
        slot.set(State::Unknown, 1_000, Some("state_in_use"));
        slot.since = 1_000;
        assert!(!may_be_starting(&slot, true, 1_001));
        assert!(may_be_starting(&slot, false, 1_001));
    }

    #[test]
    fn every_drain_path_ends_and_a_retirement_is_never_interrupted() {
        let mut ready = record();
        feed(
            &mut ready,
            &[r#"{"event":"supervision"}"#, r#"{"event":"started"}"#],
            1_000,
        );
        // An unused device is asked to retire, again every 10 s, and stopped after the grace.
        assert_eq!(drain_step(&ready, 0, 60_000, 1_000), DrainStep::Release);
        ready.release_at = Some(1_000);
        assert_eq!(drain_step(&ready, 0, 60_000, 5_000), DrainStep::Wait);
        assert_eq!(drain_step(&ready, 0, 60_000, 11_000), DrainStep::Release);
        assert_eq!(drain_step(&ready, 0, 60_000, 60_000), DrainStep::Stop);
        // A device that never started is stopped at once.
        assert_eq!(drain_step(&record(), 0, 60_000, 1), DrainStep::Stop);
        // A held one keeps its lease during the grace.
        let mut held = ready.clone();
        feed(&mut held, &[r#"{"event":"claimed"}"#], 2_000);
        assert_eq!(drain_step(&held, 0, 60_000, 30_000), DrainStep::Wait);
        assert_eq!(drain_step(&held, 0, 60_000, 60_000), DrainStep::Stop);
        // After SIGTERM it gets five minutes, then the drain reports it and stops waiting.
        held.term_at = Some(60_000);
        assert_eq!(
            drain_step(&held, 0, 60_000, 60_000 + ABANDON_MS),
            DrainStep::Wait
        );
        assert_eq!(
            drain_step(&held, 0, 60_000, 61_000 + ABANDON_MS),
            DrainStep::Abandon
        );
        // A retirement that hangs is never signalled, only abandoned after grace and five minutes.
        let mut retiring = ready.clone();
        feed(&mut retiring, &[r#"{"event":"retiring"}"#], 2_000);
        assert_eq!(drain_step(&retiring, 0, 60_000, 60_000), DrainStep::Wait);
        assert_eq!(
            drain_step(&retiring, 0, 60_000, 61_000 + ABANDON_MS),
            DrainStep::Abandon
        );
    }

    #[test]
    fn a_started_device_is_bookable_only_while_the_hub_accepts_its_worker() {
        let mut rec = SlotRecord::default();
        feed(&mut rec, &[r#"{"event":"started"}"#], 1_000);
        assert_eq!(rec.state, State::Ready);
        assert!(!rec.bookable(), "no word from the hub yet");
        assert_eq!(
            feed(&mut rec, &[r#"{"event":"hub_connected"}"#], 2_000),
            vec![Note::Hub(HubLink::Connected)]
        );
        assert!(rec.bookable());
        assert_eq!(
            feed(&mut rec, &[r#"{"event":"hub_refused"}"#], 3_000),
            vec![Note::Hub(HubLink::Refused)]
        );
        assert!(!rec.bookable());
        assert_eq!(
            feed(&mut rec, &[r#"{"event":"hub_refused"}"#], 4_000),
            vec![]
        );
        assert_eq!(rec.state, State::Ready, "the device itself is still there");
    }
}

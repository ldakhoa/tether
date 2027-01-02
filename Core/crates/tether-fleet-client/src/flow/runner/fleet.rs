#[cfg(test)]
mod admission_tests;
mod external;
mod held;
pub(in crate::flow) use external::supervise_at_interval;
pub use external::{external, external_with_progress, while_held};
pub(in crate::flow) use held::{Held, Waited, refused as refused_as, with_device};
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tether_core::tools::{Tool, reach};
use tether_hub_link::administration::ended_message;
use tether_hub_link::agent::{
    ACTIVITY, DEVICE_STOPPED, Reply, Request, VIDEO_READ, VIDEO_START, VIDEO_STOP,
};
use tether_hub_link::{launch_defaults, metadata};
use tokio::runtime::{Builder, Runtime};
use tokio::time::{Instant, sleep_until, timeout};
use tokio_util::sync::CancellationToken;

use super::{
    Case, Driver, Flow, HUB_VARIABLES, Launches, Options, Problem, Recording, Runner, Step,
};
use crate::devices::Row;
use crate::fleet_mcp::devices::{Connection, OpenError, QueueWait, valid_image};
use crate::flow::{
    fleet::{Fleet, Selection, Unkept, group_queued},
    live, replay,
    video::{Capture, Publisher},
};
use crate::problem::exit_status;
use crate::session::exit;

const LOST: &str = "Fleet connection lost. Check the device state before repeating any input.";
const CANCELLED: &str = "Fleet run cancelled. Check the device state before repeating any input.";
const EXPIRED: &str = "Fleet admission timed out. Check the Mac's load and device limits.";
const BOOT_FAILED: &str =
    "The Mac could not boot the held device. Check Mac approval and fleet support.";
const BOOT_UNKNOWN: &str = "Boot result unknown. Release was not confirmed.";
const QUEUE_FULL: &str = "Fleet queue is full.";
const TAKEN: &str = "This device is in use, or its Mac has no room or is away. Try again later, or choose another device.";
const UNREACHED: &str = "Cannot reach the Fleet hub. No device was held.";
/// The hub's own sentence is printed beside this one.
const DECIDED: &str = "The hub did not admit this device request. No device was held.";
/// How long a claim may take apart from its wait in a queue: the hub's decision, then the Mac's.
const CLAIM: Duration = Duration::from_secs(25).saturating_add(metadata::LONGEST_DECISION);
/// How long a booked device may take to answer once it is attached.
const ATTACH: Duration = Duration::from_secs(25);
const NOT_ATTACHED: &str = "The new device for the next flow did not answer.";
const NO_NEW_DEVICE: &str = "The worker could not switch devices (--reset device), so it ran no more flows. See the message above.";
const REFUSED: &str = "Cannot hold this device. Check availability and the device control token.";
const INSTALL_NEEDS_APPROVAL: &str = "Build installation needs approval on the Mac, and nobody there could give it. Start that Mac's host with --allow install_app (for example tether serve --hub <origin> --fleet-agent-access --detached --allow install_app, or the same options on tether hub serve --join), or have someone at the Mac approve the install in Tether and choose Always.";
const INSTALL_DECLINED: &str = "The Mac declined the build installation, or the device hold ended. Ask the person at the Mac, or start its host with --allow install_app.";
const INSTALL_NO_ROOM: &str = "The Mac has less free disk space than it keeps free, so it did not install the build. Free some space on that Mac, or use another one.";
const INSTALL_FAILED: &str = "Build installation failed on the Mac. Check that the build is for this device (platform, architecture and minimum OS), and that the Mac allows installs: --allow install_app on a standalone host, or an approval in the Tether app.";

/// What to say about a device that the hub or the Mac did not give. The hub's own sentence, when
/// it decided against the claim, is printed first.
fn refused(error: &OpenError, label: &str) -> &'static str {
    if let Some(sentence) = error.decision() {
        diagnostic!("{label}: {sentence}");
        return DECIDED;
    }
    match error.refusal().code().map(exit_status) {
        Some(exit::NO_DEVICE) => TAKEN,
        Some(exit::UNREACHABLE) => UNREACHED,
        _ => REFUSED,
    }
}

/// Why the Mac did not install the build, with what to do about it, or `None` when it did.
fn install_problem(reply: &Reply) -> Option<&'static str> {
    match reply {
        Reply::Done { .. } => None,
        Reply::Failed { message } if message == tether_hub_link::agent::INSTALL_NEEDS_APPROVAL => {
            Some(INSTALL_NEEDS_APPROVAL)
        }
        // A worker's sentence says itself where its operator allows installs.
        Reply::Failed { message } if message == tether_hub_link::agent::INSTALL_NOT_ALLOWED => {
            Some(tether_hub_link::agent::INSTALL_NOT_ALLOWED)
        }
        Reply::Failed { message } if message == tether_hub_link::agent::INSTALL_DECLINED => {
            Some(INSTALL_DECLINED)
        }
        Reply::Failed { message } if message == tether_hub_link::agent::INSUFFICIENT_DISK => {
            Some(INSTALL_NO_ROOM)
        }
        _ => Some(INSTALL_FAILED),
    }
}

fn wait<Output>(
    runtime: &Runtime,
    stop: &CancellationToken,
    limit: Duration,
    timeout_message: &'static str,
    operation: impl Future<Output = Result<Output, impl Sized>>,
) -> Result<Output, &'static str> {
    let deadline = Instant::now() + limit;
    let result = runtime.block_on(async {
        if Instant::now() >= deadline {
            return Err(timeout_message);
        }
        tokio::select! {
            biased;
            _ = stop.cancelled() => Err(CANCELLED),
            _ = sleep_until(deadline) => Err(timeout_message),
            result = operation => result.map_err(|_| LOST),
        }
    });
    // A poll can span the deadline or cancellation. A buffered reply
    // must not authorize the next operation after a scheduling stall.
    if stop.is_cancelled() {
        Err(CANCELLED)
    } else if Instant::now() >= deadline {
        Err(timeout_message)
    } else {
        result
    }
}

fn request(tool: &str, arguments: Value) -> Request {
    Request {
        tool: tool.into(),
        arguments: arguments.as_object().unwrap().clone(),
    }
}

struct Alternates {
    release_unconfirmed: Arc<AtomicBool>,
    queued_at: Option<Instant>,
    initial: Mutex<VecDeque<Selection>>,
    // Keep sibling workers disjoint, including all of their alternatives.
    // Immediate admission never reuses an ID. An invalidated queued group
    // can rediscover its own IDs only at a new revision.
    assigned: Mutex<HashSet<String>>,
}

impl Alternates {
    async fn queue(
        &self,
        fleet: &Fleet,
        selection: &mut Selection,
        expires: Instant,
        label: &str,
    ) -> Result<Connection, &'static str> {
        let filters = fleet.grant_fields(selection)?;
        let baseline = filters.get("baseline").and_then(Value::as_str);
        let mut retired = HashMap::<String, HashSet<String>>::new();
        loop {
            let mut others = std::mem::take(&mut selection.alternatives);
            let choices = std::iter::once(&*selection)
                .chain(&others)
                .map(|s| Ok((s.row.id.as_str(), s.revision.as_deref().ok_or(REFUSED)?)))
                .collect::<Result<Vec<_>, &'static str>>()?;
            let mut additions = Vec::new();
            let grant = Connection::open_any(
                &fleet.dialer, &fleet.token, &choices, QueueWait::Automatic(expires), &filters,
                async || {
                    let excluded = self.assigned.lock().unwrap().clone();
                    let idle_only = choices.len() + additions.len() >= 4;
                    let rows = fleet.refresh_candidates(1, &excluded, idle_only, baseline).await.ok()?;
                    let mut assigned = self.assigned.lock().unwrap();
                    let fresh = rows.into_iter().find(|s| assigned.insert(s.row.id.clone()))?;
                    let pair = (fresh.row.id.clone(), fresh.revision.clone()?);
                    additions.push(fresh);
                    diagnostic!("{label}: added a queue candidate");
                    Some(pair)
                },
            ).await.map_err(|error| match error {
                OpenError::Refused(message, _) if message == tether_hub_link::agent::QUEUE_EXPIRED => EXPIRED,
                OpenError::Refused(message, _) if message == tether_hub_link::agent::QUEUE_FULL => QUEUE_FULL,
                error if error.decision().is_some() => refused(&error, label),
                _ => "Fleet grant unconfirmed. Check device state, revisions and hub support before retrying.",
            })?;
            if let Some((connection, index, cold)) = grant {
                others.extend(additions);
                if index > 0 {
                    std::mem::swap(selection, &mut others[index - 1]);
                }
                // Selected proves the hub dispatched only this target and
                // dropped its sibling tickets. Let other waiting workers
                // discover the unused devices under their own deadlines.
                // Never return an ambiguous attempt or the winner to the pool.
                let mut assigned = self.assigned.lock().unwrap();
                for unused in others {
                    assigned.remove(&unused.row.id);
                }
                selection.row.state = if cold { "shutdown" } else { "booted" }.into();
                return Ok(connection);
            }
            // The hub explicitly retired every ticket before dispatch.
            // Refresh at most once per second, using the original constraints.
            for (id, revision) in choices.into_iter().chain(
                additions
                    .iter()
                    .filter_map(|s| Some((s.row.id.as_str(), s.revision.as_deref()?))),
            ) {
                retired
                    .entry(id.into())
                    .or_default()
                    .insert(revision.into());
            }
            diagnostic!(
                "{label}: queue targets changed before dispatch, looking for a fresh match"
            );
            *selection =
                tokio::time::timeout_at(expires, self.replacement(fleet, &retired, baseline))
                    .await
                    .map_err(|_| EXPIRED)??;
        }
    }

    async fn replacement(
        &self,
        fleet: &Fleet,
        retired: &HashMap<String, HashSet<String>>,
        baseline: Option<&str>,
    ) -> Result<Selection, &'static str> {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let mut excluded = self.assigned.lock().unwrap().clone();
            excluded.retain(|id| !retired.contains_key(id));
            let rows = fleet
                .refresh_candidates(1, &excluded, false, baseline)
                .await
                .map_err(|_| "Cannot refresh the Fleet inventory.")?;
            // A sibling may have selected a new arrival during the request.
            let mut assigned = self.assigned.lock().unwrap();
            let mut available = rows
                .into_iter()
                .filter(|row| match retired.get(&row.row.id) {
                    Some(old) => row.revision.as_ref().is_some_and(|rev| !old.contains(rev)),
                    None => assigned.insert(row.row.id.clone()),
                });
            if let Some(mut first) = available.next() {
                first.alternatives = available.collect();
                return Ok(first);
            }
        }
    }

    fn next(
        &self,
        fleet: &Fleet,
        runtime: &Runtime,
        deadline: Instant,
        drained: &CancellationToken,
        refreshed: &mut bool,
        baseline: Option<&str>,
    ) -> Option<Selection> {
        {
            let mut initial = self.initial.lock().unwrap();
            if let Some(index) = initial
                .iter()
                .position(|next| next.baseline.as_deref() == baseline)
            {
                return initial.remove(index);
            }
        }
        if fleet.parallel.is_none() || std::mem::replace(refreshed, true) {
            return None;
        }
        // No locks across network I/O. Two workers can see the same new Mac.
        let excluded = self.assigned.lock().unwrap().clone();
        let rows = runtime.block_on(async {
            tokio::select! {
                biased;
                _ = fleet.stop.cancelled() => None,
                _ = drained.cancelled() => None,
                _ = sleep_until(deadline) => None,
                result = fleet.refresh_candidates(1, &excluded, false, baseline) => result.ok(),
            }
        })?;
        let mut assigned = self.assigned.lock().unwrap();
        rows.into_iter()
            .find(|row| assigned.insert(row.row.id.clone()))
    }
}

#[derive(Default)]
struct AdmissionTiming {
    grants: u32,
    to_grant: Duration,
    boot: Option<Duration>,
}

struct Device {
    timing: AdmissionTiming,
    release_unconfirmed: Arc<AtomicBool>,
    /// Unlike release_unconfirmed, this belongs to one hold, including its queued clips.
    lost_hold: CancellationToken,
    runtime: Runtime,
    stop: CancellationToken,
    connection: Option<Connection>,
    watch_id: Option<String>,
    video: Option<Capture>,
    flow: usize,
    /// False on an Android emulator, which takes no launch variables.
    takes_environment: bool,
    /// The longest one start may take on the device's Mac, in seconds.
    start_seconds: u64,
    /// The hub's line in the answer of a launch that failed, until the runner reads it.
    launch_note: Option<String>,
    /// Released on purpose, before the run's end, so that nothing more of it is shared.
    withheld: bool,
}

impl Device {
    fn hold(
        fleet: &Fleet,
        selection: &mut Selection,
        alternates: Option<&Alternates>,
        label: &str,
        drained: &CancellationToken,
        mut before_boot: impl FnMut(&mut Self) -> Result<(), &'static str>,
        mut unknown_boot: impl FnMut(),
    ) -> Result<Option<Self>, &'static str> {
        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "Cannot start the fleet worker.")?;
        let mut device = Self {
            timing: AdmissionTiming::default(),
            release_unconfirmed: alternates
                .map(|pool| pool.release_unconfirmed.clone())
                .unwrap_or_default(),
            lost_hold: CancellationToken::new(),
            runtime,
            stop: fleet.stop.clone(),
            connection: None,
            watch_id: None,
            video: None,
            flow: 0,
            takes_environment: true,
            start_seconds: selection.start_seconds,
            launch_note: None,
            withheld: false,
        };
        let started = alternates
            .and_then(|pool| pool.queued_at)
            .unwrap_or_else(Instant::now);
        // A positive budget covers the very first claim and local checks.
        // Zero permits one attempt, but its deadline already excludes retries.
        let timed = !fleet.admission_timeout.is_zero();
        let deadline = started + fleet.admission_timeout;
        let mut queued = None;
        if let Some(seconds) = fleet.queue_seconds
            && fleet.unkept.is_none()
        {
            let expires = started + Duration::from_secs(seconds);
            let pool = alternates.ok_or(REFUSED)?;
            queued = device.runtime.block_on(async {
                tokio::select! {
                    biased;
                    _ = fleet.stop.cancelled() => Err(CANCELLED),
                    _ = drained.cancelled() => Ok(None),
                    // A request dispatched before queue expiry can still be
                    // awaiting the Mac. Discovery never uses this extra time.
                    _ = sleep_until(deadline.min(expires + CLAIM)) => Err(EXPIRED),
                    result = pool.queue(fleet, selection, expires, label) => result.map(Some),
                }
            })?;
            if queued.is_none() {
                return Ok(None);
            }
        }
        let mut last = None;
        let mut refreshed = false;
        let mut granted = false;
        loop {
            let claim = if let Some(connection) = queued.take() {
                Some(Ok(connection))
            } else if let Some(unkept) = &fleet.unkept {
                let over = || {
                    fleet.stop.is_cancelled()
                        || drained.is_cancelled()
                        || (timed && Instant::now() >= deadline)
                };
                let claim = device.claim_unkept(fleet, unkept, selection, &over);
                if fleet.stop.is_cancelled() {
                    return Err(CANCELLED);
                }
                if drained.is_cancelled() {
                    return Ok(None);
                }
                Some(claim)
            } else {
                let row = &selection.row;
                device.runtime.block_on(async {
                    let connect = async {
                        if last.is_some() {
                            tokio::time::sleep(Duration::from_secs(2)).await;
                        }
                        if timed && Instant::now() >= deadline {
                            return Err(EXPIRED);
                        }
                        let filters = fleet.grant_fields(selection)?;
                        let open = Connection::open_selected(
                            &fleet.dialer,
                            &fleet.token,
                            &row.id,
                            selection.revision.as_deref(),
                            &filters,
                        );
                        timeout(CLAIM, open).await.map(Some).map_err(|_| REFUSED)
                    };
                    tokio::select! {
                        biased;
                        _ = fleet.stop.cancelled() => Err(CANCELLED),
                        _ = drained.cancelled() => Ok(None),
                        _ = sleep_until(deadline), if timed => Err(EXPIRED),
                        result = connect => result,
                    }
                })?
            };
            let row = &selection.row;
            // Only explicit admission responses may redirect a worker. A lost
            // connection or a boot attempt permanently rules out reselection.
            let available_elsewhere = match &claim {
                Some(Err(OpenError::Waiting(_))) => true,
                Some(Err(OpenError::Refused(message, _))) => {
                    message == tether_hub_link::agent::RESERVED
                }
                _ => false,
            } || (fleet.unkept.is_some()
                && matches!(&claim, Some(Err(error))
                    if error.refusal().code().map(exit_status) == Some(exit::NO_DEVICE)));
            if !granted
                && available_elsewhere
                && Instant::now() < deadline
                && let Some(pool) = alternates
            {
                let next = pool.next(
                    fleet,
                    &device.runtime,
                    deadline,
                    drained,
                    &mut refreshed,
                    selection.baseline.as_deref(),
                );
                if fleet.stop.is_cancelled() {
                    return Err(CANCELLED);
                }
                if drained.is_cancelled() {
                    return Ok(None);
                }
                if Instant::now() >= deadline {
                    return Err(EXPIRED);
                }
                if let Some(next) = next {
                    *selection = next;
                    diagnostic!("{label}: trying another matching device before dispatch.");
                    continue;
                }
            }
            let reason = match claim {
                None => return Ok(None),
                Some(Err(error @ OpenError::Refused(..))) => return Err(refused(&error, label)),
                Some(Err(OpenError::Waiting(reason))) => reason,
                Some(Ok(connection)) => {
                    fleet.note_metadata();
                    device.timing.grants += 1;
                    device.timing.to_grant = started.elapsed();
                    granted = true;
                    device.connection = Some(connection);
                    if drained.is_cancelled() {
                        return Ok(None);
                    }
                    if timed && Instant::now() >= deadline {
                        return Err(EXPIRED);
                    }
                    let tier = fleet
                        .service_tier
                        .as_ref()
                        .filter(|_| selection.chooses_tier);
                    if tier.is_none()
                        && let Some(asked) = &fleet.service_tier
                        && asked.name() != "stock"
                    {
                        diagnostic!(
                            "{label}: this device has no service tiers, so the run uses it as it is instead of {}. Pass --strict-tier to leave such devices out.",
                            asked.name()
                        );
                    }
                    if !row.is_shut_down() && tier.is_none() {
                        return Ok(Some(device));
                    }
                    // A retry gets a new lease. Check locality again before every boot request.
                    before_boot(&mut device)?;
                    if fleet.stop.is_cancelled() {
                        return Err(CANCELLED);
                    }
                    if drained.is_cancelled() {
                        return Ok(None);
                    }
                    // Another device may have been selected since.
                    device.start_seconds = selection.start_seconds;
                    let mut boot = request("boot_device", json!({"admission":"immediate"}));
                    if let Some(tier) = tier {
                        boot.arguments.insert("serviceTier".into(), json!(tier));
                    }
                    // An absent reply cannot distinguish a lost request from a
                    // completed boot. Only an explicit Waiting permits retry.
                    let boot_start = Instant::now();
                    if timed && boot_start >= deadline {
                        return Err(EXPIRED);
                    }
                    match device.exchange(&boot).inspect_err(|_| {
                        unknown_boot();
                        diagnostic!("{BOOT_UNKNOWN}");
                    })? {
                        Reply::Done { .. } => {
                            device.timing.boot = Some(boot_start.elapsed());
                            return Ok(Some(device));
                        }
                        // This device is deleted once it is let go: ask again on the same hold.
                        Reply::Waiting { reason } if fleet.unkept.is_some() => {
                            device.timing.grants -= 1;
                            queued = device.connection.take();
                            std::thread::sleep(Duration::from_secs(2));
                            reason
                        }
                        Reply::Waiting { reason } => {
                            device.release()?;
                            reason
                        }
                        Reply::Failed { message }
                            if message == tether_hub_link::agent::START_STORAGE_FAILURE =>
                        {
                            return Err(tether_hub_link::agent::START_STORAGE_FAILURE);
                        }
                        Reply::Failed { message }
                            if message == tether_hub_link::agent::SERVICE_TIER_UNAVAILABLE =>
                        {
                            return Err(tether_hub_link::agent::SERVICE_TIER_UNAVAILABLE);
                        }
                        _ => return Err(BOOT_FAILED),
                    }
                }
            };
            if last != Some(reason) {
                diagnostic!("{label}: waiting for admission. {reason}");
                last = Some(reason);
            }
            if Instant::now() >= deadline {
                return Err(EXPIRED);
            }
        }
    }

    /// Books one of the devices of `selection` with retention `none` and attaches it.
    fn claim_unkept(
        &self,
        fleet: &Fleet,
        unkept: &Unkept,
        selection: &mut Selection,
        over: &dyn Fn() -> bool,
    ) -> Result<Connection, OpenError> {
        let booked = fleet
            .book_unkept(unkept, selection, over)
            .map_err(|problem| {
                OpenError::Refused(problem.message().to_owned(), Some(problem.refusal.clone()))
            })?;
        let connection = self.runtime.block_on(async {
            let open = Connection::open_booking(
                &fleet.dialer,
                &fleet.token,
                &booked.id,
                &selection.row.id,
                &booked.revision,
            );
            tokio::select! {
                biased;
                _ = fleet.stop.cancelled() => Err(CANCELLED.into()),
                result = timeout(CLAIM, open) => result.unwrap_or_else(|_| Err(REFUSED.into())),
            }
        });
        if connection.is_err() {
            fleet.cancel_booking(&booked.id);
        }
        connection
    }

    /// Puts another disposable device like `held`, ready for the next flow, in the place of this
    /// one. This one is released only then, and stays when any of it fails. Answers with the new
    /// device and, for a live run, the link to watch it.
    fn renew(
        &mut self,
        fleet: &Fleet,
        held: &Selection,
        live: bool,
    ) -> Result<(Selection, Option<String>), String> {
        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "Cannot start the fleet worker.")?;
        let (booking, selection) = fleet
            .fresh(held)
            .map_err(|problem| problem.message().to_owned())?;
        let mut next = Self {
            timing: AdmissionTiming::default(),
            release_unconfirmed: self.release_unconfirmed.clone(),
            lost_hold: CancellationToken::new(),
            runtime,
            stop: fleet.stop.clone(),
            connection: None,
            watch_id: None,
            video: None,
            flow: 0,
            takes_environment: !selection.row.platform.eq_ignore_ascii_case("android"),
            start_seconds: selection.start_seconds,
            launch_note: None,
            withheld: false,
        };
        let url = match next.attach(fleet, &booking, &selection, live) {
            Ok(url) => url,
            Err(message) => {
                drop(next);
                fleet.drop_fresh(&booking);
                return Err(message.into());
            }
        };
        // The previous hold may have gone idle during setup. A closed stream
        // cannot confirm release. On either error, dropping next releases the
        // prepared replacement without running a step on it.
        if let Some(connection) = &mut self.connection {
            let ended = connection.end_within(Duration::from_millis(100));
            if self.runtime.block_on(ended).is_some() {
                self.lose_hold();
                return Err(LOST.into());
            }
        }
        self.release()?;
        *self = next;
        Ok((selection, url))
    }

    /// Attaches the booked device, starts it when needed, and prepares it as the first one was.
    fn attach(
        &mut self,
        fleet: &Fleet,
        booking: &str,
        selection: &Selection,
        live: bool,
    ) -> Result<Option<String>, &'static str> {
        let revision = selection.revision.as_deref().ok_or(REFUSED)?;
        let open = Connection::open_booking(
            &fleet.dialer,
            &fleet.token,
            booking,
            &selection.row.id,
            revision,
        );
        let opened = wait(&self.runtime, &self.stop, ATTACH, NOT_ATTACHED, open);
        self.connection = Some(opened.map_err(|message| match message {
            CANCELLED => CANCELLED,
            _ => NOT_ATTACHED,
        })?);
        let tier = (fleet.service_tier.as_ref()).filter(|_| selection.chooses_tier);
        if selection.row.is_shut_down() || tier.is_some() {
            let mut boot = request("boot_device", json!({"admission":"immediate"}));
            if let Some(tier) = tier {
                boot.arguments.insert("serviceTier".into(), json!(tier));
            }
            let started = Instant::now();
            loop {
                let message = match self.exchange(&boot)? {
                    Reply::Done { .. } => break,
                    // The Mac started nothing: it has no room now.
                    Reply::Waiting { .. } if started.elapsed() < fleet.admission_timeout => {
                        self.runtime.block_on(async {
                            tokio::select! {
                                _ = self.stop.cancelled() => {}
                                _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                            }
                        });
                        if self.stop.is_cancelled() {
                            return Err(CANCELLED);
                        }
                        continue;
                    }
                    Reply::Waiting { .. } => return Err(EXPIRED),
                    Reply::Failed { message } => message,
                    _ => String::new(),
                };
                return Err([
                    tether_hub_link::agent::START_STORAGE_FAILURE,
                    tether_hub_link::agent::SERVICE_TIER_UNAVAILABLE,
                ]
                .into_iter()
                .find(|known| message == *known)
                .unwrap_or(BOOT_FAILED));
            }
        }
        // Not the token that says that no flow is left: this device is for one.
        self.prepare(fleet, &CancellationToken::new())?;
        if live {
            self.share(fleet).map(Some)
        } else {
            Ok(None)
        }
    }

    // A recorder can refuse a clip without affecting the hold. An explicit
    // end or an out-of-sequence video reply makes this connection unusable,
    // even when the peer has not yet closed it.
    fn still_held(tool: &str, reply: &Reply) -> bool {
        match (tool, reply) {
            (_, Reply::Failed { message }) => {
                message != DEVICE_STOPPED
                    && message.as_str() != ended_message(None)
                    && !message.starts_with(&ended_message(Some("")))
            }
            (VIDEO_START, Reply::Done { text }) => {
                matches!(text.as_str(), "video-started" | "video-no-keyframe")
            }
            (VIDEO_STOP, Reply::FlowVideo { .. }) | (VIDEO_READ, Reply::VideoChunk { .. }) => true,
            (VIDEO_START | VIDEO_STOP | VIDEO_READ, _) => false,
            _ => true,
        }
    }

    fn lose_hold(&mut self) {
        self.lost_hold.cancel();
        self.release_unconfirmed.store(true, Ordering::Relaxed);
        self.connection = None;
    }

    /// Reporting a result can take long enough for the hub to end the idle hold.
    /// Poll the control stream before sending the staged screenshot, without a device request.
    fn can_share_screen(&mut self) -> bool {
        let Some(connection) = &mut self.connection else {
            return false;
        };
        let ended = connection.end_within(Duration::from_millis(5));
        if self.runtime.block_on(ended).is_some() {
            self.lose_hold();
            return false;
        }
        !self.stop.is_cancelled() && !self.withheld
    }

    fn exchange(&mut self, request: &Request) -> Result<Reply, &'static str> {
        let connection = self.connection.as_mut().ok_or(LOST)?;
        let seconds = match request.tool.as_str() {
            "install_app" => 325,
            "boot_device" => request.boot_client_limit(self.start_seconds).as_secs(),
            _ => 205,
        };
        let time = self.video.as_ref().map(Capture::elapsed);
        let result = wait(
            &self.runtime,
            &self.stop,
            Duration::from_secs(seconds),
            LOST,
            connection.replay_observing(request, |reply| {
                if let (Some(video), Some(time)) = (&mut self.video, time) {
                    video.gesture(request, reply, time);
                }
            }),
        );
        if !result
            .as_ref()
            .is_ok_and(|reply| Self::still_held(&request.tool, reply))
        {
            self.lose_hold();
        }
        result
    }

    fn start_video(&mut self, publisher: &Publisher, index: usize) {
        let Ok(file) = tempfile::tempfile() else {
            return publisher.failed();
        };
        match self.exchange(&request(VIDEO_START, json!({}))) {
            Ok(Reply::Done { text }) if text == "video-started" => {
                self.video = Some(Capture::new(file))
            }
            Ok(Reply::Done { text }) if text == "video-no-keyframe" => {
                publisher.no_keyframe(index, file)
            }
            _ => publisher.failed(),
        }
    }

    fn stop_video(&mut self, publisher: Option<&Publisher>) -> Option<(Capture, u64, bool)> {
        let clip = self.video.take()?;
        if let Ok(Reply::FlowVideo { bytes, limited }) =
            self.exchange(&request(VIDEO_STOP, json!({})))
        {
            return Some((clip, bytes, limited));
        }
        if let Some(publisher) = publisher
            && !self.stop.is_cancelled()
        {
            publisher.failed();
        }
        None
    }

    fn video_chunk(&mut self, seq: u64) -> Option<String> {
        match self.exchange(&request(VIDEO_READ, json!({"seq":seq}))) {
            Ok(Reply::VideoChunk { data }) => Some(data),
            _ => None,
        }
    }

    fn prepare(&mut self, fleet: &Fleet, drained: &CancellationToken) -> Result<(), &'static str> {
        let mut args = fleet.build.as_ref().map_or_else(
            || json!({}),
            |build| json!({"buildId":build.id, "bundle_id":build.bundle}),
        );
        if fleet.requires_ios {
            args["requiresIos"] = json!(true);
        }
        if !fleet.app_control.is_empty() {
            args["appControl"] = json!(true);
        }
        if fleet.network {
            args["network"] = json!(true);
        }
        match self.exchange(&request("check_flow", args))? {
            Reply::Done { text } if text == "flow-ready" => {}
            Reply::Failed { message } => {
                if let Some(sentence) = crate::flow::replay::known_refusal("check_flow", &message) {
                    return Err(sentence);
                }
                let mut named = fleet.app_control.clone();
                named.extend(fleet.network.then_some("network"));
                if !named.is_empty() {
                    // A hub that does not know the steps refuses the check as an unknown build.
                    diagnostic!(
                        "This flow uses {}. The hub and the Mac must both be new enough for them.",
                        named.join(", ")
                    );
                    return Err(
                        "Fleet readiness check failed. The hub or the Mac may be too old for the steps named above: update them or remove those steps.",
                    );
                }
                return Err("Fleet readiness check failed. Check the hold, build and platform.");
            }
            _ => return Err("Fleet readiness check failed. Check the hold, build and platform."),
        }
        if fleet.network {
            self.flow_network(None)?;
        }
        if let Some(build) = &fleet.build
            && build.install
            && !drained.is_cancelled()
        {
            let reply = self.exchange(&request("install_app", json!({"buildId":build.id})))?;
            if let Some(problem) = install_problem(&reply) {
                return Err(problem);
            }
            let proof = Request::check_installation(build.id, &build.bundle);
            if !matches!(self.exchange(&proof)?, Reply::Done { text } if text == "build-ready") {
                return Err(
                    "Cannot confirm the installed build on this hold. Check the device and Mac host version. No flow steps ran.",
                );
            }
        }
        Ok(())
    }

    /// Checks that the Mac can cut this device's network (`None`), cuts it or brings it back.
    fn flow_network(&mut self, offline: Option<bool>) -> Result<(), &'static str> {
        let answer = match self.exchange(&replay::network_request(offline))? {
            Reply::Done { text } => Ok(text),
            Reply::Failed { message } => Err(message),
            _ => Ok(String::new()),
        };
        replay::network_confirmed(offline, answer.as_deref().map_err(String::as_str))
    }

    fn share(&mut self, fleet: &Fleet) -> Result<String, &'static str> {
        let connection = self.connection.as_mut().ok_or(LOST)?;
        let (id, url) = wait(
            &self.runtime,
            &self.stop,
            Duration::from_secs(15),
            LOST,
            connection.share(&fleet.dialer, false, false),
        )
        .map_err(|_| {
            self.lose_hold();
            "Live sharing failed. Check the hub and Mac watch limits."
        })?;
        self.watch_id = Some(id);
        Ok(url)
    }

    fn release(&mut self) -> Result<(), &'static str> {
        if let Some(mut connection) = self.connection.take() {
            let disconnect = request("disconnect_device", json!({}));
            if !matches!(
                wait(
                    &self.runtime,
                    &CancellationToken::new(),
                    Duration::from_secs(5),
                    LOST,
                    connection.request(&disconnect)
                ),
                Ok(Reply::Released)
            ) {
                self.lose_hold();
                return Err("The Mac did not confirm device release; closing the connection.");
            }
        }
        Ok(())
    }
}

/// What the Mac's failure means for a step. Only a reason this client knows says that nothing
/// was sent; after any other one an action may have reached the device.
fn failed_reply(tool: Tool, message: &str) -> Problem {
    if let Some(reason) = reach::refusal(message) {
        return Problem::before_touch(reason);
    }
    let unexplained = if tool.annotations().read_only {
        "Fleet operation failed. Check Mac approval and the device hold."
    } else {
        "Fleet operation failed, and the action may have reached the device. Check the device, Mac approval and the hold before repeating it."
    };
    Problem::environment(
        crate::flow::replay::known_refusal(tool.name(), message).unwrap_or(unexplained),
    )
}

impl Drop for Device {
    fn drop(&mut self) {
        if let Err(message) = self.release() {
            diagnostic!("{message}");
        }
    }
}

impl Driver for Device {
    const CAN_BATCH: bool = false;
    const HOLD_ENDS_OFFLINE: bool = true;

    fn network(&mut self, offline: bool) -> Result<(), Problem> {
        if self.withheld && !offline {
            // The device was released, and its Mac brings it back.
            return Ok(());
        }
        (self.flow_network(Some(offline))).map_err(Problem::environment)
    }

    fn takes_launch_environment(&self) -> bool {
        self.takes_environment
    }

    fn connection_loss(&self) -> Option<&'static str> {
        (self.connection.is_none() && !self.withheld && !self.stop.is_cancelled()).then_some(LOST)
    }

    fn refused_launch_note(&mut self) -> Option<String> {
        self.launch_note.take()
    }

    /// Releases the device: that also closes a live view, which nothing else ends, and its Mac
    /// throws away the video of the flow.
    fn withhold(&mut self) {
        self.withheld = true;
        self.watch_id = None;
        self.video = None;
        if let Err(message) = self.release() {
            diagnostic!("{message}");
        }
    }

    fn perform(&mut self, tool: Tool, args: Value, _: bool) -> Result<Value, Problem> {
        let operation = replay::fleet_request(tool, args)
            .ok_or_else(|| Problem::environment("Unsupported fleet operation."))?;
        match self.exchange(&operation).map_err(Problem::environment)? {
            Reply::Done { text } if tool != Tool::Screenshot => {
                Ok(json!({"content":[{"type":"text","text":text}]}))
            }
            Reply::Image { mime, data }
                if tool == Tool::Screenshot && valid_image(&mime, &data) =>
            {
                Ok(json!({"content":[{"type":"image","mimeType":mime,"data":data}]}))
            }
            Reply::Failed { message } => {
                if tool == Tool::LaunchApp {
                    self.launch_note = launch_defaults::note_in(&message).map(str::to_owned);
                }
                Err(failed_reply(tool, &message))
            }
            _ => Err(Problem::environment(
                "Unexpected response from the fleet device.",
            )),
        }
    }

    fn activity(
        &mut self,
        number: usize,
        step: &Step,
        outcome: Option<bool>,
    ) -> Result<(), Problem> {
        if outcome.is_none()
            && let Some(video) = &mut self.video
        {
            video.step();
        }
        if self.watch_id.is_none() {
            return Ok(());
        }
        let mut event = live::step_event(self.flow, number, step);
        if let Some(passed) = outcome {
            live::finish_event(&mut event, step, passed);
        }
        match self
            .exchange(&request(ACTIVITY, event))
            .map_err(Problem::environment)?
        {
            Reply::Done { .. } => Ok(()),
            _ => Err(Problem::environment(
                "Could not report live fleet activity.",
            )),
        }
    }
}

/// A disposable host can disappear between retirement and the next boot.
/// Poll for initial inventory. Once tickets are submitted, only a definitive
/// pre-dispatch invalidation can authorize another discovery.
fn discover(
    fleet: &Fleet,
    count: usize,
    started: Option<Instant>,
) -> Result<Vec<Selection>, String> {
    let Some((start, seconds)) = started.zip(fleet.queue_seconds) else {
        return fleet.devices(count).map_err(String::from);
    };
    let deadline = start + Duration::from_secs(seconds);
    let runtime = Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Cannot start fleet discovery.")?;
    runtime.block_on(async {
        let excluded = HashSet::new();
        let find = async {
            loop {
                let rows = fleet
                    .refresh(count, &excluded)
                    .await
                    .map_err(|error| format!("cannot list fleet devices: {error}"))?;
                if !rows.is_empty() {
                    return Ok(rows);
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        };
        tokio::select! {
            biased;
            _ = fleet.stop.cancelled() => Err(CANCELLED.into()),
            _ = sleep_until(deadline) => Err(EXPIRED.into()),
            result = find => result,
        }
    })
}

pub(in crate::flow) fn run_fleet(
    flows: &[Flow],
    cases: &mut [Case],
    options: Options<'_>,
    fleet: Fleet,
    recording: &mut Recording,
) {
    let mut pending = VecDeque::new();
    for (index, (flow, case)) in flows.iter().zip(cases).enumerate() {
        if flow.skip {
            recording.result(index, case, None, None);
        } else {
            pending.push_back((index, flow, case));
        }
    }
    if fleet.live && options.private {
        diagnostic!("live sharing disabled because a flow uses secrets");
    }
    if pending.is_empty() {
        return;
    }
    let queued_at = fleet.queue_seconds.map(|_| Instant::now());
    let mut devices = match discover(&fleet, pending.len(), queued_at) {
        Ok(devices) => devices,
        Err(message) => {
            for (index, _, case) in pending {
                case.fail(Problem::environment(&message));
                recording.result(index, case, None, None);
            }
            return;
        }
    };
    let workers = fleet
        .parallel
        .unwrap_or(1)
        .min(devices.len())
        .min(pending.len());
    let assigned = devices.iter().map(|d| d.row.id.clone()).collect();
    if fleet.queue_seconds.is_some() {
        group_queued(&mut devices, workers);
    }
    let alternates = Alternates {
        release_unconfirmed: Arc::default(),
        queued_at,
        assigned: Mutex::new(assigned),
        initial: Mutex::new(devices.split_off(workers).into()),
    };
    let ci = recording.ci;
    let exposed = recording.exposed.clone();
    let recording = Mutex::new(recording);
    let queue = Mutex::new(pending);
    let drained = CancellationToken::new();
    let failure = Mutex::new("No available fleet device remained to run this flow.");
    std::thread::scope(|scope| {
        for (slot, mut selection) in devices.into_iter().enumerate() {
            let alternates = &alternates;
            let (fleet, queue, recording, failure) = (&fleet, &queue, &recording, &failure);
            let (drained, exposed) = (&drained, &exposed);
            scope.spawn(move || {
                let mut label = format!("Device {}", slot + 1);
                let mut prepare = || {
                    let held = Device::hold(
                        fleet,
                        &mut selection,
                        Some(alternates),
                        &label,
                        drained,
                        |_| Ok(()),
                        || {},
                    );
                    if !options.private {
                        label.push_str(&format!(" ({})", selection.row.name));
                    }
                    let Some(mut device) = held? else {
                        return Ok(None);
                    };
                    if drained.is_cancelled() {
                        return Ok(None);
                    }
                    device.prepare(fleet, drained)?;
                    if drained.is_cancelled() {
                        return Ok(None);
                    }
                    if fleet.live && !options.private && !exposed.is_cancelled() {
                        let url = device.share(fleet)?;
                        if !ci {
                            diagnostic!("watch {label}: {url}");
                        }
                    }
                    Ok::<_, &'static str>(Some(device))
                };
                let driver = match prepare() {
                    Ok(Some(mut device)) => {
                        device.takes_environment =
                            !selection.row.platform.eq_ignore_ascii_case("android");
                        device
                    }
                    Ok(None) => return,
                    Err(message) => {
                        diagnostic!("{label}: {message}");
                        *failure.lock().unwrap() = message;
                        return;
                    }
                };
                let mut runner = Runner {
                    driver,
                    watch: None,
                    within: options.within,
                    private: options.private,
                    typing: options.typing,
                    cancelled: Some(&fleet.stop),
                    secrets: options.secrets,
                    launches: Launches {
                        exposed: exposed.clone(),
                        ..Launches::default()
                    },
                    offline: false,
                    stranded: false,
                };
                recording.lock().unwrap().device(
                    slot,
                    &selection.row,
                    runner.driver.watch_id.as_deref(),
                );
                let mut first = true;
                while !fleet.stop.is_cancelled() && !exposed.is_cancelled() {
                    let (index, flow, case) = {
                        let mut pending = queue.lock().unwrap();
                        let Some(next) = pending.pop_front() else {
                            break;
                        };
                        if pending.is_empty() {
                            drained.cancel();
                        }
                        next
                    };
                    if !std::mem::take(&mut first) && fleet.reset_device.is_some() {
                        let live = fleet.live && !options.private && !exposed.is_cancelled();
                        let url = match runner.driver.renew(fleet, &selection, live) {
                            Ok((next, url)) => {
                                selection = next;
                                url
                            }
                            Err(message) => {
                                diagnostic!("{label}: {message}");
                                case.fail(Problem::environment(&message));
                                (recording.lock().unwrap()).result(index, case, None, None);
                                *failure.lock().unwrap() = NO_NEW_DEVICE;
                                break;
                            }
                        };
                        let id = selection.row.id.clone();
                        alternates.assigned.lock().unwrap().insert(id);
                        label = format!("Device {}", slot + 1);
                        if !options.private {
                            label.push_str(&format!(" ({})", selection.row.name));
                        }
                        diagnostic!("{label}: a new device for the next flow");
                        if let Some(url) = url.filter(|_| !ci) {
                            diagnostic!("watch {label}: {url}");
                        }
                        // The first launch on a new device is a first launch again.
                        runner.launches = Launches {
                            exposed: exposed.clone(),
                            ..Launches::default()
                        };
                        let watch = runner.driver.watch_id.as_deref();
                        (recording.lock().unwrap()).device(slot, &selection.row, watch);
                    }
                    let row = &selection.row;
                    runner.driver.flow = index + 1;
                    if fleet.parallel.is_some() {
                        case.device = Some(label.clone());
                    }
                    let (share, video) = {
                        let mut report = recording.lock().unwrap();
                        report.start(index, slot, row);
                        (
                            report.capture_screen(),
                            report.video(&runner.driver.lost_hold),
                        )
                    };
                    let clean = flow.clear_targets().next().is_some();
                    let prepared = if row.is_emulator() || clean {
                        replay::prepare_device(
                            &fleet.stop,
                            &mut |request| match runner.driver.exchange(&request)? {
                                Reply::Done { text } => Ok(text),
                                _ => Err(replay::NETWORK_FAILURE),
                            },
                            clean,
                        )
                    } else {
                        Ok(())
                    };
                    if prepared.is_ok()
                        && let Some(publisher) = &video
                    {
                        runner.driver.start_video(publisher, index);
                    }
                    // A refused recording is optional. Losing the hold during setup
                    // ends this flow before there is a first step to report.
                    if let Some(reason) = runner
                        .driver
                        .connection_loss()
                        .or(prepared.err())
                        .or_else(|| fleet.stop.is_cancelled().then_some(CANCELLED))
                    {
                        case.fail(Problem::environment(reason));
                        recording
                            .lock()
                            .unwrap()
                            .result(index, case, Some(row), None);
                        *failure.lock().unwrap() = reason;
                        break;
                    }
                    let mut screenshot = runner.run_flow(index, flow, case, options, share);
                    let stopped = runner.driver.stop_video(video.as_ref());
                    // Stopping the video can lose this hold after the screen was captured.
                    // Other slots still have their own holds.
                    if share && screenshot.is_some() && runner.driver.connection_loss().is_some() {
                        screenshot = None;
                        case.screenshot_missed = Some("connection-lost");
                    }
                    let publisher = {
                        let mut report = recording.lock().unwrap();
                        case.video_pending =
                            stopped.is_some() && report.video(&runner.driver.lost_hold).is_some();
                        report.result_while_held(
                            index,
                            case,
                            Some(row),
                            screenshot.as_ref(),
                            || runner.driver.can_share_screen(),
                        );
                        if share
                            && screenshot.is_some()
                            && runner.driver.connection_loss().is_some()
                        {
                            case.screenshot_missed = Some("connection-lost");
                        }
                        // An unacknowledged result cannot own a new recording.
                        report.video(&runner.driver.lost_hold)
                    };
                    if exposed.is_cancelled() {
                        // The other devices stop too, also one that still waits for its turn.
                        drained.cancel();
                        break;
                    }
                    if let (Some((clip, bytes, limited)), Some(publisher)) = (stopped, publisher)
                        && clip
                            .collect(&publisher, index, bytes, limited, |seq| {
                                runner.driver.video_chunk(seq)
                            })
                            .is_none()
                        && !fleet.stop.is_cancelled()
                    {
                        publisher.failed();
                    }
                    if runner.driver.connection.is_none() || case.last_outcome() == "environment" {
                        if let Some(reason) = runner.driver.connection_loss() {
                            *failure.lock().unwrap() = reason;
                        }
                        break;
                    }
                    if runner.stranded {
                        *failure.lock().unwrap() = super::LEFT_OFFLINE;
                        break;
                    }
                }
            });
        }
    });
    // Joining all workers also waits for drops during setup, cancellation
    // and normal completion. A lost final acknowledgement cannot turn green
    // just because another worker completed every remaining flow.
    let recording = recording.into_inner().unwrap();
    recording.release_unconfirmed = alternates.release_unconfirmed.load(Ordering::Relaxed);
    let reason = if fleet.stop.is_cancelled() {
        CANCELLED
    } else if exposed.is_cancelled() {
        HUB_VARIABLES
    } else {
        failure.into_inner().unwrap()
    };
    for (index, _, case) in queue.into_inner().unwrap() {
        case.fail(Problem::environment(reason));
        recording.result(index, case, None, None);
    }
}

#[cfg(test)]
mod failure_tests {
    use super::*;

    #[test]
    fn an_unknown_reason_reads_as_may_have_landed_for_an_action_and_never_as_unsent() {
        let problem = failed_reply(Tool::Tap, "ack_lost_later: nothing this client knows.");
        assert!(!problem.before_touch);
        assert_eq!(problem.kind, "environment");
        assert!(
            problem.message.contains("may have reached the device"),
            "{}",
            problem.message
        );
        assert!(!problem.message.contains("ack_lost_later"));
        assert!(!problem.message.contains("reconnect"));
        // A read sends nothing to the device.
        let read = failed_reply(
            Tool::DescribeUi,
            "ack_lost_later: nothing this client knows.",
        );
        assert!(
            !read.message.contains("may have reached"),
            "{}",
            read.message
        );
        assert!(failed_reply(Tool::Tap, reach::COVERED).before_touch);
    }
}

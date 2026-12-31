use super::{AgentLease, AgentPurpose, CircuitError, LiveHost, Shared, lock};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tether_components::Platform;
use tether_hub_link::refusal::Code;
use tokio::sync::Notify;
use tokio::time::{Duration, Instant, timeout_at};

/// Per connected Mac. Waiters for unrelated devices never block one another.
#[derive(Default)]
pub(super) struct Queue(Vec<Entry>);

struct Entry {
    device: String,
    revision: String,
    deadline: Instant,
    principal: String,
    platform: Option<Platform>,
    ready: Arc<Notify>,
    rank: Rank,
    /// Whether a hold on this device would exceed a limit on the principal. Such a
    /// request stays queued but does not stand ahead of the others. Set by
    /// [`Shared::apply_account_limit`] under the hosts lock.
    at_limit: std::cell::Cell<bool>,
}

/// What moves a waiting request ahead of or behind the others.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rank {
    /// What the operator's admission program gave, 0 without one.
    pub priority: i32,
    /// Since when the request waits.
    pub since: Instant,
    /// When its booking was made, in milliseconds since 1970: one that comes back to a line stands
    /// before those that were made later. None for a request without a booking.
    turn: Option<i64>,
    /// Tells this request from every other of the hub. One request may stand in line for several
    /// devices of a Mac, and takes one place of the Mac's and its account's limit there.
    request: u64,
}

impl Rank {
    /// How much a waiting request gains for each full minute, so that one with a low priority is
    /// not passed forever.
    const STEP: i64 = 100;

    pub(crate) fn new(priority: i32) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self {
            priority,
            since: Instant::now(),
            turn: None,
            request: NEXT.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// The rank of a booking that was made at `turn`, `waited` ago.
    pub(crate) fn of_booking(priority: i32, turn: i64, waited: Duration) -> Self {
        let rank = Self::new(priority);
        Self {
            since: rank.since.checked_sub(waited).unwrap_or(rank.since),
            turn: Some(turn),
            ..rank
        }
    }

    fn strength(self, now: Instant) -> i64 {
        let minutes = now.saturating_duration_since(self.since).as_secs() / 60;
        i64::from(self.priority) + Self::STEP * i64::try_from(minutes).unwrap_or(i64::MAX / 200)
    }
}

/// Which of `entries`, which are in today's order, is served first. Requests of one priority keep
/// that order among themselves, whatever they have waited: it is what shares a device out between
/// accounts. Between priorities the longest wait of each counts, and a tie goes to today's order.
/// With one priority for all, as without an admission program, this is the first entry.
fn first(entries: &[&Entry], now: Instant) -> Option<usize> {
    let mut best: Option<(i64, usize)> = None;
    let mut seen: Vec<i32> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let priority = entry.rank.priority;
        if seen.contains(&priority) {
            continue;
        }
        seen.push(priority);
        let strength = entries[index..]
            .iter()
            .filter(|other| other.rank.priority == priority)
            .map(|other| other.rank.strength(now))
            .max()
            .unwrap_or(i64::MIN);
        if best.is_none_or(|(most, _)| strength > most) {
            best = Some((strength, index));
        }
    }
    best.map(|(_, index)| index)
}

impl Queue {
    /// Puts a request at the end, or before the first booking that was made after its own.
    fn join(&mut self, entry: Entry) {
        let later = |other: &Entry| {
            (entry.rank.turn.zip(other.rank.turn)).is_some_and(|(own, its)| its > own)
        };
        let place = self.0.iter().position(later).unwrap_or(self.0.len());
        self.0.insert(place, entry);
    }

    /// The unexpired requests for `device` in today's order. One held back by its account's own
    /// limit lets the others past and is left out, unless it is `own`.
    fn eligible(&self, device: &str, own: Option<&Arc<Notify>>, now: Instant) -> Vec<&Entry> {
        self.0
            .iter()
            .filter(|entry| entry.device == device && entry.deadline > now)
            .filter(|entry| {
                !entry.at_limit.get() || own.is_some_and(|own| Arc::ptr_eq(&entry.ready, own))
            })
            .collect()
    }

    /// How many requests wait for `device`, and the highest priority among them.
    pub(super) fn waiting(&self, device: &str) -> Option<(usize, i32)> {
        let now = Instant::now();
        let waiting = self
            .0
            .iter()
            .filter(|entry| entry.device == device && entry.deadline > now);
        let highest = waiting.clone().map(|entry| entry.rank.priority).max()?;
        Some((waiting.count(), highest))
    }

    /// How many requests wait for any device of the Mac, and since when the oldest does.
    pub(super) fn length(&self) -> (usize, Option<Instant>) {
        let now = Instant::now();
        let waiting = self.0.iter().filter(|entry| entry.deadline > now);
        (
            waiting.clone().count(),
            waiting.map(|entry| entry.rank.since).min(),
        )
    }

    /// The place in which the request with this ticket will be served, from 1.
    fn position(&self, device: &str, ready: &Arc<Notify>) -> Option<usize> {
        let now = Instant::now();
        let mut left = self.eligible(device, Some(ready), now);
        let mut place = 1;
        while let Some(index) = first(&left, now) {
            if Arc::ptr_eq(&left[index].ready, ready) {
                return Some(place);
            }
            left.remove(index);
            place += 1;
        }
        None
    }

    /// Marks each waiting request whose principal `at_limit` says is at its limit.
    /// Wakes the queue when a request moves behind or ahead of the others for this reason.
    pub(super) fn mark_at_limit(&self, at_limit: impl Fn(&str, Option<Platform>) -> bool) {
        let mut changed = false;
        for entry in &self.0 {
            let now = at_limit(&entry.principal, entry.platform);
            changed |= entry.at_limit.replace(now) != now;
        }
        if changed {
            self.refresh();
        }
    }

    /// Wakes the waiting requests of `principal`, whatever device they wait for.
    pub(super) fn wake_owner(&self, principal: &str) {
        for entry in self.0.iter().filter(|entry| entry.principal == principal) {
            entry.ready.notify_one();
        }
    }

    // The task driving timeout_at may not have resumed yet. Admission,
    // discovery and wakeups must agree on the first unexpired ticket.
    fn head(&self, device: &str) -> Option<&Entry> {
        let now = Instant::now();
        let entries = self.eligible(device, None, now);
        first(&entries, now).map(|index| entries[index])
    }

    pub(super) fn pending(&self, device: &str) -> bool {
        self.head(device).is_some()
    }

    /// Whether a request other than `ticket` stands first for `device`.
    pub(super) fn others(&self, device: &str, ticket: Option<&Arc<Notify>>) -> bool {
        self.head(device)
            .is_some_and(|entry| ticket.is_none_or(|own| !Arc::ptr_eq(&entry.ready, own)))
    }

    /// The different requests that wait here, those of `principal` only when one is given.
    fn requests(&self, principal: Option<&str>) -> HashSet<u64> {
        let now = Instant::now();
        self.0
            .iter()
            .filter(|entry| entry.deadline > now)
            .filter(|entry| principal.is_none_or(|principal| entry.principal == principal))
            .map(|entry| entry.rank.request)
            .collect()
    }

    /// Why another request of `principal` cannot wait here now, if it cannot. `own` is a request
    /// that may wait here already, for another device: it has its place.
    pub(super) fn full(
        &self,
        limits: &crate::settings::Limits,
        principal: Option<&str>,
        own: Option<Rank>,
    ) -> Option<Code> {
        let all = self.requests(None);
        if own.is_some_and(|own| all.contains(&own.request)) {
            return None;
        }
        if all.len() >= limits.queue_per_mac {
            return Some(Code::QueueFull);
        }
        principal
            .is_some_and(|principal| {
                self.requests(Some(principal)).len() >= limits.queue_per_account
            })
            .then_some(Code::AccountQueueFull)
    }

    /// The requests of `principal` that wait here.
    pub(super) fn waiting_by(&self, principal: &str) -> HashSet<u64> {
        self.requests(Some(principal))
    }

    pub(super) fn wake(&self, device: &str) {
        // Let followers arm a timer for the current head, too. The first
        // task can stall after receiving a release but before its expiry.
        let now = Instant::now();
        for entry in &self.0 {
            if entry.device == device && entry.deadline > now {
                entry.ready.notify_one();
            }
        }
    }

    pub(super) fn inventory_changed(&mut self, revisions: &super::HashMap<String, String>) {
        // Wake every waiter, including those about to be removed. A stale
        // task may be slow to resume and must not reserve a replacement
        // device or consume the account's queue budget in the meantime.
        self.refresh();
        self.0
            .retain(|entry| revisions.get(&entry.device) == Some(&entry.revision));
    }

    pub(super) fn refresh(&self) {
        for entry in &self.0 {
            entry.ready.notify_one();
        }
    }
}

struct Ticket<'a> {
    shared: &'a Shared,
    host: &'a str,
    device: &'a str,
    connection: u64,
    ready: Arc<Notify>,
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        if let Some(host) = lock(&self.shared.hosts).get_mut(self.host)
            && host.connection == self.connection
        {
            host.queue.0.retain(|e| !Arc::ptr_eq(&e.ready, &self.ready));
            host.queue.wake(self.device);
        }
    }
}

impl LiveHost {
    fn available_for_queue(&self, device: &str) -> bool {
        !self.takes_no_grants()
            && !self.creates
            && self.pending_circuits < super::MAX_PENDING_CIRCUITS
            && !self.agent_leases.contains_key(device)
            && self.agent_cold(device).is_some()
            && self.start_limit(device).is_none()
    }
}

impl<'a> AgentLease<'a> {
    /// A load update or a full transport can invalidate a reservation before
    /// the Mac sees it. Only try unused, immediately available alternatives
    /// from the original authorized list. Never requeue or retry a sent open.
    ///
    /// `grant_for` supplies the limit and any filters to check at each dispatch.
    /// `sent` is told which candidate's Mac was asked, with its lease, in the same step and
    /// before anything can end this: from there on only that Mac knows whether its device is free.
    pub(crate) async fn open_selected<'g>(
        self,
        selected: usize,
        candidates: impl Iterator<Item = (&'a str, &'a str, &'a str)>,
        flexible: bool,
        deadline: Option<Instant>,
        grant_for: impl Fn(usize) -> Result<super::DirectGrant<'g>, CircuitError>,
        sent: impl Fn(usize, &mut Self),
    ) -> Result<(usize, Self, super::Circuit, Option<bool>), CircuitError> {
        let shared = self.shared;
        let owner = self.owner.clone();
        let mut remaining = candidates.enumerate().filter(|(i, _)| *i != selected);
        let (mut index, mut lease) = (selected, self);
        loop {
            if deadline.is_some_and(|until| Instant::now() >= until) {
                return Err(CircuitError::QueueExpired);
            }
            // Only pre-dispatch refusal can start a new budget on another Mac.
            let dispatch = grant_for(index).and_then(|grant| {
                lease.expires_at = grant.limit.map(|limit| Instant::now() + limit);
                shared.dispatch_grant(lease.host, Some(&lease), deadline, grant)
            });
            let reason = match dispatch {
                Ok(wait) => {
                    sent(index, &mut lease);
                    let cold = flexible.then_some(wait.cold);
                    let circuit = tokio::select! {
                        biased;
                        _ = lease.disconnected.cancelled() => return Err(CircuitError::NotConnected),
                        result = lease.finish_open(wait) => result?,
                    };
                    return Ok((index, lease, circuit, cold));
                }
                Err(
                    reason @ (CircuitError::Busy
                    | CircuitError::Overloaded
                    | CircuitError::NotConnected),
                ) if flexible => reason,
                Err(reason) => return Err(reason),
            };
            drop(lease);
            let Some(deadline) = deadline else {
                return Err(reason);
            };
            (index, lease) = remaining
                .find_map(|(i, (host, device, revision))| {
                    if Instant::now() >= deadline {
                        return None;
                    }
                    shared
                        .reserve_agent_for(host, device, revision, owner.as_deref())
                        .ok()
                        .map(|next| (i, next))
                })
                .ok_or(reason)?;
        }
    }
}

type Reservation<'a> = Result<(usize, AgentLease<'a>), CircuitError>;

struct Candidate<'a, 'p> {
    host: &'a str,
    device: &'a str,
    revision: String,
    ready: Arc<Notify>,
    index: usize,
    state: CandidateState<'a, 'p>,
}

enum CandidateState<'a, 'p> {
    Join,
    Waiting(futures_util::future::BoxFuture<'p, Result<AgentLease<'a>, CircuitError>>),
    Full(std::pin::Pin<Box<tokio::time::Sleep>>),
    Probe,
    /// A probe that lost only because the account held its limit. The device may still be idle
    /// when the account has room, so the probe is repeated.
    ProbeLater(std::pin::Pin<Box<tokio::time::Sleep>>),
}

/// One request, one deadline. Appending an authorized alternative must not
/// cancel earlier tickets or let two independent tasks dispatch to Macs.
pub(crate) struct WaitGroup<'a, 'p> {
    shared: &'a Shared,
    principal: &'p str,
    deadline: Instant,
    rank: Rank,
    pending: Vec<Candidate<'a, 'p>>,
    count: usize,
}

impl<'a: 'p, 'p> WaitGroup<'a, 'p> {
    /// Gives the request its place among the others. Set it before the group is first polled.
    pub(crate) fn with_priority(mut self, priority: i32) -> Self {
        self.rank.priority = priority;
        self
    }

    pub(crate) fn append(&mut self, target: (&'a str, &'a str, &'a str)) {
        self.append_ticket(target, Arc::new(Notify::new()));
    }

    /// [`Self::append`] with the caller's own ticket, by which it can ask for the place in the
    /// queue. The answer is the number the group gives the device.
    pub(crate) fn append_ticket(
        &mut self,
        target: (&'a str, &'a str, &str),
        ready: Arc<Notify>,
    ) -> usize {
        self.push(target, ready, CandidateState::Join)
    }

    /// Gives up the place for `target`, which the request may not have any more. The others keep
    /// theirs, and the group ends as unavailable when none is left.
    pub(crate) fn remove(&mut self, target: (&str, &str, &str)) {
        self.pending.retain(|candidate| {
            (
                candidate.host,
                candidate.device,
                candidate.revision.as_str(),
            ) != target
        });
    }

    /// A probe that loses to another hold must never acquire a queue position or retry.
    pub(crate) fn probe_idle(&mut self, target: (&'a str, &'a str, &'a str)) {
        self.push(target, Arc::new(Notify::new()), CandidateState::Probe);
    }

    fn push(
        &mut self,
        (host, device, revision): (&'a str, &'a str, &str),
        ready: Arc<Notify>,
        state: CandidateState<'a, 'p>,
    ) -> usize {
        let index = self.count;
        self.pending.push(Candidate {
            host,
            device,
            revision: revision.to_owned(),
            ready,
            index,
            state,
        });
        self.count += 1;
        index
    }

    /// Leaves the queue of device `index`. The other places stay as they are.
    pub(crate) fn withdraw(&mut self, index: usize) {
        self.pending.retain(|candidate| candidate.index != index);
    }

    /// Whether the group still waits for device `index`.
    pub(crate) fn waits_for(&self, index: usize) -> bool {
        self.pending
            .iter()
            .any(|candidate| candidate.index == index)
    }

    /// Whether nothing is left to wait for. A group that is polled then ends.
    pub(crate) fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

impl<'a: 'p, 'p> Future for WaitGroup<'a, 'p> {
    type Output = Reservation<'a>;

    fn poll(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        use std::task::Poll;
        let group = self.get_mut();
        let mut waiting = false;
        let mut index = 0;
        while index < group.pending.len() {
            if Instant::now() >= group.deadline {
                group.pending.clear();
                return Poll::Ready(Err(CircuitError::QueueExpired));
            }
            let candidate = &mut group.pending[index];
            let (host, device) = (candidate.host, candidate.device);
            let result = match &mut candidate.state {
                CandidateState::Join => {
                    let (shared, principal) = (group.shared, group.principal);
                    let (deadline, rank) = (group.deadline, group.rank);
                    let (revision, ready) = (candidate.revision.clone(), candidate.ready.clone());
                    candidate.state = CandidateState::Waiting(Box::pin(async move {
                        shared
                            .wait_with_ticket(
                                host, device, &revision, principal, deadline, ready, rank,
                            )
                            .await
                    }));
                    continue;
                }
                CandidateState::Full(timer) => {
                    if timer.as_mut().poll(cx).is_ready() {
                        candidate.state = CandidateState::Join;
                        continue;
                    }
                    index += 1;
                    continue;
                }
                CandidateState::ProbeLater(timer) => {
                    if timer.as_mut().poll(cx).is_ready() {
                        candidate.state = CandidateState::Probe;
                        continue;
                    }
                    index += 1;
                    continue;
                }
                CandidateState::Probe => {
                    match group.shared.reserve_agent_for(
                        host,
                        device,
                        &candidate.revision,
                        Some(group.principal),
                    ) {
                        Err(CircuitError::AccountFull) => {
                            candidate.state = CandidateState::ProbeLater(Box::pin(
                                tokio::time::sleep(std::time::Duration::from_secs(1)),
                            ));
                            continue;
                        }
                        result => result.map_err(|_| CircuitError::NotConnected),
                    }
                }
                CandidateState::Waiting(ticket) => match ticket.as_mut().poll(cx) {
                    Poll::Pending => {
                        waiting = true;
                        index += 1;
                        continue;
                    }
                    Poll::Ready(result) => result,
                },
            };
            if Instant::now() >= group.deadline {
                group.pending.clear();
                return Poll::Ready(Err(CircuitError::QueueExpired));
            }
            match result {
                Ok(lease) => {
                    let selected = candidate.index;
                    group.pending.clear();
                    return Poll::Ready(Ok((selected, lease)));
                }
                // The device is taken, or this Mac's queue has no room for the request.
                Err(
                    CircuitError::Busy | CircuitError::QueueFull | CircuitError::AccountQueueFull,
                ) => {
                    // No ticket here. Only a live sibling can keep this group
                    // waiting. On retry use normal limits and join at the tail.
                    candidate.state = CandidateState::Full(Box::pin(tokio::time::sleep(
                        std::time::Duration::from_secs(1),
                    )));
                }
                Err(CircuitError::QueueExpired) => {
                    group.pending.clear();
                    return Poll::Ready(Err(CircuitError::QueueExpired));
                }
                Err(_) => {
                    group.pending.remove(index);
                }
            }
        }
        if waiting {
            Poll::Pending
        } else if group.pending.is_empty() {
            Poll::Ready(Err(CircuitError::NotConnected))
        } else {
            group.pending.clear();
            Poll::Ready(Err(CircuitError::Busy))
        }
    }
}

impl Shared {
    pub(crate) fn wait_any<'a: 'p, 'p>(
        &'a self,
        candidates: impl Iterator<Item = (&'a str, &'a str, &'a str)>,
        principal: &'p str,
        deadline: Instant,
    ) -> WaitGroup<'a, 'p> {
        let mut group = self.wait_group(principal, deadline, Rank::new(0));
        for candidate in candidates {
            group.append(candidate);
        }
        group
    }

    /// A group with nothing in it yet. With the `rank` of an earlier one it is the same request,
    /// which has waited since then.
    pub(crate) fn wait_group<'a: 'p, 'p>(
        &'a self,
        principal: &'p str,
        deadline: Instant,
        rank: Rank,
    ) -> WaitGroup<'a, 'p> {
        WaitGroup {
            shared: self,
            principal,
            deadline,
            rank,
            pending: Vec::new(),
            count: 0,
        }
    }

    #[cfg(test)]
    pub(crate) async fn wait_agent<'a>(
        &'a self,
        id: &'a str,
        device: &'a str,
        revision: &str,
        principal: &str,
        deadline: Instant,
    ) -> Result<AgentLease<'a>, CircuitError> {
        self.wait_with_ticket(
            id,
            device,
            revision,
            principal,
            deadline,
            Arc::new(Notify::new()),
            Rank::new(0),
        )
        .await
        // A direct connection hears that the queue is full, not whose.
        .map_err(|reason| match reason {
            CircuitError::QueueFull | CircuitError::AccountQueueFull => CircuitError::Busy,
            other => other,
        })
    }

    /// Match the actual ticket, including when a later request uses the
    /// same principal, device and inventory revision.
    pub(crate) fn queue_position(
        &self,
        host: &str,
        device: &str,
        ready: &Arc<Notify>,
    ) -> Option<usize> {
        lock(&self.hosts).get(host)?.queue.position(device, ready)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn wait_with_ticket<'a>(
        &'a self,
        id: &'a str,
        device: &'a str,
        revision: &str,
        principal: &str,
        deadline: Instant,
        ready: Arc<Notify>,
        rank: Rank,
    ) -> Result<AgentLease<'a>, CircuitError> {
        let (ticket, disconnected) = {
            let mut hosts = lock(&self.hosts);
            let counts = self.apply_account_limit(&hosts);
            let host = hosts
                .get_mut(id)
                .filter(|host| self.routes_agents(host))
                .ok_or(CircuitError::NotConnected)?;
            let platform = host.device_platform(device);
            let full = counts.full(principal, platform);
            if Instant::now() >= deadline {
                return Err(CircuitError::QueueExpired);
            }
            // Only waiting consumes queue slots. An idle device with no
            // earlier tickets remains usable even when a sibling is saturated.
            let reserved = host
                .check_reservation(device, revision, AgentPurpose::Automation, self.load_limit)
                .and(if full {
                    Err(CircuitError::AccountFull)
                } else {
                    Ok(())
                });
            match reserved {
                Err(
                    CircuitError::Busy
                    | CircuitError::Overloaded
                    | CircuitError::Limit(_)
                    | CircuitError::AccountFull,
                ) => {}
                Err(other) => return Err(other),
                Ok(()) => {
                    let lease = self.grant_locked(
                        host,
                        id,
                        device,
                        revision,
                        AgentPurpose::Automation,
                        Some(principal),
                    );
                    self.apply_account_limit(&hosts);
                    return Ok(lease);
                }
            }
            let now = Instant::now();
            host.queue.0.retain(|entry| entry.deadline > now);
            match host.queue.full(&self.limits(), Some(principal), Some(rank)) {
                Some(Code::AccountQueueFull) => return Err(CircuitError::AccountQueueFull),
                Some(_) => return Err(CircuitError::QueueFull),
                None => {}
            }
            host.queue.join(Entry {
                device: device.into(),
                revision: revision.into(),
                deadline,
                principal: principal.into(),
                platform,
                ready: ready.clone(),
                rank,
                at_limit: std::cell::Cell::new(full),
            });
            (
                Ticket {
                    shared: self,
                    host: id,
                    device,
                    connection: host.connection,
                    ready,
                },
                host.cancel.clone(),
            )
        };
        let acquire = async {
            loop {
                let blocked_until = {
                    let mut hosts = lock(&self.hosts);
                    let counts = self.apply_account_limit(&hosts);
                    let host = hosts
                        .get_mut(id)
                        .filter(|h| {
                            h.connection == ticket.connection
                                && h.matches_agent(device, revision)
                                && self.routes_agents(h)
                        })
                        .ok_or(CircuitError::NotConnected)?;
                    // timeout_at polls its inner future before the timer.
                    // A release and the deadline may both be ready on wake.
                    if Instant::now() >= deadline {
                        return Err(CircuitError::QueueExpired);
                    }
                    if counts.full(principal, host.device_platform(device)) {
                        // Stays queued, and does not stand ahead of other accounts, until one
                        // of this account's devices is let go or the limit is raised.
                        None
                    } else if let Some(until) = host.overloaded_until(self.load_limit) {
                        Some(Instant::from_std(until))
                    } else if !host.available_for_queue(device) {
                        None
                    } else {
                        let first = host.queue.head(device).ok_or(CircuitError::QueueExpired)?;
                        if !Arc::ptr_eq(&first.ready, &ticket.ready) {
                            // The order also changes with time. The first one may have
                            // looked while another was still ahead of it.
                            first.ready.notify_one();
                            // Do not depend on the previous waiter's timeout
                            // future being polled to free an idle device.
                            Some(first.deadline)
                        } else {
                            // Under the grant lock, give already waiting accounts
                            // their turn before this account wins again. Stable
                            // partition preserves each account's arrival order and
                            // the order for every unrelated device. The winning
                            // ticket drops before the lease reaches its caller.
                            host.queue.0.sort_by_key(|entry| {
                                entry.device == device && entry.principal == principal
                            });
                            let lease = self.grant_locked(
                                host,
                                id,
                                device,
                                revision,
                                AgentPurpose::Automation,
                                Some(principal),
                            );
                            self.apply_account_limit(&hosts);
                            return Ok(lease);
                        }
                    }
                };
                tokio::select! {
                    _ = tokio::time::sleep_until(blocked_until.unwrap_or(deadline)), if blocked_until.is_some() => {}
                    _ = disconnected.cancelled() => return Err(CircuitError::NotConnected),
                    _ = ticket.ready.notified() => {}
                }
            }
        };
        timeout_at(deadline, acquire)
            .await
            .map_err(|_| CircuitError::QueueExpired)?
    }
}

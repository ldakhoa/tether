use super::{AgentLease, AgentPurpose, CircuitError, LiveHost, Shared, lock};
use std::sync::Arc;
use tokio::sync::Notify;
use tokio::time::{Instant, timeout_at};

/// Per connected Mac. Waiters for unrelated devices never block one another.
#[derive(Default)]
pub(super) struct Queue(Vec<Entry>);

struct Entry {
    device: String,
    revision: String,
    deadline: Instant,
    principal: String,
    ready: Arc<Notify>,
}

impl Queue {
    // The task driving timeout_at may not have resumed yet. Admission,
    // discovery and wakeups must agree on the first unexpired ticket.
    fn head(&self, device: &str) -> Option<&Entry> {
        let now = Instant::now();
        self.0
            .iter()
            .find(|entry| entry.device == device && entry.deadline > now)
    }

    pub(super) fn pending(&self, device: &str) -> bool {
        self.head(device).is_some()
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
        self.pending_circuits < super::MAX_PENDING_CIRCUITS
            && !self.agent_leases.contains_key(device)
            && self.agent_cold(device).is_some()
    }
}

impl<'a> AgentLease<'a> {
    /// A load update or a full transport can invalidate a reservation before
    /// the Mac sees it. Only try unused, immediately available alternatives
    /// from the original authorized list. Never requeue or retry a sent open.
    pub(crate) async fn open_selected(
        self,
        selected: usize,
        candidates: impl Iterator<Item = (&'a str, &'a str, &'a str)>,
        flexible: bool,
        deadline: Option<Instant>,
        limit_for: impl Fn(usize) -> Option<std::time::Duration>,
    ) -> Result<(usize, Self, super::Circuit, Option<bool>), CircuitError> {
        let shared = self.shared;
        let mut remaining = candidates.enumerate().filter(|(i, _)| *i != selected);
        let (mut index, mut lease) = (selected, self);
        loop {
            if deadline.is_some_and(|until| Instant::now() >= until) {
                return Err(CircuitError::QueueExpired);
            }
            // Only pre-dispatch refusal can start a new budget on another Mac.
            lease.expires_at = limit_for(index).map(|limit| Instant::now() + limit);
            let reason = match lease.dispatch(deadline) {
                Ok(wait) => {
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
                        .reserve_agent(host, device, revision)
                        .ok()
                        .map(|next| (i, next))
                })
                .ok_or(reason)?;
        }
    }
}

type Reservation<'a> = Result<(usize, AgentLease<'a>), CircuitError>;

struct Candidate<'a, 'p> {
    target: (&'a str, &'a str, &'a str),
    index: usize,
    state: CandidateState<'a, 'p>,
}

enum CandidateState<'a, 'p> {
    Join,
    Waiting(futures_util::future::BoxFuture<'p, Result<AgentLease<'a>, CircuitError>>),
    Full(std::pin::Pin<Box<tokio::time::Sleep>>),
    Probe,
}

/// One request, one deadline. Appending an authorized alternative must not
/// cancel earlier tickets or let two independent tasks dispatch to Macs.
pub(crate) struct WaitGroup<'a, 'p> {
    shared: &'a Shared,
    principal: &'p str,
    deadline: Instant,
    pending: Vec<Candidate<'a, 'p>>,
    count: usize,
}

impl<'a: 'p, 'p> WaitGroup<'a, 'p> {
    pub(crate) fn append(&mut self, target: (&'a str, &'a str, &'a str)) {
        self.pending.push(Candidate {
            target,
            index: self.count,
            state: CandidateState::Join,
        });
        self.count += 1;
    }

    /// A losing probe must never acquire a queue position or retry.
    pub(crate) fn probe_idle(&mut self, target: (&'a str, &'a str, &'a str)) {
        self.pending.push(Candidate {
            target,
            index: self.count,
            state: CandidateState::Probe,
        });
        self.count += 1;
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
            let (host, device, revision) = candidate.target;
            let result = match &mut candidate.state {
                CandidateState::Join => {
                    candidate.state = CandidateState::Waiting(Box::pin(group.shared.wait_agent(
                        host,
                        device,
                        revision,
                        group.principal,
                        group.deadline,
                    )));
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
                CandidateState::Probe => group
                    .shared
                    .reserve_agent(host, device, revision)
                    .map_err(|_| CircuitError::NotConnected),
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
                Err(CircuitError::Busy) => {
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
        let mut group = WaitGroup {
            shared: self,
            principal,
            deadline,
            pending: Vec::new(),
            count: 0,
        };
        for candidate in candidates {
            group.append(candidate);
        }
        group
    }

    pub(crate) async fn wait_agent<'a>(
        &'a self,
        id: &'a str,
        device: &'a str,
        revision: &str,
        principal: &str,
        deadline: Instant,
    ) -> Result<AgentLease<'a>, CircuitError> {
        let ready = Arc::new(Notify::new());
        let (ticket, disconnected) = {
            let mut hosts = lock(&self.hosts);
            let host = hosts.get_mut(id).ok_or(CircuitError::NotConnected)?;
            if Instant::now() >= deadline {
                return Err(CircuitError::QueueExpired);
            }
            // Only waiting consumes queue slots. An idle device with no
            // earlier tickets remains usable even when a sibling is saturated.
            match self.reserve_locked(host, id, device, revision, AgentPurpose::Automation) {
                Err(CircuitError::Busy | CircuitError::Overloaded) => {}
                result => return result,
            }
            let now = Instant::now();
            host.queue.0.retain(|entry| entry.deadline > now);
            if host.queue.0.len() >= 32
                || host
                    .queue
                    .0
                    .iter()
                    .filter(|e| e.principal == principal)
                    .count()
                    >= 4
            {
                return Err(CircuitError::Busy);
            }
            host.queue.0.push(Entry {
                device: device.into(),
                revision: revision.into(),
                deadline,
                principal: principal.into(),
                ready: ready.clone(),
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
                    let host = hosts
                        .get_mut(id)
                        .filter(|h| {
                            h.connection == ticket.connection && h.matches_agent(device, revision)
                        })
                        .ok_or(CircuitError::NotConnected)?;
                    // timeout_at polls its inner future before the timer.
                    // A release and the deadline may both be ready on wake.
                    if Instant::now() >= deadline {
                        return Err(CircuitError::QueueExpired);
                    }
                    if let Some(until) = host.overloaded_until(self.load_limit) {
                        Some(Instant::from_std(until))
                    } else if !host.available_for_queue(device) {
                        None
                    } else {
                        let first = host.queue.head(device).ok_or(CircuitError::QueueExpired)?;
                        if !Arc::ptr_eq(&first.ready, &ticket.ready) {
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
                            return Ok(self.grant_locked(
                                host,
                                id,
                                device,
                                revision,
                                AgentPurpose::Automation,
                            ));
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

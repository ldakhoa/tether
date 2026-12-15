use super::{AgentLease, CircuitError, LiveHost, Shared, lock};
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
    ) -> Result<(usize, Self, super::Circuit, Option<bool>), CircuitError> {
        let shared = self.shared;
        let mut remaining = candidates.enumerate().filter(|(i, _)| *i != selected);
        let (mut index, mut lease) = (selected, self);
        loop {
            if deadline.is_some_and(|until| Instant::now() >= until) {
                return Err(CircuitError::QueueExpired);
            }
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

impl Shared {
    /// Poll tickets in this task only. Dropping the losing futures removes
    /// all their tickets before the caller can dispatch to the selected Mac.
    /// Every candidate shares the dispatch deadline, even if authorization
    /// or scheduling delayed the first poll of this future.
    pub(crate) async fn wait_any<'a>(
        &'a self,
        candidates: impl Iterator<Item = (&'a str, &'a str, &'a str)>,
        principal: &str,
        deadline: Instant,
    ) -> Result<(usize, AgentLease<'a>), CircuitError> {
        let mut pending = Vec::new();
        for (index, (host, device, revision)) in candidates.enumerate() {
            pending.push(Box::pin(async move {
                self.wait_agent(host, device, revision, principal, deadline)
                    .await
                    .map(|lease| (index, lease))
            }));
        }
        let mut failure = CircuitError::NotConnected;
        while !pending.is_empty() {
            // select_all may reorder its remaining futures when a stale
            // candidate drops out. Keep the original priority on every poll.
            let (index, result) = std::future::poll_fn(|cx| {
                for (index, ticket) in pending.iter_mut().enumerate() {
                    if let std::task::Poll::Ready(result) = ticket.as_mut().poll(cx) {
                        return std::task::Poll::Ready((index, result));
                    }
                }
                std::task::Poll::Pending
            })
            .await;
            if Instant::now() >= deadline {
                return Err(CircuitError::QueueExpired);
            }
            drop(pending.remove(index));
            match result {
                Ok(selected) => return Ok(selected),
                Err(CircuitError::QueueExpired) => return Err(CircuitError::QueueExpired),
                Err(CircuitError::Busy) => failure = CircuitError::Busy,
                Err(_) => {}
            }
        }
        Err(failure)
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
            match self.reserve_locked(host, id, device, revision) {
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
                            return Ok(self.grant_locked(host, id, device, revision));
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

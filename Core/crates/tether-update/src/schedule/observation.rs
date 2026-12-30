use super::{Batch, OBSERVE, Reason, Schedule, Version, checkpoint::Receipt};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// A sample is bound to the exact release, request and installation. The observer is
/// responsible for checking the actual responding version and probing useful work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observation {
    pub machine: String,
    pub artifact: [u8; 32],
    pub started_at: u64,
    pub observed_at: u64,
    pub result: ResultKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultKind {
    Healthy { version: Version, useful: bool },
    Failed,
}

/// No time without fresh samples counts towards the pilot's ten healthy minutes.
const MAX_GAP: u64 = 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Health {
    first: u64,
    latest: u64,
    useful: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Active {
    pub(super) batch: Batch,
    /// Results from before the most recent resume must not certify a batch.
    pub(super) floor: u64,
    ready: BTreeSet<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    health: Option<Health>,
}

impl Active {
    pub(super) fn new(batch: Batch) -> Self {
        Self {
            floor: batch.started_at,
            batch,
            ready: BTreeSet::new(),
            health: None,
        }
    }

    pub(super) fn reset_observation(&mut self) {
        self.health = None;
        self.ready.clear();
    }

    pub(super) fn valid(&self, now: u64, paused: bool) -> bool {
        let batch = &self.batch;
        self.floor >= batch.started_at
            && self.floor <= now
            && now <= batch.deadline
            && (!paused || (self.health.is_none() && self.ready.is_empty()))
            && self.ready.len() < batch.machines.len()
            && self
                .ready
                .iter()
                .all(|id| batch.machines.iter().any(|(target, _)| id == target))
            && self.health.as_ref().is_none_or(|h| {
                batch.pilot
                    && self.floor <= h.first
                    && h.first <= h.latest
                    && h.latest <= now
                    && !(h.useful && h.latest - h.first >= OBSERVE)
            })
    }

    pub(super) fn waiting(&self) -> Reason {
        if self.health.is_some() {
            Reason::Observing
        } else {
            Reason::AwaitingResult
        }
    }

    fn ready(&mut self, now: u64, useful: bool) -> bool {
        if !self.batch.pilot {
            return useful;
        }
        match &mut self.health {
            Some(health) if now <= health.latest => false,
            Some(health) if now - health.latest <= MAX_GAP => {
                health.latest = now;
                health.useful |= useful;
                health.useful && now.saturating_sub(health.first) >= OBSERVE
            }
            _ => {
                self.health = Some(Health {
                    first: now,
                    latest: now,
                    useful,
                });
                false
            }
        }
    }
}

impl Schedule {
    /// Ignore a reply from another operation. A failed or late result for this one freezes
    /// expansion, including during a pause. A pause never earns observation time.
    pub fn observe(&mut self, sample: &Observation) {
        let Some((_, release)) = &self.selected else {
            return;
        };
        let now = sample.observed_at;
        if self.frozen.is_some() || sample.artifact != release.artifact || now < sample.started_at {
            return;
        }
        let healthy = matches!(sample.result, ResultKind::Healthy {version, ..} if version == release.version);
        if let Some(receipt) = self.checked.get(&sample.machine) {
            if sample.started_at == receipt.started_at && !healthy {
                self.frozen = Some(Reason::Unhealthy);
            }
            return;
        }
        let Some(active) = &mut self.active else {
            return;
        };
        if sample.started_at != active.batch.started_at
            || !active
                .batch
                .machines
                .iter()
                .any(|(id, _)| *id == sample.machine)
        {
            return;
        }
        if now > active.batch.deadline {
            self.frozen = Some(Reason::TimedOut);
            return;
        }
        if !healthy {
            self.frozen = Some(Reason::Unhealthy);
            return;
        }
        if now < active.floor
            || (active.batch.pilot && self.last_tick.is_some_and(|last| now < last))
        {
            return;
        }
        // Independent machines in the same batch may report in either order.
        let checked_at = self.last_tick.unwrap_or_default().max(now);
        self.last_tick = Some(checked_at);
        // Remember the time of a matching sample even during a pause. Otherwise a resume
        // in the same second could replay it as evidence of fresh work.
        if self.paused {
            return;
        }
        let useful = matches!(sample.result, ResultKind::Healthy { useful: true, .. });
        if active.ready(now, useful) {
            active.ready.insert(sample.machine.clone());
        }
        if active
            .batch
            .machines
            .iter()
            .all(|(id, _)| active.ready.contains(id))
        {
            for id in &active.ready {
                self.checked.insert(
                    id.clone(),
                    Receipt {
                        release: release.clone(),
                        started_at: active.batch.started_at,
                        checked_at,
                        pilot: active.batch.pilot,
                    },
                );
            }
            self.active = None;
        }
    }
}

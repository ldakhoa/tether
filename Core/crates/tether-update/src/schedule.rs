//! Preview an unattended update. No clock, file, process, network or installer is consulted.
//!
//! One row represents one installation, with ALL its services and workers. A tick produces a
//! new checkpoint and at most one batch. Persist that checkpoint before acting on the batch.
//! Repeating a tick on the returned state never issues the same work again.

use crate::Version;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod checkpoint;
mod observation;
mod window;
pub use observation::{Observation, ResultKind};
pub use window::{Clock, Window};

#[cfg(test)]
mod tests;

const OBSERVE: u64 = 10 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Channel {
    Stable,
    Beta,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verification {
    Missing,
    ChecksumOnly,
    ApprovedSignature,
}

/// Immutable release identity. A different build of the same version needs its own pilot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub version: Version,
    pub channel: Channel,
    pub published_at: u64,
    pub artifact: [u8; 32],
    pub verification: Verification,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub channel: Channel,
    pub minimum_age_secs: u64,
    pub window: Window,
    /// Budget for drain, installation, checks and a possible return to the previous version.
    /// Pilot observation time is additional.
    pub work_secs: u32,
    pub reserve_slots: u32,
    pub max_batch: u16,
    /// An operator may approve one specific older version.
    pub downgrade_to: Option<Version>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Ready,
    NotAllowed,
    Unsupported,
    Disconnected,
    Draining,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Worker,
    /// The hub restarts along with its workers. This interrupts the entire fleet.
    HubAndWorkers {
        backup_ready: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compatibility {
    Compatible,
    IncompatibleState,
    NoRollback,
}

/// A complete snapshot, grouped by installation rather than worker name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machine {
    pub id: String,
    pub role: Role,
    pub service: Service,
    pub version: Version,
    /// The installed program's identity, if known. A matching version alone is insufficient.
    pub artifact: Option<[u8; 32]>,
    pub compatibility: Compatibility,
    pub active_leases: u32,
    /// Spare, healthy slots currently accepting work, excluding existing leases.
    pub free_slots: u32,
    /// Work in a common recent interval, used to prefer the least busy machine.
    pub recent_work: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Disabled,
    Paused,
    InvalidPolicy,
    WrongChannel,
    Unverified,
    TooNew,
    InvalidClock,
    OutsideWindow,
    TooLittleTime,
    DuplicateTick,
    InvalidInventory,
    Offline,
    NoService,
    NoConsent,
    Draining,
    AlreadyCurrent,
    Downgrade,
    Schema,
    Rollback,
    NeedsBackup,
    InUse,
    FleetInUse,
    Reserve,
    PilotFirst,
    BatchLimit,
    HubAlone,
    AwaitingResult,
    Observing,
    Unhealthy,
    TimedOut,
    ChangedInstallation,
}

/// A batch is scoped to a release and a tick. The source version is part of each decision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    pub release: Release,
    pub started_at: u64,
    pub deadline: u64,
    pub pilot: bool,
    pub machines: Vec<(String, Version)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preview {
    pub batch: Option<Batch>,
    pub skipped: BTreeMap<String, Reason>,
    pub blocked: Option<Reason>,
}

impl Preview {
    fn blocked(reason: Reason) -> Self {
        Self {
            blocked: Some(reason),
            ..Self::default()
        }
    }
}

/// Disabled until an operator selects both the policy and the exact release.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "checkpoint::Record")]
pub struct Schedule {
    schema: checkpoint::Schema,
    selected: Option<(Policy, Release)>,
    paused: bool,
    frozen: Option<Reason>,
    last_tick: Option<u64>,
    checked: BTreeMap<String, checkpoint::Receipt>,
    active: Option<observation::Active>,
}

impl Schedule {
    pub fn enabled(policy: Policy, release: Release) -> Self {
        Self {
            selected: Some((policy, release)),
            ..Self::default()
        }
    }

    pub fn release(&self) -> Option<&Release> {
        self.selected.as_ref().map(|(_, target)| target)
    }

    /// Reconcile a saved controller with the policy and receipts it was using.
    pub fn policy(&self) -> Option<&Policy> {
        self.selected.as_ref().map(|(policy, _)| policy)
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// A failed outcome cannot be cleared by resuming the controller.
    pub fn frozen_reason(&self) -> Option<Reason> {
        self.frozen
    }

    pub fn last_tick(&self) -> Option<u64> {
        self.last_tick
    }

    /// The pilot stays identifiable after its active batch is retired.
    pub fn pilot(&self) -> Option<&str> {
        if let Some(batch) = self.active().filter(|batch| batch.pilot) {
            return batch.machines.first().map(|(id, _)| id.as_str());
        }
        self.checked
            .iter()
            .find_map(|(id, receipt)| receipt.pilot.then_some(id.as_str()))
    }

    pub fn verified(&self) -> impl Iterator<Item = &str> {
        self.checked.keys().map(String::as_str)
    }

    /// Return the batch start and completion times for an accepted machine.
    /// An updater receipt must belong to this interval even after another batch starts.
    pub fn verification_times(&self, machine: &str) -> Option<(u64, u64)> {
        self.checked
            .get(machine)
            .map(|receipt| (receipt.started_at, receipt.checked_at))
    }

    pub fn active(&self) -> Option<&Batch> {
        self.active.as_ref().map(|active| &active.batch)
    }

    pub fn pause(&mut self) {
        if self.selected.is_none() || self.frozen.is_some() {
            return;
        }
        self.paused = true;
        if let Some(active) = &mut self.active {
            active.reset_observation();
        }
    }

    /// Resuming cannot clear a failed pilot or a failure in a later batch.
    /// With an active batch, resume in a later second than the last tick or observation.
    /// The same second returns [`Reason::DuplicateTick`] and leaves the batch paused
    /// so a replay cannot count as fresh work. Independent machines may still report
    /// together in the new second. The deadline stays fixed.
    pub fn resume(&mut self, now: u64) -> Result<(), Reason> {
        if let Some(reason) = self.frozen {
            return Err(reason);
        }
        if !self.paused {
            return Ok(());
        }
        if self.last_tick.is_some_and(|last| now < last) {
            return Err(Reason::InvalidClock);
        }
        if let Some(active) = &mut self.active {
            if self.last_tick == Some(now) {
                return Err(Reason::DuplicateTick);
            }
            if now > active.batch.deadline {
                self.frozen = Some(Reason::TimedOut);
                return Err(Reason::TimedOut);
            }
            active.floor = now;
        }
        self.last_tick = Some(now);
        self.paused = false;
        Ok(())
    }

    pub fn preview(&self, time: &Clock, machines: &[Machine]) -> Preview {
        let Some((policy, release)) = &self.selected else {
            return Preview::blocked(Reason::Disabled);
        };
        if let Some(reason) = self.frozen {
            return Preview::blocked(reason);
        }
        if self.last_tick.is_some_and(|last| time.now < last) {
            return Preview::blocked(Reason::InvalidClock);
        }
        if self.active().is_some_and(|batch| time.now > batch.deadline) {
            return Preview::blocked(Reason::TimedOut);
        }
        let mut ids = BTreeSet::new();
        if machines
            .iter()
            .any(|m| m.id.trim().is_empty() || !ids.insert(&m.id))
            || machines.iter().filter(|m| m.role != Role::Worker).count() > 1
        {
            return Preview::blocked(Reason::InvalidInventory);
        }

        // A completed installation disappearing or reverting must not free up an update slot.
        for id in self.checked.keys() {
            if !machines.iter().any(|m| {
                &m.id == id
                    && m.version == release.version
                    && m.artifact == Some(release.artifact)
                    && m.service == Service::Ready
            }) {
                return Preview::blocked(Reason::ChangedInstallation);
            }
        }
        if self.paused {
            return Preview::blocked(Reason::Paused);
        }
        if self.last_tick == Some(time.now) {
            return Preview::blocked(Reason::DuplicateTick);
        }
        if let Some(active) = &self.active {
            return Preview::blocked(active.waiting());
        }
        let pilot = self.checked.is_empty();
        let budget = policy.budget(pilot);
        if let Err(problem) = policy.check(release, time, budget) {
            return Preview::blocked(problem);
        }
        policy.select(release, machines, time.now, budget, pilot)
    }

    /// The preview alone never advances a rollout. A successful tick reserves its choices
    /// against a second dispatch even if the controller restarts before seeing a reply.
    pub fn tick(&mut self, time: &Clock, machines: &[Machine]) -> Preview {
        let plan = self.preview(time, machines);
        if matches!(
            plan.blocked,
            Some(Reason::TimedOut | Reason::ChangedInstallation)
        ) {
            self.frozen = plan.blocked;
        }
        if let Some(batch) = &plan.batch {
            self.active = Some(observation::Active::new(batch.clone()));
        }
        if plan.batch.is_some()
            || matches!(
                plan.blocked,
                Some(Reason::Paused | Reason::AwaitingResult | Reason::Observing)
            )
        {
            self.last_tick = Some(time.now);
        }
        plan
    }
}

impl Policy {
    fn budget(&self, pilot: bool) -> u64 {
        u64::from(self.work_secs) + if pilot { OBSERVE } else { 0 }
    }

    fn approved(&self, release: &Release) -> Result<(), Reason> {
        if self.work_secs == 0 || self.max_batch == 0 || !self.window.valid() {
            return Err(Reason::InvalidPolicy);
        }
        if self.channel != release.channel {
            return Err(Reason::WrongChannel);
        }
        if release.verification != Verification::ApprovedSignature || release.artifact == [0; 32] {
            return Err(Reason::Unverified);
        }
        Ok(())
    }

    fn check(&self, release: &Release, time: &Clock, budget: u64) -> Result<(), Reason> {
        self.approved(release)?;
        if time
            .now
            .checked_sub(release.published_at)
            .is_none_or(|age| age < self.minimum_age_secs)
        {
            return Err(Reason::TooNew);
        }
        self.window.check(time, budget)
    }

    fn select(
        &self,
        release: &Release,
        machines: &[Machine],
        now: u64,
        budget: u64,
        pilot: bool,
    ) -> Preview {
        let mut plan = Preview::default();
        let mut rows: Vec<_> = machines.iter().collect();
        rows.sort_by_key(|m| (m.recent_work, m.role != Role::Worker, &m.id));
        let mut free: u64 = machines
            .iter()
            .filter(|m| matches!(m.service, Service::Ready | Service::NotAllowed))
            .map(|m| u64::from(m.free_slots))
            .sum();
        let in_use = machines
            .iter()
            .any(|m| m.active_leases != 0 || m.service == Service::Disconnected);
        let mut chosen = Vec::new();
        let mut updating_hub = false;
        for host in rows {
            let hub = host.role != Role::Worker;
            let cost = if hub {
                free
            } else {
                u64::from(host.free_slots)
            };
            let skip = if let Some(reason) = host.skip(release, self.downgrade_to, in_use) {
                reason
            } else if pilot && !chosen.is_empty() {
                Reason::PilotFirst
            } else if updating_hub || (hub && !chosen.is_empty()) {
                Reason::HubAlone
            } else if chosen.len() >= usize::from(self.max_batch) {
                Reason::BatchLimit
            } else if free < cost + u64::from(self.reserve_slots) {
                Reason::Reserve
            } else {
                chosen.push((host.id.clone(), host.version));
                free -= cost;
                updating_hub = hub;
                continue;
            };
            plan.skipped.insert(host.id.clone(), skip);
        }
        if !chosen.is_empty() {
            // The window check proves the sum cannot exceed the offset validity limit.
            plan.batch = Some(Batch {
                release: release.clone(),
                started_at: now,
                deadline: now + budget,
                pilot,
                machines: chosen,
            });
        }
        plan
    }
}

impl Machine {
    fn skip(&self, release: &Release, downgrade: Option<Version>, in_use: bool) -> Option<Reason> {
        match self.service {
            Service::NotAllowed => return Some(Reason::NoConsent),
            Service::Disconnected => return Some(Reason::Offline),
            Service::Unsupported => return Some(Reason::NoService),
            Service::Draining => return Some(Reason::Draining),
            Service::Ready => {}
        }
        if self.version == release.version {
            return Some(if self.artifact == Some(release.artifact) {
                Reason::AlreadyCurrent
            } else {
                Reason::ChangedInstallation
            });
        }
        if release.version < self.version && downgrade != Some(release.version) {
            return Some(Reason::Downgrade);
        }
        if self.active_leases != 0 {
            return Some(Reason::InUse);
        }
        if let Role::HubAndWorkers { backup_ready } = self.role {
            if !backup_ready {
                return Some(Reason::NeedsBackup);
            }
            if in_use {
                return Some(Reason::FleetInUse);
            }
        }
        match self.compatibility {
            Compatibility::Compatible => None,
            Compatibility::IncompatibleState => Some(Reason::Schema),
            Compatibility::NoRollback => Some(Reason::Rollback),
        }
    }
}

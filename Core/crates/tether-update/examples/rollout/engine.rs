//! Persist a decision before each operation. The controller never writes a second request
//! for a missing receipt. The simulated host and the controller keep separate records.

use serde::{Deserialize, Serialize};
use tether_update::schedule::{
    Batch, Channel, Clock, Observation, Policy, Reason, ResultKind, Schedule, Verification, Window,
};
use tether_update::{Request, Stage, Version};

use super::report::{Incident, Migration, Phase, Role, Rollback, State};
use super::runner;
use super::services::{Host, Image, Package, version};

const START: u64 = 86_400;

// Replacing a shared hub can interrupt a hold on any worker, including on return.
fn check_shared_hub(services: &[Host], slot: usize) -> Result<(), Incident> {
    if services[slot].role != Role::HubAndWorkers {
        return Ok(());
    }
    if services.iter().any(|s| !s.connected) {
        return Err(Incident::Disconnected);
    }
    if services.iter().any(|s| s.holds != 0) {
        return Err(Incident::Busy);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Case {
    Disabled,
    Pilot,
    Success,
    NoService,
    Checksum,
    Unsigned,
    Artifact,
    Incompatible,
    NoBackup,
    Busy,
    Changed,
    OperatorStop,
    Disconnected,
    Migration,
    Health,
    Timeout,
    Uncertain,
    Rollback,
    BatchFailure,
    Downgrade,
    ApprovedDowngrade,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub slot: usize,
    pub generation: u64,
    pub prior: Version,
    pub downgrade_to: Option<Version>,
    pub request: Request,
    pub stage: Stage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub prior: Version,
    pub downgrade_to: Option<Version>,
    pub phase: Phase,
    pub incident: Option<Incident>,
    pub healthy_for: u64,
    generation: u64,
    last_sample: Option<u64>,
}

impl Member {
    pub(super) fn command(&self, batch: &Batch, slot: usize, stage: Stage) -> Option<Command> {
        let request = runner::request(batch, &slot.to_string(), self.prior)?;
        if request.version < self.prior && self.downgrade_to != Some(request.version) {
            return None;
        }
        Some(Command {
            slot,
            downgrade_to: self.downgrade_to,
            generation: self.generation,
            prior: self.prior,
            request,
            stage,
        })
    }

    fn sample(&mut self, now: u64) {
        self.healthy_for = self
            .last_sample
            .and_then(|last| now.checked_sub(last))
            .filter(|gap| *gap <= 60)
            .map_or(0, |gap| (self.healthy_for + gap).min(600));
        self.last_sample = Some(now);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Control {
    pub state: State,
    pub pilot: Option<u8>,
    pub rows: Vec<Member>,
    pub now: u64,
    pub schedule: Schedule,
    pub dispatched: Option<Command>,
    pub(super) stopping: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Simulation {
    pub case: Case,
    pub package: Package,
    pub control: Control,
    pub services: Vec<Host>,
    // A fresh controller can query this receipt, never infer success from the clock.
    pub receipt: Option<(Command, Result<(), Incident>)>,
}

impl Simulation {
    pub fn new(case: Case) -> Self {
        let mut package = Package::approved();
        let from = if matches!(case, Case::Downgrade | Case::ApprovedDowngrade) {
            version("1.3.0")
        } else {
            version("1.1.0")
        };
        let mut services = vec![Host::new(Role::Worker, from)];
        if matches!(case, Case::Success | Case::BatchFailure) {
            services.extend([
                Host::new(Role::Worker, from),
                Host::new(Role::Worker, from),
                Host::new(Role::HubAndWorkers, from),
            ]);
        }
        match case {
            Case::Checksum => package.release.verification = Verification::ChecksumOnly,
            Case::Unsigned => package.release.verification = Verification::Missing,
            Case::Artifact => package.bytes.push(1),
            Case::NoService => services[0].allowed = false,
            Case::Incompatible => services[0].compatible = false,
            Case::NoBackup => {
                services[0].role = Role::HubAndWorkers;
                services[0].backup_ready = false;
            }
            _ => {}
        }
        let downgrade_to = (case == Case::ApprovedDowngrade).then_some(package.release.version);
        let policy = Policy {
            channel: Channel::Stable,
            minimum_age_secs: 3600,
            window: Window {
                zone: "UTC".into(),
                start: 0,
                end: 180,
            },
            work_secs: 900,
            reserve_slots: 0,
            max_batch: 2,
            downgrade_to,
        };
        let rows = services
            .iter()
            .map(|host| Member {
                prior: host.installed.version,
                phase: Phase::Pending,
                generation: host.generation,
                incident: None,
                downgrade_to,
                last_sample: None,
                healthy_for: 0,
            })
            .collect();
        let mut control = Control {
            state: State::Disabled,
            schedule: Schedule::default(),
            pilot: None,
            rows,
            now: START,
            dispatched: None,
            stopping: false,
        };
        if case != Case::Disabled {
            if package.release != Package::approved().release {
                control.rows[0].incident = Some(Incident::Unverified);
            } else if !services[0].allowed {
                control.rows[0].incident = Some(Incident::Service);
            } else {
                control.state = State::Running;
                control.schedule = Schedule::enabled(policy, package.release.clone());
            }
        }
        Self {
            case,
            package,
            control,
            services,
            receipt: None,
        }
    }

    pub fn pause(&mut self) {
        self.confirm();
        let c = &mut self.control;
        if c.state == State::Running && !c.stopping {
            c.schedule.pause();
            c.state = State::Paused;
            for row in c.rows.iter_mut().filter(|r| r.phase == Phase::Observing) {
                row.last_sample = None;
                row.healthy_for = 0;
            }
        }
    }

    pub fn resume(&mut self) -> Result<(), &'static str> {
        let c = &mut self.control;
        if c.state != State::Paused {
            return Err("only a paused simulation can resume");
        }
        if c.schedule.frozen_reason().is_some() || c.stopping {
            return Err("simulation stopped");
        }
        let now = c.now + 1;
        let expired = match c.schedule.resume(now) {
            Ok(()) => false,
            Err(Reason::TimedOut) => true,
            Err(_) => return Err("cannot resume this schedule"),
        };
        c.state = State::Running;
        c.now = now;
        if expired {
            let i = self.active().first().copied().ok_or("no resumable batch")?;
            self.fail(i, Incident::Timeout);
        }
        Ok(())
    }

    fn active(&self) -> Vec<usize> {
        self.control
            .schedule
            .active()
            .into_iter()
            .flat_map(|b| &b.machines)
            .map(|(id, _)| id.parse::<usize>().expect("validated slot"))
            .collect()
    }

    // A later controller check cannot give an old or replaced updater result fresh credit.
    fn current_receipt(&self, i: usize) -> bool {
        let Some(progress) = &self.services[i].progress else {
            return false;
        };
        let row = &self.control.rows[i];
        let schedule = &self.control.schedule;
        let id = i.to_string();
        let (start, end) = if row.phase == Phase::Verified {
            let Some(times) = schedule.verification_times(&id) else {
                return false;
            };
            times
        } else {
            let Some(batch) = schedule.active() else {
                return false;
            };
            (batch.started_at, self.control.now)
        };
        // A receipt dated partway through the observation would invalidate the earlier work.
        let last = match row.last_sample {
            Some(last) if last <= end => last,
            None if row.phase == Phase::Observing && row.healthy_for == 0 => end,
            _ => return false,
        };
        let Some(first) = last.checked_sub(row.healthy_for) else {
            return false;
        };
        let Some(request) = runner::issued(start, &self.package.release, &id, row.prior) else {
            return false;
        };
        runner::returned(&request, row.prior, progress)
            && u64::try_from(progress.started_at).is_ok_and(|time| time >= start)
            && progress
                .finished_at
                .is_some_and(|time| u64::try_from(time).is_ok_and(|time| time <= first))
    }

    pub(super) fn drift(&self, i: usize) -> Option<Incident> {
        let row = &self.control.rows[i];
        let service = &self.services[i];
        if row.phase == Phase::Pending {
            return (service.installed != Image::original(row.prior)
                || service.generation != row.generation)
                .then_some(Incident::Changed);
        }
        if matches!(row.phase, Phase::Observing | Phase::Verified) && !self.current_receipt(i) {
            return Some(Incident::Changed);
        }
        if row.phase != Phase::Verified {
            return row
                .phase
                .stage()
                .and_then(|stage| service.check_drain(stage).err());
        }
        let release = &self.package.release;
        if !service.desired {
            Some(Incident::OperatorStop)
        } else if !service.connected {
            Some(Incident::Disconnected)
        } else if !service.allowed {
            Some(Incident::Service)
        } else if service.migration != Migration::Applied {
            Some(Incident::Migration)
        } else if service.rollback == Rollback::Failed {
            Some(Incident::Rollback)
        } else if service.rollback != Rollback::Eligible || !service.has_backup(row.prior) {
            Some(Incident::Compatibility)
        } else if service.drained
            || service.installed.version != release.version
            || service.installed.schema != 2
            || service.installed.digest != release.artifact
            || service.generation != row.generation
        {
            Some(Incident::Changed)
        } else {
            None
        }
    }

    // Report every affected machine, even when a different one is already returning.
    fn reconcile(&mut self) {
        for i in 0..self.services.len() {
            if let Some(reason) = self.drift(i) {
                self.fail(i, reason);
                self.control.rows[i].phase = Phase::Quarantined;
            }
        }
    }

    fn select(&mut self) {
        let c = &mut self.control;
        if c.rows.iter().all(|row| row.phase == Phase::Verified) {
            c.state = State::Complete;
            return;
        }
        let clock = Clock {
            now: c.now,
            zone: "UTC".into(),
            offset_minutes: 0,
            valid_until: START + 86_400,
        };
        let inventory: Vec<_> = self
            .services
            .iter()
            .enumerate()
            .map(|(i, h)| h.inventory(i))
            .collect();
        let plan = c.schedule.tick(&clock, &inventory);
        if let Some(batch) = plan.batch {
            for (id, _) in batch.machines {
                let i: usize = id.parse().expect("inventory slot");
                c.rows[i].phase = Phase::Staging;
                if batch.pilot {
                    c.pilot = Some(i as u8 + 1);
                }
            }
            return;
        }
        let Some(index) = c.rows.iter().position(|row| row.phase == Phase::Pending) else {
            self.fail(0, Incident::Uncertain);
            return;
        };
        let reason = plan
            .blocked
            .or_else(|| plan.skipped.get(&index.to_string()).copied());
        let incident = match reason {
            Some(Reason::InUse | Reason::FleetInUse | Reason::Reserve | Reason::Draining) => {
                Incident::Busy
            }
            Some(Reason::Downgrade) => Incident::Downgrade,
            Some(Reason::NeedsBackup | Reason::Schema | Reason::Rollback) => {
                Incident::Compatibility
            }
            Some(Reason::ChangedInstallation | Reason::AlreadyCurrent) => Incident::Changed,
            Some(Reason::Offline) => Incident::Disconnected,
            Some(Reason::NoService | Reason::NoConsent) => Incident::Service,
            _ => Incident::Timeout,
        };
        c.rows[index].incident = Some(incident);
        c.rows[index].phase = Phase::Stopped;
        c.state = State::Stopped;
    }

    fn fail(&mut self, i: usize, incident: Incident) {
        let c = &mut self.control;
        c.stopping = true;
        let row = &mut c.rows[i];
        row.incident = Some(incident);
        if matches!(
            incident,
            Incident::Uncertain | Incident::Disconnected | Incident::Changed | Incident::Rollback
        ) || (incident == Incident::OperatorStop && self.services[i].drained)
        {
            row.phase = Phase::Quarantined;
        }
        if let Some(batch) = c.schedule.active() {
            let sample = Observation {
                machine: i.to_string(),
                artifact: batch.release.artifact,
                started_at: batch.started_at,
                observed_at: c.now,
                result: ResultKind::Failed,
            };
            c.schedule.observe(&sample);
        }
    }

    pub(super) fn confirm(&mut self) {
        let Some(cmd) = self.control.dispatched.take() else {
            return;
        };
        let i = cmd.slot;
        let result = self
            .receipt
            .take()
            .filter(|(receipt, _)| receipt == &cmd)
            .map_or(Err(Incident::Uncertain), |(_, result)| result);
        let result = result.and_then(|()| {
            if cmd.stage == Stage::Returning {
                self.services[i].returned_to(&cmd)
            } else {
                Ok(())
            }
        });
        if let Err(reason) = result {
            if cmd.stage == Stage::Returning {
                self.control.rows[i].phase = Phase::Quarantined;
                // Keep the original cause as well as the failed return.
                let service = &mut self.services[i];
                if service.generation == cmd.generation && service.rollback != Rollback::Unavailable
                {
                    service.rollback = Rollback::Failed;
                }
                if self.control.rows[i].incident.is_none() {
                    self.control.rows[i].incident = Some(reason);
                }
            } else {
                self.fail(i, reason);
            }
            return;
        }
        self.control.rows[i].phase = match cmd.stage {
            Stage::Checking => Phase::VerifiedArtifact,
            Stage::Copying => Phase::Draining,
            Stage::Waiting => Phase::Switching,
            Stage::Installing => Phase::Restarting,
            Stage::Restarting => Phase::Observing,
            Stage::Returning => Phase::Restored,
            Stage::Unknown => unreachable!("not issued by the simulation"),
        };
    }

    fn recovery(&mut self, group: &[usize]) -> Option<Command> {
        for &i in group {
            let shared = check_shared_hub(&self.services, i);
            let row = &mut self.control.rows[i];
            let service = &mut self.services[i];
            if row.phase == Phase::Quarantined {
                continue;
            }
            // The replacement owns its staged bytes and rollback record.
            if service.generation != row.generation {
                row.incident.get_or_insert(Incident::Changed);
                row.phase = Phase::Quarantined;
                continue;
            }
            service.staged = None;
            if row.phase == Phase::Restored {
                // A different member may have been returning while this one went away.
                let result = self
                    .control
                    .schedule
                    .active()
                    .and_then(|batch| row.command(batch, i, Stage::Returning))
                    .ok_or(Incident::Uncertain)
                    .and_then(|cmd| service.returned_to(&cmd));
                if let Err(reason) = result {
                    row.incident.get_or_insert(reason);
                    row.phase = Phase::Quarantined;
                    service.rollback = Rollback::Failed;
                }
                continue;
            }
            if service.drained || service.installed != Image::original(row.prior) {
                if let Err(reason) = service.check(row.generation).and(shared) {
                    row.incident.get_or_insert(reason);
                    row.phase = Phase::Quarantined;
                    continue;
                }
                if let Some(order) =
                    row.command(self.control.schedule.active()?, i, Stage::Returning)
                {
                    return Some(order);
                }
                row.phase = Phase::Quarantined;
                row.incident.get_or_insert(Incident::Uncertain);
                continue;
            }
            row.phase = Phase::Stopped;
        }
        self.control.state = State::Stopped;
        None
    }

    fn observe(&mut self, group: &[usize]) {
        let batch = self.control.schedule.active().unwrap().clone();
        for &i in group {
            let cmd = self.control.rows[i]
                .command(&batch, i, Stage::Restarting)
                .unwrap();
            let case = self.fault(i);
            let service = &mut self.services[i];
            if let Err(reason) = service.probe(&cmd, &batch.release, case) {
                self.fail(i, reason);
                return;
            }
            let c = &mut self.control;
            c.rows[i].sample(c.now);
            c.schedule.observe(&Observation {
                machine: i.to_string(),
                artifact: service.installed.digest,
                started_at: batch.started_at,
                observed_at: c.now,
                result: ResultKind::Healthy {
                    version: service.installed.version,
                    useful: true,
                },
            });
        }
        if self.control.schedule.active().is_none() {
            for &i in group {
                self.control.rows[i].phase = Phase::Verified;
                self.services[i].staged = None;
            }
        }
    }

    fn fault(&self, slot: usize) -> Case {
        match self.case {
            Case::BatchFailure if slot != 2 => Case::Success,
            other => other,
        }
    }

    /// Every member reaches the same barrier before the first switch. A shared hub
    /// also needs every other installation to remain idle and reachable.
    fn plan(&mut self) -> Option<Command> {
        self.confirm();
        let group = self.active();
        self.reconcile();
        if self.control.stopping {
            return self.recovery(&group);
        }
        if group.is_empty() {
            self.control.now += 1;
            self.select();
            return None;
        }
        let i = *group
            .iter()
            .min_by_key(|&&i| self.control.rows[i].phase)
            .unwrap();
        let observing = self.control.rows[i].phase == Phase::Observing;
        let c = &mut self.control;
        let batch = c.schedule.active().unwrap();
        c.now += if observing && c.rows[i].last_sample.is_some() {
            60
        } else {
            1
        };
        if observing && self.case == Case::Timeout {
            c.now = batch.deadline + 1;
        }
        if c.now > batch.deadline {
            self.fail(i, Incident::Timeout);
            return None;
        }
        if let Err(reason) = check_shared_hub(&self.services, i) {
            self.fail(i, reason);
            return None;
        }
        if observing {
            self.observe(&group);
            return None;
        }
        if c.rows[i].phase == Phase::Switching {
            for &slot in &group {
                let Some(order) = c.rows[slot].command(batch, slot, Stage::Installing) else {
                    self.fail(slot, Incident::Compatibility);
                    return None;
                };
                if let Err(reason) = self.services[slot].pre_switch(&order, &self.package) {
                    self.fail(slot, reason);
                    return None;
                }
            }
        }
        let order = c.rows[i]
            .phase
            .stage()
            .and_then(|stage| c.rows[i].command(batch, i, stage));
        if order.is_none() {
            self.fail(i, Incident::Compatibility);
        }
        order
    }

    /// A simulated durable write separates reserving an operation from calling its
    /// adapter. Dropping the acknowledgment cannot turn that operation into a new one.
    pub fn advance(&mut self) -> Result<(), &'static str> {
        if self.control.state != State::Running {
            return Ok(());
        }
        if self.control.schedule.frozen_reason().is_some() && !self.control.stopping {
            return Err("schedule stopped without a recovery record");
        }
        let Some(cmd) = self.plan() else {
            return Ok(());
        };
        // Recovery goes through exactly the same barrier as a forward step.
        self.control.dispatched = Some(cmd.clone());
        let record = serde_json::to_vec(&self.control).map_err(|_| "cannot save controller")?;
        self.control = serde_json::from_slice(&record).map_err(|_| "invalid controller")?;
        self.execute(cmd);
        Ok(())
    }

    fn execute(&mut self, cmd: Command) {
        let case = self.fault(cmd.slot);
        let service = &mut self.services[cmd.slot];
        match (case, cmd.stage) {
            (Case::OperatorStop, Stage::Copying) => service.desired = false,
            (Case::Busy, Stage::Waiting) => service.holds = 1,
            (Case::Changed, Stage::Installing) => service.generation += 1,
            (Case::Disconnected, Stage::Restarting) => service.connected = false,
            _ => {}
        }
        let result = service.apply(&cmd, &self.package, case, self.control.now);
        if case != Case::Uncertain || cmd.stage != Stage::Installing {
            self.receipt = Some((cmd, result));
        }
    }
}

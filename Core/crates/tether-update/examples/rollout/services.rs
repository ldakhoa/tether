//! Fake packages and services. Only a built-in approval can authorize a fixture. No keys,
//! package managers, service APIs, processes, network requests or real devices are involved.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tether_update::schedule::{
    Channel, Compatibility, Machine, Release, Role as Placement, Service, Verification,
};
use tether_update::{Outcome, Progress, Stage, Version};

use super::report::{Incident, Migration, Role, Rollback};
use super::{Case, Command, runner};

#[cfg(test)]
mod tests;

pub fn version(text: &str) -> Version {
    Version::parse(text).expect("fixture version")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Image {
    pub version: Version,
    pub digest: [u8; 32],
    pub schema: u8,
}

impl Image {
    pub fn original(v: Version) -> Self {
        Self {
            version: v,
            digest: Sha256::digest(format!("saved {v}")).into(),
            schema: 1,
        }
    }

    fn target(release: &Release, schema: u8) -> Self {
        Self {
            version: release.version,
            digest: release.artifact,
            schema,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub release: Release,
    pub bytes: Vec<u8>,
}

impl Package {
    /// A signed catalog is a fixture here. The digest comes from the approved entry,
    /// never from the package being checked.
    pub fn approved() -> Self {
        let bytes = b"example update for 1.2.0".to_vec();
        Self {
            release: Release {
                version: version("1.2.0"),
                channel: Channel::Stable,
                published_at: 0,
                artifact: Sha256::digest(&bytes).into(),
                verification: Verification::ApprovedSignature,
            },
            bytes,
        }
    }

    pub fn verify(&self, bytes: &[u8]) -> Result<(), Incident> {
        if self.release != Self::approved().release {
            return Err(Incident::Unverified);
        }
        if <[u8; 32]>::from(Sha256::digest(bytes)) != self.release.artifact {
            return Err(Incident::Artifact);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Operation {
    DrainWorkers,
    DrainHub,
    Install,
    StartHub,
    StartWorkers,
    Restore,
    Grant,
    Read,
    Release,
}

/// The operation journal keeps the grant numbers distinct across controller restarts.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Grant {
    request: String,
    generation: u64,
    number: usize,
}

impl Grant {
    fn verify(&self, read: Option<Grant>, release: Option<Grant>) -> Result<(), Incident> {
        if release.as_ref() != Some(self) || read.as_ref() != Some(self) {
            return Err(Incident::Health);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Host {
    pub role: Role,
    pub generation: u64,
    pub installed: Image,
    pub migration: Migration,
    pub rollback: Rollback,
    pub connected: bool,
    pub desired: bool,
    pub allowed: bool,
    pub compatible: bool,
    pub backup_ready: bool,
    pub holds: u32,
    pub operations: Vec<Operation>,
    pub progress: Option<Progress>,
    pub staged: Option<Vec<u8>>,
    /// Exact prior build and schema the operator has permitted us to restore.
    pub approved_return: Option<Image>,
    pub saved: Option<Image>,
    pub drained: bool,
}

impl Host {
    pub fn new(role: Role, prior: Version) -> Self {
        let installed = Image::original(prior);
        Self {
            role,
            generation: 1,
            approved_return: Some(installed.clone()),
            installed,
            migration: Migration::None,
            rollback: Rollback::Unavailable,
            connected: true,
            desired: true,
            allowed: true,
            compatible: true,
            backup_ready: true,
            holds: 0,
            operations: Vec::new(),
            progress: None,
            staged: None,
            saved: None,
            drained: false,
        }
    }

    pub fn observable(&self) -> bool {
        self.connected && self.desired && !self.drained
    }

    pub fn inventory(&self, slot: usize) -> Machine {
        Machine {
            id: slot.to_string(),
            role: match self.role {
                Role::Worker => Placement::Worker,
                Role::HubAndWorkers => Placement::HubAndWorkers {
                    backup_ready: self.backup_ready,
                },
            },
            service: if !self.connected {
                Service::Disconnected
            } else if !self.allowed || !self.desired {
                Service::NotAllowed
            } else if self.drained {
                Service::Draining
            } else {
                Service::Ready
            },
            version: self.installed.version,
            artifact: Some(self.installed.digest),
            compatibility: if !self.compatible {
                Compatibility::IncompatibleState
            } else if self.approved_return.is_none() {
                Compatibility::NoRollback
            } else {
                Compatibility::Compatible
            },
            active_leases: self.holds,
            free_slots: u32::from(self.observable() && self.holds == 0),
            recent_work: slot as u64,
        }
    }

    fn start(&mut self) {
        if self.role == Role::HubAndWorkers {
            self.operations.push(Operation::StartHub);
        }
        self.operations.push(Operation::StartWorkers);
        self.drained = false;
    }

    fn stop(&mut self) {
        self.operations.push(Operation::DrainWorkers);
        if self.role == Role::HubAndWorkers {
            self.operations.push(Operation::DrainHub);
        }
        self.drained = true;
    }

    pub fn check(&self, generation: u64) -> Result<(), Incident> {
        if !self.desired {
            return Err(Incident::OperatorStop);
        }
        if !self.connected {
            return Err(Incident::Disconnected);
        }
        if !self.allowed {
            return Err(Incident::Service);
        }
        if self.generation != generation {
            return Err(Incident::Changed);
        }
        if self.holds != 0 {
            return Err(Incident::Busy);
        }
        Ok(())
    }

    /// Only a confirmed Waiting operation may take credit for draining the worker.
    /// Starting it again after somebody else drained it would undo their stop.
    pub fn check_drain(&self, stage: Stage) -> Result<(), Incident> {
        if self.drained && matches!(stage, Stage::Checking | Stage::Copying | Stage::Waiting) {
            return Err(if self.desired {
                Incident::Changed
            } else {
                Incident::OperatorStop
            });
        }
        Ok(())
    }

    pub fn has_backup(&self, prior: Version) -> bool {
        let prior = Image::original(prior);
        self.compatible
            && self.backup_ready
            && self.saved.as_ref() == Some(&prior)
            && self.approved_return.as_ref() == Some(&prior)
    }

    fn pending(&self, cmd: &Command, stage: Stage) -> bool {
        self.progress.as_ref().is_some_and(|p| {
            p.id == cmd.request.id
                && p.by_hub
                && p.from == cmd.prior
                && p.to == Some(cmd.request.version)
                && p.stage == stage
                && p.outcome.is_none()
                && p.reason.is_none()
                && p.failed_at.is_none()
                && p.finished_at.is_none()
                && !p.down
        })
    }

    /// A drained sibling may have already installed the same approved release.
    /// Its updater must still identify this decision and the exact installed image.
    pub fn pre_switch(&self, cmd: &Command, package: &Package) -> Result<(), Incident> {
        self.check(cmd.generation)?;
        if !self.has_backup(cmd.prior)
            || self.rollback != Rollback::Eligible
            || cmd.request.now
            || cmd.request.version != package.release.version
            || (cmd.request.version < cmd.prior && cmd.downgrade_to != Some(cmd.request.version))
        {
            return Err(Incident::Compatibility);
        }
        package.verify(self.staged.as_deref().ok_or(Incident::Artifact)?)?;
        if !self.drained {
            return Err(Incident::Uncertain);
        }
        let switched = self.operations.contains(&Operation::Install);
        let valid = if switched {
            matches!(cmd.stage, Stage::Installing | Stage::Restarting)
                && self.pending(cmd, Stage::Installing)
                && self.migration == Migration::Applied
                && self.installed == Image::target(&package.release, 2)
        } else {
            cmd.stage == Stage::Installing
                && self.pending(cmd, Stage::Waiting)
                && self.migration == Migration::Pending
                && self.installed == Image::original(cmd.prior)
        };
        if !valid {
            return Err(Incident::Changed);
        }
        Ok(())
    }

    /// A failed migration is the one known partial installation. It still has the
    /// prior schema. No other mixture of saved and target state is safe to replace.
    fn can_return(&self, cmd: &Command, case: Case) -> bool {
        let release = Package::approved().release;
        if !self.has_backup(cmd.prior)
            || self.rollback != Rollback::Eligible
            || cmd.request.version != release.version
            || cmd.request.now
        {
            return false;
        }
        let prior = Image::original(cmd.prior);
        if !self.operations.contains(&Operation::Install) {
            return self.drained
                && self.migration == Migration::Pending
                && self.installed == prior
                && self.pending(cmd, Stage::Waiting);
        }
        if self.migration == Migration::Failed {
            return case == Case::Migration
                && self.drained
                && self.pending(cmd, Stage::Installing)
                && self.installed == Image::target(&release, prior.schema);
        }
        self.migration == Migration::Applied
            && self.installed == Image::target(&release, 2)
            && if self.drained {
                self.pending(cmd, Stage::Installing)
            } else {
                self.progress
                    .as_ref()
                    .is_some_and(|p| runner::returned(&cmd.request, cmd.prior, p))
            }
    }

    fn restore(&mut self, cmd: &Command, case: Case) -> Result<(), Incident> {
        if !self.can_return(cmd, case) {
            self.rollback = Rollback::Unavailable;
            return Err(Incident::Rollback);
        }
        if !self.drained {
            self.stop();
        }
        self.operations.push(Operation::Restore);
        if case == Case::Rollback {
            self.rollback = Rollback::Failed;
            return Err(Incident::Rollback);
        }
        self.installed = Image::original(cmd.prior);
        self.migration = Migration::Restored;
        self.start();
        self.rollback = Rollback::Returned;
        Ok(())
    }

    /// A return receipt alone cannot establish that the expected service is back.
    pub fn returned_to(&self, cmd: &Command) -> Result<(), Incident> {
        self.check(cmd.generation)?;
        if cmd.stage != Stage::Returning
            || !self.observable()
            || !self.has_backup(cmd.prior)
            || self.installed != Image::original(cmd.prior)
            || self.migration != Migration::Restored
            || self.rollback != Rollback::Returned
            || !self.progress.as_ref().is_some_and(|p| {
                p.id == cmd.request.id
                    && p.by_hub
                    && p.from == cmd.prior
                    && p.to == Some(cmd.request.version)
            })
        {
            return Err(Incident::Rollback);
        }
        Ok(())
    }

    /// The same stages as the updater. Desired state, instance, holds and staged bytes
    /// are checked again after each interruption, including just before a switch.
    pub fn apply(
        &mut self,
        cmd: &Command,
        package: &Package,
        case: Case,
        now: u64,
    ) -> Result<(), Incident> {
        self.check(cmd.generation)?;
        self.check_drain(cmd.stage)?;
        if cmd.stage == Stage::Returning {
            return self.restore(cmd, case);
        }
        if cmd.request.version != package.release.version
            || cmd.request.now
            || (cmd.request.version < cmd.prior
                && (cmd.downgrade_to != Some(cmd.request.version)
                    || case != Case::ApprovedDowngrade))
        {
            return Err(Incident::Compatibility);
        }
        let prior = Image::original(cmd.prior);
        if !self.compatible || !self.backup_ready || self.approved_return.as_ref() != Some(&prior) {
            return Err(Incident::Compatibility);
        }
        if matches!(cmd.stage, Stage::Installing | Stage::Restarting) {
            self.pre_switch(cmd, package)?;
        } else {
            if self.installed != prior {
                return Err(Incident::Changed);
            }
            if cmd.stage == Stage::Checking {
                self.staged = Some(package.bytes.clone());
            }
            package.verify(self.staged.as_deref().ok_or(Incident::Artifact)?)?;
        }
        if cmd.stage == Stage::Checking {
            self.progress = Some(Progress {
                id: cmd.request.id.clone(),
                by_hub: true,
                from: cmd.prior,
                to: Some(cmd.request.version),
                stage: Stage::Checking,
                outcome: None,
                reason: None,
                failed_at: None,
                down: false,
                started_at: now as i64,
                finished_at: None,
                noted: false,
            });
            return Ok(());
        }
        let previous = match cmd.stage {
            Stage::Copying => Stage::Checking,
            Stage::Waiting => Stage::Copying,
            Stage::Installing => Stage::Waiting,
            Stage::Restarting => Stage::Installing,
            _ => return Err(Incident::Uncertain),
        };
        if !self.pending(cmd, previous) {
            return Err(Incident::Changed);
        }
        let progress = self.progress.as_mut().ok_or(Incident::Changed)?;
        progress.stage = cmd.stage;
        match cmd.stage {
            Stage::Copying => {
                self.saved = Some(self.installed.clone());
                self.rollback = Rollback::Eligible;
                self.migration = Migration::Pending;
            }
            Stage::Waiting => {
                if !progress.pauses() || self.saved.as_ref() != Some(&prior) {
                    return Err(Incident::Compatibility);
                }
                self.stop();
            }
            Stage::Installing => {
                self.operations.push(Operation::Install);
                self.installed.version = cmd.request.version;
                self.installed.digest = package.release.artifact;
                if case == Case::Migration {
                    self.migration = Migration::Failed;
                    return Err(Incident::Migration);
                }
                self.installed.schema = 2;
                self.migration = Migration::Applied;
            }
            Stage::Restarting => {
                progress.outcome = Some(Outcome::Updated);
                progress.finished_at = Some(now as i64);
                self.start();
            }
            _ => return Err(Incident::Uncertain),
        }
        Ok(())
    }

    fn reserve(&mut self, cmd: &Command) -> Grant {
        let expected = Grant {
            request: cmd.request.id.clone(),
            generation: cmd.generation,
            number: self.operations.len(),
        };
        self.operations.push(Operation::Grant);
        self.holds += 1;
        expected
    }

    fn active_grant(&self) -> Option<Grant> {
        if self.holds != 1 || !self.observable() {
            return None;
        }
        Some(Grant {
            request: self.progress.as_ref()?.id.clone(),
            generation: self.generation,
            number: self
                .operations
                .iter()
                .rposition(|op| *op == Operation::Grant)?,
        })
    }

    /// The fixture device displays the current worker reservation. A cached
    /// response from an earlier read, even on the same build, is different.
    fn read_device(&mut self, case: Case) -> Option<Grant> {
        self.operations.push(Operation::Read);
        match case {
            Case::Health | Case::Rollback | Case::BatchFailure => None,
            _ => self.active_grant(),
        }
    }

    fn release(&mut self, expected: &Grant) -> Option<Grant> {
        let active = self.active_grant().filter(|grant| grant == expected)?;
        self.holds = 0;
        self.operations.push(Operation::Release);
        Some(active)
    }

    /// A fresh synthetic reservation, read and release on the returning worker. Merely
    /// answering a version query cannot produce this sample.
    pub fn probe(&mut self, cmd: &Command, release: &Release, case: Case) -> Result<(), Incident> {
        self.check(cmd.generation)?;
        if !self.has_backup(cmd.prior) || self.rollback != Rollback::Eligible {
            return Err(Incident::Compatibility);
        }
        if !self.observable()
            || cmd.stage != Stage::Restarting
            || *release != Package::approved().release
            || self.installed != Image::target(release, 2)
            || cmd.request.version != release.version
            || self.migration != Migration::Applied
            || !self
                .progress
                .as_ref()
                .is_some_and(|p| runner::returned(&cmd.request, cmd.prior, p))
        {
            return Err(Incident::Changed);
        }
        let expected = self.reserve(cmd);
        let read = self.read_device(case);
        // A failed read must still relinquish its own reservation.
        let released = self.release(&expected);
        expected.verify(read, released)
    }
}

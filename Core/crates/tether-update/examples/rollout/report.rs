//! Closed, display-only projection. No service IDs, package paths, logs or checkpoint data.

use serde::{Deserialize, Serialize};
use tether_update::{Stage, Version};

use super::Simulation;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Disabled,
    Running,
    Paused,
    Stopped,
    Complete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Worker,
    HubAndWorkers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Pending,
    Staging,
    VerifiedArtifact,
    Draining,
    Switching,
    Restarting,
    Observing,
    Verified,
    Stopped,
    Restored,
    Quarantined,
}

impl Phase {
    pub fn stage(self) -> Option<Stage> {
        Some(match self {
            Self::Staging => Stage::Checking,
            Self::VerifiedArtifact => Stage::Copying,
            Self::Draining => Stage::Waiting,
            Self::Switching => Stage::Installing,
            Self::Restarting => Stage::Restarting,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Migration {
    None,
    Pending,
    Applied,
    Restored,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rollback {
    Unavailable,
    Eligible,
    Returned,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Incident {
    Service,
    Unverified,
    Artifact,
    Compatibility,
    Downgrade,
    Busy,
    Changed,
    OperatorStop,
    Disconnected,
    Migration,
    Health,
    Timeout,
    Uncertain,
    Rollback,
}

impl Incident {
    pub fn recovery(self) -> &'static str {
        match self {
            Self::Service => "Check service installation and permission for each unit.",
            Self::Unverified => "Obtain approved signed release metadata.",
            Self::Artifact => "Compare the staged bytes with the approved release.",
            Self::Compatibility => "Check schema support and the backup for the prior version.",
            Self::Downgrade => "Obtain explicit operator approval for this exact downgrade.",
            Self::Busy => "Wait for active holds to end and review spare capacity.",
            Self::Changed => "Identify the installed build and review the plan again.",
            Self::OperatorStop => "Leave the service stopped until the operator requests a start.",
            Self::Disconnected => "Reconcile the installed version and health after reconnecting.",
            Self::Migration => "Inspect the saved state and schema before any further update.",
            Self::Health => "Check service health, a fresh device operation and release.",
            Self::Timeout => "Check what finished and review the maintenance window.",
            Self::Uncertain => "Inspect the installation and reconcile the outstanding operation.",
            Self::Rollback => "Keep the machine isolated and recover from a verified backup.",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub slot: u8,
    pub role: Role,
    pub prior: Version,
    pub observed: Option<Version>,
    pub phase: Phase,
    pub health_seconds: u64,
    pub downgrade_approved: bool,
    pub operator_stopped: bool,
    pub migration: Migration,
    pub rollback: Rollback,
    pub incident: Option<Incident>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    format: &'static str,
    target: Version,
    pub state: State,
    #[serde(rename = "recoveryPending")]
    pub recovery_pending: bool,
    pilot: Option<u8>,
    pub machines: Vec<Row>,
}

impl Simulation {
    pub fn report(&self) -> Report {
        let control = &self.control;
        Report {
            format: "tether-rollout-simulation-v1",
            target: self.package.release.version,
            state: if control.stopping {
                State::Stopped
            } else {
                control.state
            },
            recovery_pending: control.stopping && control.state == State::Running,
            pilot: control.pilot,
            machines: control
                .rows
                .iter()
                .zip(&self.services)
                .enumerate()
                .map(|(index, (row, service))| Row {
                    slot: index as u8 + 1,
                    role: service.role,
                    prior: row.prior,
                    observed: service.observable().then_some(service.installed.version),
                    phase: row.phase,
                    health_seconds: row.healthy_for,
                    downgrade_approved: row.downgrade_to == Some(self.package.release.version),
                    operator_stopped: !service.desired,
                    migration: service.migration,
                    rollback: service.rollback,
                    incident: row.incident,
                })
                .collect(),
        }
    }
}

impl std::fmt::Display for Report {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(
            out,
            "Offline simulation   Target {}   {:?}   Pilot {}",
            self.target,
            self.state,
            self.pilot
                .map_or_else(|| "none".into(), |slot| slot.to_string())
        )?;
        if self.recovery_pending {
            writeln!(
                out,
                "Further updates are blocked. Resume this simulation checkpoint only to finish recovery checks."
            )?;
        }
        for row in &self.machines {
            let observed = row
                .observed
                .map_or_else(|| "unknown".into(), |v| v.to_string());
            writeln!(
                out,
                "  {}  {:?}  {} -> {}  {:?}  {} s healthy",
                row.slot, row.role, row.prior, observed, row.phase, row.health_seconds
            )?;
            writeln!(
                out,
                "     Migration {:?}   Rollback {:?}   Downgrade approved {}",
                row.migration, row.rollback, row.downgrade_approved
            )?;
            if row.operator_stopped && row.incident != Some(Incident::OperatorStop) {
                writeln!(out, "     {}", Incident::OperatorStop.recovery())?;
            }
            if row.rollback == Rollback::Failed && row.incident != Some(Incident::Rollback) {
                writeln!(out, "     {}", Incident::Rollback.recovery())?;
            }
            if let Some(reason) = row.incident {
                writeln!(out, "     {:?}. {}", reason, reason.recovery())?;
            }
        }
        Ok(())
    }
}

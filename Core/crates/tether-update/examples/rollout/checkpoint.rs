//! Only a locally produced, bounded simulation checkpoint can resume. The checksum catches
//! accidental damage. It is never a package approval or an authentication mechanism.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tether_update::{Stage, schedule::Reason};

use super::{
    Simulation,
    report::{Phase, State},
};

pub const LIMIT: usize = 128 * 1024;
const FORMAT: &str = "tether-fake-services-v1";
const BAD: &str = "invalid simulation checkpoint";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    format: String,
    checksum: [u8; 32],
    snapshot: Simulation,
}

fn checksum(sim: &Simulation) -> Result<[u8; 32], &'static str> {
    let bytes = serde_json::to_vec(sim).map_err(|_| BAD)?;
    Ok(Sha256::digest(bytes).into())
}

impl Simulation {
    pub fn save(&self) -> Result<String, &'static str> {
        let file = File {
            format: FORMAT.into(),
            checksum: checksum(self)?,
            snapshot: self.clone(),
        };
        let text = serde_json::to_string(&file).map_err(|_| BAD)?;
        if text.len() >= LIMIT {
            return Err(BAD);
        }
        Ok(text)
    }

    pub fn restore(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() > LIMIT {
            return Err(BAD);
        }
        let file: File = serde_json::from_slice(bytes).map_err(|_| BAD)?;
        let sim = file.snapshot;
        if file.format != FORMAT
            || checksum(&sim)? != file.checksum
            || sim.save()?.as_bytes() != bytes.trim_ascii()
            || !sim.valid()
        {
            return Err(BAD);
        }
        Ok(sim)
    }

    fn valid(&self) -> bool {
        let seed = Self::new(self.case);
        let c = &self.control;
        if seed.package != self.package
            || seed.services.len() != self.services.len()
            || c.rows.len() != self.services.len()
            || c.now < seed.control.now
            || c.now > seed.control.now + 86_400
            || c.pilot
                .is_some_and(|slot| slot == 0 || usize::from(slot) > c.rows.len())
            || c.schedule.release() != seed.control.schedule.release()
            || c.schedule.policy() != seed.control.schedule.policy()
            || c.schedule.last_tick().is_some_and(|t| t > c.now)
            || c.schedule.pilot() != c.pilot.map(|n| (n - 1).to_string()).as_deref()
            || (c.schedule.is_paused() != (c.state == State::Paused)
                && !(c.stopping
                    && c.schedule.is_paused()
                    && c.schedule.frozen_reason() == Some(Reason::TimedOut)))
            || (c.schedule.frozen_reason().is_some() && !c.stopping)
            || (c.stopping && !matches!(c.state, State::Running | State::Stopped))
            || (c.state == State::Complete
                && (c.schedule.active().is_some()
                    || (0..c.rows.len()).any(|i| self.drift(i).is_some())))
            || (matches!(c.state, State::Running | State::Paused)
                && !c.stopping
                && c.rows
                    .iter()
                    .any(|r| r.incident.is_some() || r.phase >= Phase::Stopped))
            || (c.stopping && !c.rows.iter().any(|row| row.incident.is_some()))
            || (c.state == State::Disabled && self != &seed)
            || (c.state != State::Disabled && c.schedule.release().is_none())
            || (c.state == State::Stopped && c.rows.iter().all(|r| r.incident.is_none()))
            || (c.state == State::Complete && c.rows.iter().any(|r| r.phase != Phase::Verified))
        {
            return false;
        }
        if let Some(batch) = c.schedule.active() {
            for (id, prior) in &batch.machines {
                let Ok(i) = id.parse::<usize>() else {
                    return false;
                };
                if i >= c.rows.len() || id != &i.to_string() || c.rows[i].prior != *prior {
                    return false;
                }
            }
        }
        let verified: Vec<_> = c.schedule.verified().collect();
        if verified.iter().any(|id| {
            !c.rows.iter().enumerate().any(|(i, r)| {
                i.to_string() == *id && matches!(r.phase, Phase::Verified | Phase::Quarantined)
            })
        }) {
            return false;
        }
        for (i, row) in c.rows.iter().enumerate() {
            let active = c
                .schedule
                .active()
                .is_some_and(|b| b.machines.iter().any(|(id, _)| *id == i.to_string()));
            if (!c.stopping
                && active != (row.phase >= Phase::Staging && row.phase <= Phase::Observing))
                || (row.phase == Phase::Verified && !verified.contains(&i.to_string().as_str()))
                || row.prior != seed.control.rows[i].prior
                || row.downgrade_to != seed.control.rows[i].downgrade_to
                || self.services[i].role != seed.services[i].role
                || row.healthy_for > 600
                || (row.phase == Phase::Verified
                    && c.pilot == Some(i as u8 + 1)
                    && row.healthy_for != 600)
            {
                return false;
            }
        }
        if let Some(cmd) = &c.dispatched {
            if c.state != State::Running {
                return false;
            }
            let Some(batch) = c.schedule.active() else {
                return false;
            };
            let Some(row) = c.rows.get(cmd.slot) else {
                return false;
            };
            let stage = if c.stopping {
                Some(Stage::Returning)
            } else {
                row.phase.stage()
            };
            if stage != Some(cmd.stage)
                || row.command(batch, cmd.slot, cmd.stage).as_ref() != Some(cmd)
            {
                return false;
            }
        } else if self.receipt.is_some() {
            return false;
        }
        true
    }
}

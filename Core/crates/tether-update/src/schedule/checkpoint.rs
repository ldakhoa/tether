//! Check internal consistency on restore. A truncated record must never look like a
//! new rollout. The caller is responsible for durable storage and authenticating its input.

use super::{Policy, Reason, Release, Schedule, observation::Active};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Schema {
    #[default]
    V1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    pub(super) release: Release,
    pub(super) started_at: u64,
    pub(super) checked_at: u64,
    pub(super) pilot: bool,
}

// Require even the nullable keys. Serde otherwise silently fills missing fields with None.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    schema: Schema,
    #[serde(deserialize_with = "Option::deserialize")]
    selected: Option<(Policy, Release)>,
    paused: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    frozen: Option<Reason>,
    #[serde(deserialize_with = "Option::deserialize")]
    last_tick: Option<u64>,
    checked: BTreeMap<String, Receipt>,
    #[serde(deserialize_with = "Option::deserialize")]
    active: Option<Active>,
}

impl TryFrom<Record> for Schedule {
    type Error = &'static str;

    fn try_from(record: Record) -> Result<Self, Self::Error> {
        let model = Self {
            schema: record.schema,
            selected: record.selected,
            paused: record.paused,
            frozen: record.frozen,
            last_tick: record.last_tick,
            checked: record.checked,
            active: record.active,
        };
        model
            .valid()
            .then_some(model)
            .ok_or("inconsistent update checkpoint")
    }
}

impl Schedule {
    fn valid(&self) -> bool {
        let Some((policy, release)) = &self.selected else {
            return self == &Self::default();
        };
        if policy.approved(release).is_err()
            || !matches!(
                self.frozen,
                None | Some(Reason::Unhealthy | Reason::TimedOut | Reason::ChangedInstallation)
            )
        {
            return false;
        }
        let Some(now) = self.last_tick else {
            return self.checked.is_empty() && self.active.is_none() && self.frozen.is_none();
        };
        let old_enough = |start: u64| {
            start
                .checked_sub(release.published_at)
                .is_some_and(|age| age >= policy.minimum_age_secs)
        };
        if !self.checked.is_empty() {
            let mut pilots = self.checked.values().filter(|r| r.pilot);
            let Some(pilot) = pilots.next() else {
                return false;
            };
            if pilots.next().is_some()
                || pilot.checked_at.saturating_sub(pilot.started_at) < super::OBSERVE
                || self.checked.iter().any(|(id, row)| {
                    id.trim().is_empty()
                        || row.release != *release
                        || row.checked_at > now
                        || row.checked_at < row.started_at
                        || row.checked_at - row.started_at > policy.budget(row.pilot)
                        || !old_enough(row.started_at)
                        || (!row.pilot && row.started_at <= pilot.checked_at)
                })
            {
                return false;
            }
        }
        let Some(active) = &self.active else {
            return self.frozen.is_none() || !self.checked.is_empty();
        };
        let batch = &active.batch;
        let mut ids = BTreeSet::new();
        batch.release == *release
            && old_enough(batch.started_at)
            && batch.pilot == self.checked.is_empty()
            && batch.started_at.checked_add(policy.budget(batch.pilot)) == Some(batch.deadline)
            && self
                .checked
                .values()
                .all(|row| row.checked_at < batch.started_at)
            && !batch.machines.is_empty()
            && (!batch.pilot || batch.machines.len() == 1)
            && batch.machines.len() <= usize::from(policy.max_batch)
            && batch.machines.iter().all(|(id, version)| {
                !id.trim().is_empty()
                    && ids.insert(id)
                    && !self.checked.contains_key(id)
                    && *version != release.version
                    && (*version < release.version || policy.downgrade_to == Some(release.version))
            })
            && active.valid(now, self.paused)
    }
}

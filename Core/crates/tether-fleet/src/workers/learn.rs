//! What the supervisor learns: when devices of each baseline were granted, and how long each
//! phase usually takes. No holder, token, device or generation is ever written here.
use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::store;

pub const MAX_GRANTS: usize = 10_000;
pub const KEEP_MS: u64 = 30 * 24 * 3600 * 1000;
pub const WINDOW_MS: u64 = 24 * 3600 * 1000;
const MAX_TIMINGS: usize = 20;
const MAX_BASELINES: usize = 64;
const MAX_MISSED: usize = 1_000;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Provisioning,
    Starting,
    Retiring,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    /// Baseline name and version.
    pub b: String,
    /// Milliseconds since 1970.
    pub t: u64,
    /// How many devices of this baseline were held at that moment, this one included.
    pub n: u8,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Learned {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub grants: Vec<Grant>,
    #[serde(default)]
    pub timings: BTreeMap<String, BTreeMap<Phase, Vec<u64>>>,
    /// When a device of a baseline was granted that had to start first, although the target
    /// keeps some started. Milliseconds since 1970.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub missed: BTreeMap<String, Vec<u64>>,
}

/// What `started: "learn"` comes to now, and why, in words for `status`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Estimate {
    pub count: u8,
    pub why: String,
}

impl Learned {
    pub fn load(path: &Path) -> Self {
        // A damaged file only loses what was learned. It never stops the supervisor.
        store::read_private(path, 2 << 20)
            .ok()
            .flatten()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            .filter(|learned| learned.version == 1)
            .unwrap_or_else(|| Self {
                version: 1,
                ..Self::default()
            })
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let bytes = serde_json::to_vec(self).map_err(|_| "Cannot encode what was learned.")?;
        store::write_private(path, &bytes)
    }

    pub fn prune(&mut self, now: u64) {
        self.version = 1;
        self.grants
            .retain(|g| now.saturating_sub(g.t) <= KEEP_MS && g.t <= now + 60_000);
        if self.grants.len() > MAX_GRANTS {
            let extra = self.grants.len() - MAX_GRANTS;
            self.grants.drain(..extra);
        }
        for times in self.missed.values_mut() {
            times.retain(|&t| now.saturating_sub(t) <= WINDOW_MS && t <= now + 60_000);
        }
        self.missed.retain(|_, times| !times.is_empty());
    }

    /// Notes a grant that found no started device.
    pub fn record_missed(&mut self, baseline: &str, now: u64) {
        if self.missed.len() >= MAX_BASELINES && !self.missed.contains_key(baseline) {
            return;
        }
        let times = self.missed.entry(baseline.to_owned()).or_default();
        times.push(now);
        if times.len() > MAX_MISSED {
            times.remove(0);
        }
    }

    /// How many grants of the last 24 hours found no started device.
    pub fn missed(&self, baseline: &str, now: u64) -> usize {
        self.missed.get(baseline).map_or(0, |times| {
            times
                .iter()
                .filter(|&&t| now.saturating_sub(t) <= WINDOW_MS)
                .count()
        })
    }

    pub fn record_grant(&mut self, baseline: &str, now: u64, held: u8) {
        self.grants.push(Grant {
            b: baseline.to_owned(),
            t: now,
            n: held.max(1),
        });
        self.prune(now);
    }

    pub fn record_time(&mut self, baseline: &str, phase: Phase, ms: u64) {
        let list = self
            .timings
            .entry(baseline.to_owned())
            .or_default()
            .entry(phase)
            .or_default();
        list.push(ms);
        if list.len() > MAX_TIMINGS {
            list.remove(0);
        }
        while self.timings.len() > MAX_BASELINES {
            let other = self.timings.keys().find(|key| *key != baseline).cloned();
            let Some(other) = other else { break };
            self.timings.remove(&other);
        }
    }

    /// The median of the recent times, if there are any.
    pub fn usual(&self, baseline: &str, phase: Phase) -> Option<u64> {
        let mut times = self.timings.get(baseline)?.get(&phase)?.clone();
        if times.is_empty() {
            return None;
        }
        times.sort_unstable();
        Some(times[times.len() / 2])
    }

    /// The highest number held at one moment in the last 24 hours, once there were `learn_after`
    /// grants in the last 30 days, and never more than `most`.
    pub fn estimate(&self, baseline: &str, most: u8, learn_after: u32, now: u64) -> Estimate {
        let mine = self
            .grants
            .iter()
            .filter(|g| g.b == baseline && now.saturating_sub(g.t) <= KEEP_MS)
            .collect::<Vec<_>>();
        if mine.len() < learn_after as usize {
            return Estimate {
                count: 0,
                why: format!(
                    "Learning: {} of {learn_after} grants seen in 30 days. None kept started yet.",
                    mine.len()
                ),
            };
        }
        let peak = mine
            .iter()
            .filter(|g| now.saturating_sub(g.t) <= WINDOW_MS)
            .map(|g| g.n)
            .max()
            .unwrap_or(0);
        if peak == 0 {
            return Estimate {
                count: 0,
                why: "No grants in the last 24 hours. None kept started.".into(),
            };
        }
        let count = peak.min(most);
        let why = if peak > most {
            format!("Up to {peak} held at once in the last 24 hours, capped at most {most}.")
        } else {
            format!("Up to {peak} held at once in the last 24 hours.")
        };
        Estimate { count, why }
    }

    /// Clears grants and times for one baseline, or for all of them.
    pub fn forget(&mut self, baseline: Option<&str>) -> usize {
        let before = self.grants.len();
        match baseline {
            Some(id) => {
                self.grants.retain(|g| g.b != id);
                self.timings.remove(id);
                self.missed.remove(id);
            }
            None => {
                self.grants.clear();
                self.timings.clear();
                self.missed.clear();
            }
        }
        before - self.grants.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 3600 * 1000;

    #[test]
    fn three_grants_teach_the_peak_of_the_last_day_and_it_decays() {
        let mut learned = Learned::default();
        let start = 100 * 24 * HOUR;
        learned.record_grant("phone@1", start, 1);
        learned.record_grant("phone@1", start + HOUR, 3);
        assert_eq!(learned.estimate("phone@1", 4, 3, start + HOUR).count, 0);
        learned.record_grant("phone@1", start + 2 * HOUR, 2);
        let now = start + 2 * HOUR;
        assert_eq!(learned.estimate("phone@1", 4, 3, now).count, 3);
        let capped = learned.estimate("phone@1", 2, 3, now);
        assert_eq!(capped.count, 2);
        assert!(capped.why.contains("capped"));
        // A day later the peak is gone but the grants still count toward learning.
        let later = learned.estimate("phone@1", 4, 3, start + 27 * HOUR);
        assert_eq!(later.count, 0);
        assert!(later.why.contains("No grants"));
        // After 30 days they are pruned.
        learned.prune(start + 31 * 24 * HOUR);
        assert!(learned.grants.is_empty());
    }

    #[test]
    fn missed_grants_count_for_a_day_and_an_older_file_has_none() {
        let mut learned: Learned = serde_json::from_str(r#"{"version":1,"grants":[]}"#).unwrap();
        assert_eq!(learned.missed("phone@1", HOUR), 0);
        for i in 0..(MAX_MISSED as u64 + 5) {
            learned.record_missed("phone@1", 100 * HOUR + i);
        }
        assert_eq!(learned.missed["phone@1"].len(), MAX_MISSED);
        assert_eq!(learned.missed("phone@1", 101 * HOUR), MAX_MISSED);
        assert_eq!(learned.missed("tablet@1", 101 * HOUR), 0);
        assert_eq!(learned.missed("phone@1", 125 * HOUR), 0);
        learned.prune(125 * HOUR);
        assert!(learned.missed.is_empty());
        learned.record_missed("phone@1", 125 * HOUR);
        learned.forget(Some("phone@1"));
        assert_eq!(learned.missed("phone@1", 125 * HOUR), 0);
    }

    #[test]
    fn forget_clears_one_baseline_or_all_and_the_file_is_bounded() {
        let mut learned = Learned::default();
        for i in 0..(MAX_GRANTS as u64 + 50) {
            learned.record_grant(if i % 2 == 0 { "a@1" } else { "b@1" }, 1_000_000 + i, 1);
        }
        assert_eq!(learned.grants.len(), MAX_GRANTS);
        for i in 0..30 {
            learned.record_time("a@1", Phase::Starting, i);
        }
        assert_eq!(learned.timings["a@1"][&Phase::Starting].len(), MAX_TIMINGS);
        assert_eq!(learned.usual("a@1", Phase::Starting), Some(20));
        let removed = learned.forget(Some("a@1"));
        assert_eq!(removed, MAX_GRANTS / 2);
        assert!(learned.grants.iter().all(|g| g.b == "b@1"));
        assert!(learned.usual("a@1", Phase::Starting).is_none());
        learned.forget(None);
        assert!(learned.grants.is_empty());
    }
}

//! What this pool's supervisor told the hub and has not taken back: targets that stay below their
//! number of started devices, and devices it did not start or stop. It is kept in the state
//! folder, so a new supervisor neither tells the same thing twice nor forgets to say that it is
//! over.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use tether_hub_link::protocol::{HostEvent, HostEventKind};

use super::foreign::Found;
use super::{store, tell};

/// How long started devices may be missing at least before that is told.
pub const PATIENCE_MS: u64 = 5 * 60_000;
/// A pass this long after the last one follows a sleep of the machine: waiting starts again.
const GAP_MS: u64 = 60_000;
const FILE_LIMIT: u64 = 256 << 10;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Told {
    version: u32,
    /// The baselines whose target was missed.
    pub targets: BTreeSet<String>,
    /// By slot.
    pub foreign: BTreeMap<u8, BTreeSet<Found>>,
}

impl Told {
    /// A damaged file is only forgotten: the worst that follows is an event told again.
    pub fn load(path: &Path) -> Self {
        store::read_private(path, FILE_LIMIT)
            .ok()
            .flatten()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            .filter(|told| told.version == 1)
            .unwrap_or_else(|| Self {
                version: 1,
                ..Self::default()
            })
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let bytes = serde_json::to_vec(self).map_err(|_| "Cannot encode what was told.")?;
        store::write_private(path, &bytes)
    }
}

/// The started devices of one target at one pass.
#[derive(Debug, PartialEq, Eq)]
pub struct Level {
    pub baseline: String,
    /// How many are wanted, and how many there are now.
    pub goal: usize,
    pub ready: usize,
    /// How long one usually takes until it is started, in milliseconds; 0 when unknown.
    pub usual: u64,
    /// Why more are missing, in the supervisor's own word.
    pub why: &'static str,
}

/// Watches how long each target has been below its number of started devices.
#[derive(Default)]
pub struct Shortfalls {
    since: BTreeMap<String, u64>,
    last: u64,
}

impl Shortfalls {
    /// Takes in one pass. `levels` has every target that wants devices now, so none of them while
    /// the pool drains. Each shortfall is told once, after [`PATIENCE_MS`] or three times what a
    /// start usually takes, and its end once.
    pub fn pass(
        &mut self,
        levels: &[Level],
        told: &mut BTreeSet<String>,
        now: u64,
    ) -> Vec<HostEvent> {
        if now.abs_diff(self.last) > GAP_MS {
            self.since.clear();
        }
        self.last = now;
        let mut events = Vec::new();
        let wanted = |id: &str| {
            levels
                .iter()
                .find(|level| level.baseline == id && level.goal > 0)
        };
        self.since.retain(|id, _| wanted(id).is_some());
        told.retain(|id| {
            let word = match wanted(id) {
                None => "not_wanted",
                Some(level) if level.ready >= level.goal => "met",
                Some(_) => return true,
            };
            events.push(tell::on_target(HostEventKind::TargetMet, now, id, word));
            false
        });
        for level in levels.iter().filter(|level| level.goal > 0) {
            if level.ready >= level.goal {
                self.since.remove(&level.baseline);
                continue;
            }
            let since = *self.since.entry(level.baseline.clone()).or_insert(now);
            let patience = level.usual.saturating_mul(3).max(PATIENCE_MS);
            if now.saturating_sub(since) >= patience && told.insert(level.baseline.clone()) {
                let kind = HostEventKind::TargetMissed;
                let missing = level.goal - level.ready;
                events.push(HostEvent {
                    count: Some(u32::try_from(missing).unwrap_or(u32::MAX)),
                    ..tell::on_target(kind, now, &level.baseline, level.why)
                });
            }
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level(ready: usize, goal: usize, usual: u64) -> Level {
        Level {
            baseline: "phone@1".into(),
            goal,
            ready,
            usual,
            why: "limit_memory",
        }
    }

    /// One pass a second from `from` to `to`, both in seconds: every event with its second.
    fn passes(
        watch: &mut Shortfalls,
        told: &mut BTreeSet<String>,
        (from, to): (u64, u64),
        levels: &[Level],
    ) -> Vec<(u64, HostEventKind, String, Option<u32>)> {
        (from..=to)
            .flat_map(|second| {
                let events = watch.pass(levels, told, second * 1_000);
                events.into_iter().map(move |event| {
                    assert_eq!(event.at, second as i64);
                    assert_eq!(event.more.unwrap().baseline.as_deref(), Some("phone@1"));
                    (second, event.event, event.reason.unwrap(), event.count)
                })
            })
            .collect()
    }

    #[test]
    fn a_target_that_stays_below_its_number_is_told_once_and_so_is_its_end() {
        let (mut watch, mut told) = (Shortfalls::default(), BTreeSet::new());
        let missed = |second| {
            let why = "limit_memory".to_owned();
            (second, HostEventKind::TargetMissed, why, Some(2))
        };
        let met = |second, why: &str| (second, HostEventKind::TargetMet, why.to_owned(), None);
        // Below for less than five minutes, then met: nothing to tell.
        assert_eq!(
            passes(&mut watch, &mut told, (1_000, 1_299), &[level(1, 3, 0)]),
            []
        );
        assert_eq!(
            passes(&mut watch, &mut told, (1_300, 1_301), &[level(3, 3, 0)]),
            []
        );
        assert_eq!(
            passes(&mut watch, &mut told, (1_302, 3_000), &[level(1, 3, 0)]),
            [missed(1_602)]
        );
        // Another supervisor reads what was told, and says when it is over.
        let mut watch = Shortfalls::default();
        assert_eq!(
            passes(&mut watch, &mut told, (3_100, 3_900), &[level(1, 3, 0)]),
            []
        );
        assert_eq!(
            passes(&mut watch, &mut told, (3_901, 3_910), &[level(3, 3, 0)]),
            [met(3_901, "met")]
        );
        // A slow start gets three times its usual time.
        let slow = [level(1, 3, 200_000)];
        assert_eq!(
            passes(&mut watch, &mut told, (4_000, 4_700), &slow),
            [missed(4_600)]
        );
        // No longer in the file, or the pool drains.
        assert_eq!(
            passes(&mut watch, &mut told, (4_701, 4_702), &[]),
            [met(4_701, "not_wanted")]
        );
        assert!(told.is_empty());
    }

    #[test]
    fn a_sleeping_machine_does_not_count_as_waiting() {
        let (mut watch, mut told) = (Shortfalls::default(), BTreeSet::new());
        assert_eq!(
            passes(&mut watch, &mut told, (1_000, 1_100), &[level(0, 1, 0)]),
            []
        );
        assert_eq!(
            passes(&mut watch, &mut told, (9_000, 9_299), &[level(0, 1, 0)]),
            []
        );
        assert_eq!(
            passes(&mut watch, &mut told, (9_300, 9_300), &[level(0, 1, 0)]).len(),
            1
        );
        // A target that wants none is never missed.
        assert_eq!(
            passes(&mut watch, &mut told, (9_301, 9_301), &[level(0, 0, 0)])[0].2,
            "not_wanted"
        );
    }

    #[test]
    fn what_was_told_survives_a_restart_and_a_damaged_file_is_forgotten() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = root.path().canonicalize().unwrap().join("told.json");
        let mut told = Told::load(&path);
        told.targets.insert("phone@1".into());
        let found = Found::new(
            "00000000-0000-0000-0000-00000000A001",
            super::super::foreign::What::Foreign,
        );
        told.foreign.entry(3).or_default().insert(found);
        told.save(&path).unwrap();
        assert_eq!(Told::load(&path), told);
        std::fs::write(&path, b"{\"version\":1,\"targets\":7}").unwrap();
        assert!(Told::load(&path).targets.is_empty());
    }
}

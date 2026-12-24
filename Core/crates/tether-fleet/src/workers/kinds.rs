//! What a pool keeps without its workers file naming it: one started device of a kind that
//! bookings asked for and no worker of the hub offered.
//!
//! The hub counts such bookings, and a worker leaves the counts in the pool (see
//! [`tether_hub_link::baseline::kinds`]). With `learn_kinds` in the workers file the supervisor
//! turns a kind that was asked for often enough into a target of its own, with the automatic
//! recipe of its model and system version from what is installed here. Nothing is downloaded.
//! Such targets come after all others, and a kind goes once nobody used it for a week.
//!
//! The file in the state folder holds kinds, counts, times and recipes: never who asked.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tether_fleet_client::worker::installed::Installed;
use tether_fleet_client::worker::kinds::{self, DeviceKind, Wanted};
use tether_fleet_client::worker::{Held, Platform, auto, hold};

use super::config::{MAX_SLOTS, Target, WorkersFile};
use super::store;

/// A kind nobody used for this long is no longer kept.
pub const UNUSED_MS: u64 = 7 * 24 * 3600 * 1000;
/// The most kinds whose end is remembered. A booking counts for a day only, so an older end says
/// nothing any more.
const MOST_ENDED: usize = 256;
const HOUR_MS: u64 = 3600 * 1000;
const DAY_MS: u64 = 24 * HOUR_MS;

/// A kind that is kept, and why.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Kept {
    #[serde(flatten)]
    kind: DeviceKind,
    /// How many bookings of one day asked for it, when it was learned.
    times: u32,
    /// When it was asked for often enough, in milliseconds since 1970, as the times below.
    asked: u64,
    learned: u64,
    /// When a device of it was last held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    used: Option<u64>,
    /// Its recipe with the digest.
    baseline: String,
}

/// A kind that was kept until `at`. What was asked before does not teach it again.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Ended {
    #[serde(flatten)]
    kind: DeviceKind,
    at: u64,
}

/// The file in the state folder.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Record {
    version: u32,
    #[serde(default)]
    kinds: Vec<Kept>,
    #[serde(default)]
    ended: Vec<Ended>,
    /// Nothing that was asked before this teaches anything.
    #[serde(default)]
    forgotten: u64,
}

impl Record {
    /// A damaged file only loses what was learned.
    fn load(path: &Path) -> Self {
        store::read_private(path, 256 << 10)
            .ok()
            .flatten()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            .filter(|record| record.version == 1)
            .map(|mut record| {
                record.kinds.truncate(MAX_SLOTS.into());
                record.kinds.retain(|one| one.kind.valid());
                record
            })
            .unwrap_or_default()
    }

    fn save(&mut self, path: &Path) -> Result<(), String> {
        self.version = 1;
        let bytes = serde_json::to_vec(self).map_err(|_| "Cannot encode the learned kinds.")?;
        store::write_private(path, &bytes)
    }

    fn ends(&mut self, kind: DeviceKind, now: u64) {
        self.ended
            .retain(|one| one.kind != kind && now.saturating_sub(one.at) <= 2 * DAY_MS);
        if self.ended.len() >= MOST_ENDED {
            self.ended.remove(0);
        }
        self.ended.push(Ended { kind, at: now });
    }

    /// Whether what was asked at `asked` counts after what ended or was forgotten.
    fn counts(&self, kind: &DeviceKind, asked: u64) -> bool {
        asked > self.forgotten
            && !(self.ended.iter()).any(|one| one.kind == *kind && asked <= one.at)
    }
}

/// `name@version` of a pin.
fn id(pin: &str) -> &str {
    pin.split_once('#').map_or(pin, |(id, _)| id)
}

/// Why a kind that was asked for often enough is not kept.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Lacks {
    /// No installed runtime or system image makes it.
    NotInstalled,
    /// The file's targets and the learned ones are as many as there can be.
    Room,
    /// Its recipe could not be written or read.
    Recipe,
}

impl Lacks {
    fn as_str(self) -> &'static str {
        match self {
            Self::NotInstalled => "not_installed",
            Self::Room => "too_many_targets",
            Self::Recipe => "recipe_failed",
        }
    }
}

/// Something the supervisor says once.
#[derive(Debug, PartialEq)]
pub struct Said {
    pub event: &'static str,
    pub message: String,
    pub kind: String,
}

/// The learned kinds of one supervisor.
pub struct Learning {
    path: PathBuf,
    record: Record,
    /// Keeps the recipes from being removed while this supervisor starts devices from them, by
    /// their pins. A kind without one here has no target.
    held: Vec<Held>,
    /// Kinds asked for often enough that are not kept.
    lacking: Vec<(Wanted, Lacks)>,
    /// What was asked for when this machine was last asked what is installed.
    considered: Vec<DeviceKind>,
    /// The pool's folder could not be made; said once.
    refused: bool,
}

impl Learning {
    pub fn load(path: PathBuf, file: &WorkersFile) -> Self {
        let record = Record::load(&path);
        // One that is gone is made again once this machine said what is installed.
        let held = (record.kinds.iter())
            .filter_map(|one| hold(&file.pool, &one.baseline).ok())
            .collect();
        Self {
            path,
            record,
            held,
            lacking: Vec::new(),
            considered: Vec::new(),
            refused: false,
        }
    }

    /// Lets the workers of the pool ask the hub for its counts, as long as the file says so.
    /// Kinds of a platform the file no longer lists go. The first is whether one did; the second
    /// a sentence when nothing can be learned although the file allows it.
    pub fn follow(&mut self, file: &WorkersFile) -> (bool, Option<&'static str>) {
        let before = self.record.kinds.len();
        (self.record.kinds).retain(|one| file.learn_kinds.contains(&one.kind.platform));
        let gone = self.record.kinds.len() != before;
        if gone {
            self.let_go();
            let _ = self.record.save(&self.path);
        }
        if file.learn_kinds.is_empty() {
            self.lacking.clear();
            self.considered.clear();
            self.refused = false;
            kinds::close(&file.pool);
            return (gone, None);
        }
        let refused = kinds::open(&file.pool).err();
        let first = !std::mem::replace(&mut self.refused, refused.is_some());
        (gone, refused.filter(|_| first))
    }

    /// Lets go of the recipes no kind has any more.
    fn let_go(&mut self) {
        let pins: BTreeSet<_> = (self.record.kinds.iter())
            .map(|one| one.baseline.as_str())
            .collect();
        self.held
            .retain(|one| pins.contains(one.baseline.pin().as_str()));
    }

    pub fn baselines(&self) -> impl Iterator<Item = &Held> {
        self.held.iter()
    }

    /// The targets of the learned kinds, to follow those of the file: none that the file has
    /// itself, and no more than fit.
    pub fn targets(&self, file: &WorkersFile, own: &[Held]) -> Vec<(Target, Platform)> {
        let room = usize::from(MAX_SLOTS).saturating_sub(own_targets(file));
        let mut seen = BTreeSet::new();
        (self.record.kinds.iter())
            // Two kinds become one when a kind without a version follows a newer system.
            .filter(|one| seen.insert(one.baseline.as_str()))
            .filter_map(|one| {
                let held = (self.held.iter()).find(|held| held.baseline.pin() == one.baseline)?;
                let platform = held.baseline.platform();
                (serves(file, platform) && !makes(own, platform, held.baseline.spec()))
                    .then(|| (Target::learned(one.baseline.clone()), platform))
            })
            .take(room)
            .collect()
    }

    /// Notes that devices of these baselines are held now, once an hour.
    pub fn used<'a>(&mut self, baselines: impl IntoIterator<Item = &'a str>, now: u64) {
        let mut changed = false;
        for baseline in baselines {
            for one in &mut self.record.kinds {
                if id(&one.baseline) == baseline
                    && one.used.is_none_or(|last| now.abs_diff(last) >= HOUR_MS)
                {
                    one.used = Some(now);
                    changed = true;
                }
            }
        }
        if changed {
            let _ = self.record.save(&self.path);
        }
    }

    /// Drops the kinds that nobody used for a week.
    pub fn drop_unused(&mut self, now: u64) -> Vec<Said> {
        let unused = |one: &Kept| {
            now.saturating_sub(one.used.unwrap_or(one.learned).max(one.learned)) >= UNUSED_MS
        };
        let (gone, kept): (Vec<_>, Vec<_>) =
            (std::mem::take(&mut self.record.kinds).into_iter()).partition(unused);
        self.record.kinds = kept;
        if gone.is_empty() {
            return Vec::new();
        }
        self.let_go();
        let said = (gone.iter())
            .map(|one| Said {
                event: "kind_dropped",
                message: format!(
                    "No longer keeping a device of {}: nobody used one for 7 days.",
                    one.kind.words()
                ),
                kind: one.kind.words(),
            })
            .collect();
        for one in gone {
            self.record.ends(one.kind, now);
        }
        let _ = self.record.save(&self.path);
        said
    }

    /// Whether `one` could become a target of `file`.
    fn teaches(&self, file: &WorkersFile, one: &Wanted) -> bool {
        file.learn_kinds.contains(&one.kind.platform)
            && serves(file, one.kind.platform)
            && !self.record.kinds.iter().any(|kept| kept.kind == one.kind)
            && self.record.counts(&one.kind, milliseconds(one.since))
    }

    /// Whether a kind was asked for often enough since this machine was last asked what is
    /// installed, so that it is worth asking again.
    pub fn news(&self, file: &WorkersFile) -> bool {
        !file.learn_kinds.is_empty()
            && (kinds::wanted(&file.pool).iter())
                .any(|one| self.teaches(file, one) && !self.considered.contains(&one.kind))
    }

    /// Learns from what was asked for and what is installed now. `own` are the baselines of the
    /// file's targets.
    pub fn learn(
        &mut self,
        file: &WorkersFile,
        own: &[Held],
        installed: &Installed,
        now: u64,
    ) -> Vec<Said> {
        let mut said = Vec::new();
        if file.learn_kinds.is_empty() {
            return said;
        }
        let mut changed = self.follow_installed(file, installed, now);
        let wanted = kinds::wanted(&file.pool);
        self.considered = wanted.iter().map(|one| one.kind.clone()).collect();
        self.lacking.clear();
        for one in wanted {
            if !self.teaches(file, &one) {
                continue;
            }
            let Some(fit) = one.kind.fit(installed) else {
                self.lacking.push((one, Lacks::NotInstalled));
                continue;
            };
            // Another name for something that is kept already.
            let platform = one.kind.platform;
            if makes(own, platform, &fit.spec) || makes(&self.held, platform, &fit.spec) {
                continue;
            }
            if own_targets(file) + self.record.kinds.len() >= usize::from(MAX_SLOTS) {
                self.lacking.push((one, Lacks::Room));
                continue;
            }
            let Some(held) = recipe(file, platform, &fit, installed) else {
                self.lacking.push((one, Lacks::Recipe));
                continue;
            };
            let words = one.kind.words();
            said.push(Said {
                event: "kind_learned",
                message: format!(
                    "Keeping one started device of {words} from {}: {} bookings within a day \
                     asked for it and no worker offered one.",
                    held.baseline.id(),
                    one.times
                ),
                kind: words,
            });
            self.record.kinds.push(Kept {
                times: one.times,
                asked: milliseconds(one.since),
                learned: now,
                used: None,
                baseline: held.baseline.pin(),
                kind: one.kind,
            });
            self.held.push(held);
            changed = true;
        }
        if changed {
            let _ = self.record.save(&self.path);
        }
        said
    }

    /// A kind without a system version follows the newest that is installed, and one whose
    /// runtime is gone has no target until it is back. True when a recipe changed.
    fn follow_installed(&mut self, file: &WorkersFile, installed: &Installed, now: u64) -> bool {
        let mut changed = false;
        for one in &mut self.record.kinds {
            let place = (self.held.iter()).position(|held| held.baseline.pin() == one.baseline);
            let made = (one.kind.fit(installed))
                .and_then(|fit| recipe(file, one.kind.platform, &fit, installed));
            match (made, place) {
                (Some(made), Some(_)) if made.baseline.pin() == one.baseline => {}
                (Some(made), place) => {
                    changed |= made.baseline.pin() != one.baseline;
                    one.baseline = made.baseline.pin();
                    match place {
                        Some(place) => self.held[place] = made,
                        None => self.held.push(made),
                    }
                }
                // A machine that could not say what is installed changes nothing.
                (None, Some(place))
                    if installed
                        .stale(&self.held[place].baseline, None, now / 1000)
                        .is_some_and(|stale| stale.blocks()) =>
                {
                    self.held.remove(place);
                }
                (None, _) => {}
            }
        }
        changed
    }

    /// Every kind asked for often enough: those with a device and why, then the others.
    pub fn status(&self) -> Value {
        let kept = self.record.kinds.iter().map(|one| {
            let held = self.held.iter().any(|h| h.baseline.pin() == one.baseline);
            json!({
                "kind": one.kind.words(),
                "platform": one.kind.platform,
                "state": if held { "kept" } else { Lacks::NotInstalled.as_str() },
                "baseline": held.then(|| id(&one.baseline)),
                "times": one.times,
                "asked": one.asked,
                "learned": one.learned,
                "used": one.used,
            })
        });
        let lacking = self.lacking.iter().map(|(one, lacks)| {
            json!({
                "kind": one.kind.words(),
                "platform": one.kind.platform,
                "state": lacks.as_str(),
                "baseline": null,
                "times": one.times,
                "asked": milliseconds(one.since),
                "learned": null,
                "used": null,
            })
        });
        kept.chain(lacking).collect()
    }
}

/// How many targets the file itself has.
fn own_targets(file: &WorkersFile) -> usize {
    file.targets.iter().filter(|target| !target.learned).count()
}

fn milliseconds(seconds: i64) -> u64 {
    u64::try_from(seconds).unwrap_or(0).saturating_mul(1000)
}

fn serves(file: &WorkersFile, platform: Platform) -> bool {
    file.serves(platform).is_ok() && file.limit(platform) > 0
}

/// Whether one of these baselines makes the same device.
fn makes(baselines: &[Held], platform: Platform, spec: &str) -> bool {
    baselines
        .iter()
        .any(|one| one.baseline.platform() == platform && one.baseline.spec() == spec)
}

/// The automatic recipe of a kind, made when it does not exist yet, and held.
fn recipe(
    file: &WorkersFile,
    platform: Platform,
    fit: &kinds::Fit,
    installed: &Installed,
) -> Option<Held> {
    let recipe = auto::recipe(&file.pool, platform, &fit.model, &fit.os, installed).ok()??;
    hold(&file.pool, &recipe.pin()).ok()
}

/// Forgets the learned kinds, or the one whose recipe is `baseline` (without a digest), and how
/// many there were. What was asked until now does not teach them again. The caller holds the
/// supervisor's locks.
pub fn forget(path: &Path, baseline: Option<&str>, now: u64) -> Result<usize, String> {
    let mut record = Record::load(path);
    let (gone, kept): (Vec<_>, Vec<_>) = (std::mem::take(&mut record.kinds).into_iter())
        .partition(|one| baseline.is_none_or(|wanted| id(&one.baseline) == wanted));
    record.kinds = kept;
    let count = gone.len();
    if baseline.is_none() {
        record.forgotten = now;
        record.ended.clear();
    } else if count == 0 {
        return Ok(0);
    }
    for one in gone {
        record.ends(one.kind, now);
    }
    record.save(path)?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    use tether_fleet_client::worker::Baseline;
    use tether_fleet_client::worker::kinds::{AskedKind, ENOUGH};

    const HOUR: u64 = HOUR_MS;
    const TYPE: &str = "com.apple.CoreSimulator.SimDeviceType";

    /// A Mac with iPhone 17 and iPhone 17 Pro on these versions of iOS.
    fn a_mac(versions: &[&str]) -> Installed {
        let runtimes = versions
            .iter()
            .map(|version| {
                json!({"identifier": format!("com.apple.CoreSimulator.SimRuntime.iOS-{}",
                        version.replace('.', "-")),
                    "isAvailable": true, "version": version, "buildversion": "24A1",
                    "supportedDeviceTypes": [
                        {"name": "iPhone 17", "identifier": format!("{TYPE}.iPhone-17")},
                        {"name": "iPhone 17 Pro", "identifier": format!("{TYPE}.iPhone-17-Pro")}]})
            })
            .collect::<Vec<_>>();
        let text = json!({"runtimes": runtimes}).to_string();
        Installed::from_parts(Some(&text), None)
    }

    struct World {
        root: tempfile::TempDir,
        file: WorkersFile,
    }

    impl World {
        /// A pool that learns, whose file keeps an iPhone 17 with iOS 27.0.
        fn new(learn: Value) -> Self {
            let root = tempfile::tempdir().unwrap();
            let base = root.path().canonicalize().unwrap();
            let folders = ["", "pool", "pool/1", "state"];
            for dir in folders.map(|folder| base.join(folder)) {
                let _ = std::fs::create_dir(&dir);
                std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            let mut targets = vec![json!({"baseline":"phone@1","ready":1})];
            if !learn.is_null() {
                targets.push(json!({"learn_kinds": learn}));
            }
            let value = json!({"version":1,"hub":"https://hub.example.com",
                "pool": base.join("pool"), "state": base.join("state"),
                "tokens": base.join("tokens"), "daemon": "/usr/local/bin/tether",
                "targets": targets});
            let path = base.join("workers.json");
            std::fs::write(&path, value.to_string()).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            let file = WorkersFile::load(&path).unwrap();
            let spec = format!("{TYPE}.iPhone-17@com.apple.CoreSimulator.SimRuntime.iOS-27-0");
            Baseline::create(&file.pool, "phone@1", Platform::Ios, &spec).unwrap();
            Self { root, file }
        }

        fn path(&self) -> PathBuf {
            self.root.path().join("state/kinds.json")
        }

        fn learning(&self) -> Learning {
            Learning::load(self.path(), &self.file)
        }

        fn own(&self) -> Vec<Held> {
            vec![hold(&self.file.pool, "phone@1").unwrap()]
        }

        /// What a worker leaves when the hub counted these bookings just now.
        fn asked(&self, kinds: &[(&str, Option<&str>)]) {
            let asked = kinds
                .iter()
                .map(|(key, os)| AskedKind {
                    kind: DeviceKind {
                        platform: if key.starts_with("apple/") {
                            Platform::Ios
                        } else {
                            Platform::Android
                        },
                        model_key: (*key).into(),
                        os_version: os.map(str::to_owned),
                        form: None,
                    },
                    times: ENOUGH + 1,
                    ago: 0,
                })
                .collect();
            assert!(kinds::leave(&self.file.pool, asked));
        }

        fn ids(&self, learning: &Learning) -> Vec<String> {
            (learning.targets(&self.file, &self.own()).iter())
                .map(|(target, _)| target.id().to_owned())
                .collect()
        }
    }

    const PRO: &str = "apple/iphone-17-pro";
    const PRO_27: &str = "auto-iphone-17-pro-27-0@1";

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "simulators need a Mac")]
    fn a_kind_that_was_asked_for_gets_a_started_device_from_what_is_installed() {
        let world = World::new(json!(["ios"]));
        let (own, now) = (world.own(), super::super::now_ms());
        let mut learning = world.learning();
        assert_eq!(learning.follow(&world.file), (false, None));
        assert!(!learning.news(&world.file));
        world.asked(&[
            (PRO, None),
            // Another name for the same device, and one the file keeps itself.
            (PRO, Some("27")),
            ("apple/iphone-17", None),
            // Not installed, and of a platform the file does not name.
            ("apple/iphone-16", None),
            ("google/pixel-9", None),
        ]);
        assert!(learning.news(&world.file));
        let said = learning.learn(&world.file, &own, &a_mac(&["26.2", "27.0"]), now);
        assert_eq!(said.len(), 1);
        assert_eq!(said[0].event, "kind_learned");
        assert!(
            said[0].message.contains("4 bookings"),
            "{}",
            said[0].message
        );
        assert_eq!(world.ids(&learning), [PRO_27]);
        let (target, platform) = &learning.targets(&world.file, &own)[0];
        assert!(target.learned && target.wanted() == 1);
        assert_eq!(*platform, Platform::Ios);
        assert_eq!(target.started(), super::super::config::Started::Count(1));
        // Nothing new until something else is asked for.
        assert!(!learning.news(&world.file));

        let status = learning.status();
        assert_eq!(status[0]["state"], "kept");
        assert_eq!(status[0]["kind"], PRO);
        assert_eq!(status[0]["baseline"], PRO_27);
        assert_eq!(status[1]["kind"], "apple/iphone-16");
        assert_eq!(status[1]["state"], "not_installed");
        assert_eq!(status.as_array().unwrap().len(), 2);

        // A supervisor that starts again keeps it at once, without asking what is installed.
        drop(learning);
        assert_eq!(world.ids(&world.learning()), [PRO_27]);
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "simulators need a Mac")]
    fn a_kind_without_a_version_follows_the_newest_system_and_a_missing_one_has_no_target() {
        let world = World::new(json!(["ios"]));
        let (own, now) = (world.own(), super::super::now_ms());
        let mut learning = world.learning();
        learning.follow(&world.file);
        world.asked(&[(PRO, None)]);
        learning.learn(&world.file, &own, &a_mac(&["27.0"]), now);
        learning.learn(&world.file, &own, &a_mac(&["27.0", "27.1"]), now);
        assert_eq!(world.ids(&learning), ["auto-iphone-17-pro-27-1@1"]);
        // A Mac that did not answer is no reason to give anything up.
        learning.learn(&world.file, &own, &Installed::default(), now);
        assert_eq!(world.ids(&learning), ["auto-iphone-17-pro-27-1@1"]);
        learning.learn(&world.file, &own, &a_mac(&[]), now);
        assert!(world.ids(&learning).is_empty());
        assert_eq!(learning.status()[0]["state"], "not_installed");
        learning.learn(&world.file, &own, &a_mac(&["27.0"]), now);
        assert_eq!(world.ids(&learning), [PRO_27]);
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "simulators need a Mac")]
    fn a_kind_goes_after_a_week_without_use_and_old_bookings_do_not_bring_it_back() {
        let world = World::new(json!(["ios"]));
        let (own, now) = (world.own(), super::super::now_ms());
        let mac = a_mac(&["27.0"]);
        let mut learning = world.learning();
        learning.follow(&world.file);
        world.asked(&[(PRO, None)]);
        learning.learn(&world.file, &own, &mac, now);
        assert!(learning.drop_unused(now + UNUSED_MS - 1).is_empty());
        // Somebody holds one: the week begins again.
        learning.used([PRO_27, "phone@1"], now + UNUSED_MS - HOUR);
        assert!(learning.drop_unused(now + UNUSED_MS).is_empty());
        let later = now + 2 * UNUSED_MS - HOUR;
        let said = learning.drop_unused(later);
        assert_eq!(said[0].event, "kind_dropped");
        assert!(world.ids(&learning).is_empty());
        // The list in the pool still names it, asked for before its end.
        assert_eq!(kinds::wanted(&world.file.pool).len(), 1);
        assert!(!learning.news(&world.file));
        assert!(learning.learn(&world.file, &own, &mac, later).is_empty());
        assert!(world.ids(&world.learning()).is_empty());
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "simulators need a Mac")]
    fn forget_clears_one_kind_or_all_of_them_for_good() {
        let world = World::new(json!(["ios"]));
        let (own, now) = (world.own(), super::super::now_ms());
        let mac = a_mac(&["26.2", "27.0"]);
        let mut learning = world.learning();
        learning.follow(&world.file);
        world.asked(&[(PRO, None), (PRO, Some("26.2"))]);
        learning.learn(&world.file, &own, &mac, now);
        assert_eq!(world.ids(&learning).len(), 2);
        drop(learning);

        assert_eq!(forget(&world.path(), Some("phone@1"), now), Ok(0));
        assert_eq!(forget(&world.path(), Some(PRO_27), now + HOUR), Ok(1));
        let mut learning = world.learning();
        assert_eq!(world.ids(&learning), ["auto-iphone-17-pro-26-2@1"]);
        assert!(learning.learn(&world.file, &own, &mac, now).is_empty());
        drop(learning);

        assert_eq!(forget(&world.path(), None, now + HOUR), Ok(1));
        // Not even what was asked for and never learned comes back.
        world.asked(&[(PRO, None), ("apple/iphone-17", Some("26.2"))]);
        let mut learning = world.learning();
        assert!(!learning.news(&world.file));
        assert!(learning.learn(&world.file, &own, &mac, now).is_empty());
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "simulators need a Mac")]
    fn learned_kinds_and_the_files_targets_are_at_most_sixteen() {
        let mut world = World::new(json!(["ios"]));
        let (own, now) = (world.own(), super::super::now_ms());
        for n in 2..=15 {
            (world.file.targets).push(Target {
                learned: false,
                ..Target::learned(format!("phone@{n}"))
            });
        }
        let mut learning = world.learning();
        learning.follow(&world.file);
        world.asked(&[(PRO, None), (PRO, Some("26.2"))]);
        let mac = a_mac(&["26.2", "27.0"]);
        assert_eq!(learning.learn(&world.file, &own, &mac, now).len(), 1);
        assert_eq!(world.ids(&learning), [PRO_27]);
        assert_eq!(learning.status()[1]["state"], "too_many_targets");
        // The file grew: its own targets come first.
        (world.file.targets).push(Target {
            learned: false,
            ..Target::learned("phone@16".into())
        });
        assert!(world.ids(&learning).is_empty());
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "simulators need a Mac")]
    fn a_file_that_learns_no_more_forgets_and_tells_the_hub_nothing() {
        let world = World::new(json!(["ios"]));
        let (own, now) = (world.own(), super::super::now_ms());
        let mut learning = world.learning();
        learning.follow(&world.file);
        assert!(kinds::word(&world.file.pool).is_some());
        world.asked(&[(PRO, None)]);
        learning.learn(&world.file, &own, &a_mac(&["27.0"]), now);
        let mut silent = world.file.clone();
        silent.learn_kinds.clear();
        assert_eq!(learning.follow(&silent), (true, None));
        assert_eq!(learning.follow(&silent), (false, None));
        assert_eq!(kinds::word(&world.file.pool), None);
        assert!(learning.targets(&silent, &own).is_empty());
        assert_eq!(learning.status(), json!([]));
        assert!(world.ids(&world.learning()).is_empty());
    }

    #[test]
    fn nothing_is_learned_of_a_platform_without_a_place() {
        let mut world = World::new(json!(["ios", "android"]));
        world.file.limits.ios = 0;
        world.file.limits.android = 0;
        let mut learning = world.learning();
        assert_eq!(learning.follow(&world.file).1, None);
        world.asked(&[(PRO, None), ("google/pixel-9", None)]);
        assert!(!learning.news(&world.file));
        let own = world.own();
        let now = super::super::now_ms();
        assert!(
            learning
                .learn(&world.file, &own, &a_mac(&["27.0"]), now)
                .is_empty()
        );
    }

    #[test]
    fn a_damaged_file_only_loses_what_was_learned() {
        let world = World::new(json!(["ios"]));
        store::write_private(&world.path(), b"{").unwrap();
        assert!(world.ids(&world.learning()).is_empty());
        assert_eq!(forget(&world.path(), None, 5), Ok(0));
        assert_eq!(Record::load(&world.path()).forgotten, 5);
    }
}

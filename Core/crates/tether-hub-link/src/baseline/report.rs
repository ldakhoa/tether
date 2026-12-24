//! What a pool's workers tell their hub about baselines: names, versions, digests and whether
//! each still fits its Mac. Never a path, and nothing of what a saved device holds.
//!
//! Every worker names the baseline its own device was made from. The pool's list comes from one
//! of its workers at a time, the one that holds the lock of [`FILE`], so a pool with many slots
//! reports each change once. The file also keeps what was last reported, so a change made while
//! no worker ran is still an event when the next one starts.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustix::fd::OwnedFd;
use rustix::fs::{FlockOperation, Mode, OFlags, fchmod, flock, openat};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::installed::Installed;
use super::{Baseline, Kind, Platform, kinds, pool, removal, version};
use crate::protocol::{HostEvent, HostEventKind, More, event_word};

const FILE: &str = ".tether-reported";
const FILE_LIMIT: u64 = 64 << 10;
/// The most baselines of one pool a hub is told about, by name and version.
pub const MOST: usize = 64;
/// How long the answer about installed runtimes and images is kept.
const INSTALLED_FOR: Duration = Duration::from_secs(600);

/// One baseline as a hub knows it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Summary {
    pub name: String,
    pub version: u32,
    /// `recipe` or `image`. A string, so that a hub shows a kind it does not know yet.
    pub kind: String,
    /// `ios` or `android`.
    pub platform: String,
    pub digest: String,
    /// Why it no longer fits the Mac, such as `runtime_changed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale: Option<String>,
}

fn short_word(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 32
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

impl Summary {
    pub fn new(baseline: &Baseline, stale: Option<super::installed::Stale>) -> Option<Self> {
        let (name, version) = version(baseline.id()).ok()?;
        Some(Self {
            name: name.to_owned(),
            version,
            kind: baseline.kind().as_str().to_owned(),
            platform: match baseline.platform() {
                Platform::Ios => "ios",
                Platform::Android => "android",
            }
            .to_owned(),
            digest: baseline.digest(),
            stale: stale.map(|reason| reason.as_str().to_owned()),
        })
    }

    pub fn id(&self) -> String {
        format!("{}@{}", self.name, self.version)
    }

    fn valid(&self) -> bool {
        version(&self.id()).is_ok()
            && short_word(&self.kind)
            && short_word(&self.platform)
            && self.digest.len() == 64
            && self.digest.bytes().all(|b| b.is_ascii_hexdigit())
            && self.stale.as_deref().is_none_or(short_word)
    }

    /// Whether this baseline answers a request for `wanted`: a name alone, or `name@version`.
    /// Whoever chooses a device by its baseline uses this and [`keep_newest`].
    pub fn answers(&self, wanted: &str) -> bool {
        match wanted.split_once('@') {
            Some(_) => self.id() == wanted,
            None => self.name == wanted,
        }
    }
}

/// Whether `wanted` can be asked for: `name` or `name@version`.
pub fn valid_wanted(wanted: &str) -> bool {
    let (name, given) = wanted.split_once('@').unwrap_or((wanted, "1"));
    version(&format!("{name}@{given}")).is_ok()
}

/// Whether `baseline`, as a hub lists it with a device, answers a request for `wanted`.
pub fn answers(baseline: &Value, wanted: &str) -> bool {
    serde_json::from_value::<Summary>(baseline.clone()).is_ok_and(|one| one.answers(wanted))
}

/// Of `rows`, which all answer `wanted`, keeps those of the version it means: a name alone is the
/// newest version there is. `baseline` reads what a row's device was made from.
pub fn keep_newest<T>(rows: &mut Vec<T>, wanted: &str, baseline: impl Fn(&T) -> &Value) {
    if wanted.contains('@') {
        return;
    }
    let version = |row: &T| baseline(row)["version"].as_u64();
    let newest = rows.iter().filter_map(version).max();
    rows.retain(|row| version(row) == newest);
}

/// What one worker reports.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Report {
    /// What the worker's own disposable device was made from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<Summary>,
    /// The pool's baselines, from the one worker that reports for its pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<Vec<Summary>>,
    /// Whether the pool removes a version when an administrator of the hub asks for it
    /// ([`super::removal`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removes: bool,
    /// The random word of a pool that learns which kinds of device its hub is asked for
    /// ([`super::kinds`]). It is for the hub alone, which never passes it on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub learns: Option<String>,
}

impl Report {
    /// The report as a hub keeps it: only well-formed rows, each version once, within [`MOST`].
    pub fn bounded(mut self) -> Self {
        self.device = self.device.filter(Summary::valid);
        if let Some(rows) = &mut self.pool {
            rows.retain(Summary::valid);
            rows.sort_by(|a, b| (&a.name, a.version).cmp(&(&b.name, b.version)));
            rows.dedup_by(|a, b| a.id() == b.id());
            rows.truncate(MOST);
        }
        self.learns = self.learns.filter(|word| event_word(word));
        self
    }
}

/// Reads a pool for the worker that reports about it.
pub struct Reporter {
    pool: PathBuf,
    device: Option<Baseline>,
    sdk: Option<PathBuf>,
    installed: Option<(Instant, Installed)>,
    turn: Option<OwnedFd>,
}

impl Reporter {
    /// `device` is the baseline the worker's own device was made from.
    pub fn new(pool: PathBuf, device: Option<Baseline>, sdk: Option<PathBuf>) -> Self {
        Self {
            pool,
            device,
            sdk,
            installed: None,
            turn: None,
        }
    }

    /// The report now, and what changed in the pool since the last one from any of its workers.
    pub fn read(&mut self) -> (Report, Vec<HostEvent>) {
        let installed = match &self.installed {
            Some((read, installed)) if read.elapsed() < INSTALLED_FOR => installed.clone(),
            _ => {
                let installed = Installed::read(self.sdk.clone());
                self.installed = Some((Instant::now(), installed.clone()));
                installed
            }
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        self.read_with(&installed, now)
    }

    pub fn read_with(&mut self, installed: &Installed, now: u64) -> (Report, Vec<HostEvent>) {
        let summary = |one: &Baseline| Summary::new(one, installed.stale(one, None, now));
        let device = self.device.as_ref().and_then(summary);
        let list = self
            .has_turn()
            .then(|| Baseline::list(&self.pool).ok())
            .flatten()
            .map(|list| {
                // The last ones by name and version when there are more than a hub keeps.
                let from = list.len().saturating_sub(MOST);
                list[from..].iter().filter_map(summary).collect::<Vec<_>>()
            });
        let events = list
            .as_deref()
            .map(|list| self.changes(list, i64::try_from(now).unwrap_or(i64::MAX)))
            .unwrap_or_default();
        let report = Report {
            device,
            pool: list,
            removes: removal::accepts(&self.pool),
            learns: kinds::word(&self.pool),
        };
        (report, events)
    }

    /// Whether this worker reports for its pool. The lock goes with the process, and then
    /// another worker takes the turn at its next reading.
    fn has_turn(&mut self) -> bool {
        if self.turn.is_none() {
            self.turn = self.take_turn();
        }
        self.turn.is_some()
    }

    /// The locked file of the pool's reporter, unless another worker has it.
    fn take_turn(&self) -> Option<OwnedFd> {
        let dir = pool(&self.pool).ok()?;
        let fd = openat(
            &dir,
            FILE,
            OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .ok()?;
        flock(&fd, FlockOperation::NonBlockingLockExclusive).ok()?;
        fchmod(&fd, Mode::RUSR | Mode::WUSR).ok()?;
        Some(fd)
    }

    /// Compares `list` with what was reported last and remembers it.
    fn changes(&self, list: &[Summary], at: i64) -> Vec<HostEvent> {
        let Some(file) = &self.turn else {
            return Vec::new();
        };
        let mut text = vec![0; FILE_LIMIT as usize];
        let read = rustix::io::pread(file, &mut text, 0).unwrap_or(0);
        let before = serde_json::from_slice::<Vec<Summary>>(&text[..read]).ok();
        if before.as_deref() == Some(list) {
            return Vec::new();
        }
        let bytes = serde_json::to_vec(list).unwrap_or_default();
        // One write of one page or a few; a torn file reads as no earlier report.
        if rustix::fs::ftruncate(file, 0).is_err()
            || rustix::io::pwrite(file, &bytes, 0) != Ok(bytes.len())
        {
            return Vec::new();
        }
        let mut events = changed(before.as_deref(), list, at);
        for event in &mut events {
            if event.event == HostEventKind::BaselineRemoved
                && let Some(id) = event.reason.as_deref()
                && let Some(asked) = removal::asked_for(&self.pool, id)
            {
                event.more = Some(Box::new(More {
                    asked: Some(asked),
                    ..More::default()
                }));
            }
        }
        events
    }
}

/// The events between two lists. A pool that was never reported announces only its saved
/// devices: its recipes are older than the report.
fn changed(before: Option<&[Summary]>, after: &[Summary], at: i64) -> Vec<HostEvent> {
    let event = |event, one: &Summary| HostEvent {
        event,
        at,
        device: None,
        // A hub takes a baseline's name and version here, for these events only.
        reason: Some(one.id()),
        count: None,
        more: None,
    };
    let find = |rows: &[Summary], one: &Summary| {
        rows.iter()
            .find(|row| row.name == one.name && row.version == one.version)
            .cloned()
    };
    let known = before.unwrap_or_default();
    let mut events = Vec::new();
    for one in after {
        let old = find(known, one);
        if old.as_ref().is_none_or(|old| old.digest != one.digest)
            && (before.is_some() || one.kind == Kind::Image.as_str())
        {
            events.push(event(HostEventKind::BaselineSaved, one));
        }
        if one.stale.is_some() && old.is_none_or(|old| old.stale != one.stale) {
            events.push(event(HostEventKind::BaselineStale, one));
        }
    }
    // A full list may have pushed the oldest versions out without removing them.
    if after.len() < MOST {
        events.extend(
            known
                .iter()
                .filter(|one| find(after, one).is_none())
                .map(|one| event(HostEventKind::BaselineRemoved, one)),
        );
    }
    events
}

/// The SDK the daemon and `tether-fleet` read image revisions from: the one the environment
/// names, or its usual place.
pub fn android_sdk() -> Option<PathBuf> {
    ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .chain(std::env::var_os("HOME").map(|home| {
            Path::new(&home).join(if cfg!(target_os = "macos") {
                "Library/Android/sdk"
            } else {
                "Android/Sdk"
            })
        }))
        .find(|sdk| sdk.is_absolute() && sdk.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    const SPEC: &str = "pixel-9@system-images/android-36/google_apis/arm64-v8a/";

    fn a_pool() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(root.path().join("1"))
            .unwrap();
        root
    }

    fn row(name: &str, version: u32) -> Summary {
        Summary {
            name: name.into(),
            version,
            kind: "image".into(),
            platform: "ios".into(),
            digest: "a".repeat(64),
            stale: None,
        }
    }

    fn names(events: &[HostEvent]) -> Vec<(HostEventKind, &str)> {
        events
            .iter()
            .map(|event| (event.event, event.reason.as_deref().unwrap()))
            .collect()
    }

    #[test]
    fn one_worker_reports_for_a_pool_and_the_next_one_knows_what_changed_meanwhile() {
        let root = a_pool();
        let path = root.path().to_owned();
        let first = Baseline::create(&path, "phone@1", Platform::Android, SPEC).unwrap();
        let installed = Installed::default();
        let mut one = Reporter::new(path.clone(), Some(first), None);
        let mut two = Reporter::new(path.clone(), None, None);
        let (report, events) = one.read_with(&installed, 10);
        assert_eq!(report.device.unwrap().id(), "phone@1");
        assert_eq!(report.pool.unwrap().len(), 1);
        // Recipes from before the first report are not news.
        assert!(events.is_empty());
        assert_eq!(two.read_with(&installed, 10).0, Report::default());
        assert!(one.read_with(&installed, 11).1.is_empty());
        drop(one);
        Baseline::create(&path, "phone@2", Platform::Android, SPEC).unwrap();
        super::super::remove(&path, "phone@1", None, true).unwrap();
        let (report, events) = two.read_with(&installed, 12);
        assert_eq!(report.pool.unwrap()[0].id(), "phone@2");
        assert_eq!(
            names(&events),
            [
                (HostEventKind::BaselineSaved, "phone@2"),
                (HostEventKind::BaselineRemoved, "phone@1")
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_removal_the_hub_asked_for_is_told_with_the_hubs_word_for_it() {
        let root = a_pool();
        let path = root.path().to_owned();
        for id in ["phone@1", "phone@2"] {
            Baseline::create(&path, id, Platform::Android, SPEC).unwrap();
        }
        let installed = Installed::default();
        let mut reporter = Reporter::new(path.clone(), None, None);
        assert!(!reporter.read_with(&installed, 10).0.removes);
        removal::open(&path).unwrap();
        assert!(reporter.read_with(&installed, 11).0.removes);
        // Nobody answers it here; the request itself is what counts.
        let said = removal::ask(&path, "phone@1".into(), "r1".into()).await;
        assert_eq!(said, removal::Answer::Pending);
        let order = removal::take(&path).unwrap();
        assert!(removal::remember(&path, &order));
        for id in ["phone@1", "phone@2"] {
            super::super::remove(&path, id, None, true).unwrap();
        }
        let (_, events) = reporter.read_with(&installed, 12);
        let asked: Vec<_> = events
            .iter()
            .map(|event| {
                let more = event.more.as_deref();
                (
                    event.reason.as_deref().unwrap(),
                    more.and_then(|more| more.asked.as_deref()),
                )
            })
            .collect();
        assert_eq!(asked, [("phone@1", Some("r1")), ("phone@2", None)]);
    }

    #[test]
    fn a_saved_device_and_a_new_reason_to_be_stale_are_events_once() {
        let fresh = [row("shop", 1)];
        assert_eq!(
            names(&changed(None, &fresh, 1)),
            [(HostEventKind::BaselineSaved, "shop@1")]
        );
        let mut old = fresh.clone();
        old[0].stale = Some("runtime_changed".into());
        assert_eq!(
            names(&changed(Some(&fresh), &old, 1)),
            [(HostEventKind::BaselineStale, "shop@1")]
        );
        assert!(changed(Some(&old), &old, 1).is_empty());
    }

    #[test]
    fn a_hub_keeps_only_well_formed_rows_within_the_limit() {
        let mut rows: Vec<_> = (1..=100).map(|n| row("shop", n)).collect();
        rows.push(row("shop", 1));
        rows.push(row("Shop", 1));
        rows.push(Summary {
            digest: "/Users/someone".into(),
            ..row("path", 1)
        });
        rows.push(Summary {
            stale: Some("a sentence".into()),
            ..row("words", 1)
        });
        let kept = Report {
            device: Some(row("../shop", 1)),
            pool: Some(rows),
            removes: false,
            learns: Some("/Users/someone".into()),
        }
        .bounded();
        assert_eq!((kept.device, kept.learns), (None, None));
        let pool = kept.pool.unwrap();
        assert_eq!(pool.len(), MOST);
        assert!(pool.iter().all(|one| one.name == "shop"));
        // The largest message still fits what a pool's file may hold.
        assert!((serde_json::to_vec(&pool).unwrap().len() as u64) < FILE_LIMIT);
    }

    #[test]
    fn a_name_means_its_newest_version_and_a_version_means_itself() {
        let offered = [row("shop", 2), row("shop", 10), row("shopping", 11)];
        let versions = |wanted: &str| {
            let mut rows: Vec<Value> = offered.iter().map(|one| serde_json::json!(one)).collect();
            rows.retain(|row| answers(row, wanted));
            keep_newest(&mut rows, wanted, |row| row);
            rows.iter()
                .map(|row| row["version"].as_u64().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(versions("shop"), [10]);
        assert_eq!(versions("shop@2"), [2]);
        assert!(versions("shop@3").is_empty());
        for good in ["shop", "shop@3"] {
            assert!(valid_wanted(good), "{good}");
        }
        for bad in ["", "Shop", "shop@", "shop@0", "../x"] {
            assert!(!valid_wanted(bad), "{bad}");
        }
    }
}

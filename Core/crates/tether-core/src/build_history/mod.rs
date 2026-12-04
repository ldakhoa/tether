//! Build history: every Xcode build on this Mac, from Xcode, `xcodebuild` or Tether's own
//! Build & Run, kept for as long as the person wants it.
//!
//! Xcode logs each action under `<DerivedData>/<project>-<hash>/Logs/Build/`: an entry in
//! `LogStoreManifest.plist` (title, scheme, start and stop, outcome) and an `.xcactivitylog`
//! with every task. [`BuildHistory`] imports new entries into its own store ([`store`]), since
//! Xcode deletes the logs when DerivedData is cleaned. Builds are de-duplicated by the log's
//! unique identifier, so importing again, or finding one log through two roots, adds nothing.
//!
//! Where logs are looked for ([`LogRoots`]): Xcode's DerivedData folder (the default
//! `~/Library/Developer/Xcode/DerivedData`, plus a custom location set in Xcode's
//! preferences), and the folder Tether's Build & Run builds in, whose builds are marked as
//! Tether's. A DerivedData location relative to each workspace is not supported.
//!
//! The app (through the FFI) and the `build_history` tool share one [`BuildHistory`] per store
//! file ([`BuildHistory::shared`]).

pub mod activity_log;
pub mod manifest;
pub mod store;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::SystemTime;

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

use activity_log::ActivityFacts;
use manifest::FolderInfo;
use store::Store;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BuildAction {
    #[default]
    Build,
    Clean,
    Test,
    Archive,
    Analyze,
    Other,
}

impl BuildAction {
    /// From a log title: Xcode's ("Build Notes", "Clean Notes") or xcodebuild's ("Building
    /// workspace Notes with scheme Notes").
    pub fn from_title(title: &str) -> Self {
        match title.split_whitespace().next().unwrap_or("") {
            "Build" | "Building" | "Run" | "Running" | "Profile" | "Profiling" | "Install"
            | "Installing" => Self::Build,
            "Clean" | "Cleaning" => Self::Clean,
            "Test" | "Testing" => Self::Test,
            "Archive" | "Archiving" => Self::Archive,
            "Analyze" | "Analyzing" => Self::Analyze,
            _ => Self::Other,
        }
    }

    /// "Notes" from Xcode's "Build Notes", for a manifest entry without a scheme name.
    pub fn scheme_from_title(title: &str) -> Option<&str> {
        let (verb, rest) = title.split_once(' ')?;
        if rest.contains(" with scheme ") {
            return rest
                .split(" with scheme ")
                .nth(1)?
                .split(" and configuration ")
                .next();
        }
        (Self::from_title(verb) != Self::Other).then_some(rest.trim())
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Clean => "clean",
            Self::Test => "test",
            Self::Archive => "archive",
            Self::Analyze => "analyze",
            Self::Other => "other",
        }
    }
}

/// Whether a build started from nothing. See [`manifest::classify`] for the rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BuildKind {
    Clean,
    Incremental,
    #[default]
    Unknown,
}

impl BuildKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Incremental => "incremental",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BuildOutcome {
    Succeeded,
    Failed,
    #[default]
    Unknown,
}

impl BuildOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }
}

/// Who started the build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BuildSource {
    #[default]
    Xcode,
    Xcodebuild,
    Tether,
}

impl BuildSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Xcode => "Xcode",
            Self::Xcodebuild => "xcodebuild",
            Self::Tether => "Tether",
        }
    }
}

/// One action Xcode logged.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BuildRecord {
    /// The log's unique identifier.
    pub id: String,
    pub action: BuildAction,
    pub scheme: String,
    /// The workspace or project file name, e.g. "Notes.xcworkspace", or its name from the title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub configuration: Option<String>,
    /// e.g. "iOS Simulator".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// Seconds since 1970.
    pub started_at: f64,
    /// Seconds.
    pub duration: f64,
    pub outcome: BuildOutcome,
    pub errors: u32,
    pub warnings: u32,
    pub kind: BuildKind,
    /// One sentence on why the build has its kind.
    pub kind_reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compile_tasks: Option<u32>,
    pub source: BuildSource,
    /// The `.xcactivitylog`; it may be gone since.
    pub log_path: String,
    /// The log's title as Xcode wrote it.
    pub title: String,
}

/// Which builds a query wants. Every filter is optional.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BuildQuery {
    /// Matched ignoring case.
    pub scheme: Option<String>,
    /// Matched ignoring case against the project's file name, with or without its extension.
    pub project: Option<String>,
    /// Seconds since 1970; builds that started at or after it.
    pub since: Option<f64>,
    pub until: Option<f64>,
    pub kind: Option<BuildKind>,
    pub outcome: Option<BuildOutcome>,
    /// `None`: every action but clean, which builds nothing.
    pub action: Option<BuildAction>,
    /// How many builds the report lists, newest first. The summary covers all that match.
    pub limit: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DurationStats {
    pub count: usize,
    pub total: f64,
    pub median: f64,
    pub mean: f64,
    pub longest: f64,
}

impl DurationStats {
    pub fn of(durations: impl IntoIterator<Item = f64>) -> Self {
        let mut values: Vec<f64> = durations.into_iter().collect();
        if values.is_empty() {
            return Self::default();
        }
        values.sort_by(f64::total_cmp);
        let count = values.len();
        let median = if count % 2 == 1 {
            values[count / 2]
        } else {
            (values[count / 2 - 1] + values[count / 2]) / 2.0
        };
        let total: f64 = values.iter().sum();
        Self {
            count,
            total,
            median,
            mean: total / count as f64,
            longest: values[count - 1],
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BuildSummary {
    pub all: DurationStats,
    pub clean: DurationStats,
    pub incremental: DurationStats,
    pub unknown: DurationStats,
    pub succeeded: usize,
    pub failed: usize,
}

impl BuildSummary {
    pub fn of<'a>(records: impl IntoIterator<Item = &'a BuildRecord> + Clone) -> Self {
        let of_kind = |kind: BuildKind| {
            DurationStats::of(
                records
                    .clone()
                    .into_iter()
                    .filter(|r| r.kind == kind)
                    .map(|r| r.duration),
            )
        };
        Self {
            all: DurationStats::of(records.clone().into_iter().map(|r| r.duration)),
            clean: of_kind(BuildKind::Clean),
            incremental: of_kind(BuildKind::Incremental),
            unknown: of_kind(BuildKind::Unknown),
            succeeded: records
                .clone()
                .into_iter()
                .filter(|r| r.outcome == BuildOutcome::Succeeded)
                .count(),
            failed: records
                .into_iter()
                .filter(|r| r.outcome == BuildOutcome::Failed)
                .count(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SchemeSummary {
    pub scheme: String,
    /// The project most of the scheme's builds came from.
    pub project: Option<String>,
    pub summary: BuildSummary,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BuildReport {
    /// Newest first, at most the query's limit.
    pub builds: Vec<BuildRecord>,
    pub summary: BuildSummary,
    /// The matching builds by scheme, most total time first.
    pub schemes: Vec<SchemeSummary>,
    /// Every scheme with a build in the query's period, ignoring its other filters, for a picker.
    pub known_schemes: Vec<String>,
}

/// Where to look for logs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogRoots {
    /// Xcode's DerivedData (default and custom location) and Tether's build folder.
    Xcode {
        home: PathBuf,
        tether_builds: PathBuf,
    },
    /// Exactly these folders of DerivedData folders, for tests.
    Fixed(Vec<LogRoot>),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LogRoot {
    /// A folder of DerivedData folders, each with `Logs/Build`.
    pub path: PathBuf,
    /// Set for Tether's build folder: every build there is Tether's.
    pub source: Option<BuildSource>,
}

impl LogRoots {
    pub fn resolve(&self) -> Vec<LogRoot> {
        match self {
            Self::Fixed(roots) => roots.clone(),
            Self::Xcode {
                home,
                tether_builds,
            } => {
                let mut roots = vec![LogRoot {
                    path: tether_builds.clone(),
                    source: Some(BuildSource::Tether),
                }];
                for path in xcode_derived_data_folders(home) {
                    if !roots.iter().any(|r| r.path == path) {
                        roots.push(LogRoot { path, source: None });
                    }
                }
                roots
            }
        }
    }
}

/// The default DerivedData folder and a custom one from Xcode's preferences
/// (`IDECustomDerivedDataLocation`, or `IDEDerivedDataPathOverride`), when absolute.
pub fn xcode_derived_data_folders(home: &Path) -> Vec<PathBuf> {
    let mut folders = vec![home.join("Library/Developer/Xcode/DerivedData")];
    let preferences = home.join("Library/Preferences/com.apple.dt.Xcode.plist");
    if let Ok(plist::Value::Dictionary(values)) = plist::Value::from_file(preferences) {
        for key in ["IDECustomDerivedDataLocation", "IDEDerivedDataPathOverride"] {
            let Some(text) = values.get(key).and_then(plist::Value::as_string) else {
                continue;
            };
            let path = match text.strip_prefix("~/") {
                Some(rest) => home.join(rest),
                None => PathBuf::from(text),
            };
            if path.is_absolute() && !folders.contains(&path) {
                folders.push(path);
            }
        }
    }
    folders
}

/// What [`BuildHistory`] needs to know to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryConfig {
    /// The JSON Lines file Tether keeps.
    pub store: PathBuf,
    pub roots: LogRoots,
}

impl HistoryConfig {
    /// `~/Library/Application Support/dev.tether.Tether/BuildHistory/builds.jsonl` (the
    /// release's; the app passes its own build's store), reading Xcode's DerivedData and
    /// `tether_builds` (Build & Run's folder).
    pub fn for_home(home: &Path, tether_builds: &Path) -> Self {
        Self {
            store: crate::identity::AppIdentity::release()
                .bundle_support_folder(home)
                .join("BuildHistory/builds.jsonl"),
            roots: LogRoots::Xcode {
                home: home.to_owned(),
                tether_builds: tether_builds.to_owned(),
            },
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportSummary {
    /// Builds added to the store.
    pub added: usize,
    /// Log stores read because they changed since the last import.
    pub manifests_read: usize,
    /// An error writing the store, as a sentence; the builds are kept in memory regardless.
    pub store_error: Option<String>,
}

/// The build history of this Mac: a store plus an importer. Cheap to call often:
/// [`refresh`](Self::refresh) only re-reads log stores whose manifest changed.
pub struct BuildHistory {
    config: HistoryConfig,
    state: Mutex<Option<State>>,
    /// Held for a whole refresh, so two refreshes do not read the same logs twice.
    refreshing: Mutex<()>,
}

struct State {
    store: Store,
    records: Vec<BuildRecord>,
    ids: HashSet<String>,
    /// Each manifest's modification time and size when it was last read.
    seen: HashMap<PathBuf, (SystemTime, u64)>,
}

impl BuildHistory {
    /// A history that opens its store on first use.
    pub fn new(config: HistoryConfig) -> Self {
        Self {
            config,
            state: Mutex::new(None),
            refreshing: Mutex::new(()),
        }
    }

    /// The one history for `config.store` in this process, so the app and the agent tools
    /// share their records and never append the same build twice.
    pub fn shared(config: HistoryConfig) -> Arc<Self> {
        static OPEN: OnceLock<Mutex<HashMap<PathBuf, Weak<BuildHistory>>>> = OnceLock::new();
        let mut open = OPEN.get_or_init(Default::default).lock().unwrap();
        open.retain(|_, history| history.strong_count() > 0);
        if let Some(history) = open.get(&config.store).and_then(Weak::upgrade) {
            return history;
        }
        let history = Arc::new(Self::new(config));
        open.insert(history.config.store.clone(), Arc::downgrade(&history));
        history
    }

    pub fn config(&self) -> &HistoryConfig {
        &self.config
    }

    fn with_state<T>(&self, body: impl FnOnce(&mut State) -> T) -> std::io::Result<T> {
        let mut guard = self.state.lock().unwrap();
        if guard.is_none() {
            let (store, loaded) = Store::open(&self.config.store)?;
            let ids = loaded.records.iter().map(|r| r.id.clone()).collect();
            *guard = Some(State {
                store,
                records: loaded.records,
                ids,
                seen: HashMap::new(),
            });
        }
        Ok(body(guard.as_mut().expect("opened above")))
    }

    /// Imports builds Xcode logged since the last call. Blocking: file reads and parsing.
    pub fn refresh(&self) -> std::io::Result<ImportSummary> {
        self.refresh_reading(&activity_log::read)
    }

    /// [`refresh`](Self::refresh) with another reader for activity logs, for tests.
    pub fn refresh_reading(
        &self,
        read_log: &dyn Fn(&Path) -> Option<ActivityFacts>,
    ) -> std::io::Result<ImportSummary> {
        let _refreshing = self.refreshing.lock().unwrap();
        let seen = self.with_state(|s| s.seen.clone())?;
        let mut summary = ImportSummary::default();

        // First only the manifests' sizes and dates, which is all most refreshes need.
        let mut changed: Vec<(PathBuf, LogRoot, (SystemTime, u64))> = Vec::new();
        for root in self.config.roots.resolve() {
            let Ok(folders) = std::fs::read_dir(&root.path) else {
                continue;
            };
            for folder in folders.flatten() {
                let derived = folder.path();
                let manifest_path = derived.join("Logs/Build/LogStoreManifest.plist");
                let Ok(metadata) = std::fs::metadata(&manifest_path) else {
                    continue;
                };
                let stamp = (
                    metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                    metadata.len(),
                );
                if seen.get(&manifest_path) != Some(&stamp)
                    && !changed.iter().any(|(d, _, _)| *d == derived)
                {
                    changed.push((derived, root.clone(), stamp));
                }
            }
        }
        if changed.is_empty() {
            return Ok(summary);
        }

        let known = self.with_state(|s| s.ids.clone())?;
        let mut found: Vec<BuildRecord> = Vec::new();
        let mut found_ids: HashSet<String> = HashSet::new();
        let mut now_seen: Vec<(PathBuf, (SystemTime, u64))> = Vec::new();
        for (derived, root, stamp) in changed {
            let logs = derived.join("Logs/Build");
            let manifest_path = logs.join("LogStoreManifest.plist");
            let Ok(data) = std::fs::read(&manifest_path) else {
                continue;
            };
            summary.manifests_read += 1;
            // A manifest Xcode is rewriting this moment may not parse; leave it unseen so the
            // next refresh reads it again.
            let Ok(entries) = manifest::parse(&data) else {
                continue;
            };
            now_seen.push((manifest_path, stamp));
            let info = FolderInfo::read(&derived, root.source);
            for index in 0..entries.len() {
                let id = &entries[index].id;
                if known.contains(id) || found_ids.contains(id) {
                    continue;
                }
                found_ids.insert(id.clone());
                found.push(manifest::record(&entries, index, &logs, &info, read_log));
            }
        }
        found.sort_by(|a, b| a.started_at.total_cmp(&b.started_at));
        self.with_state(|state| {
            found.retain(|r| !state.ids.contains(&r.id));
            if let Err(error) = state.store.append(&found) {
                summary.store_error = Some(format!(
                    "Could not save the build history to {}: {error}.",
                    state.store.path().display()
                ));
            }
            summary.added = found.len();
            for record in found {
                state.ids.insert(record.id.clone());
                state.records.push(record);
            }
            state
                .records
                .sort_by(|a, b| a.started_at.total_cmp(&b.started_at));
            state.seen.extend(now_seen);
            summary
        })
    }

    /// Every record, oldest first.
    pub fn records(&self) -> std::io::Result<Vec<BuildRecord>> {
        self.with_state(|s| s.records.clone())
    }

    pub fn query(&self, query: &BuildQuery) -> std::io::Result<BuildReport> {
        self.with_state(|s| report(&s.records, query))
    }
}

/// The report `query` asks for, over `records`.
pub fn report(records: &[BuildRecord], query: &BuildQuery) -> BuildReport {
    let in_period = |r: &&BuildRecord| {
        query.since.is_none_or(|since| r.started_at >= since)
            && query.until.is_none_or(|until| r.started_at < until)
    };
    let matching: Vec<&BuildRecord> = records
        .iter()
        .filter(in_period)
        .filter(|r| match query.action {
            Some(action) => r.action == action,
            None => r.action != BuildAction::Clean,
        })
        .filter(|r| {
            query
                .scheme
                .as_ref()
                .is_none_or(|s| r.scheme.eq_ignore_ascii_case(s))
        })
        .filter(|r| {
            query.project.as_ref().is_none_or(|wanted| {
                r.project.as_ref().is_some_and(|p| {
                    p.eq_ignore_ascii_case(wanted)
                        || Path::new(p)
                            .file_stem()
                            .is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(wanted))
                })
            })
        })
        .filter(|r| query.kind.is_none_or(|k| r.kind == k))
        .filter(|r| query.outcome.is_none_or(|o| r.outcome == o))
        .collect();

    let mut by_scheme: HashMap<&str, Vec<&BuildRecord>> = HashMap::new();
    for record in &matching {
        by_scheme.entry(&record.scheme).or_default().push(record);
    }
    let mut schemes: Vec<SchemeSummary> = by_scheme
        .into_iter()
        .map(|(scheme, records)| {
            let mut projects: HashMap<&str, usize> = HashMap::new();
            for record in &records {
                if let Some(project) = &record.project {
                    *projects.entry(project).or_default() += 1;
                }
            }
            SchemeSummary {
                scheme: scheme.to_owned(),
                project: projects
                    .into_iter()
                    .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(a.0)))
                    .map(|(p, _)| p.to_owned()),
                summary: BuildSummary::of(records.iter().copied()),
            }
        })
        .collect();
    schemes.sort_by(|a, b| {
        b.summary
            .all
            .total
            .total_cmp(&a.summary.all.total)
            .then_with(|| a.scheme.cmp(&b.scheme))
    });

    let mut known: Vec<String> = records
        .iter()
        .filter(in_period)
        .filter(|r| r.action != BuildAction::Clean)
        .map(|r| r.scheme.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    known.sort_by(|a, b| {
        a.to_lowercase()
            .cmp(&b.to_lowercase())
            .then_with(|| a.cmp(b))
    });

    BuildReport {
        summary: BuildSummary::of(matching.iter().copied()),
        builds: matching
            .iter()
            .rev()
            .take(query.limit)
            .map(|r| (*r).clone())
            .collect(),
        schemes,
        known_schemes: known,
    }
}

/// "1.3 s", "42 s", "2 min 05 s", "1 h 02 min".
pub fn format_duration(seconds: f64) -> String {
    if seconds < 10.0 {
        return format!("{seconds:.1} s");
    }
    let whole = seconds.round() as u64;
    match whole {
        0..60 => format!("{whole} s"),
        60..3600 => format!("{} min {:02} s", whole / 60, whole % 60),
        _ => format!("{} h {:02} min", whole / 3600, (whole % 3600) / 60),
    }
}

fn format_time(seconds: f64) -> String {
    DateTime::from_timestamp(seconds as i64, 0)
        .map(|t| t.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "?".into())
}

fn stats_line(label: &str, stats: &DurationStats) -> String {
    if stats.count == 0 {
        return format!("{label}: none");
    }
    format!(
        "{label}: {} build{}, median {}, total {}",
        stats.count,
        if stats.count == 1 { "" } else { "s" },
        format_duration(stats.median),
        format_duration(stats.total)
    )
}

impl BuildReport {
    /// The report as text for an agent: the summary, the schemes, then one row per build.
    pub fn text(&self, period: &str) -> String {
        let mut lines = Vec::new();
        let s = &self.summary;
        if s.all.count == 0 {
            lines.push(format!("No builds {period} match."));
            if !self.known_schemes.is_empty() {
                lines.push(format!(
                    "Schemes with builds {period}: {}.",
                    self.known_schemes.join(", ")
                ));
            }
            return lines.join("\n");
        }
        lines.push(format!(
            "{} {period}: total {}, median {}, mean {}, longest {}.",
            if s.all.count == 1 {
                "1 build".to_owned()
            } else {
                format!("{} builds", s.all.count)
            },
            format_duration(s.all.total),
            format_duration(s.all.median),
            format_duration(s.all.mean),
            format_duration(s.all.longest),
        ));
        lines.push(stats_line("Clean", &s.clean));
        lines.push(stats_line("Incremental", &s.incremental));
        if s.unknown.count > 0 {
            lines.push(stats_line("Kind unknown", &s.unknown));
        }
        lines.push(format!("Succeeded: {}, failed: {}.", s.succeeded, s.failed));
        if self.schemes.len() > 1 {
            lines.push(String::new());
            lines.push("By scheme (most total time first):".into());
            for scheme in &self.schemes {
                let project = scheme
                    .project
                    .as_ref()
                    .map(|p| format!(" ({p})"))
                    .unwrap_or_default();
                let mut line = format!(
                    "- {}{project}: {} builds, median {}, total {}",
                    scheme.scheme,
                    scheme.summary.all.count,
                    format_duration(scheme.summary.all.median),
                    format_duration(scheme.summary.all.total)
                );
                if scheme.summary.clean.count > 0 {
                    line.push_str(&format!(
                        "; clean median {}",
                        format_duration(scheme.summary.clean.median)
                    ));
                }
                if scheme.summary.incremental.count > 0 {
                    line.push_str(&format!(
                        "; incremental median {}",
                        format_duration(scheme.summary.incremental.median)
                    ));
                }
                lines.push(line);
            }
        }
        if !self.builds.is_empty() {
            lines.push(String::new());
            lines.push(format!(
                "{} most recent:",
                if self.builds.len() == s.all.count {
                    "All builds,".to_owned()
                } else {
                    format!("The {}", self.builds.len())
                }
            ));
            lines.push(
                "started | scheme | project | action | kind | result | duration | compile tasks | platform | configuration | source | log"
                    .into(),
            );
            for b in &self.builds {
                let dash = || "-".to_owned();
                lines.push(format!(
                    "{} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {}",
                    format_time(b.started_at),
                    b.scheme,
                    b.project.clone().unwrap_or_else(dash),
                    b.action.as_str(),
                    b.kind.as_str(),
                    match (b.outcome, b.errors) {
                        (BuildOutcome::Failed, n) if n > 0 =>
                            format!("failed ({n} error{})", if n == 1 { "" } else { "s" }),
                        (outcome, _) => outcome.as_str().to_owned(),
                    },
                    format_duration(b.duration),
                    b.compile_tasks.map(|n| n.to_string()).unwrap_or_else(dash),
                    b.platform.clone().unwrap_or_else(dash),
                    b.configuration.clone().unwrap_or_else(dash),
                    b.source.as_str(),
                    if Path::new(&b.log_path).exists() {
                        b.log_path.clone()
                    } else {
                        "(deleted)".to_owned()
                    },
                ));
            }
        }
        lines.join("\n")
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Write;

    use super::manifest::tests::{Entry, manifest};
    use super::*;

    pub fn record(id: &str, scheme: &str, started_at: f64) -> BuildRecord {
        BuildRecord {
            id: id.into(),
            scheme: scheme.into(),
            project: Some(format!("{scheme}.xcodeproj")),
            started_at,
            duration: 12.5,
            outcome: BuildOutcome::Succeeded,
            kind: BuildKind::Incremental,
            kind_reason: "test".into(),
            log_path: format!("/nowhere/{id}.xcactivitylog"),
            title: format!("Build {scheme}"),
            ..Default::default()
        }
    }

    fn timed(id: &str, scheme: &str, kind: BuildKind, duration: f64) -> BuildRecord {
        BuildRecord {
            kind,
            duration,
            ..record(id, scheme, 0.0)
        }
    }

    fn scratch() -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("tether-history-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// A DerivedData folder `name` under `root` whose log store holds `entries`, each with a
    /// gzip activity log of `strings`.
    fn derived_data(root: &Path, name: &str, entries: &[Entry], strings: &[(&str, &[&str])]) {
        let logs = root.join(name).join("Logs/Build");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("LogStoreManifest.plist"), manifest(entries)).unwrap();
        for (id, strings) in strings {
            let data = super::activity_log::tests::slf(strings);
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(&data).unwrap();
            std::fs::write(
                logs.join(format!("{id}.xcactivitylog")),
                encoder.finish().unwrap(),
            )
            .unwrap();
        }
    }

    const FRESH: &[&str] = &[
        "Create build directory $(OBJROOT)",
        "SwiftCompile normal arm64 Compiling\\ A.swift /work/A.swift",
        "SwiftCompile normal arm64 Compiling\\ B.swift /work/B.swift",
        "Ld /dd/Build/Products/Debug-iphonesimulator/Notes.app/Notes normal",
    ];
    const WARM: &[&str] = &[
        "SwiftCompile normal arm64 Compiling\\ B.swift /work/B.swift",
        "Ld /dd/Build/Products/Debug-iphonesimulator/Notes.app/Notes normal",
    ];

    fn history(root: &Path, store: &Path, tether: Option<&Path>) -> BuildHistory {
        let mut roots = vec![LogRoot {
            path: root.to_owned(),
            source: None,
        }];
        if let Some(tether) = tether {
            roots.push(LogRoot {
                path: tether.to_owned(),
                source: Some(BuildSource::Tether),
            });
        }
        BuildHistory::new(HistoryConfig {
            store: store.to_owned(),
            roots: LogRoots::Fixed(roots),
        })
    }

    #[test]
    fn imports_a_log_store_with_kinds_durations_and_sources() {
        let folder = scratch();
        let root = folder.join("DerivedData");
        let mut clean = Entry::build("C", "Notes", 1000.0, 0.2);
        clean.title = "Clean";
        let mut failed = Entry::build("F", "Notes", 1300.0, 4.0);
        failed.status = "E";
        failed.errors = 3;
        failed.command_line = true;
        derived_data(
            &root,
            "Notes-bxsinlulitwdhceugxhcmkjpljge",
            &[
                Entry::build("A", "Notes", 900.0, 95.0),
                clean,
                Entry::build("B", "Notes", 1100.0, 80.0),
                Entry::build("D", "Notes", 1200.0, 6.5),
                failed,
            ],
            &[("A", FRESH), ("B", FRESH), ("D", WARM), ("F", WARM)],
        );
        let tether = folder.join("TetherBuilds");
        derived_data(
            &tether,
            "Notes-1a2b3c",
            &[Entry::build("T", "Notes", 1400.0, 3.0)],
            &[("T", WARM)],
        );
        let history = history(&root, &folder.join("store/builds.jsonl"), Some(&tether));
        let summary = history.refresh().unwrap();
        assert_eq!(summary.added, 6);
        assert_eq!(summary.store_error, None);

        let records = history.records().unwrap();
        let by_id = |id: &str| records.iter().find(|r| r.id == id).unwrap();
        assert_eq!(by_id("A").kind, BuildKind::Clean);
        assert_eq!(by_id("A").duration, 95.0);
        assert_eq!(by_id("A").started_at, 900.0 + manifest::APPLE_EPOCH);
        assert_eq!(by_id("A").compile_tasks, Some(2));
        assert_eq!(by_id("A").platform.as_deref(), Some("iOS Simulator"));
        assert_eq!(by_id("A").configuration.as_deref(), Some("Debug"));
        assert_eq!(by_id("A").project.as_deref(), Some("Notes"));
        assert_eq!(by_id("A").source, BuildSource::Xcode);
        assert_eq!(by_id("C").action, BuildAction::Clean);
        assert_eq!(by_id("B").kind, BuildKind::Clean);
        assert_eq!(by_id("D").kind, BuildKind::Incremental);
        assert_eq!(by_id("D").compile_tasks, Some(1));
        assert_eq!(by_id("F").outcome, BuildOutcome::Failed);
        assert_eq!(by_id("F").errors, 3);
        assert_eq!(by_id("F").source, BuildSource::Xcodebuild);
        assert_eq!(by_id("T").source, BuildSource::Tether);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn importing_again_or_through_a_second_root_adds_nothing() {
        let folder = scratch();
        let root = folder.join("DerivedData");
        derived_data(
            &root,
            "Notes-abc",
            &[Entry::build("A", "Notes", 100.0, 10.0)],
            &[("A", FRESH)],
        );
        let store = folder.join("store/builds.jsonl");
        // The same folder as Tether's too: one log, found twice.
        let history = history(&root, &store, Some(&root));
        assert_eq!(history.refresh().unwrap().added, 1);
        let again = history.refresh().unwrap();
        assert_eq!((again.added, again.manifests_read), (0, 0));

        // Xcode logs another build: the manifest changes and only the new entry is added.
        derived_data(
            &root,
            "Notes-abc",
            &[
                Entry::build("A", "Notes", 100.0, 10.0),
                Entry::build("B", "Notes", 200.0, 2.0),
            ],
            &[("B", WARM)],
        );
        let next = history.refresh().unwrap();
        assert_eq!((next.added, next.manifests_read), (1, 1));

        // A new process reading the same store and logs adds nothing either.
        let reopened = super::tests::history(&root, &store, None);
        assert_eq!(reopened.refresh().unwrap().added, 0);
        assert_eq!(reopened.records().unwrap().len(), 2);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn builds_stay_after_xcode_deletes_their_logs() {
        let folder = scratch();
        let root = folder.join("DerivedData");
        derived_data(
            &root,
            "Notes-abc",
            &[Entry::build("A", "Notes", 100.0, 10.0)],
            &[("A", FRESH)],
        );
        let store = folder.join("store/builds.jsonl");
        history(&root, &store, None).refresh().unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        let later = history(&root, &store, None);
        assert_eq!(later.refresh().unwrap().added, 0);
        let report = later
            .query(&BuildQuery {
                limit: 10,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(report.builds.len(), 1);
        assert!(report.text("in total").contains("(deleted)"));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_log_that_cannot_be_read_leaves_the_kind_unknown() {
        let folder = scratch();
        let root = folder.join("DerivedData");
        derived_data(
            &root,
            "Notes-abc",
            &[Entry::build("A", "Notes", 100.0, 10.0)],
            &[],
        );
        let history = history(&root, &folder.join("builds.jsonl"), None);
        history.refresh_reading(&|_| None).unwrap();
        let records = history.records().unwrap();
        assert_eq!(records[0].kind, BuildKind::Unknown);
        assert_eq!(records[0].compile_tasks, None);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn stats_have_medians_for_odd_and_even_counts() {
        let odd = DurationStats::of([5.0, 1.0, 3.0]);
        assert_eq!(
            (odd.count, odd.median, odd.total, odd.longest),
            (3, 3.0, 9.0, 5.0)
        );
        let even = DurationStats::of([4.0, 1.0, 3.0, 10.0]);
        assert_eq!(even.median, 3.5);
        assert_eq!(even.mean, 4.5);
        assert_eq!(DurationStats::of([]), DurationStats::default());
    }

    #[test]
    fn reports_filter_summarise_and_split_by_scheme() {
        let mut records = vec![
            timed("1", "Notes", BuildKind::Clean, 100.0),
            timed("2", "Notes", BuildKind::Incremental, 10.0),
            timed("3", "Notes", BuildKind::Incremental, 20.0),
            timed("4", "Widgets", BuildKind::Clean, 60.0),
            timed("5", "Widgets", BuildKind::Unknown, 5.0),
            BuildRecord {
                action: BuildAction::Clean,
                ..timed("6", "Notes", BuildKind::Unknown, 0.5)
            },
            BuildRecord {
                outcome: BuildOutcome::Failed,
                errors: 2,
                ..timed("7", "notes", BuildKind::Incremental, 3.0)
            },
        ];
        for (index, record) in records.iter_mut().enumerate() {
            record.started_at = 1_000.0 * (index as f64 + 1.0);
        }
        let all = report(
            &records,
            &BuildQuery {
                limit: 3,
                ..Default::default()
            },
        );
        assert_eq!(all.summary.all.count, 6, "the clean action is left out");
        assert_eq!(all.summary.clean.count, 2);
        assert_eq!(all.summary.clean.median, 80.0);
        assert_eq!(all.summary.incremental.count, 3);
        assert_eq!(all.summary.incremental.median, 10.0);
        assert_eq!(all.summary.unknown.count, 1);
        assert_eq!((all.summary.succeeded, all.summary.failed), (5, 1));
        let ids: Vec<&str> = all.builds.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(ids, ["7", "5", "4"], "newest first, limited");
        assert_eq!(all.schemes[0].scheme, "Notes");
        assert_eq!(all.schemes[0].summary.all.total, 130.0);
        assert_eq!(all.schemes[0].project.as_deref(), Some("Notes.xcodeproj"));
        assert_eq!(all.known_schemes, ["Notes", "notes", "Widgets"]);

        let notes = report(
            &records,
            &BuildQuery {
                scheme: Some("NOTES".into()),
                kind: Some(BuildKind::Incremental),
                since: Some(2_500.0),
                limit: 10,
                ..Default::default()
            },
        );
        let ids: Vec<&str> = notes.builds.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(ids, ["7", "3"]);
        let by_project = report(
            &records,
            &BuildQuery {
                project: Some("widgets".into()),
                outcome: Some(BuildOutcome::Succeeded),
                limit: 10,
                ..Default::default()
            },
        );
        assert_eq!(by_project.summary.all.count, 2);
        let cleans = report(
            &records,
            &BuildQuery {
                action: Some(BuildAction::Clean),
                limit: 10,
                ..Default::default()
            },
        );
        assert_eq!(cleans.builds.len(), 1);

        let text = all.text("in total");
        assert!(
            text.starts_with("6 builds in total: total 3 min 18 s, median 15 s"),
            "{text}"
        );
        assert!(
            text.contains("Clean: 2 builds, median 1 min 20 s, total 2 min 40 s"),
            "{text}"
        );
        assert!(
            text.contains("- Notes (Notes.xcodeproj): 3 builds"),
            "{text}"
        );
        assert!(text.contains("failed (2 errors)"), "{text}");
        assert!(text.contains("The 3 most recent:"), "{text}");
        let none = report(
            &records,
            &BuildQuery {
                scheme: Some("Nope".into()),
                limit: 10,
                ..Default::default()
            },
        );
        assert!(none.text("today").starts_with("No builds today match."));
    }

    #[test]
    fn the_shared_history_is_one_per_store() {
        let folder = scratch();
        let config = HistoryConfig {
            store: folder.join("builds.jsonl"),
            roots: LogRoots::Fixed(vec![]),
        };
        let a = BuildHistory::shared(config.clone());
        let b = BuildHistory::shared(config.clone());
        assert!(Arc::ptr_eq(&a, &b));
        let other = BuildHistory::shared(HistoryConfig {
            store: folder.join("other.jsonl"),
            ..config
        });
        assert!(!Arc::ptr_eq(&a, &other));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn xcode_preferences_add_a_custom_derived_data_folder() {
        let home = scratch();
        assert_eq!(
            xcode_derived_data_folders(&home),
            [home.join("Library/Developer/Xcode/DerivedData")]
        );
        let preferences = home.join("Library/Preferences");
        std::fs::create_dir_all(&preferences).unwrap();
        let mut values = plist::Dictionary::new();
        values.insert("IDECustomDerivedDataLocation".into(), "~/Builds/DD".into());
        values.insert("IDEDerivedDataPathOverride".into(), "relative/DD".into());
        plist::Value::Dictionary(values)
            .to_file_binary(preferences.join("com.apple.dt.Xcode.plist"))
            .unwrap();
        assert_eq!(
            xcode_derived_data_folders(&home),
            [
                home.join("Library/Developer/Xcode/DerivedData"),
                home.join("Builds/DD")
            ]
        );
        let roots = LogRoots::Xcode {
            home: home.clone(),
            tether_builds: home.join("Caches/Builds"),
        }
        .resolve();
        assert_eq!(roots[0].source, Some(BuildSource::Tether));
        assert_eq!(roots.len(), 3);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(format_duration(1.26), "1.3 s");
        assert_eq!(format_duration(42.4), "42 s");
        assert_eq!(format_duration(125.0), "2 min 05 s");
        assert_eq!(format_duration(3725.0), "1 h 02 min");
    }
}

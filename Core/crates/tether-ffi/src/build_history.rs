//! The build history for the app's Build tab (`LiveBuildHistoryService`). The same
//! [`BuildHistory`] serves the `build_history` tool: both use [`BuildHistory::shared`].

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tether_core::build_history::{
    BuildAction, BuildHistory, BuildKind, BuildOutcome, BuildQuery, BuildRecord, BuildReport,
    BuildSource, BuildSummary, DurationStats, HistoryConfig, LogRoot, LogRoots,
};
use tether_core::tools::HostPaths;

use crate::on_runtime;
use crate::types::optional_path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBuildKind {
    Clean,
    Incremental,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBuildOutcome {
    Succeeded,
    Failed,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBuildAction {
    Build,
    Clean,
    Test,
    Archive,
    Analyze,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBuildSource {
    Xcode,
    Xcodebuild,
    Tether,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiBuildRecord {
    pub id: String,
    pub action: FfiBuildAction,
    pub scheme: String,
    pub project: Option<String>,
    pub project_path: Option<String>,
    pub configuration: Option<String>,
    pub platform: Option<String>,
    /// Seconds since 1970.
    pub started_at: f64,
    /// Seconds.
    pub duration: f64,
    pub outcome: FfiBuildOutcome,
    pub errors: u32,
    pub warnings: u32,
    pub kind: FfiBuildKind,
    pub kind_reason: String,
    pub compile_tasks: Option<u32>,
    pub source: FfiBuildSource,
    pub log_path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct FfiDurationStats {
    pub count: u32,
    pub total: f64,
    pub median: f64,
    pub mean: f64,
    pub longest: f64,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiBuildSummary {
    pub all: FfiDurationStats,
    pub clean: FfiDurationStats,
    pub incremental: FfiDurationStats,
    pub unknown: FfiDurationStats,
    pub succeeded: u32,
    pub failed: u32,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiSchemeSummary {
    pub scheme: String,
    pub project: Option<String>,
    pub summary: FfiBuildSummary,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiBuildReport {
    /// Newest first.
    pub builds: Vec<FfiBuildRecord>,
    pub summary: FfiBuildSummary,
    pub schemes: Vec<FfiSchemeSummary>,
    pub known_schemes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiBuildQuery {
    pub scheme: Option<String>,
    /// Seconds since 1970.
    pub since: Option<f64>,
    pub kind: Option<FfiBuildKind>,
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiImportSummary {
    pub added: u32,
    /// Set when the store could not be read or written, as a sentence.
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiBuildHistoryError {
    #[error("{message}")]
    Failed { message: String },
}

/// Tether's history of Xcode builds on this Mac.
#[derive(uniffi::Object)]
pub struct FfiBuildHistory {
    history: Arc<BuildHistory>,
}

#[uniffi::export]
impl FfiBuildHistory {
    /// - `store_path`: nil for `~/Library/Application Support/dev.tether.Tether/BuildHistory/builds.jsonl`.
    /// - `log_roots`: folders of DerivedData folders to read instead of Xcode's (for tests and
    ///   the demo). Nil reads Xcode's DerivedData, including a custom location from Xcode's
    ///   preferences, and `tether_builds_root`.
    /// - `tether_builds_root`: Build & Run's folder; nil for `~/Library/Caches/dev.tether.Tether/Builds`.
    #[uniffi::constructor]
    pub fn new(
        store_path: Option<String>,
        log_roots: Option<Vec<String>>,
        tether_builds_root: Option<String>,
    ) -> Arc<Self> {
        let home = HostPaths::from_environment().home;
        let tether_builds = optional_path(tether_builds_root)
            .unwrap_or_else(|| tether_core::build::XcodeBuilder::new(&home).derived_data_root);
        let mut config = HistoryConfig::for_home(&home, &tether_builds);
        if let Some(store) = optional_path(store_path) {
            config.store = store;
        }
        if let Some(roots) = log_roots {
            config.roots = LogRoots::Fixed(
                roots
                    .into_iter()
                    .map(|path| LogRoot {
                        source: (Path::new(&path) == tether_builds).then_some(BuildSource::Tether),
                        path: PathBuf::from(path),
                    })
                    .collect(),
            );
        }
        Arc::new(Self {
            history: BuildHistory::shared(config),
        })
    }

    /// Imports builds logged since the last call. Cheap when nothing changed.
    pub async fn refresh(&self) -> FfiImportSummary {
        let history = self.history.clone();
        on_runtime(async move {
            match tokio::task::spawn_blocking(move || history.refresh()).await {
                Ok(Ok(summary)) => FfiImportSummary {
                    added: u32::try_from(summary.added).unwrap_or(u32::MAX),
                    error: summary.store_error,
                },
                Ok(Err(error)) => FfiImportSummary {
                    added: 0,
                    error: Some(format!("Could not read the build history: {error}.")),
                },
                Err(error) => FfiImportSummary {
                    added: 0,
                    error: Some(format!("Importing builds failed: {error}.")),
                },
            }
        })
        .await
    }

    pub async fn report(
        &self,
        query: FfiBuildQuery,
    ) -> Result<FfiBuildReport, FfiBuildHistoryError> {
        let history = self.history.clone();
        let query = BuildQuery {
            scheme: query.scheme.filter(|s| !s.is_empty()),
            since: query.since,
            kind: query.kind.map(|k| match k {
                FfiBuildKind::Clean => BuildKind::Clean,
                FfiBuildKind::Incremental => BuildKind::Incremental,
                FfiBuildKind::Unknown => BuildKind::Unknown,
            }),
            limit: query.limit as usize,
            ..Default::default()
        };
        on_runtime(async move {
            tokio::task::spawn_blocking(move || history.query(&query))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()))
        })
        .await
        .map(Into::into)
        .map_err(|message| FfiBuildHistoryError::Failed {
            message: format!("Could not read the build history: {message}."),
        })
    }

    /// The store file, for "Show in Finder".
    pub fn store_path(&self) -> String {
        self.history.config().store.to_string_lossy().into_owned()
    }
}

impl From<DurationStats> for FfiDurationStats {
    fn from(s: DurationStats) -> Self {
        Self {
            count: u32::try_from(s.count).unwrap_or(u32::MAX),
            total: s.total,
            median: s.median,
            mean: s.mean,
            longest: s.longest,
        }
    }
}

impl From<BuildSummary> for FfiBuildSummary {
    fn from(s: BuildSummary) -> Self {
        Self {
            all: s.all.into(),
            clean: s.clean.into(),
            incremental: s.incremental.into(),
            unknown: s.unknown.into(),
            succeeded: u32::try_from(s.succeeded).unwrap_or(u32::MAX),
            failed: u32::try_from(s.failed).unwrap_or(u32::MAX),
        }
    }
}

impl From<BuildRecord> for FfiBuildRecord {
    fn from(r: BuildRecord) -> Self {
        Self {
            id: r.id,
            action: match r.action {
                BuildAction::Build => FfiBuildAction::Build,
                BuildAction::Clean => FfiBuildAction::Clean,
                BuildAction::Test => FfiBuildAction::Test,
                BuildAction::Archive => FfiBuildAction::Archive,
                BuildAction::Analyze => FfiBuildAction::Analyze,
                BuildAction::Other => FfiBuildAction::Other,
            },
            scheme: r.scheme,
            project: r.project,
            project_path: r.project_path,
            configuration: r.configuration,
            platform: r.platform,
            started_at: r.started_at,
            duration: r.duration,
            outcome: match r.outcome {
                BuildOutcome::Succeeded => FfiBuildOutcome::Succeeded,
                BuildOutcome::Failed => FfiBuildOutcome::Failed,
                BuildOutcome::Unknown => FfiBuildOutcome::Unknown,
            },
            errors: r.errors,
            warnings: r.warnings,
            kind: match r.kind {
                BuildKind::Clean => FfiBuildKind::Clean,
                BuildKind::Incremental => FfiBuildKind::Incremental,
                BuildKind::Unknown => FfiBuildKind::Unknown,
            },
            kind_reason: r.kind_reason,
            compile_tasks: r.compile_tasks,
            source: match r.source {
                BuildSource::Xcode => FfiBuildSource::Xcode,
                BuildSource::Xcodebuild => FfiBuildSource::Xcodebuild,
                BuildSource::Tether => FfiBuildSource::Tether,
            },
            log_path: r.log_path,
        }
    }
}

impl From<BuildReport> for FfiBuildReport {
    fn from(r: BuildReport) -> Self {
        Self {
            builds: r.builds.into_iter().map(Into::into).collect(),
            summary: r.summary.into(),
            schemes: r
                .schemes
                .into_iter()
                .map(|s| FfiSchemeSummary {
                    scheme: s.scheme,
                    project: s.project,
                    summary: s.summary.into(),
                })
                .collect(),
            known_schemes: r.known_schemes,
        }
    }
}

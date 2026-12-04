//! Xcode's index of the build logs in one DerivedData folder: `Logs/Build/LogStoreManifest.plist`.
//!
//! Each entry describes one action (a build, clean, test, archive or analyze) with its title,
//! scheme, start and stop times and outcome. Xcode adds the entry when the action ends, so an
//! entry always describes a finished action.

use std::path::{Path, PathBuf};

use plist::Value;

use super::activity_log::ActivityFacts;
use super::{BuildAction, BuildKind, BuildOutcome, BuildRecord, BuildSource};

/// Seconds from 1970 to 2001, the epoch the manifest's times count from.
pub const APPLE_EPOCH: f64 = 978_307_200.0;

#[derive(Debug, Clone, PartialEq)]
pub struct ManifestEntry {
    /// The log's unique identifier, which Xcode also uses as its file name.
    pub id: String,
    pub file_name: String,
    /// e.g. "Build Notes", "Clean Notes", "Building workspace Notes with scheme Notes".
    pub title: String,
    pub scheme: Option<String>,
    pub container: Option<String>,
    /// Seconds since 1970.
    pub started: f64,
    pub stopped: f64,
    /// `IDECommandLineBuildLog` for xcodebuild; Xcode's own builds use other classes.
    pub class_name: String,
    /// `S` succeeded, `W` succeeded with warnings, `E` failed.
    pub status: Option<String>,
    pub errors: u32,
    pub warnings: u32,
}

impl ManifestEntry {
    pub fn action(&self) -> BuildAction {
        BuildAction::from_title(&self.title)
    }

    pub fn outcome(&self) -> BuildOutcome {
        match self.status.as_deref() {
            Some("E") => BuildOutcome::Failed,
            Some("S" | "W") if self.errors == 0 => BuildOutcome::Succeeded,
            _ if self.errors > 0 => BuildOutcome::Failed,
            _ => BuildOutcome::Unknown,
        }
    }
}

/// The entries of a manifest, oldest first.
pub fn parse(data: &[u8]) -> Result<Vec<ManifestEntry>, String> {
    let value = Value::from_reader(std::io::Cursor::new(data)).map_err(|e| e.to_string())?;
    let logs = value
        .as_dictionary()
        .and_then(|d| d.get("logs"))
        .and_then(Value::as_dictionary)
        .ok_or("the manifest has no logs")?;
    let mut entries: Vec<ManifestEntry> = logs
        .iter()
        .filter_map(|(key, entry)| {
            let entry = entry.as_dictionary()?;
            let text = |name: &str| {
                entry
                    .get(name)
                    .and_then(Value::as_string)
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != "<nil>")
                    .map(str::to_owned)
            };
            let time = |name: &str| {
                entry.get(name).and_then(|v| {
                    v.as_real()
                        .or_else(|| v.as_signed_integer().map(|i| i as f64))
                })
            };
            let observable = entry
                .get("primaryObservable")
                .and_then(Value::as_dictionary);
            let count = |name: &str| {
                observable
                    .and_then(|o| o.get(name))
                    .and_then(Value::as_signed_integer)
                    .and_then(|n| u32::try_from(n).ok())
                    .unwrap_or(0)
            };
            let id = text("uniqueIdentifier").unwrap_or_else(|| key.clone());
            let started = time("timeStartedRecording")? + APPLE_EPOCH;
            let stopped = time("timeStoppedRecording")
                .map(|t| t + APPLE_EPOCH)
                .unwrap_or(started)
                .max(started);
            Some(ManifestEntry {
                file_name: text("fileName").unwrap_or_else(|| format!("{id}.xcactivitylog")),
                id,
                title: text("title").or_else(|| text("signature"))?,
                scheme: text("schemeIdentifier-schemeName"),
                container: text("schemeIdentifier-containerName"),
                started,
                stopped,
                class_name: text("className").unwrap_or_default(),
                status: observable
                    .and_then(|o| o.get("highLevelStatus"))
                    .and_then(Value::as_string)
                    .map(str::to_owned),
                errors: count("totalNumberOfErrors"),
                warnings: count("totalNumberOfWarnings"),
            })
        })
        .collect();
    entries.sort_by(|a, b| a.started.total_cmp(&b.started).then(a.id.cmp(&b.id)));
    Ok(entries)
}

/// The project or workspace a title names, e.g. "Notes" from "Building workspace Notes with
/// scheme Notes". Xcode's own titles ("Build Notes") name only the scheme.
pub fn project_from_title(title: &str) -> Option<&str> {
    let rest = title
        .split_once(" workspace ")
        .or_else(|| title.split_once(" project "))?
        .1;
    let name = rest.split(" with scheme ").next()?.trim();
    (!name.is_empty()).then_some(name)
}

/// "Release" from "Building project Notes with scheme Notes and configuration Release".
pub fn configuration_from_title(title: &str) -> Option<&str> {
    let configuration = title.split(" and configuration ").nth(1)?.trim();
    (!configuration.is_empty()).then_some(configuration)
}

/// Clean, incremental or unknown, and why.
///
/// - Clean when the activity log shows the build creating its intermediates folder or the
///   products folder for its configuration and platform ([`ActivityFacts::created_build_folder`]):
///   Xcode creates those only when they are missing, so the build could reuse nothing. That
///   covers a new DerivedData folder, Product ▸ Clean Build Folder, `xcodebuild clean build`
///   and a first build for another configuration or platform.
/// - Clean when the action just before it in the same log store was a clean of the same
///   scheme. This matters only when the activity log could not be read.
/// - Incremental when the activity log was read and shows neither: the build started from what
///   an earlier build left.
/// - Unknown otherwise (the log is gone or unreadable), rather than a guess.
pub fn classify(
    facts: Option<&ActivityFacts>,
    previous: Option<&ManifestEntry>,
    scheme: Option<&str>,
) -> (BuildKind, &'static str) {
    if facts.is_some_and(|f| f.created_build_folder) {
        return (
            BuildKind::Clean,
            "The build created its build folder, so nothing from an earlier build was reused.",
        );
    }
    if let Some(previous) = previous
        && previous.action() == BuildAction::Clean
        && previous.scheme.as_deref() == scheme
    {
        return (
            BuildKind::Clean,
            "It ran right after a clean of the same scheme.",
        );
    }
    if facts.is_some() {
        return (
            BuildKind::Incremental,
            "The build folder was already there, so the build reused earlier results.",
        );
    }
    (
        BuildKind::Unknown,
        "The activity log could not be read, so the kind of build is not known.",
    )
}

/// What the importer knows about the DerivedData folder a manifest is in.
#[derive(Debug, Clone, Default)]
pub struct FolderInfo {
    /// The `.xcodeproj` or `.xcworkspace` from the folder's `info.plist`.
    pub workspace_path: Option<String>,
    /// The folder's name without Xcode's hash, e.g. "Notes" from "Notes-abcdef…".
    pub folder_name: Option<String>,
    pub source: Option<BuildSource>,
}

impl FolderInfo {
    /// Reads `<derived data folder>/info.plist`, which xcodebuild and Xcode write.
    pub fn read(derived_data_folder: &Path, source: Option<BuildSource>) -> Self {
        let workspace_path = Value::from_file(derived_data_folder.join("info.plist"))
            .ok()
            .and_then(|v| {
                v.as_dictionary()?
                    .get("WorkspacePath")?
                    .as_string()
                    .map(str::to_owned)
            })
            .filter(|p| !p.is_empty());
        let folder_name = derived_data_folder
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .map(|name| match name.rsplit_once('-') {
                Some((stem, hash))
                    if hash.len() >= 20 && hash.chars().all(|c| c.is_ascii_lowercase()) =>
                {
                    stem.to_owned()
                }
                _ => name,
            });
        Self {
            workspace_path,
            folder_name,
            source,
        }
    }
}

/// The record for entry `index` of `entries`, reading its activity log from `logs_folder`.
pub fn record(
    entries: &[ManifestEntry],
    index: usize,
    logs_folder: &Path,
    folder: &FolderInfo,
    read_log: &dyn Fn(&Path) -> Option<ActivityFacts>,
) -> BuildRecord {
    let entry = &entries[index];
    let action = entry.action();
    let log_path: PathBuf = logs_folder.join(&entry.file_name);
    let facts = if action == BuildAction::Clean {
        None
    } else {
        read_log(&log_path)
    };
    let previous = index.checked_sub(1).map(|i| &entries[i]);
    let (kind, reason) = if action == BuildAction::Clean {
        (BuildKind::Unknown, "A clean builds nothing.")
    } else {
        classify(facts.as_ref(), previous, entry.scheme.as_deref())
    };
    let project = folder
        .workspace_path
        .as_deref()
        .and_then(|p| Path::new(p).file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .or_else(|| project_from_title(&entry.title).map(str::to_owned))
        .or_else(|| folder.folder_name.clone())
        .or_else(|| entry.container.clone());
    let source = folder
        .source
        .unwrap_or(if entry.class_name == "IDECommandLineBuildLog" {
            BuildSource::Xcodebuild
        } else {
            BuildSource::Xcode
        });
    BuildRecord {
        id: entry.id.clone(),
        action,
        scheme: entry
            .scheme
            .clone()
            .or_else(|| BuildAction::scheme_from_title(&entry.title).map(str::to_owned))
            .unwrap_or_else(|| entry.title.clone()),
        project,
        project_path: folder.workspace_path.clone(),
        configuration: configuration_from_title(&entry.title)
            .map(str::to_owned)
            .or_else(|| facts.as_ref().and_then(|f| f.configuration.clone())),
        platform: facts.as_ref().and_then(|f| f.platform.clone()),
        started_at: entry.started,
        duration: entry.stopped - entry.started,
        outcome: entry.outcome(),
        errors: entry.errors,
        warnings: entry.warnings,
        kind,
        kind_reason: reason.to_owned(),
        compile_tasks: facts.as_ref().map(|f| f.compile_tasks),
        source,
        log_path: log_path.to_string_lossy().into_owned(),
        title: entry.title.clone(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use plist::Dictionary;

    pub struct Entry<'a> {
        pub id: &'a str,
        pub title: &'a str,
        pub scheme: &'a str,
        /// Seconds since 2001.
        pub started: f64,
        pub seconds: f64,
        pub status: &'a str,
        pub errors: i64,
        pub command_line: bool,
    }

    impl<'a> Entry<'a> {
        pub fn build(id: &'a str, scheme: &'a str, started: f64, seconds: f64) -> Self {
            Self {
                id,
                title: "Build",
                scheme,
                started,
                seconds,
                status: "S",
                errors: 0,
                command_line: false,
            }
        }
    }

    /// A manifest in Xcode's layout holding `entries`, as XML.
    pub fn manifest(entries: &[Entry]) -> Vec<u8> {
        let mut logs = Dictionary::new();
        for e in entries {
            let mut log = Dictionary::new();
            let title = if e.title == "Build" || e.title == "Clean" {
                format!("{} {}", e.title, e.scheme)
            } else {
                e.title.to_owned()
            };
            log.insert("fileName".into(), format!("{}.xcactivitylog", e.id).into());
            log.insert("uniqueIdentifier".into(), e.id.into());
            log.insert("title".into(), title.clone().into());
            log.insert("signature".into(), title.into());
            log.insert("schemeIdentifier-schemeName".into(), e.scheme.into());
            log.insert(
                "schemeIdentifier-containerName".into(),
                "Notes project".into(),
            );
            log.insert("schemeIdentifier-sharedScheme".into(), 1.into());
            log.insert("timeStartedRecording".into(), e.started.into());
            log.insert(
                "timeStoppedRecording".into(),
                (e.started + e.seconds).into(),
            );
            log.insert(
                "className".into(),
                if e.command_line {
                    "IDECommandLineBuildLog"
                } else {
                    "IDEActivityLogSection"
                }
                .into(),
            );
            log.insert("documentTypeString".into(), "<nil>".into());
            log.insert(
                "domainType".into(),
                "Xcode.IDEActivityLogDomainType.BuildLog".into(),
            );
            let mut observable = Dictionary::new();
            observable.insert("highLevelStatus".into(), e.status.into());
            observable.insert("totalNumberOfErrors".into(), e.errors.into());
            observable.insert("totalNumberOfWarnings".into(), 2.into());
            observable.insert("totalNumberOfAnalyzerIssues".into(), 0.into());
            observable.insert("totalNumberOfTestFailures".into(), 0.into());
            log.insert("primaryObservable".into(), Value::Dictionary(observable));
            log.insert("hasPrimaryLog".into(), true.into());
            logs.insert(e.id.into(), Value::Dictionary(log));
        }
        let mut root = Dictionary::new();
        root.insert("logFormatVersion".into(), 13.into());
        root.insert("logs".into(), Value::Dictionary(logs));
        let mut out = Vec::new();
        Value::Dictionary(root).to_writer_xml(&mut out).unwrap();
        out
    }

    #[test]
    fn entries_come_out_oldest_first_with_unix_times_and_outcomes() {
        let mut failed = Entry::build("B", "Notes", 200.0, 3.0);
        failed.status = "E";
        failed.errors = 2;
        let data = manifest(&[failed, Entry::build("A", "Notes", 100.0, 61.5)]);
        let entries = parse(&data).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, "A");
        assert_eq!(entries[0].started, 100.0 + APPLE_EPOCH);
        assert_eq!(entries[0].stopped - entries[0].started, 61.5);
        assert_eq!(entries[0].outcome(), BuildOutcome::Succeeded);
        assert_eq!(entries[0].action(), BuildAction::Build);
        assert_eq!(entries[1].outcome(), BuildOutcome::Failed);
        assert_eq!(entries[1].errors, 2);
        assert!(parse(b"not a plist").is_err());
    }

    #[test]
    fn titles_name_the_action_project_and_configuration() {
        let title = "Building workspace Notes App with scheme Notes and configuration Release";
        assert_eq!(BuildAction::from_title(title), BuildAction::Build);
        assert_eq!(project_from_title(title), Some("Notes App"));
        assert_eq!(configuration_from_title(title), Some("Release"));
        assert_eq!(
            BuildAction::from_title("Cleaning project Notes with scheme Notes"),
            BuildAction::Clean
        );
        assert_eq!(BuildAction::from_title("Clean Notes"), BuildAction::Clean);
        assert_eq!(BuildAction::from_title("Test Notes"), BuildAction::Test);
        assert_eq!(
            BuildAction::from_title("Archiving workspace Notes with scheme Notes"),
            BuildAction::Archive
        );
        assert_eq!(
            BuildAction::from_title("Resolve Packages"),
            BuildAction::Other
        );
        assert_eq!(project_from_title("Build Notes"), None);
        assert_eq!(BuildAction::scheme_from_title("Build Notes"), Some("Notes"));
    }

    #[test]
    fn the_kind_follows_the_build_folder_then_a_clean_just_before() {
        let fresh = ActivityFacts {
            created_build_folder: true,
            ..Default::default()
        };
        let warm = ActivityFacts::default();
        let mut clean = Entry::build("C", "Notes", 1.0, 0.2);
        clean.title = "Clean";
        let entries = parse(&manifest(&[clean, Entry::build("B", "Notes", 0.0, 1.0)])).unwrap();
        let (cleaned, build) = (&entries[1], &entries[0]);
        assert_eq!(cleaned.action(), BuildAction::Clean);

        assert_eq!(
            classify(Some(&fresh), Some(build), Some("Notes")).0,
            BuildKind::Clean
        );
        assert_eq!(
            classify(Some(&warm), Some(build), Some("Notes")).0,
            BuildKind::Incremental
        );
        assert_eq!(
            classify(Some(&warm), None, Some("Notes")).0,
            BuildKind::Incremental
        );
        // A clean of the same scheme just before, even when the log cannot be read.
        assert_eq!(
            classify(None, Some(cleaned), Some("Notes")).0,
            BuildKind::Clean
        );
        // A clean of another scheme says nothing about this one.
        assert_eq!(
            classify(None, Some(cleaned), Some("Widgets")).0,
            BuildKind::Unknown
        );
        assert_eq!(
            classify(None, Some(build), Some("Notes")).0,
            BuildKind::Unknown
        );
        assert_eq!(classify(None, None, Some("Notes")).0, BuildKind::Unknown);
    }

    #[test]
    fn folder_names_lose_xcodes_hash() {
        let folder = std::env::temp_dir().join(format!(
            "tether-folder-{}/Notes-bxsinlulitwdhceugxhcmkjpljge",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&folder).unwrap();
        let info = FolderInfo::read(&folder, None);
        assert_eq!(info.folder_name.as_deref(), Some("Notes"));
        assert_eq!(info.workspace_path, None);
        let mut plist = Dictionary::new();
        plist.insert(
            "WorkspacePath".into(),
            "/work/Notes/Notes.xcworkspace".into(),
        );
        Value::Dictionary(plist)
            .to_file_xml(folder.join("info.plist"))
            .unwrap();
        let info = FolderInfo::read(&folder, None);
        assert_eq!(
            info.workspace_path.as_deref(),
            Some("/work/Notes/Notes.xcworkspace")
        );
        std::fs::remove_dir_all(folder.parent().unwrap()).unwrap();
    }
}

//! The `build_history` tool against a fixture DerivedData folder: Xcode's log store layout,
//! written here with made-up projects.

mod common;

use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use common::*;
use plist::{Dictionary, Value};
use serde_json::json;
use tether_core::build_history::{BuildHistory, BuildSource, HistoryConfig, LogRoot, LogRoots};
use tether_core::host::ActivityOutcome;
use tether_core::tools::{Tool, ToolFailure};

/// Seconds from 1970 to 2001, the manifest's epoch.
const APPLE_EPOCH: f64 = 978_307_200.0;

struct Log<'a> {
    id: &'a str,
    title: &'a str,
    scheme: &'a str,
    /// Seconds since 1970.
    started: f64,
    seconds: f64,
    status: &'a str,
    /// The strings of the activity log; `None` writes no log file.
    strings: Option<&'a [&'a str]>,
}

/// An SLF stream of `strings` with the header and token kinds real logs have, gzipped.
fn activity_log(strings: &[&str]) -> Vec<u8> {
    let mut data = b"SLF013#22%IDECommandLineBuildLog1@0#".to_vec();
    for string in strings {
        data.extend(format!("{}\"{string}", string.len()).as_bytes());
        let metrics = r#"{"wcDuration":42}"#;
        data.extend(format!("caa8b001eb60c841^-2({}*{metrics}", metrics.len()).as_bytes());
    }
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&data).unwrap();
    encoder.finish().unwrap()
}

fn derived_data(root: &Path, folder: &str, workspace: &str, logs: &[Log]) {
    let derived = root.join(folder);
    let build_logs = derived.join("Logs/Build");
    std::fs::create_dir_all(&build_logs).unwrap();
    let mut info = Dictionary::new();
    info.insert("WorkspacePath".into(), workspace.into());
    Value::Dictionary(info)
        .to_file_xml(derived.join("info.plist"))
        .unwrap();
    let mut entries = Dictionary::new();
    for log in logs {
        let mut entry = Dictionary::new();
        entry.insert(
            "fileName".into(),
            format!("{}.xcactivitylog", log.id).into(),
        );
        entry.insert("uniqueIdentifier".into(), log.id.into());
        entry.insert("title".into(), log.title.into());
        entry.insert("schemeIdentifier-schemeName".into(), log.scheme.into());
        entry.insert("className".into(), "IDECommandLineBuildLog".into());
        entry.insert(
            "timeStartedRecording".into(),
            (log.started - APPLE_EPOCH).into(),
        );
        entry.insert(
            "timeStoppedRecording".into(),
            (log.started - APPLE_EPOCH + log.seconds).into(),
        );
        let mut observable = Dictionary::new();
        observable.insert("highLevelStatus".into(), log.status.into());
        observable.insert(
            "totalNumberOfErrors".into(),
            i64::from(log.status == "E").into(),
        );
        observable.insert("totalNumberOfWarnings".into(), 0.into());
        entry.insert("primaryObservable".into(), Value::Dictionary(observable));
        entries.insert(log.id.into(), Value::Dictionary(entry));
        if let Some(strings) = log.strings {
            std::fs::write(
                build_logs.join(format!("{}.xcactivitylog", log.id)),
                activity_log(strings),
            )
            .unwrap();
        }
    }
    let mut manifest = Dictionary::new();
    manifest.insert("logFormatVersion".into(), 13.into());
    manifest.insert("logs".into(), Value::Dictionary(entries));
    Value::Dictionary(manifest)
        .to_file_xml(build_logs.join("LogStoreManifest.plist"))
        .unwrap();
}

const FRESH: &[&str] = &[
    "Create build directory $(OBJROOT)",
    "SwiftCompile normal arm64 Compiling\\ A.swift /work/Garden/A.swift",
    "SwiftCompile normal arm64 Compiling\\ B.swift /work/Garden/B.swift",
    "Ld /dd/Build/Products/Debug-iphonesimulator/Garden.app/Garden normal",
];
const WARM: &[&str] = &[
    "SwiftCompile normal arm64 Compiling\\ B.swift /work/Garden/B.swift",
    "Ld /dd/Build/Products/Debug-iphonesimulator/Garden.app/Garden normal",
];

fn harness_with_history() -> (Harness, std::path::PathBuf) {
    let folder = tether_scratch::folder("history");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    let xcode = folder.join("DerivedData");
    derived_data(
        &xcode,
        "Garden-bxsinlulitwdhceugxhcmkjpljge",
        "/work/Garden/Garden.xcworkspace",
        &[
            Log {
                id: "A",
                title: "Building workspace Garden with scheme Garden",
                scheme: "Garden",
                started: now - 40.0 * 86_400.0,
                seconds: 120.0,
                status: "S",
                strings: Some(FRESH),
            },
            Log {
                id: "B",
                title: "Cleaning workspace Garden with scheme Garden",
                scheme: "Garden",
                started: now - 3_000.0,
                seconds: 0.4,
                status: "S",
                strings: None,
            },
            Log {
                id: "C",
                title: "Building workspace Garden with scheme Garden",
                scheme: "Garden",
                started: now - 2_000.0,
                seconds: 90.0,
                status: "W",
                strings: Some(FRESH),
            },
            Log {
                id: "D",
                title: "Building workspace Garden with scheme Garden",
                scheme: "Garden",
                started: now - 1_000.0,
                seconds: 8.0,
                status: "E",
                strings: Some(WARM),
            },
        ],
    );
    let tether = folder.join("TetherBuilds");
    derived_data(
        &tether,
        "Garden-5d41402abc4b",
        "/work/Garden/Garden.xcworkspace",
        &[Log {
            id: "T",
            title: "Building workspace Garden with scheme GardenWidgets",
            scheme: "GardenWidgets",
            started: now - 500.0,
            seconds: 4.0,
            status: "S",
            strings: Some(WARM),
        }],
    );
    let history = Arc::new(BuildHistory::new(HistoryConfig {
        store: folder.join("store/builds.jsonl"),
        roots: LogRoots::Fixed(vec![
            LogRoot {
                path: tether,
                source: Some(BuildSource::Tether),
            },
            LogRoot {
                path: xcode,
                source: None,
            },
        ]),
    }));
    let h = Harness::with(vec![], move |host| host.build_history = Some(history));
    (h, folder)
}

#[tokio::test]
async fn reports_builds_with_a_summary_and_rows() {
    let (h, folder) = harness_with_history();
    let text = h.text("build_history", json!({})).await;
    assert!(
        text.starts_with("4 builds in total: total 3 min 42 s, median 49 s"),
        "{text}"
    );
    assert!(
        text.contains("Clean: 2 builds, median 1 min 45 s, total 3 min 30 s"),
        "{text}"
    );
    assert!(
        text.contains("Incremental: 2 builds, median 6.0 s, total 12 s"),
        "{text}"
    );
    assert!(text.contains("Succeeded: 3, failed: 1."), "{text}");
    assert!(
        text.contains("- Garden (Garden.xcworkspace): 3 builds, median 1 min 30 s"),
        "{text}"
    );
    let rows: Vec<&str> = text.lines().filter(|l| l.contains(" | Garden")).collect();
    assert_eq!(rows.len(), 4, "{text}");
    assert!(
        rows[0].contains(
            "| GardenWidgets | Garden.xcworkspace | build | incremental | succeeded | 4.0 s | 1 | iOS Simulator | Debug | Tether |"
        ),
        "{}",
        rows[0]
    );
    assert!(
        rows[1].contains("| incremental | failed (1 error) | 8.0 s | 1 |"),
        "{}",
        rows[1]
    );
    assert!(
        rows[2].contains("| clean | succeeded | 1 min 30 s | 2 |"),
        "{}",
        rows[2]
    );

    // No approval and a short activity line.
    assert!(h.approvals.asked_titles().is_empty());
    let activity = h.feed.finished();
    assert_eq!(activity[0].summary, "Read build history");
    assert_eq!(activity[0].outcome, ActivityOutcome::Succeeded);
    assert_eq!(activity[0].device_id, None);
    std::fs::remove_dir_all(folder).unwrap();
}

#[tokio::test]
async fn filters_by_scheme_period_kind_and_result() {
    let (h, folder) = harness_with_history();
    let recent = h
        .text(
            "build_history",
            json!({"scheme": "garden", "since": "7d", "limit": 1}),
        )
        .await;
    assert!(recent.starts_with("2 builds since "), "{recent}");
    assert!(recent.contains("The 1 most recent:"), "{recent}");

    let clean = h
        .text("build_history", json!({"kind": "clean", "limit": 0}))
        .await;
    assert!(clean.starts_with("2 builds in total"), "{clean}");
    assert!(!clean.contains("most recent"), "{clean}");

    let failed = h.text("build_history", json!({"result": "failed"})).await;
    assert!(failed.starts_with("1 build in total"), "{failed}");

    let cleans = h.text("build_history", json!({"action": "clean"})).await;
    assert!(
        cleans.contains("| clean | unknown | succeeded |"),
        "{cleans}"
    );

    let none = h.text("build_history", json!({"scheme": "Orchard"})).await;
    assert_eq!(
        none,
        "No builds in total match.\nSchemes with builds in total: Garden, GardenWidgets."
    );

    let invalid = h.call("build_history", json!({"since": "soon"})).await;
    assert!(
        matches!(invalid, Err(ToolFailure::Invalid(_))),
        "{invalid:?}"
    );
    std::fs::remove_dir_all(folder).unwrap();
}

#[tokio::test]
async fn the_tool_is_read_only_and_offered_only_with_a_history() {
    let annotations = Tool::BuildHistory.annotations();
    assert!(annotations.read_only);
    assert!(!annotations.open_world);
    assert!(!Tool::BuildHistory.needs_approval());
    assert!(!Tool::BuildHistory.is_serialized());

    let plain = Harness::new(vec![]);
    assert!(!plain.host.offers(Tool::BuildHistory));
    let (h, folder) = harness_with_history();
    assert!(h.host.offers(Tool::BuildHistory));
    std::fs::remove_dir_all(folder).unwrap();
}

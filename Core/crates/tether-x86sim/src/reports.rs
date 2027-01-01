//! A phone's log and its crash reports.
use std::path::Path;
use std::time::{Duration, SystemTime};

use chrono::DateTime;
use serde_json::Value;
use tether_core::model::{
    DeviceError, DeviceResult, DiagnosticReport, LogEntry, LogFilter, LogLevel, ReportKind,
};

use crate::control::Control;
use crate::failure;

/// Where the phone's system writes its reports, in the phone's own files.
const FOLDERS: [&str; 2] = [
    "Library/Logs/DiagnosticReports",
    "Library/Logs/CrashReporter",
];
const MAX_REPORT: u64 = 16 * 1024 * 1024;

/// How far back a read without a filter looks first. Reading a long stretch of the log takes much
/// longer than a short one, and a running phone writes a few hundred lines in less than this.
const FIRST_READ: Duration = Duration::from_secs(30);

impl Control {
    pub(crate) async fn logs(
        &self,
        filter: &LogFilter,
        interval: Duration,
        limit: u32,
    ) -> DeviceResult<Vec<LogEntry>> {
        let given = |text: &Option<String>| text.as_deref().is_some_and(|text| !text.is_empty());
        let filtered = given(&filter.process)
            || given(&filter.subsystem)
            || given(&filter.message_contains)
            || filter.minimum_level > LogLevel::Notice;
        if !filtered && interval > FIRST_READ {
            let recent = self.log_of(filter, FIRST_READ, limit).await?;
            if recent.len() >= limit as usize {
                return Ok(recent);
            }
        }
        self.log_of(filter, interval, limit).await
    }

    async fn log_of(
        &self,
        filter: &LogFilter,
        interval: Duration,
        limit: u32,
    ) -> DeviceResult<Vec<LogEntry>> {
        let last = format!("{}s", interval.as_secs().max(1));
        let mut args = vec!["log", "show", "--style", "ndjson", "--last", &last];
        if filter.minimum_level <= LogLevel::Info {
            args.push("--info");
        }
        if filter.minimum_level == LogLevel::Debug {
            args.push("--debug");
        }
        let predicate = predicate(filter);
        if let Some(predicate) = &predicate {
            args.extend(["--predicate", predicate]);
        }
        let output = self.inside(&args, 110).await?;
        let text = String::from_utf8_lossy(&output);
        let mut entries: Vec<LogEntry> = text
            .lines()
            .rev()
            .filter_map(entry)
            .filter(|entry| filter.matches(entry))
            .take(limit as usize)
            .collect();
        entries.reverse();
        Ok(entries)
    }

    pub(crate) fn reports(&self) -> Vec<DiagnosticReport> {
        let mut reports: Vec<DiagnosticReport> = FOLDERS
            .iter()
            .filter_map(|folder| std::fs::read_dir(self.data(folder)).ok())
            .flatten()
            .filter_map(|entry| report(&entry.ok()?.path()))
            .collect();
        reports.sort_by_key(|report| std::cmp::Reverse(report.date));
        reports
    }

    /// Reads a report [`Self::reports`] listed, and nothing else.
    pub(crate) fn report(&self, id: &str) -> DeviceResult<Vec<u8>> {
        let path = Path::new(id);
        let listed = path.symlink_metadata().is_ok_and(|meta| meta.is_file())
            && FOLDERS
                .iter()
                .any(|folder| path.parent() == Some(&self.data(folder)));
        if !listed {
            return Err(DeviceError::OperationFailed(
                "This report is no longer on the simulator.".into(),
            ));
        }
        if path.metadata().is_ok_and(|meta| meta.len() > MAX_REPORT) {
            return Err(failure("This report is too large."));
        }
        std::fs::read(path).map_err(|_| failure("This report cannot be read."))
    }
}

/// The part of a filter that the phone's `log` can apply itself.
fn predicate(filter: &LogFilter) -> Option<String> {
    let quoted = |text: &str| format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""));
    let part = |what: &str, text: &Option<String>| {
        let text = text.as_deref().filter(|text| !text.is_empty())?;
        Some(format!("{what} {}", quoted(text)))
    };
    let level = match filter.minimum_level {
        LogLevel::Error => Some("(messageType == error OR messageType == fault)".into()),
        LogLevel::Fault => Some("messageType == fault".into()),
        LogLevel::Debug | LogLevel::Info | LogLevel::Notice => None,
    };
    let parts: Vec<String> = [
        part("process ==", &filter.process),
        part("subsystem ==", &filter.subsystem),
        part("eventMessage CONTAINS[c]", &filter.message_contains),
        level,
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| parts.join(" AND "))
}

/// One line of `log show --style ndjson`; `None` for what is not a message.
fn entry(line: &str) -> Option<LogEntry> {
    let line: Value = serde_json::from_str(line).ok()?;
    if line["eventType"] != "logEvent" {
        return None;
    }
    let text = |key: &str| {
        let text = line[key].as_str().filter(|text| !text.is_empty());
        text.map(str::to_owned)
    };
    let date = line["timestamp"]
        .as_str()
        .and_then(|date| moment(date, "%Y-%m-%d %H:%M:%S%.f%z"));
    let level = match text("messageType")?.to_lowercase().as_str() {
        "debug" => LogLevel::Debug,
        "info" => LogLevel::Info,
        "error" => LogLevel::Error,
        "fault" => LogLevel::Fault,
        _ => LogLevel::Notice,
    };
    Some(LogEntry {
        date_is_estimated: date.is_none(),
        date: date.unwrap_or_else(SystemTime::now),
        level,
        process: text("processImagePath")
            .and_then(|path| Some(path.rsplit('/').next()?.to_owned()))
            .unwrap_or_else(|| "?".into()),
        process_id: line["processID"].as_i64().and_then(|id| id.try_into().ok()),
        subsystem: text("subsystem"),
        category: text("category"),
        message: text("eventMessage").unwrap_or_default(),
    })
}

fn moment(text: &str, format: &str) -> Option<SystemTime> {
    Some(DateTime::parse_from_str(text, format).ok()?.into())
}

fn report(path: &Path) -> Option<DiagnosticReport> {
    let meta = path.symlink_metadata().ok().filter(|meta| meta.is_file())?;
    let name = path.file_name()?.to_str()?.to_owned();
    if !name.ends_with(".ips") && !name.ends_with(".crash") {
        return None;
    }
    // The first line of a report says what it is about.
    let mut head = Vec::new();
    std::io::Read::read_to_end(
        &mut std::io::Read::take(std::fs::File::open(path).ok()?, 64 * 1024),
        &mut head,
    )
    .ok()?;
    let head = String::from_utf8_lossy(&head);
    let about: Value =
        serde_json::from_str(head.lines().next().unwrap_or_default()).unwrap_or_default();
    let text = |key: &str| {
        let text = about[key].as_str().filter(|text| !text.is_empty());
        text.map(str::to_owned)
    };
    let date = text("timestamp").and_then(|date| moment(&date, "%Y-%m-%d %H:%M:%S%.f %z"));
    Some(DiagnosticReport {
        id: path.to_str()?.to_owned(),
        kind: kind(text("bug_type").as_deref(), &name),
        process_name: text("app_name")
            .or_else(|| text("name"))
            .unwrap_or_else(|| process_name(&name).to_owned()),
        bundle_id: text("bundleID"),
        date_is_estimated: date.is_none(),
        date: date.or_else(|| meta.modified().ok())?,
        name,
    })
}

/// 309, and 109 in older reports, is a crash. 288 and 409 show a process that stopped responding.
fn kind(bug_type: Option<&str>, name: &str) -> ReportKind {
    match bug_type {
        Some("309" | "109") => ReportKind::Crash,
        Some("288" | "409") => ReportKind::Hang,
        None if name.ends_with(".crash") => ReportKind::Crash,
        _ => ReportKind::Diagnostic,
    }
}

/// `Notes-2026-12-03-215849.ips` is about `Notes`.
fn process_name(name: &str) -> &str {
    let base = name.rsplit_once('.').map_or(name, |(base, _)| base);
    let digits = |text: &str| text.chars().all(|c| c.is_ascii_digit() || c == '-');
    match base.char_indices().rev().filter(|(_, c)| *c == '-').nth(3) {
        Some((at, _)) if digits(&base[at..]) => &base[..at],
        _ => base,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::Launcher;

    #[test]
    fn a_log_line_is_read_and_anything_else_is_not() {
        let line = r#"{"timestamp":"2026-12-03 21:57:15.642903+0800","messageType":"Error",
            "eventType":"logEvent","processImagePath":"/private/var/Notes.app/Notes",
            "processID":412,"subsystem":"com.example.notes","category":"","eventMessage":"Oh no"}"#
            .replace('\n', "");
        let read = entry(&line).unwrap();
        assert_eq!(read.process, "Notes");
        assert_eq!(read.process_id, Some(412));
        assert_eq!(read.level, LogLevel::Error);
        assert_eq!(read.subsystem.as_deref(), Some("com.example.notes"));
        assert_eq!(read.category, None);
        let since = read.date.duration_since(SystemTime::UNIX_EPOCH).unwrap();
        assert_eq!(since.as_micros(), 1_796_306_235_642_903);
        assert!(!read.date_is_estimated);
        assert_eq!(entry("Filtering the log data using \"x\""), None);
        assert_eq!(entry(r#"{"eventType":"activityCreateEvent"}"#), None);
    }

    #[test]
    fn a_filter_becomes_a_predicate() {
        let filter = LogFilter {
            process: Some("Notes".into()),
            message_contains: Some("say \"hi\"".into()),
            minimum_level: LogLevel::Fault,
            subsystem: Some(String::new()),
        };
        assert_eq!(
            predicate(&filter).unwrap(),
            r#"process == "Notes" AND eventMessage CONTAINS[c] "say \"hi\"" AND messageType == fault"#
        );
        assert_eq!(predicate(&LogFilter::default()), None);
    }

    #[test]
    fn reports_come_from_the_phones_own_folders_only() {
        let folder = tempfile::tempdir().unwrap();
        let launcher = Launcher::new("x86sim".into(), folder.path().into());
        let control = Control::new(&launcher, folder.path());
        let reports = folder.path().join("data").join(FOLDERS[0]);
        std::fs::create_dir_all(&reports).unwrap();
        let header = r#"{"app_name":"Notes","timestamp":"2026-12-03 21:58:49.00 +0800","bundleID":"com.example.notes","bug_type":"309"}"#;
        std::fs::write(
            reports.join("Notes-2026-12-03-215849.ips"),
            format!("{header}\n{{}}"),
        )
        .unwrap();
        std::fs::write(reports.join("My-App-2026-12-03-215849.ips"), "").unwrap();
        std::fs::write(folder.path().join("private.ips"), "private").unwrap();
        std::os::unix::fs::symlink(folder.path().join("private.ips"), reports.join("x.ips"))
            .unwrap();
        let listed = control.reports();
        assert_eq!(listed.len(), 2);
        let notes = listed
            .iter()
            .find(|one| one.process_name == "Notes")
            .unwrap();
        assert_eq!(notes.kind, ReportKind::Crash);
        assert_eq!(notes.bundle_id.as_deref(), Some("com.example.notes"));
        assert!(!notes.date_is_estimated);
        assert!(listed.iter().any(|one| one.process_name == "My-App"));
        assert!(
            control
                .report(&notes.id)
                .unwrap()
                .starts_with(b"{\"app_name")
        );
        for other in ["private.ips", "data/Library/Logs/DiagnosticReports/x.ips"] {
            let path = folder.path().join(other);
            assert!(control.report(path.to_str().unwrap()).is_err(), "{other}");
        }
        let out = format!("{}/../../../../private.ips", reports.display());
        assert!(control.report(&out).is_err());
    }
}

//! Crash and hang reports, from Android's drop box: the system keeps one entry for each app that
//! crashed or stopped answering.

use std::time::{Duration, SystemTime};

use tether_core::model::{DeviceError, DeviceResult, DiagnosticReport, ReportKind};

use crate::parse::shell_quoted;
use crate::reader::check;
use crate::session::AndroidSession;

/// The line between two entries of `dumpsys dropbox --print`.
const RULE: &str = "========================================";
const LISTING: Duration = Duration::from_secs(30);

/// The kind of report an entry with this tag is, or `None` for the rest of the drop box.
pub fn kind(tag: &str) -> Option<ReportKind> {
    if tag.ends_with("_crash") || tag == "SYSTEM_TOMBSTONE" {
        Some(ReportKind::Crash)
    } else {
        tag.ends_with("_anr").then_some(ReportKind::Hang)
    }
}

/// `2026-12-04 10:15:00 data_app_crash (text, 1234 bytes)`: the clock's reading in seconds, as if
/// it stood at UTC, and the tag.
pub fn entry(line: &str) -> Option<(i64, &str)> {
    let (day, rest) = line.split_at_checked(10)?;
    let (time, rest) = rest.strip_prefix(' ')?.split_at_checked(8)?;
    let number = |text: &str, from: usize, length: usize| -> Option<i64> {
        let digits = text.get(from..from + length)?;
        let all = digits.bytes().all(|c| c.is_ascii_digit());
        all.then(|| digits.parse().ok()).flatten()
    };
    let at = |text: &str, places: [usize; 2], mark: u8| {
        places.iter().all(|&place| text.as_bytes()[place] == mark)
    };
    if !at(day, [4, 7], b'-') || !at(time, [2, 5], b':') {
        return None;
    }
    let (year, month, date) = (number(day, 0, 4)?, number(day, 5, 2)?, number(day, 8, 2)?);
    let (hour, minute, second) = (
        number(time, 0, 2)?,
        number(time, 3, 2)?,
        number(time, 6, 2)?,
    );
    let real = (1..=12).contains(&month)
        && (1..=31).contains(&date)
        && hour < 24
        && minute < 60
        && second < 61;
    if !real || !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let (tag, more) = rest.trim_start().split_once(char::is_whitespace)?;
    more.trim_start().starts_with('(').then_some((
        days(year, month, date) * 86_400 + hour * 3_600 + minute * 60 + second,
        tag,
    ))
}

/// Days from 1970-01-01 to a date of the Gregorian calendar.
fn days(year: i64, month: i64, day: i64) -> i64 {
    // Years that start in March, so that the leap day is the last of its year.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

/// `+0530` in seconds.
pub fn offset(text: &str) -> Option<i64> {
    let text = text.trim();
    let (sign, digits) = match text.split_at_checked(1)? {
        ("+", digits) => (1, digits),
        ("-", digits) => (-1, digits),
        _ => return None,
    };
    if digits.len() != 4 || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let value: i64 = digits.parse().ok()?;
    Some(sign * (value / 100 * 3_600 + value % 100 * 60))
}

/// The package in the line below an entry: `Process: com.example.app/PID: 4242/Flags: …`.
fn package(snippet: &str) -> Option<String> {
    let (_, rest) = snippet.split_once("Process: ")?;
    let end = rest
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '.')
        .unwrap_or(rest.len());
    // The line is cut off after a few dozen characters, perhaps within the name.
    (end > 0 && end < rest.len()).then(|| rest[..end].to_owned())
}

/// The crashes and hangs in the listing of the drop box, newest first. `offset` is how far the
/// device's clock is ahead of UTC, when it said so.
pub fn reports(listing: &str, offset: Option<i64>) -> Vec<DiagnosticReport> {
    let mut found: Vec<(i64, DiagnosticReport)> = Vec::new();
    let mut lines = listing.lines().peekable();
    while let Some(line) = lines.next() {
        let Some((clock, tag)) = entry(line) else {
            continue;
        };
        let Some(kind) = kind(tag) else { continue };
        let seconds = clock - offset.unwrap_or(0);
        let snippet = lines.peek().filter(|next| next.starts_with(' '));
        found.push((
            seconds,
            DiagnosticReport {
                id: format!("{tag}@{seconds}"),
                kind,
                name: format!("{tag}-{seconds}.txt"),
                process_name: tag.to_owned(),
                bundle_id: snippet.and_then(|snippet| package(snippet)),
                date_is_estimated: offset.is_none(),
                date: SystemTime::UNIX_EPOCH
                    + Duration::from_secs(u64::try_from(seconds).unwrap_or(0)),
            },
        ));
    }
    found.sort_by_key(|(seconds, _)| std::cmp::Reverse(*seconds));
    found.into_iter().map(|(_, report)| report).collect()
}

impl AndroidSession {
    async fn clock_offset(&self) -> Option<i64> {
        let output = self.shell("date +%z", Duration::from_secs(10)).await.ok()?;
        offset(&output.output())
    }

    pub(crate) async fn crash_reports(&self) -> DeviceResult<Vec<DiagnosticReport>> {
        let listing = check(
            self.adb(),
            self.serial(),
            "dumpsys dropbox",
            LISTING,
            "listing crash reports",
        )
        .await?;
        Ok(reports(&listing, self.clock_offset().await))
    }

    pub(crate) async fn crash_report(&self, id: &str) -> DeviceResult<Vec<u8>> {
        let missing = || DeviceError::OperationFailed(format!("No crash report {id}."));
        let (tag, seconds) = id
            .rsplit_once('@')
            .and_then(|(tag, seconds)| Some((tag, seconds.parse::<i64>().ok()?)))
            .filter(|(tag, _)| {
                kind(tag).is_some()
                    && tag.len() <= 128
                    && !tag.starts_with('-')
                    && (tag.bytes()).all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
            })
            .ok_or_else(missing)?;
        let text = check(
            self.adb(),
            self.serial(),
            &format!("dumpsys dropbox --print {}", shell_quoted(tag)),
            LISTING,
            "reading a crash report",
        )
        .await?;
        let clock = seconds + self.clock_offset().await.unwrap_or(0);
        text.split(RULE)
            .find(|section| {
                (section.lines().filter_map(entry)).any(|(at, name)| at == clock && name == tag)
            })
            .map(|section| section.trim().as_bytes().to_vec())
            .ok_or_else(missing)
    }
}

#[cfg(test)]
mod tests {
    use tether_core::device::DeviceSession;
    use tether_core::model::Capabilities;

    use super::*;
    use crate::fake_adb::Reply;
    use crate::session::tests::session_with;

    const LIST: &str = "Drop box contents: 5 entries
Max entries: 1000

========================================
2026-12-04 04:00:28 system_server_strictmode (contents lost)
========================================
2026-12-04 04:00:29 data_app_crash (text, 1234 bytes)
    Process: com.example.lakeside/PID: 4242/Flags: 0x3088be44/Package: com.exam ...
========================================
2026-12-04 04:02:01 data_app_anr (compressed text, 9000 bytes)
    Process: com.example.other
========================================
2026-12-04 04:01:00 SYSTEM_TOMBSTONE (text, 10 bytes)
";
    const PRINTED: &str = "Drop box contents: 5 entries
========================================
2026-12-04 04:00:28 data_app_crash (text, 10 bytes)
Process: com.example.first

========================================
2026-12-04 04:00:29 data_app_crash (text, 1234 bytes)
Process: com.example.lakeside
java.lang.IllegalStateException: Lake is empty

";

    fn device(command: &str) -> Reply {
        match command {
            "dumpsys dropbox" => Reply::ok(LIST),
            "dumpsys dropbox --print 'data_app_crash'" => Reply::ok(PRINTED),
            "date +%z" => Reply::ok("+0800\n"),
            _ => Reply::failed("no such command", 127),
        }
    }

    #[test]
    fn counts_days_and_reads_offsets() {
        assert_eq!(days(1970, 1, 1), 0);
        assert_eq!(days(2000, 3, 1), 11_017);
        assert_eq!(days(2026, 12, 4), 20_791);
        assert_eq!(offset("+0530\n"), Some(19_800));
        assert_eq!(offset("-0330"), Some(-12_600));
        assert_eq!(offset("GMT"), None);
        assert_eq!(entry("2026-13-04 04:00:28 data_app_crash (text)"), None);
        assert_eq!(entry("2026-12-04 04:00:28 data_app_crash"), None);
        assert_eq!(entry("ééééééééééé"), None);
    }

    #[tokio::test]
    async fn lists_crashes_and_hangs_newest_first_and_reads_one() {
        let (session, _adb) = session_with(device, None, None).await;
        assert!(
            session
                .capabilities()
                .contains(Capabilities::DIAGNOSTIC_REPORTS)
        );
        let reports = session.diagnostic_reports().await.unwrap();
        let told: Vec<_> = reports
            .iter()
            .map(|one| {
                (
                    one.process_name.as_str(),
                    one.kind,
                    one.bundle_id.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            told,
            [
                ("data_app_anr", ReportKind::Hang, None),
                ("SYSTEM_TOMBSTONE", ReportKind::Crash, None),
                (
                    "data_app_crash",
                    ReportKind::Crash,
                    Some("com.example.lakeside")
                ),
            ]
        );
        // 04:00:29 at +0800.
        let crash = &reports[2];
        assert_eq!(
            crash.id,
            format!("data_app_crash@{}", 20_790 * 86_400 + 72_029)
        );
        assert!(!crash.date_is_estimated);
        let text = session.read_diagnostic_report(&crash.id).await.unwrap();
        let text = String::from_utf8(text).unwrap();
        assert!(text.starts_with("2026-12-04 04:00:29 data_app_crash"));
        assert!(text.ends_with("Lake is empty"), "{text}");
    }

    #[tokio::test]
    async fn a_report_that_is_not_there_reaches_no_shell() {
        let (session, adb) = session_with(device, None, None).await;
        for id in [
            "data_app_crash",
            "x'; reboot '_crash@1",
            "keymaster@1",
            "@1",
        ] {
            let error = session.read_diagnostic_report(id).await.unwrap_err();
            assert_eq!(error.to_string(), format!("No crash report {id}."));
        }
        assert_eq!(adb.commands().len(), 1);
        let error = session
            .read_diagnostic_report("data_app_crash@1")
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "No crash report data_app_crash@1.");
    }
}

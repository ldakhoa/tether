//! The `build_history` tool: how long Xcode builds on this Mac take, from Tether's build
//! history ([`crate::build_history`]). Read-only, needs no device and asks nobody.

use chrono::{DateTime, Local, NaiveDate, TimeZone};
use serde_json::{Map, Value, json};

use super::args::Args;
use super::{ToolFailure, ToolHost, ToolOutput};
use crate::build_history::{BuildAction, BuildKind, BuildOutcome, BuildQuery};

pub const DEFAULT_LIMIT: usize = 20;
pub const MAX_LIMIT: i64 = 500;

#[derive(Debug, Clone, PartialEq)]
pub struct BuildHistoryCall {
    pub query: BuildQuery,
    /// The period in words for the report, e.g. "since 2026-11-04 00:00" or "in total".
    pub period: String,
}

pub fn description() -> &'static str {
    "Report how long Xcode builds on this Mac took: every build from Xcode, xcodebuild or build_and_run that Tether has seen, kept after Xcode deletes its logs. Returns a summary (count, total, median, clean vs incremental, successes and failures, per scheme) and the most recent builds with scheme, kind, result, duration, compile tasks, platform and log path. Use it to compare clean and incremental build times, spot slow or failing schemes, or check whether a change made builds slower."
}

pub fn schema() -> Map<String, Value> {
    let mut properties = Map::new();
    properties.insert(
        "scheme".into(),
        json!({"type": "string", "description": "Only builds of this scheme, ignoring case."}),
    );
    properties.insert(
        "project".into(),
        json!({"type": "string", "description": "Only builds of this project or workspace, by file name with or without its extension, ignoring case."}),
    );
    properties.insert(
        "since".into(),
        json!({"type": "string", "description": "Only builds that started at or after this: \"today\", a number of days or hours back such as \"7d\" or \"12h\", a date such as \"2026-11-01\" (local midnight), or an RFC 3339 time. Default: all builds."}),
    );
    properties.insert(
        "kind".into(),
        json!({"type": "string", "enum": ["clean", "incremental", "unknown"], "description": "Only clean builds (nothing reused: a new or cleaned build folder), incremental ones, or those whose kind could not be told."}),
    );
    properties.insert(
        "result".into(),
        json!({"type": "string", "enum": ["succeeded", "failed"], "description": "Only builds that succeeded or failed."}),
    );
    properties.insert(
        "action".into(),
        json!({"type": "string", "enum": ["build", "test", "archive", "analyze", "clean", "other"], "description": "Only this kind of action. Default: every action but clean, which builds nothing."}),
    );
    properties.insert(
        "limit".into(),
        json!({"type": "integer", "description": "List at most this many builds, newest first, 0 to 500. Default 20. The summary always covers every matching build."}),
    );
    let mut schema = Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), Value::Object(properties));
    schema
}

pub fn parse(args: &Args, now: DateTime<Local>) -> Result<BuildHistoryCall, ToolFailure> {
    let (since, period) = match args.non_empty("since")? {
        None => (None, "in total".to_owned()),
        Some(text) => {
            let since = parse_since(&text, now).ok_or_else(|| {
                ToolFailure::Invalid(format!(
                    "build_history: \"since\" must be \"today\", a number of days or hours such as \"7d\" or \"12h\", a date such as \"2026-11-01\", or an RFC 3339 time; got \"{text}\"."
                ))
            })?;
            let label = DateTime::from_timestamp(since as i64, 0)
                .map(|t| t.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_default();
            (Some(since), format!("since {label}"))
        }
    };
    Ok(BuildHistoryCall {
        query: BuildQuery {
            scheme: args.non_empty("scheme")?,
            project: args.non_empty("project")?,
            since,
            until: None,
            kind: match args.choice("kind", &["clean", "incremental", "unknown"])? {
                Some("clean") => Some(BuildKind::Clean),
                Some("incremental") => Some(BuildKind::Incremental),
                Some(_) => Some(BuildKind::Unknown),
                None => None,
            },
            outcome: match args.choice("result", &["succeeded", "failed"])? {
                Some("succeeded") => Some(BuildOutcome::Succeeded),
                Some(_) => Some(BuildOutcome::Failed),
                None => None,
            },
            action: match args.choice(
                "action",
                &["build", "test", "archive", "analyze", "clean", "other"],
            )? {
                Some("build") => Some(BuildAction::Build),
                Some("test") => Some(BuildAction::Test),
                Some("archive") => Some(BuildAction::Archive),
                Some("analyze") => Some(BuildAction::Analyze),
                Some("clean") => Some(BuildAction::Clean),
                Some(_) => Some(BuildAction::Other),
                None => None,
            },
            limit: args
                .int("limit", 0, MAX_LIMIT)?
                .map_or(DEFAULT_LIMIT, |n| n as usize),
        },
        period,
    })
}

/// Seconds since 1970 for "today", "7d", "12h", "2026-11-01" or an RFC 3339 time.
pub fn parse_since(text: &str, now: DateTime<Local>) -> Option<f64> {
    let text = text.trim();
    let midnight = |date: NaiveDate| {
        Local
            .from_local_datetime(&date.and_hms_opt(0, 0, 0)?)
            .earliest()
            .map(|t| t.timestamp() as f64)
    };
    if text.eq_ignore_ascii_case("today") {
        return midnight(now.date_naive());
    }
    if let Some(number) = text.strip_suffix(['d', 'h'])
        && let Ok(count) = number.trim().parse::<u32>()
    {
        let unit = if text.ends_with('d') {
            86_400.0
        } else {
            3_600.0
        };
        return Some(now.timestamp() as f64 - f64::from(count) * unit);
    }
    if let Ok(date) = NaiveDate::parse_from_str(text, "%Y-%m-%d") {
        return midnight(date);
    }
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|t| t.timestamp() as f64)
}

pub fn summary(call: &BuildHistoryCall) -> String {
    match &call.query.scheme {
        Some(scheme) => format!("Read build history of {scheme}"),
        None => "Read build history".into(),
    }
}

pub async fn run(host: &ToolHost, call: &BuildHistoryCall) -> Result<ToolOutput, ToolFailure> {
    let Some(history) = host.build_history.clone() else {
        return Err(ToolFailure::Failed(
            "Build history is not available in this Tether.".into(),
        ));
    };
    let query = call.query.clone();
    let (imported, report) = tokio::task::spawn_blocking(move || {
        // Pick up builds that finished since the app last looked.
        let imported = history.refresh();
        (imported, history.query(&query))
    })
    .await
    .map_err(|e| ToolFailure::Failed(format!("Reading the build history failed: {e}.")))?;
    let report = report
        .map_err(|e| ToolFailure::Failed(format!("Could not read the build history: {e}.")))?;
    let mut text = report.text(&call.period);
    match imported {
        Ok(summary) => {
            if let Some(error) = summary.store_error {
                text.push_str(&format!("\nNote: {error}"));
            }
        }
        Err(error) => text.push_str(&format!(
            "\nNote: new builds could not be imported ({error}); this is what Tether had already."
        )),
    }
    let mut output = ToolOutput::text(text);
    output.summary = Some(summary(call));
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> DateTime<Local> {
        DateTime::parse_from_rfc3339(text)
            .unwrap()
            .with_timezone(&Local)
    }

    #[test]
    fn since_takes_words_spans_dates_and_times() {
        let now = at("2026-12-04T15:30:00Z");
        let seconds = now.timestamp() as f64;
        assert_eq!(parse_since("7d", now), Some(seconds - 7.0 * 86_400.0));
        assert_eq!(parse_since("12h", now), Some(seconds - 12.0 * 3_600.0));
        let today = parse_since("Today", now).unwrap();
        assert!(today <= seconds && seconds - today < 86_400.0);
        let date = parse_since("2026-11-01", now).unwrap();
        assert_eq!(
            DateTime::from_timestamp(date as i64, 0)
                .unwrap()
                .with_timezone(&Local)
                .format("%Y-%m-%d %H:%M")
                .to_string(),
            "2026-11-01 00:00"
        );
        assert_eq!(
            parse_since("2026-12-01T10:00:00+01:00", now),
            Some(at("2026-12-01T09:00:00Z").timestamp() as f64)
        );
        assert_eq!(parse_since("last week", now), None);
        assert_eq!(parse_since("d", now), None);
    }

    #[test]
    fn arguments_become_a_query() {
        let values = json!({"scheme": "Notes", "kind": "clean", "result": "failed", "action": "test", "limit": 5, "since": "30d"});
        let map = values.as_object().unwrap();
        let call = parse(&Args::new("build_history", map), at("2026-12-04T15:30:00Z")).unwrap();
        assert_eq!(call.query.scheme.as_deref(), Some("Notes"));
        assert_eq!(call.query.kind, Some(BuildKind::Clean));
        assert_eq!(call.query.outcome, Some(BuildOutcome::Failed));
        assert_eq!(call.query.action, Some(BuildAction::Test));
        assert_eq!(call.query.limit, 5);
        assert!(
            call.period.starts_with("since 2026-11-0"),
            "{}",
            call.period
        );

        let empty = Map::new();
        let call = parse(&Args::new("build_history", &empty), Local::now()).unwrap();
        assert_eq!(call.query.limit, DEFAULT_LIMIT);
        assert_eq!(call.period, "in total");

        let bad = json!({"since": "soon"});
        assert!(matches!(
            parse(
                &Args::new("build_history", bad.as_object().unwrap()),
                Local::now()
            ),
            Err(ToolFailure::Invalid(_))
        ));
        let bad = json!({"kind": "fast"});
        assert!(
            parse(
                &Args::new("build_history", bad.as_object().unwrap()),
                Local::now()
            )
            .is_err()
        );
    }
}

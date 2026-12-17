//! Where the time of a tool call goes.
//!
//! With `TETHER_TRACE_FILE` set to a path, the host appends one JSON object per line and stage:
//! `{"stage": "ui_discovery", "start_ns": 1, "end_ns": 2, "detail": {}}`, in nanoseconds of the
//! Mac's uptime clock. The simulator reader (`TSBTrace.m`) writes to the same file. Stages nest: a
//! `tool_call` contains everything else, and `ui_discovery` contains the traversal, the hit tests
//! and the waits of one read. Nothing on screen is written, and without the variable nothing is.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::sync::OnceLock;

use serde_json::json;

/// A stage in progress. It is written when dropped, so a cancelled call still shows its time.
#[must_use]
pub struct Span(Option<Running>);

struct Running {
    file: &'static File,
    stage: &'static str,
    tool: Option<String>,
    start: u64,
}

/// Begins a stage. Costs one check when nothing is traced.
pub fn span(stage: &'static str) -> Span {
    begin(stage, None)
}

/// Begins the stage that holds a whole tool call.
pub fn call(tool: &str) -> Span {
    begin("tool_call", Some(tool))
}

/// Runs `work` as a stage.
pub async fn during<T>(stage: &'static str, work: impl Future<Output = T>) -> T {
    let _span = span(stage);
    work.await
}

fn begin(stage: &'static str, tool: Option<&str>) -> Span {
    static FILE: OnceLock<Option<File>> = OnceLock::new();
    let file = FILE.get_or_init(|| {
        let path = std::env::var_os("TETHER_TRACE_FILE").filter(|path| !path.is_empty())?;
        OpenOptions::new().create(true).append(true).open(path).ok()
    });
    Span(file.as_ref().map(|file| Running {
        file,
        stage,
        tool: tool.map(str::to_owned),
        start: uptime(),
    }))
}

impl Drop for Span {
    fn drop(&mut self) {
        if let Some(span) = self.0.take() {
            let line = line(span.stage, span.start, uptime(), span.tool.as_deref());
            // One write per line: the Swift side appends to the same file.
            let mut file = span.file;
            let _ = file.write_all(line.as_bytes());
        }
    }
}

fn line(stage: &str, start: u64, end: u64, tool: Option<&str>) -> String {
    let detail = tool.map_or_else(|| json!({}), |tool| json!({ "tool": tool }));
    format!(
        "{}\n",
        json!({"stage": stage, "start_ns": start, "end_ns": end, "detail": detail})
    )
}

/// Nanoseconds of uptime, the clock Swift's `DispatchTime.uptimeNanoseconds` reads.
#[cfg(target_vendor = "apple")]
fn uptime() -> u64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: writes one timespec this function owns.
    unsafe { libc::clock_gettime(libc::CLOCK_UPTIME_RAW, &raw mut time) };
    time.tv_sec.cast_unsigned() * 1_000_000_000 + time.tv_nsec.cast_unsigned()
}

#[cfg(not(target_vendor = "apple"))]
fn uptime() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    let start = START.get_or_init(std::time::Instant::now);
    u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_names_the_stage_its_time_and_the_tool_only() {
        let line = line("tool_call", 5, 9, Some("tap"));
        assert!(line.ends_with("}\n"));
        let value: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(
            value,
            json!({"stage": "tool_call", "start_ns": 5, "end_ns": 9, "detail": {"tool": "tap"}})
        );
    }

    #[test]
    fn the_clock_runs_forward() {
        let before = uptime();
        std::thread::sleep(std::time::Duration::from_millis(2));
        assert!(uptime() - before >= 2_000_000);
    }
}

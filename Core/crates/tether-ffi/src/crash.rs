//! Crash report summaries, for the app's crash viewer.

use tether_core::crash::{self, StackFrame};

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiStackFrame {
    pub index: u32,
    pub image: String,
    pub symbol: Option<String>,
    pub offset: Option<u64>,
    pub file: Option<String>,
    pub line: Option<u64>,
    /// `0  NotesDemo  NoteStore.load(id:) + 212 (NoteStore.swift:42)`
    pub text: String,
}

impl From<StackFrame> for FfiStackFrame {
    fn from(f: StackFrame) -> Self {
        let text = f.text();
        Self {
            index: u32::try_from(f.index).unwrap_or(u32::MAX),
            image: f.image,
            symbol: f.symbol,
            offset: f.offset,
            file: f.file,
            line: f.line,
            text,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCrashSummary {
    pub process: Option<String>,
    pub bundle_id: Option<String>,
    pub app_version: Option<String>,
    pub os_version: Option<String>,
    pub timestamp: Option<String>,
    pub exception_type: Option<String>,
    pub signal: Option<String>,
    pub exception_codes: Option<String>,
    pub termination_reason: Option<String>,
    pub messages: Vec<String>,
    pub crashed_thread: Option<u32>,
    pub crashed_thread_name: Option<String>,
    pub frames: Vec<FfiStackFrame>,
    pub exception_backtrace: Vec<FfiStackFrame>,
    /// The whole summary as text, the way `read_crash_report` shows it to agents.
    pub text: String,
}

/// Summarises an `.ips` or `.crash` report. `None` when the data is neither.
#[uniffi::export]
pub fn summarize_crash_report(data: Vec<u8>) -> Option<FfiCrashSummary> {
    let summary = crash::summarize(&data)?;
    let text = summary.text();
    Some(FfiCrashSummary {
        process: summary.process,
        bundle_id: summary.bundle_id,
        app_version: summary.app_version,
        os_version: summary.os_version,
        timestamp: summary.timestamp,
        exception_type: summary.exception_type,
        signal: summary.signal,
        exception_codes: summary.exception_codes,
        termination_reason: summary.termination_reason,
        messages: summary.messages,
        crashed_thread: summary
            .crashed_thread
            .map(|t| u32::try_from(t).unwrap_or(u32::MAX)),
        crashed_thread_name: summary.crashed_thread_name,
        frames: summary.frames.into_iter().map(Into::into).collect(),
        exception_backtrace: summary
            .exception_backtrace
            .into_iter()
            .map(Into::into)
            .collect(),
        text,
    })
}

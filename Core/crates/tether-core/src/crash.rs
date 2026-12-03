//! Summaries of crash reports: what crashed, why, and where.
//!
//! Two formats: `.ips` (a one-line JSON header, then a JSON body; what iOS 15 and later write)
//! and the older plain-text `.crash`.

use serde_json::Value;

/// How many frames of the crashed thread a summary keeps.
pub const MAX_FRAMES: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StackFrame {
    pub index: usize,
    /// Binary the frame is in, e.g. "UIKitCore".
    pub image: String,
    pub symbol: Option<String>,
    /// Bytes past the symbol's start.
    pub offset: Option<u64>,
    pub file: Option<String>,
    pub line: Option<u64>,
}

impl StackFrame {
    /// `0  NotesDemo  NoteStore.load(id:) + 212 (NoteStore.swift:42)`
    pub fn text(&self) -> String {
        let mut text = format!("{:<3}{}", self.index, self.image);
        match &self.symbol {
            Some(symbol) => {
                text.push_str("  ");
                text.push_str(symbol);
                if let Some(offset) = self.offset {
                    text.push_str(&format!(" + {offset}"));
                }
            }
            None => text.push_str("  ???"),
        }
        if let Some(file) = &self.file {
            match self.line {
                Some(line) => text.push_str(&format!(" ({file}:{line})")),
                None => text.push_str(&format!(" ({file})")),
            }
        }
        text
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CrashSummary {
    pub process: Option<String>,
    pub bundle_id: Option<String>,
    pub app_version: Option<String>,
    pub os_version: Option<String>,
    pub timestamp: Option<String>,
    /// e.g. "EXC_BREAKPOINT".
    pub exception_type: Option<String>,
    /// e.g. "SIGTRAP".
    pub signal: Option<String>,
    pub exception_codes: Option<String>,
    pub termination_reason: Option<String>,
    /// Messages the runtime left, e.g. a Swift "Fatal error: …".
    pub messages: Vec<String>,
    pub crashed_thread: Option<usize>,
    pub crashed_thread_name: Option<String>,
    /// The crashed thread's stack, innermost first, at most [`MAX_FRAMES`].
    pub frames: Vec<StackFrame>,
    /// Frames of an uncaught exception's backtrace, when the report has one.
    pub exception_backtrace: Vec<StackFrame>,
}

impl CrashSummary {
    /// The summary as text for a person or an agent.
    pub fn text(&self) -> String {
        let mut lines = Vec::new();
        let mut process = self
            .process
            .clone()
            .unwrap_or_else(|| "Unknown process".into());
        if let Some(bundle_id) = &self.bundle_id {
            process.push_str(&format!(" ({bundle_id})"));
        }
        if let Some(version) = &self.app_version {
            process.push_str(&format!(" {version}"));
        }
        lines.push(format!("Process: {process}"));
        if let Some(os) = &self.os_version {
            lines.push(format!("OS: {os}"));
        }
        if let Some(timestamp) = &self.timestamp {
            lines.push(format!("Date: {timestamp}"));
        }
        if self.exception_type.is_some() || self.signal.is_some() {
            let mut exception = self.exception_type.clone().unwrap_or_default();
            if let Some(signal) = &self.signal {
                exception = if exception.is_empty() {
                    signal.clone()
                } else {
                    format!("{exception} ({signal})")
                };
            }
            lines.push(format!("Exception: {exception}"));
        }
        if let Some(codes) = &self.exception_codes {
            lines.push(format!("Exception codes: {codes}"));
        }
        if let Some(reason) = &self.termination_reason {
            lines.push(format!("Termination: {reason}"));
        }
        for message in &self.messages {
            lines.push(format!("Message: {message}"));
        }
        if !self.exception_backtrace.is_empty() {
            lines.push("Last exception backtrace:".into());
            lines.extend(
                self.exception_backtrace
                    .iter()
                    .map(|f| format!("  {}", f.text())),
            );
        }
        if let Some(thread) = self.crashed_thread {
            let name = self
                .crashed_thread_name
                .as_ref()
                .map(|n| format!(" ({n})"))
                .unwrap_or_default();
            lines.push(format!("Crashed thread {thread}{name}:"));
            lines.extend(self.frames.iter().map(|f| format!("  {}", f.text())));
        } else if !self.frames.is_empty() {
            lines.push("Stack:".into());
            lines.extend(self.frames.iter().map(|f| format!("  {}", f.text())));
        }
        lines.join("\n")
    }
}

/// Summarises an `.ips` or `.crash` report. `None` when the data is neither.
pub fn summarize(data: &[u8]) -> Option<CrashSummary> {
    let text = String::from_utf8_lossy(data);
    let trimmed = text.trim_start();
    if trimmed.starts_with('{') {
        summarize_ips(trimmed)
    } else {
        summarize_legacy(&text)
    }
}

fn summarize_ips(text: &str) -> Option<CrashSummary> {
    let (header_line, body_text) = text.split_once('\n').unwrap_or((text, ""));
    let header: Value = serde_json::from_str(header_line.trim()).ok()?;
    let body: Value = serde_json::from_str(body_text.trim()).unwrap_or(Value::Null);
    let s = |value: &Value| value.as_str().map(str::to_owned).filter(|s| !s.is_empty());

    let mut summary = CrashSummary {
        process: s(&body["procName"])
            .or_else(|| s(&header["app_name"]))
            .or_else(|| s(&header["name"])),
        bundle_id: s(&body["bundleInfo"]["CFBundleIdentifier"]).or_else(|| s(&header["bundleID"])),
        app_version: s(&body["bundleInfo"]["CFBundleShortVersionString"])
            .or_else(|| s(&header["app_version"])),
        os_version: s(&header["os_version"]).or_else(|| s(&body["osVersion"]["train"])),
        timestamp: s(&header["timestamp"]).or_else(|| s(&body["captureTime"])),
        exception_type: s(&body["exception"]["type"]),
        signal: s(&body["exception"]["signal"]),
        exception_codes: s(&body["exception"]["codes"]),
        ..CrashSummary::default()
    };

    let termination = &body["termination"];
    summary.termination_reason = s(&termination["indicator"]).or_else(|| {
        let namespace = s(&termination["namespace"])?;
        let code = termination["code"]
            .as_u64()
            .map(|c| format!(" code {c:#x}"))
            .unwrap_or_default();
        Some(format!("{namespace}{code}"))
    });
    if let Some(reasons) = termination["reasons"].as_array() {
        summary.messages.extend(reasons.iter().filter_map(s));
    }
    // Application-specific information, e.g. {"libswiftCore.dylib": ["Fatal error: …"]}.
    if let Some(asi) = body["asi"].as_object() {
        for messages in asi.values() {
            summary
                .messages
                .extend(messages.as_array().into_iter().flatten().filter_map(s));
        }
    }

    let images: Vec<String> = body["usedImages"]
        .as_array()
        .map(|images| {
            images
                .iter()
                .map(|i| s(&i["name"]).unwrap_or_else(|| "???".into()))
                .collect()
        })
        .unwrap_or_default();
    let frames_of = |frames: &Value| -> Vec<StackFrame> {
        frames
            .as_array()
            .into_iter()
            .flatten()
            .take(MAX_FRAMES)
            .enumerate()
            .map(|(index, frame)| StackFrame {
                index,
                image: frame["imageIndex"]
                    .as_u64()
                    .and_then(|i| images.get(i as usize).cloned())
                    .unwrap_or_else(|| "???".into()),
                symbol: s(&frame["symbol"]),
                offset: frame["symbolLocation"].as_u64(),
                file: s(&frame["sourceFile"]),
                line: frame["sourceLine"].as_u64(),
            })
            .collect()
    };

    if let Some(threads) = body["threads"].as_array() {
        let crashed = body["faultingThread"]
            .as_u64()
            .map(|i| i as usize)
            .or_else(|| {
                threads
                    .iter()
                    .position(|t| t["triggered"].as_bool() == Some(true))
            });
        if let Some(index) = crashed
            && let Some(thread) = threads.get(index)
        {
            summary.crashed_thread = Some(index);
            summary.crashed_thread_name = s(&thread["name"]).or_else(|| s(&thread["queue"]));
            summary.frames = frames_of(&thread["frames"]);
        }
    }
    summary.exception_backtrace = frames_of(&body["lastExceptionBacktrace"]);
    Some(summary)
}

fn summarize_legacy(text: &str) -> Option<CrashSummary> {
    let field = |name: &str| -> Option<String> {
        text.lines().find_map(|line| {
            let rest = line.strip_prefix(name)?.strip_prefix(':')?;
            Some(rest.trim().to_owned()).filter(|v| !v.is_empty())
        })
    };
    // Something that is not a crash report has none of these.
    if field("Process").is_none() && field("Exception Type").is_none() {
        return None;
    }
    let mut summary = CrashSummary {
        process: field("Process").map(|p| p.split(" [").next().unwrap_or(&p).trim().to_owned()),
        bundle_id: field("Identifier"),
        app_version: field("Version"),
        os_version: field("OS Version"),
        timestamp: field("Date/Time"),
        exception_codes: field("Exception Codes"),
        termination_reason: field("Termination Reason"),
        ..CrashSummary::default()
    };
    if let Some(exception) = field("Exception Type") {
        // "EXC_BAD_ACCESS (SIGSEGV)"
        match exception.split_once(" (") {
            Some((kind, signal)) => {
                summary.exception_type = Some(kind.trim().to_owned());
                summary.signal = Some(signal.trim_end_matches(')').to_owned());
            }
            None => summary.exception_type = Some(exception),
        }
    }
    if let Some(message) = field("Application Specific Information") {
        summary.messages.push(message);
    }
    summary.crashed_thread = field("Crashed Thread")
        .and_then(|t| t.split_whitespace().next().and_then(|n| n.parse().ok()))
        .or_else(|| {
            text.lines().find_map(|l| {
                l.strip_prefix("Thread ")?
                    .strip_suffix(" Crashed:")?
                    .split_whitespace()
                    .next()?
                    .parse()
                    .ok()
            })
        });
    if let Some(thread) = summary.crashed_thread {
        let header = format!("Thread {thread} Crashed:");
        let header_with_name = format!("Thread {thread} Crashed::");
        let mut lines = text
            .lines()
            .skip_while(|l| !l.starts_with(&header) && !l.starts_with(&header_with_name));
        if let Some(first) = lines.next() {
            let name = first
                .split_once("::")
                .map(|(_, n)| n.trim().to_owned())
                .filter(|n| !n.is_empty());
            summary.crashed_thread_name = name;
            summary.frames = lines
                .take_while(|l| !l.trim().is_empty())
                .filter_map(parse_legacy_frame)
                .take(MAX_FRAMES)
                .collect();
        }
    }
    Some(summary)
}

/// `0   NotesDemo   0x0000000100a3c2f4 NoteStore.load(id:) + 212 (NoteStore.swift:42)`
fn parse_legacy_frame(line: &str) -> Option<StackFrame> {
    let mut parts = line.split_whitespace();
    let index = parts.next()?.parse().ok()?;
    let image = parts.next()?.to_owned();
    let address = parts.next()?;
    if !address.starts_with("0x") {
        return None;
    }
    let rest: Vec<&str> = parts.collect();
    let rest = rest.join(" ");
    let (symbol_part, location) = match rest.rfind(" (") {
        Some(start) if rest.ends_with(')') => {
            (&rest[..start], Some(&rest[start + 2..rest.len() - 1]))
        }
        _ => (rest.as_str(), None),
    };
    let (symbol, offset) = match symbol_part.rsplit_once(" + ") {
        Some((symbol, offset)) => (symbol.to_owned(), offset.trim().parse().ok()),
        None => (symbol_part.to_owned(), None),
    };
    let (file, line_number) = match location.and_then(|l| l.rsplit_once(':')) {
        Some((file, number)) if number.parse::<u64>().is_ok() => {
            (Some(file.to_owned()), number.parse().ok())
        }
        _ => (location.map(str::to_owned), None),
    };
    Some(StackFrame {
        index,
        image,
        symbol: Some(symbol).filter(|s| !s.is_empty() && !s.starts_with("0x")),
        offset,
        file,
        line: line_number,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sample `.ips` report `TetherCoreTesting.FakeSession` returns.
    pub const SAMPLE_IPS: &str = concat!(
        r#"{"app_name":"NotesDemo","timestamp":"2026-12-03 10:15:00.00 +0800","app_version":"1.2","bundleID":"com.example.Notes","bug_type":"309","os_version":"iPhone OS 26.3 (23D127)","name":"NotesDemo"}"#,
        "\n",
        r#"{"procName":"NotesDemo","bundleInfo":{"CFBundleIdentifier":"com.example.Notes","CFBundleShortVersionString":"1.2"},"exception":{"type":"EXC_BREAKPOINT","signal":"SIGTRAP","codes":"0x0000000000000001, 0x0000000100a3c2f4"},"termination":{"indicator":"Trace/BPT trap: 5"},"faultingThread":0,"threads":[{"triggered":true,"queue":"com.apple.main-thread","frames":[{"imageIndex":0,"symbol":"NoteStore.load(id:)","symbolLocation":212,"sourceFile":"NoteStore.swift","sourceLine":42},{"imageIndex":0,"symbol":"NoteListView.body.getter","symbolLocation":96,"sourceFile":"NoteListView.swift","sourceLine":17},{"imageIndex":1,"symbol":"UIApplicationMain","symbolLocation":148}]}],"usedImages":[{"name":"NotesDemo","arch":"arm64"},{"name":"UIKitCore","arch":"arm64"}]}"#
    );

    #[test]
    fn summarizes_ips() {
        let summary = summarize(SAMPLE_IPS.as_bytes()).unwrap();
        assert_eq!(summary.process.as_deref(), Some("NotesDemo"));
        assert_eq!(summary.exception_type.as_deref(), Some("EXC_BREAKPOINT"));
        assert_eq!(summary.crashed_thread, Some(0));
        assert_eq!(summary.frames.len(), 3);
        assert_eq!(
            summary.text(),
            "Process: NotesDemo (com.example.Notes) 1.2\n\
             OS: iPhone OS 26.3 (23D127)\n\
             Date: 2026-12-03 10:15:00.00 +0800\n\
             Exception: EXC_BREAKPOINT (SIGTRAP)\n\
             Exception codes: 0x0000000000000001, 0x0000000100a3c2f4\n\
             Termination: Trace/BPT trap: 5\n\
             Crashed thread 0 (com.apple.main-thread):\n  \
             0  NotesDemo  NoteStore.load(id:) + 212 (NoteStore.swift:42)\n  \
             1  NotesDemo  NoteListView.body.getter + 96 (NoteListView.swift:17)\n  \
             2  UIKitCore  UIApplicationMain + 148"
        );
    }

    #[test]
    fn summarizes_swift_fatal_errors_and_exception_backtraces() {
        let report = concat!(
            r#"{"bug_type":"309","name":"Demo"}"#,
            "\n",
            r#"{"procName":"Demo","asi":{"libswiftCore.dylib":["Demo/Model.swift:9: Fatal error: Index out of range"]},"lastExceptionBacktrace":[{"imageIndex":0,"symbol":"__exceptionPreprocess"}],"threads":[{"triggered":true,"name":"Worker","frames":[]}],"usedImages":[{"name":"CoreFoundation"}]}"#
        );
        let summary = summarize(report.as_bytes()).unwrap();
        assert_eq!(
            summary.messages,
            vec!["Demo/Model.swift:9: Fatal error: Index out of range"]
        );
        assert_eq!(summary.crashed_thread, Some(0), "found through triggered");
        assert_eq!(summary.crashed_thread_name.as_deref(), Some("Worker"));
        assert_eq!(summary.exception_backtrace[0].image, "CoreFoundation");
        assert!(
            summary
                .text()
                .contains("Message: Demo/Model.swift:9: Fatal error: Index out of range")
        );
    }

    #[test]
    fn summarizes_legacy_crash_text() {
        let report = "\
Incident Identifier: 0E2C\n\
Process:               NotesDemo [4242]\n\
Identifier:            com.example.Notes\n\
Version:               1.2 (12)\n\
Date/Time:             2026-12-03 10:15:00.000 +0800\n\
OS Version:            iPhone OS 17.5 (21F79)\n\
\n\
Exception Type:  EXC_BAD_ACCESS (SIGSEGV)\n\
Exception Codes: KERN_INVALID_ADDRESS at 0x0000000000000010\n\
Termination Reason: SIGNAL 11 Segmentation fault: 11\n\
Crashed Thread:  0\n\
\n\
Thread 0 name:  Dispatch queue: com.apple.main-thread\n\
Thread 0 Crashed:\n\
0   NotesDemo                     0x0000000100a3c2f4 NoteStore.load(id:) + 212 (NoteStore.swift:42)\n\
1   UIKitCore                     0x00000001a1b2c3d4 UIApplicationMain + 148\n\
2   dyld                          0x00000001a0000000 0x1a0000000 + 4096\n\
\n\
Thread 1:\n\
0   libsystem_kernel.dylib        0x00000001 mach_msg + 8\n";
        let summary = summarize(report.as_bytes()).unwrap();
        assert_eq!(summary.process.as_deref(), Some("NotesDemo"));
        assert_eq!(summary.exception_type.as_deref(), Some("EXC_BAD_ACCESS"));
        assert_eq!(summary.signal.as_deref(), Some("SIGSEGV"));
        assert_eq!(summary.crashed_thread, Some(0));
        assert_eq!(summary.frames.len(), 3);
        assert_eq!(
            summary.frames[0].text(),
            "0  NotesDemo  NoteStore.load(id:) + 212 (NoteStore.swift:42)"
        );
        assert_eq!(summary.frames[2].text(), "2  dyld  ???");
    }

    #[test]
    fn rejects_other_data() {
        assert!(summarize(b"hello").is_none());
        assert!(summarize(b"{not json").is_none());
        // A header with an unreadable body still gives what the header knows.
        let summary = summarize(b"{\"name\":\"X\",\"os_version\":\"iOS\"}\ngarbage").unwrap();
        assert_eq!(summary.text(), "Process: X\nOS: iOS");
    }
}

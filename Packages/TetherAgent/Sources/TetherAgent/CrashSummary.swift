import Foundation
internal import TetherCoreFFI

/// What crashed, why, and where: the summary `read_crash_report` gives agents, for the app's
/// crash viewer. Reads `.ips` reports (iOS 15 and later) and plain-text `.crash` reports.
public struct CrashSummary: Hashable, Sendable {
    public struct Frame: Hashable, Sendable {
        public var index: Int
        /// The binary, e.g. "UIKitCore".
        public var image: String
        public var symbol: String?
        /// Bytes past the symbol's start.
        public var offset: UInt64?
        public var file: String?
        public var line: Int?
        /// `0  NotesDemo  NoteStore.load(id:) + 212 (NoteStore.swift:42)`
        public var text: String
    }

    public var process: String?
    public var bundleID: String?
    public var appVersion: String?
    public var osVersion: String?
    public var timestamp: String?
    /// e.g. "EXC_BREAKPOINT".
    public var exceptionType: String?
    /// e.g. "SIGTRAP".
    public var signal: String?
    public var exceptionCodes: String?
    public var terminationReason: String?
    /// What the runtime left, e.g. a Swift "Fatal error: …".
    public var messages: [String]
    public var crashedThread: Int?
    public var crashedThreadName: String?
    /// The crashed thread's stack, innermost first, at most 20 frames.
    public var frames: [Frame]
    /// An uncaught exception's backtrace, when the report has one.
    public var exceptionBacktrace: [Frame]
    /// The whole summary as text.
    public var text: String

    /// Summarises a report. Nil when the data is neither an `.ips` nor a `.crash` report.
    public static func summarize(_ report: Data) -> CrashSummary? {
        summarizeCrashReport(data: report).map(CrashSummary.init)
    }

    /// Summarises a report. Nil when the data is neither an `.ips` nor a `.crash` report.
    public init?(report: Data) {
        guard let summary = Self.summarize(report) else { return nil }
        self = summary
    }

    private init(_ summary: FfiCrashSummary) {
        process = summary.process
        bundleID = summary.bundleId
        appVersion = summary.appVersion
        osVersion = summary.osVersion
        timestamp = summary.timestamp
        exceptionType = summary.exceptionType
        signal = summary.signal
        exceptionCodes = summary.exceptionCodes
        terminationReason = summary.terminationReason
        messages = summary.messages
        crashedThread = summary.crashedThread.map(Int.init)
        crashedThreadName = summary.crashedThreadName
        frames = summary.frames.map(Frame.init)
        exceptionBacktrace = summary.exceptionBacktrace.map(Frame.init)
        text = summary.text
    }
}

extension CrashSummary.Frame {
    fileprivate init(_ frame: FfiStackFrame) {
        self.init(
            index: Int(frame.index), image: frame.image, symbol: frame.symbol, offset: frame.offset, file: frame.file,
            line: frame.line.map { Int(clamping: $0) }, text: frame.text
        )
    }
}

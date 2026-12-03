import Foundation
import OSLog

/// Reads this process's own unified log, for when `log show` cannot run.
public protocol LogStoreReader: Sendable {
    /// Newest-last lines of JSON, one per log entry from `subsystemPrefix…` or one of `processNames`, since `since`.
    func lines(since: Date, subsystemPrefix: String, processNames: [String]) async throws -> [String]
}

/// `OSLogStore(scope: .currentProcessIdentifier)`: only what this process logged.
public struct OSLogStoreReader: LogStoreReader {
    public init() {}

    public func lines(since: Date, subsystemPrefix: String, processNames: [String]) async throws -> [String] {
        try await withCheckedThrowingContinuation { continuation in
            DispatchQueue.global(qos: .utility).async {
                continuation.resume(with: Result { try Self.read(since: since, subsystemPrefix: subsystemPrefix, processNames: processNames) })
            }
        }
    }

    private static func read(since: Date, subsystemPrefix: String, processNames: [String]) throws -> [String] {
        let store = try OSLogStore(scope: .currentProcessIdentifier)
        let predicate = NSPredicate(format: "subsystem BEGINSWITH %@ OR process IN %@", subsystemPrefix, processNames)
        let entries = try store.getEntries(at: store.position(date: since), matching: predicate)
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        var lines: [String] = []
        for entry in entries {
            guard let entry = entry as? OSLogEntryLog else { continue }
            let object: [String: String] = [
                "timestamp": formatter.string(from: entry.date),
                "process": entry.process,
                "subsystem": entry.subsystem,
                "category": entry.category,
                "level": Self.level(entry.level),
                "eventMessage": entry.composedMessage,
            ]
            if let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys, .withoutEscapingSlashes]),
                let line = String(data: data, encoding: .utf8)
            {
                lines.append(line)
            }
        }
        return lines
    }

    private static func level(_ level: OSLogEntryLog.Level) -> String {
        switch level {
        case .debug: "Debug"
        case .info: "Info"
        case .notice: "Default"
        case .error: "Error"
        case .fault: "Fault"
        default: "Undefined"
        }
    }
}

/// Tether's log lines: `log show --style ndjson --last <hours>h` for subsystems starting with
/// `dev.tether` and Tether's process names, capped (newest kept). When `log show` fails, this
/// process's own log through `OSLogStore`; the notes say which was used.
public struct LogsSource: DiagnosticSource {
    public let id = "logs"
    public let title = "Logs"
    public let summary = "Tether's log lines from the last hours, newest kept, as one JSON object per line. logs.txt says which method collected them and what was cut."
    public let primaryFile = "logs.txt"

    public init() {}

    public func collect(_ context: SourceContext) async throws -> SourceOutput {
        let configuration = context.configuration
        var info = Lines()
        guard configuration.includeLogs else {
            info.add("Logs were not collected (turned off for this export).")
            return SourceOutput(
                files: [info.file(primaryFile, about: "Why there are no logs.")], notes: ["Logs were not collected: turned off for this export."],
                metadata: ["logSource": "none"], skipped: true)
        }

        let hours = max(1, configuration.logHours)
        let predicate = Self.predicate(subsystemPrefix: configuration.subsystemPrefix, processNames: configuration.processNames)
        let limit = configuration.logByteLimit
        info.heading("How these logs were collected")
        info.field("Window", "last \(hours) h")
        info.field("Filter", predicate)

        let command = Command(
            Tools.log, ["show", "--style", "ndjson", "--info", "--last", "\(hours)h", "--predicate", predicate],
            timeout: context.timeout, outputLimit: limit)
        let result = await configuration.runner.run(command)
        var logLines: [String] = []
        var source: String
        var notes: [String] = []
        var problems: [String] = []
        if let reason = SourceContext.failure(of: result, timeout: command.timeout) {
            problems.append("log show: \(reason)")
            info.add("[failed] log show: \(reason)")
            do {
                logLines = try await configuration.logStore.lines(
                    since: context.now.addingTimeInterval(-Double(hours) * 3600),
                    subsystemPrefix: configuration.subsystemPrefix, processNames: configuration.processNames)
                source = "OSLogStore (this process only)"
                info.add("Used OSLogStore(scope: .currentProcessIdentifier) instead: only what the process that made this export logged.")
                notes.append("Logs come from OSLogStore, which can read only this process's own log, because log show failed (\(reason)).")
            } catch {
                source = "none"
                problems.append("OSLogStore: \(error.localizedDescription)")
                info.add("[failed] OSLogStore: \(error.localizedDescription)")
                notes.append("No logs: log show failed (\(reason)) and so did OSLogStore.")
            }
        } else {
            source = "log show"
            logLines = result.standardOutput.split(whereSeparator: \.isNewline).map(String.init)
            if result.truncated, !logLines.isEmpty { logLines.removeFirst() }  // the first line may be cut in half
            notes.append("Logs come from log show.")
            if result.truncated { notes.append("Older lines were dropped to keep the newest \(formatBytes(Int64(limit))).") }
        }

        // The newest lines that fit.
        var kept: [String] = []
        var size = 0
        for line in logLines.reversed() {
            let bytes = line.utf8.count + 1
            if size + bytes > limit { break }
            kept.append(line)
            size += bytes
        }
        kept.reverse()
        let dropped = logLines.count - kept.count
        if dropped > 0 && !notes.contains(where: { $0.hasPrefix("Older lines") }) {
            notes.append("Older lines were dropped to keep the newest \(formatBytes(Int64(limit))).")
        }
        info.field("Method", source)
        info.field("Lines kept", "\(kept.count)")
        if dropped > 0 || result.truncated { info.field("Older lines dropped", "yes, to keep the newest \(formatBytes(Int64(limit)))") }
        if kept.isEmpty { info.add("No log lines matched.") }

        var files = [SourceFile(name: primaryFile, text: info.text, about: "How the logs were collected: method, window, filter and what was cut.")]
        if !kept.isEmpty {
            files.append(
                SourceFile(
                    name: "logs.ndjson", text: kept.joined(separator: "\n") + "\n",
                    about: "Tether's log lines, oldest first, one JSON object per line."))
        }
        return SourceOutput(files: files, problems: problems, notes: notes, metadata: ["logSource": source])
    }

    /// `subsystem BEGINSWITH "dev.tether" OR process == "Tether" OR …`
    static func predicate(subsystemPrefix: String, processNames: [String]) -> String {
        func quoted(_ text: String) -> String {
            "\"" + text.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"") + "\""
        }
        let clauses = ["subsystem BEGINSWITH \(quoted(subsystemPrefix))"] + processNames.map { "process == \(quoted($0))" }
        return clauses.joined(separator: " OR ")
    }
}

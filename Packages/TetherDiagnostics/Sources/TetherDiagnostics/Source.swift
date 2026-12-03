import Foundation

/// One text file a source produces.
public struct SourceFile: Sendable, Hashable {
    /// Path inside the diagnostics folder (`system.txt`, `crash-reports/…`).
    public var name: String
    public var text: String
    /// What the file is, for the README.
    public var about: String

    public init(name: String, text: String, about: String) {
        self.name = name
        self.text = text
        self.about = about
    }
}

/// What a source collected, before scrubbing.
public struct SourceOutput: Sendable {
    public var files: [SourceFile]
    /// What failed, one line each, in the words the README uses. Each is also a line in the file.
    public var problems: [String]
    /// Facts for the README (which log source was used).
    public var notes: [String]
    /// Facts for `summary.json`.
    public var metadata: [String: String]
    /// Strings found while collecting that the scrubber must remove too (real device names).
    public var redactions: [String]
    /// True when the source did not run on purpose (`--no-logs`).
    public var skipped: Bool

    public init(
        files: [SourceFile], problems: [String] = [], notes: [String] = [], metadata: [String: String] = [:],
        redactions: [String] = [], skipped: Bool = false
    ) {
        self.files = files
        self.problems = problems
        self.notes = notes
        self.metadata = metadata
        self.redactions = redactions
        self.skipped = skipped
    }
}

/// Collects one section. It never throws out of the export: a throw or a time-out becomes a line
/// in the section.
public protocol DiagnosticSource: Sendable {
    var id: String { get }
    var title: String { get }
    /// What the section holds, for the README.
    var summary: String { get }
    /// The file that carries the failure line when the source fails outright.
    var primaryFile: String { get }
    func collect(_ context: SourceContext) async throws -> SourceOutput
}

/// What a source can use: the configuration and a way to run commands.
public struct SourceContext: Sendable {
    public let configuration: DiagnosticsConfiguration
    public let timeout: Duration

    public init(configuration: DiagnosticsConfiguration, timeout: Duration) {
        self.configuration = configuration
        self.timeout = timeout
    }

    public var identity: HostIdentity { configuration.identity }
    public var home: String { identity.homePath }
    public var environment: [String: String] { configuration.environment }
    public var now: Date { configuration.now() }

    /// A path from the configuration, with a leading `~` meaning the person's home folder.
    public func resolve(_ path: String) -> String {
        if path == "~" { return home }
        if path.hasPrefix("~/") { return home + "/" + path.dropFirst(2) }
        return path
    }

    /// Runs a command and returns its standard output, or records why it failed in `lines`.
    func text(
        _ executable: String, _ arguments: [String], into lines: inout Lines, timeout: Duration? = nil,
        outputLimit: Int? = nil
    ) async -> String? {
        let command = Command(executable, arguments, timeout: timeout ?? self.timeout, outputLimit: outputLimit)
        let result = await configuration.runner.run(command)
        if let reason = Self.failure(of: result, timeout: command.timeout) {
            lines.failure(command.display, reason)
            return nil
        }
        return result.standardOutput
    }

    /// Why a command did not succeed, or nil.
    static func failure(of result: CommandResult, timeout: Duration) -> String? {
        if let error = result.launchError { return "could not start (\(error))" }
        if result.timedOut { return "timed out after \(formatSeconds(timeout))" }
        if let status = result.exitStatus, status != 0 {
            let detail = result.standardError.split(whereSeparator: \.isNewline).first.map { String($0).trimmingCharacters(in: .whitespaces) }
            return "exited with status \(status)" + (detail.flatMap { $0.isEmpty ? nil : ": \($0)" } ?? "")
        }
        return nil
    }
}

/// Builds a section's text, and keeps what failed.
struct Lines {
    private(set) var lines: [String] = []
    private(set) var problems: [String] = []

    var text: String { lines.joined(separator: "\n") + "\n" }

    mutating func add(_ line: String = "") { lines.append(line) }

    mutating func heading(_ title: String) {
        if !lines.isEmpty { lines.append("") }
        lines.append("== \(title) ==")
    }

    mutating func field(_ name: String, _ value: String) { lines.append("\(name): \(value)") }

    /// A line in the section, and a problem for the README.
    mutating func failure(_ what: String, _ reason: String) {
        lines.append("[failed] \(what): \(reason)")
        problems.append("\(what): \(reason)")
    }

    func file(_ name: String, about: String) -> SourceFile { SourceFile(name: name, text: text, about: about) }
}

// MARK: Formatting

func formatSeconds(_ duration: Duration) -> String {
    let seconds = duration.seconds
    return seconds == seconds.rounded() ? "\(Int(seconds)) s" : String(format: "%.1f s", seconds)
}

func formatBytes(_ bytes: Int64) -> String {
    let units = ["bytes", "KB", "MB", "GB", "TB"]
    var value = Double(bytes)
    var index = 0
    while value >= 1024, index < units.count - 1 {
        value /= 1024
        index += 1
    }
    return index == 0 ? "\(bytes) bytes" : String(format: "%.1f %@", value, units[index])
}

/// `2026-12-04T10:15:30Z`.
func formatDate(_ date: Date) -> String {
    ISO8601DateFormatter().string(from: date)
}

func formatDuration(_ interval: TimeInterval) -> String {
    let total = max(0, Int(interval))
    let days = total / 86400
    let hours = total % 86400 / 3600
    let minutes = total % 3600 / 60
    if days > 0 { return "\(days) d \(hours) h \(minutes) min" }
    if hours > 0 { return "\(hours) h \(minutes) min" }
    return "\(minutes) min"
}

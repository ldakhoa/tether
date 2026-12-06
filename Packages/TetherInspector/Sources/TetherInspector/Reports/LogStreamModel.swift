import Foundation
import Observation
import TetherCore

/// One line in the log view. `id` grows with every line received, so it stays unique after the
/// buffer drops old lines.
public struct LogLine: Identifiable, Hashable, Sendable {
    public let id: Int
    public let entry: LogEntry

    /// "10:15:02.120 NotesDemo[4242] <Error> Sync failed", for copying.
    public var formatted: String {
        var text = entry.date.formatted(Self.timeFormat) + " " + entry.process
        if let pid = entry.processID { text += "[\(pid)]" }
        text += " <\(entry.level.title)>"
        if let subsystem = entry.subsystem {
            text += " [\(subsystem)\(entry.category.map { ":\($0)" } ?? "")]"
        }
        return text + " " + entry.message
    }

    static let timeFormat = Date.FormatStyle(date: .omitted, time: .standard)
        .hour(.twoDigits(amPM: .omitted)).minute(.twoDigits).second(.twoDigits)
        .secondFraction(.fractional(3))
}

extension LogLevel {
    public var title: String {
        switch self {
        case .debug: "Debug"
        case .info: "Info"
        case .notice: "Notice"
        case .error: "Error"
        case .fault: "Fault"
        }
    }

    /// Platform-idiomatic log severity name (Android logcat uses Warn and Fatal).
    public func title(for platform: DevicePlatform) -> String {
        guard platform == .android else { return title }
        return switch self {
        case .debug: "Debug"
        case .info: "Info"
        case .notice: "Warn"
        case .error: "Error"
        case .fault: "Fatal"
        }
    }
}

/// A live, bounded view of a device's system log.
@Observable @MainActor
public final class LogStreamModel {
    public let session: any DeviceSession
    /// The most lines kept. Older lines are dropped first.
    public let maxLines: Int
    /// How far back `run()` loads lines before going live.
    public let recentInterval: Duration
    public let recentLimit: Int

    public private(set) var lines: [LogLine] = []
    /// Process name the lines must come from; empty for all.
    public var process = ""
    /// Text the message must contain; empty for all.
    public var text = ""
    public var minimumLevel: LogLevel = .info
    public private(set) var isPaused = false
    /// Lines received while paused, shown on resume.
    public private(set) var pendingCount = 0
    /// Whether the view keeps the newest line in sight. The view turns it off when the person
    /// scrolls up, and on again when they scroll back to the bottom.
    public var followsNewLines = true
    /// True while the live stream is connected.
    public private(set) var isLive = false
    public var errorMessage: String?

    private var pending: [LogEntry] = []
    private var nextID = 0

    public init(
        session: any DeviceSession,
        maxLines: Int = 5_000,
        recentInterval: Duration = .seconds(300),
        recentLimit: Int = 500
    ) {
        self.session = session
        self.maxLines = max(1, maxLines)
        self.recentInterval = recentInterval
        self.recentLimit = recentLimit
    }

    public var isAndroid: Bool { session.device.platform == .android }
    public var isSupported: Bool { session.capabilities.contains(.logs) }

    /// What the controls ask for, as the device's filter.
    public var filter: LogFilter {
        let process = process.trimmingCharacters(in: .whitespacesAndNewlines)
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return LogFilter(
            process: process.isEmpty ? nil : process,
            messageContains: text.isEmpty ? nil : text,
            minimumLevel: minimumLevel
        )
    }

    /// Clears the view, loads recent lines matching `filter`, then follows the live log until the
    /// task is cancelled or the stream ends. Run it again when the filter changes.
    public func run() async {
        guard isSupported else { return }
        let filter = filter
        lines = []
        pending = []
        pendingCount = 0
        errorMessage = nil
        // Subscribe before reading the recent lines so nothing falls in between.
        let stream = session.logStream(matching: filter)
        do {
            let recent = try await session.recentLogs(matching: filter, last: recentInterval, limit: recentLimit)
            try Task.checkCancellation()
            append(recent)
        } catch is CancellationError {
            return
        } catch {
            errorMessage = describe(error)
        }
        isLive = true
        defer { isLive = false }
        do {
            for try await entry in stream {
                receive(entry)
            }
        } catch is CancellationError {
        } catch {
            if !Task.isCancelled { errorMessage = describe(error) }
        }
    }

    /// Adds a line as if the device had sent it.
    public func receive(_ entry: LogEntry) {
        if isPaused {
            pending.append(entry)
            if pending.count > maxLines { pending.removeFirst(pending.count - maxLines) }
            pendingCount = pending.count
        } else {
            append([entry])
        }
    }

    public func pause() {
        isPaused = true
    }

    public func resume() {
        isPaused = false
        let waiting = pending
        pending = []
        pendingCount = 0
        append(waiting)
    }

    public func clear() {
        lines = []
        pending = []
        pendingCount = 0
    }

    /// The lines with these ids as text, one per line, oldest first.
    public func text(of ids: Set<LogLine.ID>) -> String {
        lines.filter { ids.contains($0.id) }.map(\.formatted).joined(separator: "\n")
    }

    private func append(_ entries: [LogEntry]) {
        guard !entries.isEmpty else { return }
        let new = entries.suffix(maxLines).map { entry -> LogLine in
            defer { nextID += 1 }
            return LogLine(id: nextID, entry: entry)
        }
        let overflow = lines.count + new.count - maxLines
        if overflow >= lines.count {
            lines = new
        } else {
            if overflow > 0 { lines.removeFirst(overflow) }
            lines.append(contentsOf: new)
        }
    }
}

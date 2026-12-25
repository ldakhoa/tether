import Foundation
import Synchronization
import TetherCore

// Crash reports and the system log of one simulator.
//
// Simulator processes are Mac processes, so ReportCrash writes their reports to the Mac's
// ~/Library/Logs/DiagnosticReports like any other. Every process of a simulator runs in the
// coalition "com.apple.CoreSimulator.SimDevice.<UDID>", and the report records that name (and,
// for apps, a path under CoreSimulator/Devices/<UDID>), which is how a report is tied to one
// simulator. The log comes from the guest's own `log` tool through `simctl spawn`.

// MARK: - Crash reports

enum SimulatorCrashReports {
    /// ~/Library/Logs/DiagnosticReports of the user running Tether.
    static var defaultDirectory: URL {
        FileManager.default.homeDirectoryForCurrentUser.appending(path: "Library/Logs/DiagnosticReports", directoryHint: .isDirectory)
    }

    /// How far into a report the device markers are looked for. Both sit in the first few
    /// kilobytes: the header line and the start of the body.
    static let scanLength = 64 * 1024

    /// Reports in `directory` that came from the simulator `udid`, newest first.
    static func reports(for udid: String, in directory: URL = defaultDirectory) -> [DiagnosticReport] {
        guard let names = try? FileManager.default.contentsOfDirectory(atPath: directory.path) else { return [] }
        return names.filter { $0.hasSuffix(".ips") }.compactMap { name -> DiagnosticReport? in
            let url = directory.appending(path: name)
            guard let handle = try? FileHandle(forReadingFrom: url) else { return nil }
            defer { try? handle.close() }
            guard let prefix = try? handle.read(upToCount: scanLength), mentions(udid, in: prefix) else { return nil }
            let modified = (try? url.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? Date.distantPast
            return report(name: name, url: url, prefix: prefix, udid: udid, modified: modified)
        }.sorted { $0.date > $1.date }
    }

    /// Whether the bytes hold `udid` at all. Both markers `belongs` looks for contain it, so a
    /// report without it is someone else's and is not worth decoding.
    static func mentions(_ udid: String, in data: Data) -> Bool {
        var udid = udid
        return udid.withUTF8 { needle in
            data.withUnsafeBytes { memmem($0.baseAddress, $0.count, needle.baseAddress, needle.count) != nil }
        }
    }

    /// The report described by the start of a `.ips` file, when it belongs to `udid`.
    static func report(name: String, url: URL, prefix: Data, udid: String, modified: Date) -> DiagnosticReport? {
        let text = String(decoding: prefix, as: UTF8.self)
        guard belongs(text, to: udid) else { return nil }
        let headerLine = text.prefix { $0 != "\n" }
        let header = (try? JSONSerialization.jsonObject(with: Data(headerLine.utf8))) as? [String: Any] ?? [:]
        let processName = (header["app_name"] as? String) ?? (header["name"] as? String) ?? processName(fromFileName: name)
        let bundleID = (header["bundleID"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        let date = (header["timestamp"] as? String).flatMap(parseTimestamp)
        var report = DiagnosticReport(
            id: url.path, kind: kind(bugType: header["bug_type"] as? String, fileName: name), name: name,
            processName: processName, bundleID: bundleID, date: date ?? modified, localURL: url)
        if date == nil { report.dateIsEstimated = true }
        return report
    }

    static func belongs(_ text: String, to udid: String) -> Bool {
        text.contains("com.apple.CoreSimulator.SimDevice.\(udid)") || text.contains("CoreSimulator/Devices/\(udid)/")
    }

    /// ips bug types: 309 (and the older 109) are crashes; 288 and 409 are stackshots of a
    /// process that stopped responding.
    static func kind(bugType: String?, fileName: String) -> DiagnosticReport.Kind {
        switch bugType {
        case "309", "109": return .crash
        case "288", "409": return .hang
        default:
            let lower = fileName.lowercased()
            if lower.contains(".hang") || lower.contains(".spin") { return .hang }
            return .diagnostic
        }
    }

    /// "TetherFixture-2026-12-03-215849.ips" → "TetherFixture".
    static func processName(fromFileName name: String) -> String {
        let base = (name as NSString).deletingPathExtension
        let parts = base.split(separator: "-")
        guard parts.count > 4 else { return base }
        return parts.dropLast(4).joined(separator: "-")
    }

    /// "2026-12-03 21:58:49.00 +0800".
    static func parseTimestamp(_ text: String) -> Date? {
        for format in ["yyyy-MM-dd HH:mm:ss.SS Z", "yyyy-MM-dd HH:mm:ss Z"] {
            let formatter = DateFormatter()
            formatter.locale = Locale(identifier: "en_US_POSIX")
            formatter.dateFormat = format
            if let date = formatter.date(from: text) { return date }
        }
        return nil
    }
}

// MARK: - Log

enum SimulatorLog {
    /// A `log` predicate for the parts of the filter the tool can apply itself. The level is
    /// applied with `--level` (stream) or `--info`/`--debug` (show), and everything is checked
    /// again on this side with `LogFilter.matches`.
    static func predicate(for filter: LogFilter) -> String? {
        var clauses: [String] = []
        if let process = filter.process, !process.isEmpty { clauses.append("process == \(quoted(process))") }
        if let subsystem = filter.subsystem, !subsystem.isEmpty { clauses.append("subsystem == \(quoted(subsystem))") }
        if let text = filter.messageContains, !text.isEmpty { clauses.append("eventMessage CONTAINS[c] \(quoted(text))") }
        switch filter.minimumLevel {
        case .error: clauses.append("(messageType == error OR messageType == fault)")
        case .fault: clauses.append("messageType == fault")
        default: break
        }
        return clauses.isEmpty ? nil : clauses.joined(separator: " AND ")
    }

    static func quoted(_ value: String) -> String {
        "\"" + value.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"") + "\""
    }

    /// `log stream` arguments for the guest.
    static func streamArguments(for filter: LogFilter) -> [String] {
        let level: String = switch filter.minimumLevel {
        case .debug: "debug"
        case .info: "info"
        default: "default"
        }
        var arguments = ["log", "stream", "--style", "ndjson", "--level", level]
        if let predicate = predicate(for: filter) { arguments += ["--predicate", predicate] }
        return arguments
    }

    /// `log show` arguments for the last `seconds`.
    static func showArguments(for filter: LogFilter, seconds: Int) -> [String] {
        var arguments = ["log", "show", "--style", "ndjson", "--last", "\(max(1, seconds))s"]
        if filter.minimumLevel <= .info { arguments.append("--info") }
        if filter.minimumLevel <= .debug { arguments.append("--debug") }
        if let predicate = predicate(for: filter) { arguments += ["--predicate", predicate] }
        return arguments
    }

    /// The window an unfiltered read tries first. `log show` costs far more for a long window
    /// than for a short one, and a booted simulator usually writes a few hundred lines in far
    /// less than this.
    static let firstReadSeconds = 30

    /// The newest `limit` lines of the last `seconds`, where `read` gives those of a window. An
    /// unfiltered read asks for a short window first: when that already holds `limit` lines, they
    /// are the newest of the long one too. A filtered read may have to reach far back, so it
    /// reads the whole window at once.
    static func newest(
        matching filter: LogFilter, seconds: Int, limit: Int, read: (Int) async throws -> [LogEntry]
    ) async throws -> [LogEntry] {
        let unfiltered = (filter.process ?? "").isEmpty && (filter.subsystem ?? "").isEmpty
            && (filter.messageContains ?? "").isEmpty && filter.minimumLevel <= .notice
        guard unfiltered, seconds > firstReadSeconds else { return try await read(seconds) }
        let start = ContinuousClock.now
        let recent = try await read(firstReadSeconds)
        if recent.count >= limit { return recent }
        try Task.checkCancellation()
        // A window ends when its read starts, so this one is longer by the time already spent.
        return try await read(seconds + Int((ContinuousClock.now - start).components.seconds))
    }

    /// One ndjson line, or nil for anything that is not a log message (the "Filtering the log
    /// data…" banner, activities, signposts).
    static func entry(fromLine line: Substring) -> LogEntry? {
        guard line.first == "{",
            let object = try? JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any],
            (object["eventType"] as? String) == "logEvent"
        else { return nil }
        let path = (object["processImagePath"] as? String) ?? ""
        let process = path.isEmpty ? "?" : (path as NSString).lastPathComponent
        let date = (object["timestamp"] as? String).flatMap(parseTimestamp)
        var entry = LogEntry(
            date: date ?? Date(),
            level: level(fromMessageType: object["messageType"] as? String),
            process: process,
            processID: (object["processID"] as? NSNumber).map { $0.int32Value },
            subsystem: (object["subsystem"] as? String).flatMap { $0.isEmpty ? nil : $0 },
            category: (object["category"] as? String).flatMap { $0.isEmpty ? nil : $0 },
            message: (object["eventMessage"] as? String) ?? "")
        if date == nil { entry.dateIsEstimated = true }
        return entry
    }

    static func level(fromMessageType type: String?) -> LogLevel {
        switch type?.lowercased() {
        case "debug": .debug
        case "info": .info
        case "error": .error
        case "fault": .fault
        default: .notice
        }
    }

    /// "2026-12-03 21:57:15.642903+0800".
    static func parseTimestamp(_ text: String) -> Date? {
        if let date = LogTimestamp.date(from: text) { return date }
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd HH:mm:ss.SSSSSSZ"
        return formatter.date(from: text)
    }
}

// MARK: - Long-running children

/// A child process whose standard output is read line by line as it arrives. Used for
/// `log stream` and `log show`; `terminate()` ends it, and the owning session terminates every
/// one still running when it is invalidated.
final class LineProcess: Sendable {
    private let process: Process

    /// Starts the child. `line` runs on a private queue for every complete line, in order;
    /// `exit` runs once with the status after the last line.
    init(
        executable: URL,
        arguments: [String],
        environment: [String: String],
        line: @escaping @Sendable (Substring) -> Void,
        exit: @escaping @Sendable (Int32, String) -> Void
    ) throws {
        let process = Process()
        process.executableURL = executable
        process.arguments = arguments
        process.environment = ProcessInfo.processInfo.environment.merging(environment) { _, new in new }
        process.standardInput = FileHandle.nullDevice
        let output = Pipe()
        let errors = Pipe()
        process.standardOutput = output
        process.standardError = errors
        self.process = process

        let queue = DispatchQueue(label: "dev.tether.simulator.lines")
        let buffer = Locked(Data())
        let errorText = Locked(Data())
        let drained = DispatchGroup()
        drained.enter()
        output.fileHandleForReading.readabilityHandler = { handle in
            let chunk = handle.availableData
            if chunk.isEmpty {
                handle.readabilityHandler = nil
                // Hand over a last line that had no newline.
                let rest = buffer.withLock { data -> Data in defer { data.removeAll() }; return data }
                queue.async {
                    if !rest.isEmpty { line(Substring(String(decoding: rest, as: UTF8.self))) }
                    drained.leave()
                }
                return
            }
            let lines = buffer.withLock { data -> [Data] in
                data.append(chunk)
                var lines: [Data] = []
                while let newline = data.firstIndex(of: UInt8(ascii: "\n")) {
                    lines.append(data[data.startIndex..<newline])
                    data.removeSubrange(data.startIndex...newline)
                }
                return lines
            }
            guard !lines.isEmpty else { return }
            queue.async {
                for data in lines { line(Substring(String(decoding: data, as: UTF8.self))) }
            }
        }
        errors.fileHandleForReading.readabilityHandler = { handle in
            let chunk = handle.availableData
            if chunk.isEmpty {
                handle.readabilityHandler = nil
            } else {
                errorText.withLock { if $0.count < 16 * 1024 { $0.append(chunk) } }
            }
        }
        let finished = Locked(false)
        process.terminationHandler = { process in
            let status = process.terminationStatus
            drained.notify(queue: queue) {
                let alreadyDone = finished.withLock { done -> Bool in defer { done = true }; return done }
                if !alreadyDone {
                    exit(status, String(decoding: errorText.withLock { $0 }, as: UTF8.self))
                }
            }
        }
        do {
            try process.run()
        } catch {
            output.fileHandleForReading.readabilityHandler = nil
            errors.fileHandleForReading.readabilityHandler = nil
            throw DeviceError.operationFailed("Could not run \(executable.lastPathComponent): \(error.localizedDescription)")
        }
    }

    var isRunning: Bool { process.isRunning }
    var processIdentifier: Int32 { process.processIdentifier }

    /// Asks the child to stop (SIGTERM, which `simctl spawn` passes on to the guest process).
    func terminate() {
        if process.isRunning { process.terminate() }
    }
}

/// A value behind a lock that escaping closures can share.
final class Locked<Value: Sendable>: Sendable {
    private let mutex: Mutex<Value>
    init(_ value: Value) { mutex = Mutex(value) }
    func withLock<Result>(_ body: (inout sending Value) throws -> sending Result) rethrows -> sending Result {
        try mutex.withLock(body)
    }
}

/// The log children a session started, so `invalidate()` can end them.
final class LogChildren: Sendable {
    private let children = Mutex<[ObjectIdentifier: LineProcess]>([:])
    private let closed = Mutex(false)

    /// Registers a child; returns false (and terminates it) when the session is already closed.
    func add(_ child: LineProcess) -> Bool {
        if closed.withLock({ $0 }) {
            child.terminate()
            return false
        }
        children.withLock { $0[ObjectIdentifier(child)] = child }
        return true
    }

    func remove(_ child: LineProcess) {
        children.withLock { _ = $0.removeValue(forKey: ObjectIdentifier(child)) }
    }

    var count: Int { children.withLock { $0.count } }

    func terminateAll() {
        closed.withLock { $0 = true }
        let all = children.withLock { children -> [LineProcess] in defer { children.removeAll() }; return Array(children.values) }
        for child in all { child.terminate() }
    }
}

/// The newest `limit` values, in arrival order.
struct RingBuffer<Element> {
    let limit: Int
    private(set) var elements: [Element] = []
    private var start = 0

    init(limit: Int) { self.limit = max(0, limit) }

    mutating func append(_ element: Element) {
        guard limit > 0 else { return }
        if elements.count < limit {
            elements.append(element)
        } else {
            elements[start] = element
            start = (start + 1) % limit
        }
    }

    var ordered: [Element] { Array(elements[start...] + elements[..<start]) }
}

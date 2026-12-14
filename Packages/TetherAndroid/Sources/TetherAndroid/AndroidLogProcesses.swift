import Foundation
import TetherCore

struct AndroidLogProcesses: Sendable {
    private var names: [Int32: String] = [:]
    private var systemServer: Int32?

    init(listing: String) {
        for line in listing.split(whereSeparator: \.isNewline) {
            let fields = line.split(maxSplits: 2, whereSeparator: \.isWhitespace)
            guard fields.count == 3, let pid = Int32(fields[0]), pid > 0 else { continue }
            let name = fields[2].trimmingCharacters(in: .whitespaces)
            names[pid] = name
            if fields[1] == "1000", name == "system_server" { systemServer = pid }
        }
    }

    func appProcessID(package: String, process: String) throws -> Int32? {
        guard systemServer != nil, process == package || process.hasPrefix(package + ":") else {
            throw DeviceError.operationFailed("Could not check the app process.")
        }
        let matches = names.filter { $0.value == process }
        guard matches.count <= 1 else { throw DeviceError.operationFailed("Could not identify a single app process.") }
        return matches.keys.first
    }

    static func command(filter: LogFilter, live: Bool) -> String {
        let mode = live ? "-T 1" : "-d -t 20000"
        let events = filter.process == nil ? "" : " -b default -b events am_proc_start:I am_proc_died:I"
        return "logcat -v threadtime -v epoch \(mode)\(events) *:\(AndroidParsing.logcatPriority(filter.minimumLevel))"
    }

    mutating func resolve(_ entry: LogEntry, filter: LogFilter, backwards: Bool = false) -> LogEntry? {
        guard let pid = entry.processID else { return nil }
        if filter.process != nil, pid == systemServer, let change = Self.lifecycle(entry) {
            if change.started != backwards {
                names[change.pid] = change.name
            } else if names[change.pid] == change.name {
                names[change.pid] = nil
            }
            return nil
        }
        var resolved = entry
        if let name = names[pid] {
            resolved.process = name
        } else if filter.process != nil {
            return nil
        }
        return filter.matches(resolved) ? resolved : nil
    }

    private static func lifecycle(_ entry: LogEntry) -> (pid: Int32, name: String, started: Bool)? {
        let started = entry.category == "am_proc_start"
        guard started || entry.category == "am_proc_died", entry.message.first == "[", entry.message.last == "]" else { return nil }
        let fields = entry.message.dropFirst().dropLast().split(separator: ",", maxSplits: 4, omittingEmptySubsequences: false)
        guard fields.count >= (started ? 5 : 3), UInt32(fields[0]) != nil, let pid = Int32(fields[1]), pid > 0,
            !started || UInt32(fields[2]) != nil else { return nil }
        let name = fields[started ? 3 : 2]
        guard !name.isEmpty, name.utf8.count <= 255 else { return nil }
        return (pid, String(name), started)
    }
}

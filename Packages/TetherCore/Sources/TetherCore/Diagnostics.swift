import Foundation

public protocol AppProcessReporting: Sendable {
    func appProcessID(bundleID: String, process: String) async throws -> Int32?
}

/// A crash report or other diagnostic file a device produced.
public struct DiagnosticReport: Identifiable, Hashable, Sendable, Codable {
    public enum Kind: String, Sendable, Codable, CaseIterable {
        case crash
        /// The app stopped responding ("spin", "hang").
        case hang
        /// Anything else the system wrote: resource limits, jetsam, analytics.
        case diagnostic
    }

    /// Stable for the life of the report. Backends choose the form (a path, usually).
    public let id: String
    public var kind: Kind
    /// File name as the system wrote it, e.g. "MyApp-2026-12-03-101500.ips".
    public var name: String
    public var processName: String
    public var bundleID: String?
    public var date: Date
    /// True if the backend substituted a display date for an unknown event time.
    public var dateIsEstimated: Bool?
    /// Where the report already is on this Mac, when it is (simulators write to the Mac).
    public var localURL: URL?

    public init(
        id: String,
        kind: Kind,
        name: String,
        processName: String,
        bundleID: String? = nil,
        date: Date,
        localURL: URL? = nil
    ) {
        self.id = id
        self.kind = kind
        self.name = name
        self.processName = processName
        self.bundleID = bundleID
        self.date = date
        self.localURL = localURL
    }
}

public enum LogLevel: Int, Sendable, Codable, CaseIterable, Comparable {
    case debug
    case info
    /// The system's default level ("notice").
    case notice
    case error
    case fault

    public static func < (lhs: LogLevel, rhs: LogLevel) -> Bool { lhs.rawValue < rhs.rawValue }
}

/// One line of a device's system log.
public struct LogEntry: Hashable, Sendable, Codable {
    public var date: Date
    /// True if the backend substituted a display date for an unknown event time.
    public var dateIsEstimated: Bool?
    public var level: LogLevel
    public var process: String
    public var processID: Int32?
    public var subsystem: String?
    public var category: String?
    public var message: String

    public init(
        date: Date,
        level: LogLevel = .notice,
        process: String,
        processID: Int32? = nil,
        subsystem: String? = nil,
        category: String? = nil,
        message: String
    ) {
        self.date = date
        self.level = level
        self.process = process
        self.processID = processID
        self.subsystem = subsystem
        self.category = category
        self.message = message
    }
}

/// Which log lines to deliver. Empty fields match everything.
public struct LogFilter: Hashable, Sendable, Codable {
    /// Process name, exactly as the log shows it.
    public var process: String?
    public var subsystem: String?
    /// Case-insensitive text the message must contain.
    public var messageContains: String?
    public var minimumLevel: LogLevel

    public init(
        process: String? = nil,
        subsystem: String? = nil,
        messageContains: String? = nil,
        minimumLevel: LogLevel = .notice
    ) {
        self.process = process
        self.subsystem = subsystem
        self.messageContains = messageContains
        self.minimumLevel = minimumLevel
    }

    public static let everything = LogFilter(minimumLevel: .debug)

    public func matches(_ entry: LogEntry) -> Bool {
        if entry.level < minimumLevel { return false }
        if let process, entry.process != process { return false }
        if let subsystem, entry.subsystem != subsystem { return false }
        if let messageContains, !messageContains.isEmpty,
            entry.message.range(of: messageContains, options: .caseInsensitive) == nil
        {
            return false
        }
        return true
    }
}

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

/// Reads the timestamp `log show` and `log stream` print, such as
/// "2026-12-03 21:57:15.642903+0800", straight from its digits. A new `DateFormatter` for every
/// line is most of the cost of reading a log.
public enum LogTimestamp {
    /// The same date a `DateFormatter` with the format "yyyy-MM-dd HH:mm:ss.SSSSSSZ" gives, which
    /// keeps milliseconds and drops the rest. Nil for anything that is not exactly this layout
    /// with a real date and time, so that the caller can leave it to a `DateFormatter`, which
    /// decides what else it accepts.
    public static func date(from text: String) -> Date? {
        var text = text
        return text.withUTF8 { bytes -> Date? in
            guard bytes.count == 31,
                bytes[4] == UInt8(ascii: "-"), bytes[7] == UInt8(ascii: "-"), bytes[10] == UInt8(ascii: " "),
                bytes[13] == UInt8(ascii: ":"), bytes[16] == UInt8(ascii: ":"), bytes[19] == UInt8(ascii: "."),
                bytes[26] == UInt8(ascii: "+") || bytes[26] == UInt8(ascii: "-")
            else { return nil }
            func number(_ start: Int, _ length: Int) -> Int? {
                var value = 0
                for index in start..<start + length {
                    let digit = bytes[index] &- UInt8(ascii: "0")
                    guard digit < 10 else { return nil }
                    value = value * 10 + Int(digit)
                }
                return value
            }
            // Years before 1600 are left out: the formatter counts early dates in another calendar.
            guard let year = number(0, 4), year >= 1600,
                let month = number(5, 2), (1...12).contains(month),
                let day = number(8, 2), day >= 1, day <= days(in: month, of: year),
                let hour = number(11, 2), hour < 24,
                let minute = number(14, 2), minute < 60,
                let second = number(17, 2), second < 60,
                let microsecond = number(20, 6),
                let offsetHours = number(27, 2), offsetHours <= 14,
                let offsetMinutes = number(29, 2), offsetMinutes < 60
            else { return nil }
            let offset = (offsetHours * 3600 + offsetMinutes * 60) * (bytes[26] == UInt8(ascii: "-") ? -1 : 1)
            let seconds = daysSince1970(year: year, month: month, day: day) * 86400 + hour * 3600 + minute * 60 + second - offset
            let milliseconds = seconds * 1000 + microsecond / 1000
            // Divided before the change of epoch, as the formatter does, to round the same way.
            return Date(timeIntervalSinceReferenceDate: Double(milliseconds) / 1000 - Date.timeIntervalBetween1970AndReferenceDate)
        }
    }

    private static func days(in month: Int, of year: Int) -> Int {
        switch month {
        case 2: year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) ? 29 : 28
        case 4, 6, 9, 11: 30
        default: 31
        }
    }

    /// Days from 1970-01-01 to a date of the Gregorian calendar, counting years from March so that
    /// the leap day comes last.
    private static func daysSince1970(year: Int, month: Int, day: Int) -> Int {
        let year = month <= 2 ? year - 1 : year
        let era = year / 400
        let yearOfEra = year - era * 400
        let dayOfYear = (153 * (month > 2 ? month - 3 : month + 9) + 2) / 5 + day - 1
        return era * 146097 + yearOfEra * 365 + yearOfEra / 4 - yearOfEra / 100 + dayOfYear - 719468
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

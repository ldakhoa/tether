import Foundation

// MARK: Build history

/// One build Tether found in Xcode's logs: from Xcode, `xcodebuild` or Tether's Build & Run.
public struct BuildHistoryRecord: Identifiable, Hashable, Sendable {
    /// Whether the build reused earlier work.
    public enum Kind: String, Sendable, CaseIterable {
        /// Nothing was reused: a new or cleaned build folder.
        case clean
        case incremental
        /// The log was gone or unreadable, so Tether could not tell.
        case unknown
    }

    public enum Outcome: String, Sendable {
        case succeeded, failed, unknown
    }

    public enum Action: String, Sendable {
        case build, clean, test, archive, analyze, other
    }

    public enum Source: String, Sendable {
        /// Xcode's own Build or Run.
        case xcode
        case xcodebuild
        /// Tether's Build & Run.
        case tether
    }

    /// Xcode's log identifier.
    public var id: String
    public var action: Action
    public var scheme: String
    /// The workspace or project file name, such as `Notes.xcworkspace`.
    public var project: String?
    public var configuration: String?
    /// Such as "iOS Simulator" or "macOS".
    public var platform: String?
    public var startedAt: Date
    public var duration: TimeInterval
    public var outcome: Outcome
    public var errors: Int
    public var warnings: Int
    public var kind: Kind
    /// Why the build counts as `kind`, as a sentence.
    public var kindReason: String
    public var compileTasks: Int?
    public var source: Source
    /// The `.xcactivitylog` file. Xcode deletes it when its derived data is cleaned.
    public var logURL: URL

    public init(
        id: String, action: Action = .build, scheme: String, project: String? = nil, configuration: String? = nil,
        platform: String? = nil, startedAt: Date, duration: TimeInterval, outcome: Outcome = .succeeded,
        errors: Int = 0, warnings: Int = 0, kind: Kind, kindReason: String = "", compileTasks: Int? = nil,
        source: Source = .xcode, logURL: URL
    ) {
        self.id = id
        self.action = action
        self.scheme = scheme
        self.project = project
        self.configuration = configuration
        self.platform = platform
        self.startedAt = startedAt
        self.duration = duration
        self.outcome = outcome
        self.errors = errors
        self.warnings = warnings
        self.kind = kind
        self.kindReason = kindReason
        self.compileTasks = compileTasks
        self.source = source
        self.logURL = logURL
    }
}

public struct BuildDurationStats: Hashable, Sendable {
    public var count: Int
    public var total: TimeInterval
    public var median: TimeInterval
    public var longest: TimeInterval

    public init(count: Int = 0, total: TimeInterval = 0, median: TimeInterval = 0, longest: TimeInterval = 0) {
        self.count = count
        self.total = total
        self.median = median
        self.longest = longest
    }

    /// Statistics of `durations`, for fakes and tests; the live service gets them from Tether's core.
    public init(of durations: [TimeInterval]) {
        let sorted = durations.sorted()
        let middle = sorted.count / 2
        let median: TimeInterval =
            if sorted.isEmpty { 0 } else if sorted.count.isMultiple(of: 2) { (sorted[middle - 1] + sorted[middle]) / 2 } else { sorted[middle] }
        self.init(count: sorted.count, total: sorted.reduce(0, +), median: median, longest: sorted.last ?? 0)
    }
}

public struct BuildHistorySummary: Hashable, Sendable {
    public var all: BuildDurationStats
    public var clean: BuildDurationStats
    public var incremental: BuildDurationStats
    public var unknown: BuildDurationStats
    public var succeeded: Int
    public var failed: Int

    public init(
        all: BuildDurationStats = .init(), clean: BuildDurationStats = .init(), incremental: BuildDurationStats = .init(),
        unknown: BuildDurationStats = .init(), succeeded: Int = 0, failed: Int = 0
    ) {
        self.all = all
        self.clean = clean
        self.incremental = incremental
        self.unknown = unknown
        self.succeeded = succeeded
        self.failed = failed
    }

    public init(of records: [BuildHistoryRecord]) {
        func stats(_ kind: BuildHistoryRecord.Kind) -> BuildDurationStats {
            BuildDurationStats(of: records.filter { $0.kind == kind }.map(\.duration))
        }
        self.init(
            all: BuildDurationStats(of: records.map(\.duration)), clean: stats(.clean), incremental: stats(.incremental),
            unknown: stats(.unknown), succeeded: records.count { $0.outcome == .succeeded },
            failed: records.count { $0.outcome == .failed }
        )
    }
}

public struct BuildSchemeSummary: Hashable, Sendable, Identifiable {
    public var scheme: String
    public var project: String?
    public var summary: BuildHistorySummary
    public var id: String { "\(scheme)\u{1F}\(project ?? "")" }

    public init(scheme: String, project: String?, summary: BuildHistorySummary) {
        self.scheme = scheme
        self.project = project
        self.summary = summary
    }
}

public struct BuildHistoryReport: Hashable, Sendable {
    /// The most recent matching builds, newest first, up to the query's limit.
    public var builds: [BuildHistoryRecord]
    /// Every matching build, not only `builds`.
    public var summary: BuildHistorySummary
    /// Busiest scheme first.
    public var schemes: [BuildSchemeSummary]
    /// Every scheme with builds in the period, whatever the scheme filter, for a picker.
    public var knownSchemes: [String]

    public init(
        builds: [BuildHistoryRecord] = [], summary: BuildHistorySummary = .init(), schemes: [BuildSchemeSummary] = [],
        knownSchemes: [String] = []
    ) {
        self.builds = builds
        self.summary = summary
        self.schemes = schemes
        self.knownSchemes = knownSchemes
    }
}

public struct BuildHistoryQuery: Hashable, Sendable {
    /// Only this scheme, ignoring case.
    public var scheme: String?
    /// Only builds that started at or after this.
    public var since: Date?
    public var kind: BuildHistoryRecord.Kind?
    /// How many builds to list; the summary covers all of them.
    public var limit: Int

    public init(scheme: String? = nil, since: Date? = nil, kind: BuildHistoryRecord.Kind? = nil, limit: Int = 50) {
        self.scheme = scheme
        self.since = since
        self.kind = kind
        self.limit = limit
    }
}

/// Every Xcode build on this Mac that Tether has seen, kept in Tether's own store so builds
/// stay after Xcode deletes their logs. The `build_history` agent tool reads the same store.
public protocol BuildHistoryService: AnyObject, Sendable {
    /// Clean builds (the action, which builds nothing) are left out.
    func report(_ query: BuildHistoryQuery) async throws -> BuildHistoryReport
    /// Imports builds logged since the last look. Returns how many were added.
    @discardableResult
    func refresh() async -> Int
    /// Yields whenever builds were added, while Tether watches Xcode's logs.
    func updates() -> AsyncStream<Void>
}

import Foundation
import Synchronization
import TetherCore

/// A build history held in memory, with the same filtering and summaries as Tether's core.
/// `demo()` makes a month of made-up builds for the demo and screenshots.
public final class FakeBuildHistoryService: BuildHistoryService {
    private struct State {
        var records: [BuildHistoryRecord]
        var pending: [BuildHistoryRecord] = []
        var failure: String?
        var queries: [BuildHistoryQuery] = []
    }

    private let state: Mutex<State>
    private let changes = Broadcaster<Void>(delivery: .latestOnly, replaysLatest: false)

    public init(records: [BuildHistoryRecord] = []) {
        state = Mutex(State(records: records))
    }

    // MARK: Test control

    /// Adds `records` as if Xcode had just logged them, and tells subscribers.
    public func add(_ records: [BuildHistoryRecord]) {
        state.withLock { $0.records += records }
        changes.send(())
    }

    /// Holds `records` back until the next `refresh()`.
    public func queue(_ records: [BuildHistoryRecord]) { state.withLock { $0.pending += records } }
    /// Makes `report` throw this message; nil lets it work again.
    public func fail(with message: String?) { state.withLock { $0.failure = message } }
    public var queries: [BuildHistoryQuery] { state.withLock { $0.queries } }

    // MARK: BuildHistoryService

    public func report(_ query: BuildHistoryQuery) async throws -> BuildHistoryReport {
        let (records, failure) = state.withLock { state in
            state.queries.append(query)
            return (state.records, state.failure)
        }
        if let failure { throw FakeBuildHistoryError(message: failure) }
        let inPeriod = records.filter { record in record.action != .clean && (query.since.map { record.startedAt >= $0 } ?? true) }
        let matching = inPeriod
            .filter { record in query.scheme.map { record.scheme.caseInsensitiveCompare($0) == .orderedSame } ?? true }
            .filter { record in query.kind.map { record.kind == $0 } ?? true }
            .sorted { $0.startedAt > $1.startedAt }
        let schemes = Dictionary(grouping: matching) { SchemeKey(scheme: $0.scheme, project: $0.project) }
            .map { BuildSchemeSummary(scheme: $0.key.scheme, project: $0.key.project, summary: BuildHistorySummary(of: $0.value)) }
            .sorted { ($0.summary.all.count, $1.scheme) > ($1.summary.all.count, $0.scheme) }
        return BuildHistoryReport(
            builds: Array(matching.prefix(max(0, query.limit))),
            summary: BuildHistorySummary(of: matching),
            schemes: schemes,
            knownSchemes: Set(inPeriod.map(\.scheme)).sorted { $0.localizedStandardCompare($1) == .orderedAscending }
        )
    }

    @discardableResult
    public func refresh() async -> Int {
        let added = state.withLock { state in
            defer { state.pending = [] }
            state.records += state.pending
            return state.pending.count
        }
        if added > 0 { changes.send(()) }
        return added
    }

    public func updates() -> AsyncStream<Void> { changes.stream() }

    private struct SchemeKey: Hashable {
        var scheme: String
        var project: String?
    }
}

public struct FakeBuildHistoryError: LocalizedError, Hashable, Sendable {
    public var message: String
    public var errorDescription: String? { message }
}

extension FakeBuildHistoryService {
    /// A month of builds of two made-up schemes of `project` (the app's, then a smaller one, such
    /// as its widgets or watch app): mostly quick incremental builds, a clean build every few days,
    /// and the odd failure. The same every time for a given `now`.
    public static func demo(
        now: Date = Date(), project: String = "NotesDemo.xcodeproj", schemes: (app: String, other: String) = ("NotesDemo", "NotesDemoWidgets")
    ) -> FakeBuildHistoryService {
        var generator = SeededGenerator(seed: 7)
        var records: [BuildHistoryRecord] = []
        let name = (project as NSString).deletingPathExtension
        let logs = URL(filePath: "/Users/Shared/DerivedData/\(name)-demo/Logs/Build")
        for day in 0..<30 {
            let builds = day == 0 ? 6 : Int.random(in: 1...5, using: &generator)
            for index in 0..<builds {
                let hoursBack = day == 0 ? Double(index) * 0.6 + 0.1 : Double(24 * day) + Double(index) * 1.7
                let startedAt = now.addingTimeInterval(-hoursBack * 3_600)
                let isClean = index == builds - 1 && day.isMultiple(of: 4)
                let isWidget = Int.random(in: 0..<4, using: &generator) == 0
                let failed = !isClean && Int.random(in: 0..<9, using: &generator) == 0
                let duration =
                    isClean
                    ? Double.random(in: 70...110, using: &generator) * (isWidget ? 0.5 : 1)
                    : Double.random(in: 2...14, using: &generator) * (isWidget ? 0.6 : 1)
                let id = "DEMO-\(day)-\(index)"
                records.append(
                    BuildHistoryRecord(
                        id: id, scheme: isWidget ? schemes.other : schemes.app, project: project,
                        configuration: "Debug", platform: "iOS Simulator", startedAt: startedAt, duration: duration,
                        outcome: failed ? .failed : .succeeded, errors: failed ? 1 : 0, kind: isClean ? .clean : .incremental,
                        kindReason: isClean ? "Xcode created the build folder." : "The build folder already existed.",
                        compileTasks: isClean ? 48 : Int.random(in: 0...4, using: &generator),
                        source: index.isMultiple(of: 3) ? .xcodebuild : .xcode,
                        logURL: logs.appending(path: "\(id).xcactivitylog")
                    )
                )
            }
        }
        return FakeBuildHistoryService(records: records)
    }
}

/// A small deterministic generator (SplitMix64), so the demo looks the same on every run.
private struct SeededGenerator: RandomNumberGenerator {
    var state: UInt64
    init(seed: UInt64) { state = seed }
    mutating func next() -> UInt64 {
        state &+= 0x9E37_79B9_7F4A_7C15
        var z = state
        z = (z ^ (z >> 30)) &* 0xBF58_476D_1CE4_E5B9
        z = (z ^ (z >> 27)) &* 0x94D0_49BB_1331_11EB
        return z ^ (z >> 31)
    }
}

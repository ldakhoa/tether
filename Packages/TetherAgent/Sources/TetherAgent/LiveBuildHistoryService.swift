import Foundation
import Synchronization
import TetherCore
internal import TetherCoreFFI

/// The build history from Tether's Rust core, which reads Xcode's build logs and keeps its own
/// store. The `build_history` agent tool shares the same history in this process, so the app
/// and agents always agree.
///
/// While the service lives it looks for new builds every few seconds. A look only checks the
/// modification dates of Xcode's log manifests, so it is cheap when nothing was built; FSEvents
/// would save little and would need a stream per DerivedData folder, including folders that
/// appear later.
public final class LiveBuildHistoryService: BuildHistoryService {
    private let history: FfiBuildHistory
    private let changes = Broadcaster<Void>(delivery: .latestOnly, replaysLatest: false)
    private let watcher = Mutex<Task<Void, Never>?>(nil)

    /// - Parameters:
    ///   - storeURL: Nil: `~/Library/Application Support/dev.tether.Tether/BuildHistory/builds.jsonl`.
    ///     The app passes `defaultStoreURL(for:)` of the running build.
    ///   - logFolders: Folders of DerivedData folders to read instead of Xcode's, for tests.
    ///   - buildsFolder: Build & Run's derived data folder (see `XcodeBuildService`). Nil: the default.
    ///   - interval: How often to look for new builds; nil never looks on its own.
    public init(
        storeURL: URL? = nil, logFolders: [URL]? = nil, buildsFolder: URL? = nil, interval: Duration? = .seconds(3)
    ) {
        history = FfiBuildHistory(
            storePath: storeURL?.filePath, logRoots: logFolders?.map(\.filePath), tetherBuildsRoot: buildsFolder?.filePath
        )
        if let interval {
            watcher.withLock { $0 = Self.watch(history, every: interval, changes: changes) }
        }
    }

    deinit {
        watcher.withLock { $0?.cancel() }
        changes.finish()
    }

    /// The store file a build of Tether keeps: under `bundleSupportDirectory`.
    public static func defaultStoreURL(for identity: TetherIdentity, support: URL = .applicationSupportDirectory) -> URL {
        identity.bundleSupportDirectory(base: support).appending(path: "BuildHistory/builds.jsonl")
    }

    /// The store file.
    public var storeURL: URL { URL(filePath: history.storePath()) }

    public func report(_ query: BuildHistoryQuery) async throws -> BuildHistoryReport {
        do {
            let report = try await history.report(
                query: FfiBuildQuery(
                    scheme: query.scheme, since: query.since?.timeIntervalSince1970, kind: query.kind.map(Self.ffi),
                    limit: UInt32(clamping: max(0, query.limit))
                )
            )
            return Self.report(report)
        } catch FfiBuildHistoryError.Failed(let message) {
            throw BuildHistoryError(message: message)
        }
    }

    @discardableResult
    public func refresh() async -> Int {
        let summary = await history.refresh()
        if summary.added > 0 { changes.send(()) }
        return Int(summary.added)
    }

    public func updates() -> AsyncStream<Void> { changes.stream() }

    private static func watch(
        _ history: FfiBuildHistory, every interval: Duration, changes: Broadcaster<Void>
    ) -> Task<Void, Never> {
        Task.detached(priority: .utility) {
            while !Task.isCancelled {
                let summary = await history.refresh()
                if summary.added > 0 { changes.send(()) }
                try? await Task.sleep(for: interval)
            }
        }
    }

    // MARK: Conversions

    private static func ffi(_ kind: BuildHistoryRecord.Kind) -> FfiBuildKind {
        switch kind {
        case .clean: .clean
        case .incremental: .incremental
        case .unknown: .unknown
        }
    }

    private static func report(_ report: FfiBuildReport) -> BuildHistoryReport {
        BuildHistoryReport(
            builds: report.builds.map(record),
            summary: summary(report.summary),
            schemes: report.schemes.map {
                BuildSchemeSummary(scheme: $0.scheme, project: $0.project, summary: summary($0.summary))
            },
            knownSchemes: report.knownSchemes
        )
    }

    private static func summary(_ s: FfiBuildSummary) -> BuildHistorySummary {
        BuildHistorySummary(
            all: stats(s.all), clean: stats(s.clean), incremental: stats(s.incremental), unknown: stats(s.unknown),
            succeeded: Int(s.succeeded), failed: Int(s.failed)
        )
    }

    private static func stats(_ s: FfiDurationStats) -> BuildDurationStats {
        BuildDurationStats(count: Int(s.count), total: s.total, median: s.median, longest: s.longest)
    }

    private static func record(_ r: FfiBuildRecord) -> BuildHistoryRecord {
        let action: BuildHistoryRecord.Action =
            switch r.action {
            case .build: .build
            case .clean: .clean
            case .test: .test
            case .archive: .archive
            case .analyze: .analyze
            case .other: .other
            }
        let outcome: BuildHistoryRecord.Outcome =
            switch r.outcome {
            case .succeeded: .succeeded
            case .failed: .failed
            case .unknown: .unknown
            }
        let kind: BuildHistoryRecord.Kind =
            switch r.kind {
            case .clean: .clean
            case .incremental: .incremental
            case .unknown: .unknown
            }
        let source: BuildHistoryRecord.Source =
            switch r.source {
            case .xcode: .xcode
            case .xcodebuild: .xcodebuild
            case .tether: .tether
            }
        return BuildHistoryRecord(
            id: r.id, action: action, scheme: r.scheme, project: r.project, configuration: r.configuration,
            platform: r.platform, startedAt: Date(timeIntervalSince1970: r.startedAt), duration: r.duration,
            outcome: outcome, errors: Int(r.errors), warnings: Int(r.warnings), kind: kind, kindReason: r.kindReason,
            compileTasks: r.compileTasks.map(Int.init), source: source, logURL: URL(filePath: r.logPath)
        )
    }
}

public struct BuildHistoryError: LocalizedError, Hashable, Sendable {
    public var message: String
    public var errorDescription: String? { message }
}

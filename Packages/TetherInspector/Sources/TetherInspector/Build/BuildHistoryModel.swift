import Foundation
import Observation
import TetherCore

/// The Build tab's history of Xcode builds on this Mac: a period, an optional scheme, and the
/// report for them. It needs no device, so the tab shows it even when nothing is selected.
@Observable
@MainActor
public final class BuildHistoryModel {
    public enum Period: String, CaseIterable, Identifiable, Sendable {
        case today, week, month, all

        public var id: Self { self }

        public var title: String {
            switch self {
            case .today: "Today"
            case .week: "7 Days"
            case .month: "30 Days"
            case .all: "All"
            }
        }

        /// The start of the period, or nil for all time.
        public func start(now: Date, calendar: Calendar = .current) -> Date? {
            switch self {
            case .today: calendar.startOfDay(for: now)
            case .week: now.addingTimeInterval(-7 * 86_400)
            case .month: now.addingTimeInterval(-30 * 86_400)
            case .all: nil
            }
        }
    }

    /// How many recent builds the list shows.
    public static let recentLimit = 50

    public let service: any BuildHistoryService
    public var period: Period = .week {
        didSet { if period != oldValue { reloadSoon() } }
    }
    /// Nil: every scheme.
    public var scheme: String? {
        didSet { if scheme != oldValue { reloadSoon() } }
    }
    public private(set) var report = BuildHistoryReport()
    /// Schemes for the picker: those with builds in the period, plus the chosen one.
    public var schemes: [String] {
        guard let scheme, !report.knownSchemes.contains(scheme) else { return report.knownSchemes }
        return report.knownSchemes + [scheme]
    }
    public private(set) var error: String?
    /// True until the first report arrives.
    public private(set) var isLoading = true

    private let now: @Sendable () -> Date
    private var pending: Task<Void, Never>?
    private var generation = 0

    public init(service: any BuildHistoryService, now: @escaping @Sendable () -> Date = Date.init) {
        self.service = service
        self.now = now
    }

    /// Imports new builds, shows the report, then reloads whenever Xcode logs another build.
    /// Runs until the calling task is cancelled; the view starts it with `.task`.
    public func run() async {
        let updates = service.updates()
        await service.refresh()
        await reload()
        for await _ in updates {
            await reload()
        }
    }

    public func reload() async {
        generation += 1
        let mine = generation
        let query = BuildHistoryQuery(scheme: scheme, since: period.start(now: now()), limit: Self.recentLimit)
        do {
            let report = try await service.report(query)
            // A newer reload (a different period or scheme) wins.
            guard mine == generation else { return }
            self.report = report
            error = nil
        } catch {
            guard mine == generation else { return }
            self.error = error.localizedDescription
        }
        isLoading = false
    }

    private func reloadSoon() {
        pending?.cancel()
        pending = Task { await reload() }
    }
}

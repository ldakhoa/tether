import Foundation
import Testing
import TetherCore
import TetherInspector
import TetherInspectorTesting

@MainActor
@Suite struct BuildHistoryModelTests {
    /// A fixed "now": 2026-06-15 12:00 UTC.
    nonisolated static let now = Date(timeIntervalSince1970: 1_781_524_800)

    static func build(
        _ id: String, scheme: String = "Garden", hoursAgo: Double, seconds: Double, kind: BuildHistoryRecord.Kind,
        outcome: BuildHistoryRecord.Outcome = .succeeded, action: BuildHistoryRecord.Action = .build
    ) -> BuildHistoryRecord {
        BuildHistoryRecord(
            id: id, action: action, scheme: scheme, project: "Garden.xcodeproj",
            startedAt: now.addingTimeInterval(-hoursAgo * 3_600), duration: seconds, outcome: outcome, kind: kind,
            logURL: URL(filePath: "/tmp/\(id).xcactivitylog")
        )
    }

    static let records = [
        build("A", hoursAgo: 1, seconds: 4, kind: .incremental),
        build("B", hoursAgo: 2, seconds: 90, kind: .clean),
        build("C", scheme: "GardenWidgets", hoursAgo: 3, seconds: 6, kind: .incremental, outcome: .failed),
        build("D", hoursAgo: 72, seconds: 10, kind: .incremental),
        build("E", hoursAgo: 24 * 20, seconds: 120, kind: .clean),
        build("F", hoursAgo: 24 * 60, seconds: 8, kind: .unknown),
        build("X", hoursAgo: 2.1, seconds: 0.3, kind: .unknown, action: .clean),
    ]

    private func makeModel(_ service: FakeBuildHistoryService) -> BuildHistoryModel {
        BuildHistoryModel(service: service, now: { BuildHistoryModelTests.now })
    }

    @Test func periodsStartWhereTheirNamesSay() {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        let now = Self.now
        #expect(BuildHistoryModel.Period.today.start(now: now, calendar: calendar) == now.addingTimeInterval(-12 * 3_600))
        #expect(BuildHistoryModel.Period.week.start(now: now) == now.addingTimeInterval(-7 * 86_400))
        #expect(BuildHistoryModel.Period.month.start(now: now) == now.addingTimeInterval(-30 * 86_400))
        #expect(BuildHistoryModel.Period.all.start(now: now) == nil)
    }

    @Test func showsTheWeekByDefaultAndFollowsThePeriodAndScheme() async {
        let service = FakeBuildHistoryService(records: Self.records)
        let model = makeModel(service)
        #expect(model.isLoading)
        await model.reload()
        #expect(!model.isLoading)
        #expect(model.period == .week)
        // Clean actions build nothing and are left out.
        #expect(model.report.builds.map(\.id) == ["A", "B", "C", "D"])
        #expect(model.report.summary.all.count == 4)
        #expect(model.report.summary.clean.count == 1)
        #expect(model.report.summary.incremental.count == 3)
        #expect(model.report.summary.incremental.median == 6)
        #expect(model.report.summary.failed == 1)
        #expect(model.schemes == ["Garden", "GardenWidgets"])
        #expect(model.report.schemes.first?.scheme == "Garden")
        #expect(service.queries.last?.since == Self.now.addingTimeInterval(-7 * 86_400))
        #expect(service.queries.last?.limit == BuildHistoryModel.recentLimit)

        model.period = .all
        await waitUntil { model.report.summary.all.count == 6 }
        #expect(model.report.summary.unknown.count == 1)
        #expect(service.queries.last?.since == nil)

        model.scheme = "GardenWidgets"
        await waitUntil { model.report.builds.map(\.id) == ["C"] }
        // The picker keeps every scheme of the period while one is chosen.
        #expect(model.schemes == ["Garden", "GardenWidgets"])
        #expect(service.queries.last?.scheme == "GardenWidgets")
    }

    @Test func keepsAChosenSchemeInThePickerWhenItHasNoBuilds() async {
        let model = makeModel(FakeBuildHistoryService(records: Self.records))
        model.period = .today
        model.scheme = "Orchard"
        await waitUntil { !model.isLoading }
        await model.reload()
        #expect(model.report.builds.isEmpty)
        #expect(model.schemes == ["Garden", "GardenWidgets", "Orchard"])
    }

    @Test func reloadsWhenNewBuildsArrive() async {
        let service = FakeBuildHistoryService(records: Self.records)
        service.queue([Self.build("Q", hoursAgo: 0.5, seconds: 3, kind: .incremental)])
        let model = makeModel(service)
        let task = Task { await model.run() }
        defer { task.cancel() }
        // The first refresh imports the queued build.
        await waitUntil { model.report.builds.first?.id == "Q" }
        service.add([Self.build("R", hoursAgo: 0.1, seconds: 2, kind: .incremental)])
        await waitUntil { model.report.builds.first?.id == "R" }
        #expect(model.report.summary.all.count == 6)
    }

    @Test func reportsErrorsAndRecovers() async {
        let service = FakeBuildHistoryService(records: Self.records)
        service.fail(with: "The build history is unreadable.")
        let model = makeModel(service)
        await model.reload()
        #expect(model.error == "The build history is unreadable.")
        service.fail(with: nil)
        await model.reload()
        #expect(model.error == nil)
        #expect(model.report.summary.all.count == 4)
    }

    @Test func theDemoHasAMonthOfBothKinds() async throws {
        let service = FakeBuildHistoryService.demo(now: Self.now)
        let report = try await service.report(BuildHistoryQuery(since: Self.now.addingTimeInterval(-30 * 86_400)))
        #expect(report.summary.clean.count > 3)
        #expect(report.summary.incremental.count > 40)
        #expect(report.summary.clean.median > report.summary.incremental.median * 5)
        #expect(report.knownSchemes == ["NotesDemo", "NotesDemoWidgets"])
    }
}

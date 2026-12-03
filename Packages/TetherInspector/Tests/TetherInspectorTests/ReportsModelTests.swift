import Foundation
import Testing
import TetherCore
import TetherCoreTesting
import TetherInspector
import TetherInspectorTesting

private struct FirstLineSummarizer: ReportSummarizer {
    func summary(of report: Data) -> String? {
        String(decoding: report, as: UTF8.self).split(separator: "\n").first.map { "Summary: \($0.prefix(20))" }
    }
}

@MainActor
@Suite struct ReportsModelTests {
    let base = makeFakeSession()

    init() {
        var reports = FakeSession.sampleReports
        reports.append(DiagnosticReport(
            id: "Recipes-old.ips", kind: .crash, name: "Recipes-old.ips", processName: "Recipes",
            bundleID: "com.example.Recipes", date: Date(timeIntervalSince1970: 1_700_000_000)
        ))
        reports.append(DiagnosticReport(
            id: "Recipes-new.ips", kind: .crash, name: "Recipes-new.ips", processName: "Recipes",
            bundleID: "com.example.Recipes", date: Date(timeIntervalSince1970: 1_800_000_000)
        ))
        base.setReports(reports)
    }

    @Test func listsReportsOfTheSectionNewestFirst() async {
        let model = ReportsModel(session: base)
        await model.refresh()
        #expect(model.section == .crashes)
        #expect(model.visibleReports.map(\.id) == ["Recipes-new.ips", "NotesDemo-2026-12-03-101500.ips", "Recipes-old.ips"])
        model.section = .spins
        #expect(model.visibleReports.map(\.id) == ["NotesDemo-2026-12-02-180210.hang"])
        model.section = .diagnostics
        #expect(model.visibleReports.map(\.processName) == ["JetsamEvent"])
        model.section = .logs
        #expect(model.visibleReports.isEmpty)
    }

    @Test func filtersByProcessNameOrBundleIdentifier() async {
        let model = ReportsModel(session: base)
        await model.refresh()
        model.filterText = "recipes"
        #expect(model.visibleReports.map(\.id) == ["Recipes-new.ips", "Recipes-old.ips"])
        model.filterText = "com.example.notes"
        #expect(model.visibleReports.map(\.id) == ["NotesDemo-2026-12-03-101500.ips"])
        model.filterText = "-old"
        #expect(model.visibleReports.map(\.id) == ["Recipes-old.ips"])
        model.filterText = "nothing like this"
        #expect(model.visibleReports.isEmpty)
    }

    @Test func readsTheSelectedReportWithItsSummary() async {
        let model = ReportsModel(session: base, summarizer: FirstLineSummarizer())
        await model.refresh()
        await model.select("NotesDemo-2026-12-03-101500.ips")
        #expect(model.selectedReport?.processName == "NotesDemo")
        #expect(model.selectedText == FakeSession.sampleCrashReport)
        #expect(model.selectedSummary == "Summary: {\"app_name\":\"NotesDe")
        #expect(!model.isReadingReport)
        await model.select(nil)
        #expect(model.selectedReport == nil)
        #expect(model.selectedText == nil)
    }

    @Test func withoutASummarizerThereIsNoSummary() async {
        let model = ReportsModel(session: base)
        await model.refresh()
        await model.select("Recipes-new.ips")
        #expect(model.selectedText != nil)
        #expect(model.selectedSummary == nil)
    }

    @Test func showsAReadFailure() async {
        let session = ScriptedSession(base: base)
        session.fail(.readDiagnosticReport, message: "Gone.")
        let model = ReportsModel(session: session)
        await model.refresh()
        await model.select("Recipes-new.ips")
        #expect(model.selectedText == nil)
        #expect(model.errorMessage == "Gone.")
    }

    @Test func deletesFromTheDeviceAndRefreshes() async {
        let model = ReportsModel(session: base)
        await model.refresh()
        await model.select("Recipes-new.ips")
        let report = try! #require(model.selectedReport)
        await model.delete(report)
        #expect(base.events.contains(.deleteReport("Recipes-new.ips")))
        #expect(!model.reports.contains { $0.id == "Recipes-new.ips" })
        #expect(model.selectedReport == nil)
    }

    @Test func writesAReportWithoutALocalFileToATemporaryFile() async throws {
        let folder = try makeTemporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let model = ReportsModel(session: base, temporaryDirectory: folder)
        await model.refresh()
        let report = try #require(model.reports.first { $0.id == "Recipes-new.ips" })
        let url = try await model.fileURL(for: report)
        #expect(url.deletingLastPathComponent().standardizedFileURL == folder.standardizedFileURL)
        #expect(url.lastPathComponent == "Recipes-new.ips")
        #expect(try String(contentsOf: url, encoding: .utf8) == FakeSession.sampleCrashReport)
    }

    @Test func usesTheLocalFileWhenThereIsOne() async throws {
        let folder = try makeTemporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let local = folder.appending(path: "Local.ips")
        try Data("local".utf8).write(to: local)
        base.setReports([DiagnosticReport(
            id: "Local.ips", kind: .crash, name: "Local.ips", processName: "Local", date: .now, localURL: local
        )])
        let model = ReportsModel(session: base, temporaryDirectory: folder.appending(path: "tmp"))
        await model.refresh()
        let url = try await model.fileURL(for: try #require(model.reports.first))
        #expect(url == local)
    }

    @Test func savesAndCopiesTheReportText() async throws {
        let folder = try makeTemporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let model = ReportsModel(session: base)
        await model.refresh()
        let report = try #require(model.reports.first)
        let destination = folder.appending(path: "Saved.ips")
        try await model.save(report, to: destination)
        #expect(try String(contentsOf: destination, encoding: .utf8) == FakeSession.sampleCrashReport)
        #expect(try await model.text(of: report) == FakeSession.sampleCrashReport)
    }

    @Test func reportsWithoutTheCapabilityAreNotLoaded() async {
        let session = ScriptedSession(base: base, capabilities: [.logs])
        let model = ReportsModel(session: session)
        #expect(!model.supportsReports)
        #expect(model.supportsLogs)
        #expect(model.isSupported)
        await model.refresh()
        #expect(model.reports.isEmpty)
        #expect(!ReportsModel(session: ScriptedSession(base: base, capabilities: [])).isSupported)
    }
}

@MainActor
@Suite struct LogStreamModelTests {
    let base = makeFakeSession()

    private func entry(_ message: String, level: LogLevel = .notice, process: String = "NotesDemo") -> LogEntry {
        LogEntry(date: Date(timeIntervalSince1970: 1_796_292_900), level: level, process: process, processID: 7, message: message)
    }

    @Test func loadsRecentLinesThenFollowsTheLiveLog() async {
        let model = LogStreamModel(session: base)
        model.minimumLevel = .debug
        let task = Task { await model.run() }
        defer { task.cancel() }
        await waitUntil { model.isLive }
        #expect(model.lines.map(\.entry) == FakeSession.sampleLogs)
        base.appendLog(entry("Live line"))
        await waitUntil { model.lines.last?.entry.message == "Live line" }
        task.cancel()
        await task.value
        #expect(!model.isLive)
    }

    @Test func passesTheFilterToTheDevice() async {
        let model = LogStreamModel(session: base)
        model.process = " NotesDemo "
        model.text = "sync"
        model.minimumLevel = .error
        #expect(model.filter == LogFilter(process: "NotesDemo", messageContains: "sync", minimumLevel: .error))
        let task = Task { await model.run() }
        defer { task.cancel() }
        await waitUntil { model.isLive }
        #expect(model.lines.map(\.entry.message) == ["Sync failed: the server returned 503"])
        base.appendLog(entry("Sync failed again", level: .error))
        base.appendLog(entry("Sync failed quietly", level: .info))
        base.appendLog(entry("Sync failed elsewhere", level: .fault, process: "Other"))
        base.appendLog(entry("Sync done", level: .fault))
        await waitUntil { model.lines.last?.entry.message == "Sync done" }
        #expect(model.lines.map(\.entry.message) == ["Sync failed: the server returned 503", "Sync failed again", "Sync done"])
    }

    @Test func keepsAtMostMaxLines() {
        let model = LogStreamModel(session: base, maxLines: 5)
        for index in 0..<12 { model.receive(entry("line \(index)")) }
        #expect(model.lines.count == 5)
        #expect(model.lines.map(\.entry.message) == (7..<12).map { "line \($0)" })
        let ids = model.lines.map(\.id)
        #expect(ids == ids.sorted())
        #expect(Set(ids).count == 5)
    }

    @Test func recentLinesAreCappedToo() async {
        for index in 0..<20 { base.appendLog(entry("old \(index)")) }
        let model = LogStreamModel(session: base, maxLines: 4)
        let task = Task { await model.run() }
        defer { task.cancel() }
        await waitUntil { model.isLive }
        #expect(model.lines.map(\.entry.message) == (16..<20).map { "old \($0)" })
    }

    @Test func pauseHoldsLinesUntilResume() {
        let model = LogStreamModel(session: base)
        model.receive(entry("before"))
        model.pause()
        model.receive(entry("during 1"))
        model.receive(entry("during 2"))
        #expect(model.isPaused)
        #expect(model.lines.map(\.entry.message) == ["before"])
        #expect(model.pendingCount == 2)
        model.resume()
        #expect(!model.isPaused)
        #expect(model.pendingCount == 0)
        #expect(model.lines.map(\.entry.message) == ["before", "during 1", "during 2"])
    }

    @Test func pausedLinesAreBoundedAsWell() {
        let model = LogStreamModel(session: base, maxLines: 3)
        model.pause()
        for index in 0..<10 { model.receive(entry("p\(index)")) }
        #expect(model.pendingCount == 3)
        model.resume()
        #expect(model.lines.map(\.entry.message) == ["p7", "p8", "p9"])
    }

    @Test func clearEmptiesTheView() {
        let model = LogStreamModel(session: base)
        model.receive(entry("a"))
        model.pause()
        model.receive(entry("b"))
        model.clear()
        #expect(model.lines.isEmpty)
        #expect(model.pendingCount == 0)
        model.resume()
        #expect(model.lines.isEmpty)
    }

    @Test func copiesSelectedLinesInOrder() {
        let model = LogStreamModel(session: base)
        model.receive(LogEntry(
            date: Date(timeIntervalSince1970: 0), level: .error, process: "NotesDemo", processID: 42,
            subsystem: "com.example.Notes", category: "sync", message: "first"
        ))
        model.receive(entry("second"))
        model.receive(entry("third"))
        let ids = Set([model.lines[2].id, model.lines[0].id])
        let text = model.text(of: ids)
        let lines = text.split(separator: "\n")
        #expect(lines.count == 2)
        #expect(lines[0].hasSuffix("NotesDemo[42] <Error> [com.example.Notes:sync] first"))
        #expect(lines[1].hasSuffix("NotesDemo[7] <Notice> third"))
    }

    @Test func showsAnErrorWhenTheLogCannotBeRead() async {
        let session = ScriptedSession(base: base)
        session.fail(.recentLogs, message: "Log unavailable.")
        let model = LogStreamModel(session: session)
        let task = Task { await model.run() }
        defer { task.cancel() }
        await waitUntil { model.errorMessage != nil }
        #expect(model.errorMessage == "Log unavailable.")
    }
}

import Foundation
import Testing
import TetherDiagnostics
import TetherDiagnosticsTesting

@Suite struct LogsSourceTests {
    static func line(_ number: Int) -> String {
        #"{"eventMessage":"line \#(number)","subsystem":"dev.tether.Tether","timestamp":"2026-12-04 10:00:00.000000+0700"}"#
    }

    func logShowCommand(hours: Int = 24) -> String {
        "log show --style ndjson --info --last \(hours)h --predicate subsystem BEGINSWITH \"dev.tether\" OR process == \"Tether\" OR process == \"tether-mcp\" OR process == \"tether\""
    }

    @Test func usesLogShowWithThePredicateAndSaysSo() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let runner = ScriptedCommandRunner()
        runner.on(logShowCommand(hours: 6), .output((1...3).map(Self.line).joined(separator: "\n") + "\n"))
        var configuration = person.configuration(runner: runner)
        configuration.logHours = 6
        let output = try await collect(LogsSource(), configuration)
        #expect(output.files.map(\.name) == ["logs.txt", "logs.ndjson"])
        #expect(output.files[1].text == (1...3).map(Self.line).joined(separator: "\n") + "\n")
        #expect(output.files[0].text.contains("Method: log show"))
        #expect(output.files[0].text.contains("Lines kept: 3"))
        #expect(output.notes == ["Logs come from log show."])
        #expect(output.metadata["logSource"] == "log show")
        #expect(output.problems.isEmpty)
        let command = try #require(runner.calls.first)
        #expect(command.executable == "/usr/bin/log")
        #expect(command.outputLimit == 5 * 1024 * 1024)
    }

    @Test func keepsTheNewestLinesWithinTheCap() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let runner = ScriptedCommandRunner()
        runner.on(logShowCommand(), .output((1...50).map(Self.line).joined(separator: "\n") + "\n"))
        var configuration = person.configuration(runner: runner)
        configuration.logByteLimit = (Self.line(50).utf8.count + 1) * 10 + 5
        let output = try await collect(LogsSource(), configuration)
        let kept = output.files[1].text.split(separator: "\n").map(String.init)
        #expect(kept.count == 10)
        #expect(kept.first == Self.line(41))
        #expect(kept.last == Self.line(50))
        #expect(output.notes.contains { $0.hasPrefix("Older lines were dropped") })
        #expect(output.files[0].text.contains("Older lines dropped: yes"))
    }

    @Test func fallsBackToOSLogStoreWhenLogShowFails() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let runner = ScriptedCommandRunner()
        runner.on(logShowCommand(), .failure(status: 1, standardError: "log: Cannot run while sandboxed"))
        var configuration = person.configuration(runner: runner)
        configuration.logStore = FakeLogStore(.success([Self.line(1), Self.line(2)]))
        let output = try await collect(LogsSource(), configuration)
        #expect(output.files[1].text == Self.line(1) + "\n" + Self.line(2) + "\n")
        #expect(output.metadata["logSource"] == "OSLogStore (this process only)")
        #expect(output.notes.first?.contains("OSLogStore") == true)
        #expect(output.notes.first?.contains("log show failed (exited with status 1: log: Cannot run while sandboxed)") == true)
        #expect(output.files[0].text.contains("[failed] log show: exited with status 1"))
        #expect(output.problems == ["log show: exited with status 1: log: Cannot run while sandboxed"])
    }

    @Test func aLogShowThatTimesOutFallsBackToo() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let runner = ScriptedCommandRunner()
        runner.on(logShowCommand(), .timedOut)
        var configuration = person.configuration(runner: runner)
        configuration.logStore = FakeLogStore(.success([Self.line(1)]))
        let output = try await collect(LogsSource(), configuration, timeout: .seconds(10))
        #expect(output.metadata["logSource"] == "OSLogStore (this process only)")
        #expect(output.problems == ["log show: timed out after 10 s"])
    }

    @Test func bothFailingLeavesNoLogsAndSaysWhy() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let runner = ScriptedCommandRunner()
        runner.on(logShowCommand(), .cannotStart("no such file"))
        var configuration = person.configuration(runner: runner)
        configuration.logStore = FakeLogStore(.failure(SomeError(message: "store unavailable")))
        let output = try await collect(LogsSource(), configuration)
        #expect(output.files.map(\.name) == ["logs.txt"])
        #expect(output.metadata["logSource"] == "none")
        #expect(output.problems.count == 2)
        #expect(output.files[0].text.contains("[failed] OSLogStore: store unavailable"))
    }

    @Test func canBeLeftOut() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let runner = ScriptedCommandRunner()
        var configuration = person.configuration(runner: runner)
        configuration.includeLogs = false
        let output = try await collect(LogsSource(), configuration)
        #expect(output.skipped)
        #expect(runner.calls.isEmpty)
        #expect(output.metadata["logSource"] == "none")
    }

    @Test func theLiveReaderIsCreatedAndAnswersWithoutThrowingOutOfTheExport() async {
        // It may find nothing, or fail where the log store is closed to this process; it must not crash.
        let reader = OSLogStoreReader()
        _ = try? await reader.lines(since: Date().addingTimeInterval(-60), subsystemPrefix: "dev.tether.tests", processNames: ["tether-diagnostics-tests"])
    }
}

@Suite struct CrashReportSourceTests {
    @Test func keepsTetherReportsNewestTenWithinThirtyDays() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let now = Date(timeIntervalSince1970: 1_764_800_000)
        let day: TimeInterval = 86400
        for index in 0..<12 {
            try person.file(
                "Library/Logs/DiagnosticReports/Tether-2026-11-\(10 + index)-101010.ips", "Tether crash \(index) in /Users/x",
                modified: now.addingTimeInterval(-Double(index + 1) * day))
        }
        try person.file("Library/Logs/DiagnosticReports/tether-mcp_2026-11-30-1.crash", "mcp crash", modified: now.addingTimeInterval(-0.5 * day))
        try person.file("Library/Logs/DiagnosticReports/Safari-2026-11-30.ips", "not ours", modified: now)
        try person.file("Library/Logs/DiagnosticReports/TetherSomethingElse-1.ips", "not ours either", modified: now)
        try person.file("Library/Logs/DiagnosticReports/Tether-ancient.ips", "too old", modified: now.addingTimeInterval(-31 * day))
        let output = try await collect(CrashReportsSource(), person.configuration(runner: ScriptedCommandRunner(), now: now))
        let names = output.files.map(\.name)
        #expect(names.first == "crash-reports.txt")
        let reports = names.dropFirst()
        #expect(reports.count == 10)
        #expect(reports.contains("crash-reports/tether-mcp_2026-11-30-1.crash"))
        #expect(reports.contains("crash-reports/Tether-2026-11-10-101010.ips"))  // the 10th newest (index 0)
        #expect(!reports.contains("crash-reports/Tether-2026-11-21-101010.ips"))  // the 11th/12th newest are dropped
        #expect(!names.contains { $0.contains("Safari") || $0.contains("SomethingElse") || $0.contains("ancient") })
        #expect(output.files[1].text.hasPrefix("mcp crash") || output.files[1].text.hasPrefix("Tether crash"))
    }

    @Test func removesFieldsThatIdentifyTheMacOrTheDeveloper() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let ips = """
            {"app_name":"Tether","timestamp":"2026-12-03 10:10:10.00 +0000","name":"Tether"}
            {
              "crashReporterKey" : "0A1B2C3D-0000-1111-2222-333344445555",
              "codeSigningTeamID" : "ABCDE12345",
              "sleepWakeUUID" : "11111111-2222-3333-4444-555555555555",
              "bootSessionUUID":"66666666-7777-8888-9999-000000000000",
              "procName" : "Tether",
              "exception" : {"type" : "EXC_BREAKPOINT"}
            }
            """
        let crash = """
            Process:               tether-mcp [4242]
            CrashReporter Key:     0A1B2C3D00001111222233334444555566667777
            Sleep/Wake UUID:       11111111-2222-3333-4444-555555555555
            Exception Type:        EXC_CRASH (SIGABRT)
            """
        try person.file("Library/Logs/DiagnosticReports/Tether-2026-12-03-101010.ips", ips, modified: Date())
        try person.file("Library/Logs/DiagnosticReports/tether-mcp_2026-12-03.crash", crash, modified: Date())
        let output = try await collect(CrashReportsSource(), person.configuration(runner: ScriptedCommandRunner(), now: Date()))
        let all = joined(output)
        for value in ["0A1B2C3D", "ABCDE12345", "11111111-2222", "66666666-7777"] {
            #expect(!all.contains(value), "\(value)")
        }
        #expect(all.contains(#""codeSigningTeamID" : "<removed>""#))
        #expect(all.contains(#""bootSessionUUID":"<removed>""#))
        #expect(all.contains("CrashReporter Key:     <removed>"))
        #expect(all.contains("EXC_BREAKPOINT") && all.contains("EXC_CRASH (SIGABRT)") && all.contains(#""procName" : "Tether""#))
    }

    @Test func noFolderIsNotAFailure() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let output = try await collect(CrashReportsSource(), person.configuration(runner: ScriptedCommandRunner()))
        #expect(joined(output).contains("No crash report folder."))
        #expect(output.problems.isEmpty)
    }

    @Test func recognisesProcessNamesByPrefixAndDelimiter() async throws {
        let names = ["Tether", "tether-mcp", "tether"]
        let matching = ["Tether-2026-12-03-194438.ips", "tether-agent-demo-2026.ips", "Tether_2026-12-03.crash", "tether.diag"]
        let other = ["Tethering-1.ips", "Tether-1.txt", "Safari-1.ips"]
        for name in matching { #expect(try await Self.matches(name, names), "\(name)") }
        for name in other { #expect(try await !Self.matches(name, names), "\(name)") }
    }

    /// Asks the source about one file name: a report folder with just that file.
    static func matches(_ name: String, _ processNames: [String]) async throws -> Bool {
        let person = try SyntheticPerson()
        defer { person.remove() }
        try person.file("Library/Logs/DiagnosticReports/\(name)", "x", modified: Date())
        var configuration = person.configuration(runner: ScriptedCommandRunner(), now: Date())
        configuration.processNames = processNames
        let output = try await collect(CrashReportsSource(), configuration)
        return output.files.count > 1
    }
}

@Suite struct TetherFilesSourceTests {
    @Test func listsNamesSizesAndDatesButNotContentsOrNetworkFolders() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let modified = Date(timeIntervalSince1970: 1_764_000_000)
        try person.file("Library/Application Support/Tether/prefs.json", "SECRET-CONTENT", modified: modified)
        try person.file("Library/Application Support/Tether/Recordings/clip.mov", String(repeating: "x", count: 2048), modified: modified)
        try person.file("Library/Application Support/Tether/Network/capture-1/flows.har", "HAR-CONTENT")
        try person.file("Library/Application Support/Tether/network/x.har", "HAR-CONTENT")
        let output = try await collect(TetherFilesSource(), person.configuration(runner: ScriptedCommandRunner()))
        let text = joined(output)
        #expect(text.contains("prefs.json  file  14 bytes  2025-11-24T16:00:00Z"))
        #expect(text.contains("Recordings/clip.mov  file  2.0 KB"))
        #expect(!text.contains("SECRET-CONTENT"))
        #expect(!text.contains("flows.har") && !text.contains("x.har"))
        #expect(text.contains("Not listed (network captures): Tether/Network/"))
        #expect(text.contains("2 files, 2.0 KB."))
    }

    @Test func aMissingFolderIsSaidNotFailed() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let output = try await collect(TetherFilesSource(), person.configuration(runner: ScriptedCommandRunner()))
        #expect(joined(output).contains("The folder does not exist"))
        #expect(output.problems.isEmpty)
    }
}

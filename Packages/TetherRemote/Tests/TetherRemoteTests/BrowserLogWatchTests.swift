import Foundation
import Testing
import TetherCore
import TetherCoreTesting
@testable import TetherRemoteHost

@Suite(.timeLimit(.minutes(1)))
struct BrowserLogWatchTests {
    private let watch = BrowserLogWatch(lifetime: .milliseconds(300))
    private let access = SessionAccessGrant()
    private let tools = SessionAccessGrant()
    private let request = BrowserLogWatch.Request(watch: UUID(), process: "Notes", level: "info", seconds: 60)
    private let session = FakeSession(device: DeviceDescriptor(
        id: DeviceID("sim"), name: "Test", kind: .simulator, platform: .iOS,
        osVersion: "26", modelName: "Test", state: .booted, backendID: "fake"))

    private func read(on other: BrowserLogWatch? = nil) async throws -> String {
        try await (other ?? watch).read(request, session: session, access: access, tools: tools)
    }

    private func emit(_ message: String, pid: Int32 = 42, process: String = "Notes", level: LogLevel = .info) {
        session.appendLog(LogEntry(date: Date(), level: level, process: process, processID: pid, message: message))
    }

    @Test func filterRejectsUnsafeProcessesAndInvalidWindows() throws {
        for identifier in ["", "org.notes\n", "org/notes", String(repeating: "a", count: 256)] {
            var invalid = request
            invalid.bundleID = identifier
            #expect(throws: RemoteToolRefusal.self) { try invalid.filter() }
        }
        #expect(try request.filter().process == "Notes")
        for name in ["", " ", "Notes/Debug", "Notes\nDemo", String(repeating: "a", count: 256)] {
            let bad = BrowserLogWatch.Request(watch: UUID(), process: name, level: "info", seconds: 60)
            #expect(throws: RemoteToolRefusal.self) { try bad.filter() }
        }
        for seconds in [0, -1, 1801] {
            let bad = BrowserLogWatch.Request(watch: UUID(), process: "Notes", level: "info", seconds: seconds)
            #expect(throws: RemoteToolRefusal.self) { try bad.filter() }
        }
    }

    @Test func silentRunsReportInitialStateReplacementExitAndReopen() async throws {
        let monitor = BrowserLogWatch(sampleInterval: .milliseconds(20))
        let target = BrowserLogWatch.Request(watch: UUID(), process: "Notes", level: "error", seconds: 60, bundleID: "org.notes")
        func events(_ pid: Int32?) async throws -> [String] {
            session.setApps([AppInfo(bundleID: "org.notes.other", name: "Notes", processID: 80),
                             AppInfo(bundleID: "org.notes", name: "Notes", processID: pid)])
            let text = try await monitor.read(target, session: session, access: access, tools: tools)
            let payload = try #require(JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
            let entries = try #require(payload["entries"] as? [[String: Any]])
            return try entries.map { entry in
                let event = try #require(entry["event"] as? String)
                let process = try #require(entry["pid"] as? Int)
                return "\(event):\(process)"
            }
        }
        #expect(try await events(42) == ["running:42"])
        #expect(try await events(43) == ["exited:42", "started:43"])
        #expect(try await events(nil) == ["exited:43"])
        #expect(try await events(43) == ["started:43"])
        await monitor.stop()
    }

    @Test func streamSurvivesBetweenCallsWithoutRepeatingOrMixingProcesses() async throws {
        async let first = read()
        try await Task.sleep(for: .milliseconds(80))
        emit("private", process: "Other")
        emit("debug", level: .debug)
        emit("opening")
        let initial = try await first
        #expect(initial.contains("opening"))
        #expect(!initial.contains("private"))
        #expect(!initial.contains("debug"))
        emit("reopened", pid: 76)
        var stale = BrowserLogWatch.Request(watch: UUID(), process: "Notes", level: "info", seconds: 60)
        stale.stop = true
        _ = try await watch.read(stale, session: session, access: access, tools: tools)
        let next = try await read()
        #expect(next.contains("reopened"))
        #expect(!next.contains("opening"))
        let json = try #require(JSONSerialization.jsonObject(with: Data(next.utf8)) as? [String: Any])
        let entries = try #require(json["entries"] as? [[String: Any]])
        #expect(entries.first?["pid"] as? Int == 76)
        #expect(entries.first?["category"] is NSNull)
        await watch.stop()
    }

    @Test(arguments: [true, false]) func revokingEitherGrantRejectsPendingData(revokeAccess: Bool) async throws {
        let pending = Task { try await read() }
        try await Task.sleep(for: .milliseconds(80))
        emit("do not deliver")
        (revokeAccess ? access : tools).revoke()
        await #expect(throws: RemoteToolRefusal.self) { try await pending.value }
        await #expect(throws: RemoteToolRefusal.self) { try await read() }
    }

    @Test func oversizedBurstsAreBoundedAndAbandonedWatchesExpire() async throws {
        let watch = BrowserLogWatch(lifetime: .milliseconds(20))
        async let pending = read(on: watch)
        try await Task.sleep(for: .milliseconds(80))
        for _ in 0..<32 { emit(String(repeating: "x", count: 4096)) }
        let batch = try await pending
        #expect(batch.utf8.count < 65536)
        #expect(!batch.contains(#""omitted":0"#))
        try await HostSessionsTests.eventuallyAsync("the abandoned watch to expire") { await !watch.isWatching }
        emit("after expiry")
        async let renewed = read(on: watch)
        try await Task.sleep(for: .milliseconds(80))
        emit("fresh")
        let result = try await renewed
        #expect(result.contains("fresh"))
        #expect(!result.contains("after expiry"))
        await watch.stop()
    }
}

import Darwin
import Foundation
import Testing
import TetherDiagnostics

@Suite struct ProcessRunnerTests {
    let runner = ProcessRunner()

    @Test func runsACommandAndCapturesBothStreams() async {
        let result = await runner.run(Command("/bin/sh", ["-c", "echo out; echo err >&2; exit 3"]))
        #expect(result.exitStatus == 3)
        #expect(result.standardOutput == "out\n")
        #expect(result.standardError == "err\n")
        #expect(!result.timedOut)
        #expect(result.launchError == nil)
    }

    @Test func aMissingExecutableIsALaunchError() async {
        let result = await runner.run(Command("/nonexistent/tool", []))
        #expect(result.exitStatus == nil)
        #expect(result.launchError != nil)
    }

    @Test func stopsACommandThatTakesTooLong() async throws {
        let started = Date()
        let result = await runner.run(Command("/bin/sh", ["-c", "echo $$; exec sleep 30"], timeout: .milliseconds(400)))
        #expect(result.timedOut)
        #expect(result.exitStatus == nil)
        #expect(Date().timeIntervalSince(started) < 5)
        // The process it started is gone.
        let pid = try #require(Int32(result.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)))
        #expect(kill(pid, 0) != 0)
    }

    @Test func cancellingTheTaskStopsTheProcess() async throws {
        let started = Date()
        let task = Task { await runner.run(Command("/bin/sh", ["-c", "echo $$; exec sleep 30"], timeout: .seconds(60))) }
        try await Task.sleep(for: .milliseconds(400))
        task.cancel()
        let result = await task.value
        #expect(Date().timeIntervalSince(started) < 10)
        #expect(result.exitStatus != 0)
        let pid = try #require(Int32(result.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)))
        #expect(kill(pid, 0) != 0)
    }

    @Test func keepsOnlyTheNewestOutput() async {
        let result = await runner.run(Command("/usr/bin/seq", ["1", "200000"], outputLimit: 1000))
        #expect(result.truncated)
        #expect(result.standardOutput.utf8.count <= 1000)
        #expect(result.standardOutput.hasSuffix("200000\n"))
    }

    @Test func displayDropsTheFolder() {
        #expect(Command("/usr/bin/xcrun", ["simctl", "list", "-j"]).display == "xcrun simctl list -j")
    }
}

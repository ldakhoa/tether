import Testing
import TetherCore

@testable import TetherSimulator

struct SimulatorSandboxLaunchTests {
    private let app = "com.example.Sample"
    private let missing = DeviceError.operationFailed(
        #"FBSOpenApplicationServiceErrorDomain: NotFound ("Application "com.example.Sample" is unknown to FrontBoard")."#)

    @Test func aMissedInstallationRefreshesOnlyTheSelectedHomeScreenAndRetriesOnce() async throws {
        var events = [String]()
        let result = try await SimulatorSandbox.launch(app, sandboxed: true) {
            events.append("launch")
            if events.count == 1 { throw missing }
            return ProcessOutput(status: 0, standardOutput: "started", standardError: "")
        } installed: {
            events.append("installed")
            return true
        } refresh: {
            events.append("refresh")
        }
        #expect(events == ["launch", "installed", "refresh", "launch"])
        #expect(result.standardOutput == "started")
    }

    @Test func aSecondFailureIsFinal() async {
        var attempts = 0
        var refreshes = 0
        await #expect(throws: missing) {
            try await SimulatorSandbox.launch(app, sandboxed: true) {
                attempts += 1
                throw missing
            } installed: { true } refresh: { refreshes += 1 }
        }
        #expect(attempts == 2)
        #expect(refreshes == 1)
    }

    @Test func aRealRefusalOrAnAbsentAppLeavesTheHomeScreenAlone() async {
        for (bundle, sandboxed, installed, error) in [
            (app, false, true, missing),
            (app, true, false, missing),
            ("com.example.Other", true, true, missing),
            (app, true, true, DeviceError.operationFailed("FBSOpenApplicationServiceErrorDomain: request denied")),
            (app, true, true, DeviceError.timedOut("launch")),
        ] {
            var attempts = 0
            await #expect(throws: error) {
                try await SimulatorSandbox.launch(bundle, sandboxed: sandboxed) {
                    attempts += 1
                    throw error
                } installed: { installed } refresh: { Issue.record("Unexpected refresh") }
            }
            #expect(attempts == 1)
        }
    }

    @Test func anotherBootOrAnUnverifiedLauncherCannotRefreshTheHomeScreen() {
        var boot = SimulatorBootState.Record(bootTime: "first")
        boot.sandboxPorts = []
        #expect(!boot.permitsHomeScreenRefresh(for: "first"))
        boot.checkedLauncher = .init(pid: 123, seconds: 10, microseconds: 2)
        #expect(boot.permitsHomeScreenRefresh(for: "first"))
        #expect(!boot.permitsHomeScreenRefresh(for: "second"))
        #expect(!boot.permitsHomeScreenRefresh(for: nil))
        #expect(!boot.verified(for: nil).permitsHomeScreenRefresh(for: "first"))
        boot.sandboxPorts = nil
        #expect(!boot.permitsHomeScreenRefresh(for: "first"))
    }

    @Test func aFailedRefreshStopsTheLaunch() async {
        var attempts = 0
        let failure = DeviceError.operationFailed("Home screen unavailable")
        await #expect(throws: failure) {
            try await SimulatorSandbox.launch(app, sandboxed: true) {
                attempts += 1
                throw missing
            } installed: { true } refresh: { throw failure }
        }
        #expect(attempts == 1)
    }

    @Test func cancellationDuringRefreshDoesNotLaunchAgain() async {
        let task = Task {
            var attempted = false
            return try await SimulatorSandbox.launch(app, sandboxed: true) {
                #expect(!attempted)
                attempted = true
                throw missing
            } installed: { true } refresh: {
                withUnsafeCurrentTask { $0?.cancel() }
            }
        }
        await #expect(throws: CancellationError.self) { try await task.value }
    }
}

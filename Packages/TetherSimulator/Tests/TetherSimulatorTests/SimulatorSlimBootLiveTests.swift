import Foundation
import Testing
import TetherCore

@testable import TetherSimulator

/// Shuts the device in `TETHER_SIM_UDID` down and boots it slim, then full. The other live suites
/// use the same device at the same time, so this one only runs with `TETHER_SIM_SLIM_TESTS=1` as
/// well, on its own (`--filter SimulatorSlimBootLiveTests`). The device must be an iPhone on a
/// runtime in `SimulatorSlimBoot.measuredRuntimes`.
@Suite(
    .enabled(
        if: LiveSimulator.enabled && LiveSimulator.udid != nil && ProcessInfo.processInfo.environment["TETHER_SIM_SLIM_TESTS"] == "1",
        "set TETHER_SIM_SLIM_TESTS=1 as well to reboot the test simulator"))
struct SimulatorSlimBootLiveTests {
    @Test func aSlimBootLeavesServicesOffForThatBootOnly() async throws {
        let id = DeviceID(try #require(LiveSimulator.udid))
        let backend = SimulatorBackend()
        let store = SimulatorSlimBoot.storeURL(udid: id.rawValue)
        try await backend.shutdown(id)
        let before = FileManager.default.contents(atPath: store.path)

        try await backend.boot(id, options: BootOptions(slim: true))
        var device = try #require(try await SimulatorBackend().devices().first { $0.id == id })
        #expect(device.state == .booted)
        #expect(device.isSlim)
        #expect(FileManager.default.contents(atPath: store.path) == before)  // Xcode's next boot is full
        #expect(try await runningLabels(id).isDisjoint(with: SimulatorSlimBoot.disabledServices))
        let session = try await backend.openSimulatorSession(for: id)
        #expect(try await session.uiTree().flattened().contains { $0.label != nil })
        await session.invalidate()

        try await backend.shutdown(id)
        try await backend.boot(id)
        device = try #require(try await SimulatorBackend().devices().first { $0.id == id })
        #expect(!device.isSlim)
        #expect(!SimulatorSlimBoot.isCanaryDisabled(printDisabledOutput: try await printDisabled(id)))
        #expect(try await runningLabels(id).contains(SimulatorSlimBoot.canary))
    }

    private func launchctl(_ id: DeviceID, _ arguments: [String]) async throws -> String {
        let simctl = try await SimulatorBackend().simctlOrThrow()
        return try await simctl.check(["spawn", id.rawValue, "launchctl"] + arguments, operation: "launchctl").standardOutput
    }

    private func printDisabled(_ id: DeviceID) async throws -> String {
        try await launchctl(id, ["print-disabled", "system"])
    }

    /// Labels of jobs that have a process (`launchctl list` rows whose PID is not "-").
    private func runningLabels(_ id: DeviceID) async throws -> Set<String> {
        let rows = try await launchctl(id, ["list"]).split(separator: "\n").dropFirst()
        return Set(rows.compactMap { row in
            let fields = row.split(separator: "\t")
            return fields.count == 3 && fields[0] != "-" ? String(fields[2]) : nil
        })
    }
}

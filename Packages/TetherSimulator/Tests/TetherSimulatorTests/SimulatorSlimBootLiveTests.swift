import Foundation
import Testing
import TetherCore

@testable import TetherSimulator

/// Shuts the device in `TETHER_SIM_UDID` down and boots it again with a slim request. The other
/// live suites use the same device at the same time, so this one only runs with
/// `TETHER_SIM_SLIM_TESTS=1` as well, on its own (`--filter SimulatorSlimBootLiveTests`).
@Suite(
    .enabled(
        if: LiveSimulator.enabled && LiveSimulator.udid != nil && ProcessInfo.processInfo.environment["TETHER_SIM_SLIM_TESTS"] == "1",
        "set TETHER_SIM_SLIM_TESTS=1 as well to reboot the test simulator"))
struct SimulatorSlimBootLiveTests {
    @Test func aSlimRequestBootsNormallyAndIsNotReportedSlim() async throws {
        let id = DeviceID(try #require(LiveSimulator.udid))
        let backend = SimulatorBackend()
        try await backend.shutdown(id)
        try await backend.boot(id, options: BootOptions(slim: true))
        let device = try #require(try await SimulatorBackend().devices().first { $0.id == id })
        #expect(device.state == .booted)
        #expect(!device.isSlim)
        let session = try await backend.openSimulatorSession(for: id)
        #expect(try await session.uiTree().flattened().contains { $0.label != nil })
        await session.invalidate()
    }
}

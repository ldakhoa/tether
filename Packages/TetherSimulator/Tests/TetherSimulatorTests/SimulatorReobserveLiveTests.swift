import Foundation
import Synchronization
import Testing
import TetherCore

@testable import TetherSimulator

/// After a restarted simulator service the device list is observed on the new connection: a
/// change made after `dropConnection()` still arrives, though the old connection's notifications
/// stopped. On the test's own simulator, which is renamed and renamed back; the service itself
/// is never ended here.
@Suite(
    .serialized,
    .enabled(if: LiveSimulator.enabled && LiveSimulator.udid != nil, "set TETHER_SIM_TESTS=1 and TETHER_SIM_UDID to a TetherTest simulator"))
struct SimulatorReobserveLiveTests {
    @Test func aChangeAfterTheConnectionIsReplacedStillArrives() async throws {
        let udid = try #require(LiveSimulator.udid)
        let backend = LiveSimulator.backend()
        let original = try #require(try await backend.devices().first { $0.id.rawValue == udid }).name
        try #require(original.hasPrefix("TetherTest-"), "Only a TetherTest simulator is renamed.")
        let renamed = original + "-Renamed"
        let lists = Mutex<[[DeviceDescriptor]]>([])
        let stream = backend.deviceChanges()
        let reader = Task { for await list in stream { lists.withLock { $0.append(list) } } }
        defer { reader.cancel() }
        try await until { !lists.withLock { $0 }.isEmpty }

        // The old service's notifications end, as they do when it dies.
        let stopOld = try await backend.stopNotificationsOfCurrentSet()
        backend.dropConnection()
        stopOld()
        let simctl = try await backend.simctlOrThrow()
        try await simctl.check(["rename", udid, renamed], operation: "to rename the test simulator")
        let arrived = (try? await until {
            lists.withLock { $0.last?.contains { $0.id.rawValue == udid && $0.name == renamed } == true }
        }) != nil
        _ = try? await simctl.check(["rename", udid, original], operation: "to rename it back")
        #expect(arrived, "The rename after the new connection did not arrive.")
    }

    private func until(_ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(20)
        while !condition() {
            guard ContinuousClock.now < deadline else { throw DeviceError.operationFailed("Timed out.") }
            try await Task.sleep(for: .milliseconds(100))
        }
    }
}

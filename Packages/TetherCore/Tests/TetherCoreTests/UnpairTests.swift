import Foundation
import Testing
import TetherCore
import TetherCoreTesting

@Suite struct UnpairTests {
    private func device(
        _ id: String, kind: DeviceKind = .physical, platform: DevicePlatform = .iOS,
        state: DeviceState = .booted, reason: String? = nil
    ) -> DeviceDescriptor {
        DeviceDescriptor(
            id: DeviceID(id), name: "Test \(id)", kind: kind, platform: platform, osVersion: "27.1",
            modelName: "Model", state: state, backendID: "fake", unavailabilityReason: reason
        )
    }

    private func makeBackend() -> FakeBackend {
        FakeBackend(devices: [
            device("PHONE"),
            device("PAD", platform: .iPadOS, state: .unavailable, reason: "Locked since it restarted."),
            device("STRANGER", state: .unavailable, reason: DeviceDescriptor.notPairedReason),
            device("WATCH", platform: .watchOS),
            device("SIM", kind: .simulator),
            device("EMU", kind: .emulator, platform: .android),
        ])
    }

    @Test func onlyAPairedRealIPhoneOrIPadCanBeUnpaired() {
        #expect(device("a").canBeUnpaired)
        #expect(device("a", platform: .iPadOS).canBeUnpaired)
        // Paired but not usable right now: still paired.
        #expect(device("a", state: .unavailable, reason: "Not connected: connect it with a cable.").canBeUnpaired)
        #expect(!device("a", state: .unavailable, reason: DeviceDescriptor.notPairedReason).canBeUnpaired)
        #expect(!device("a", platform: .watchOS).canBeUnpaired)
        #expect(!device("a", platform: .tvOS).canBeUnpaired)
        #expect(!device("a", kind: .simulator).canBeUnpaired)
        #expect(!device("a", kind: .emulator, platform: .android).canBeUnpaired)
    }

    @Test func notPairedIsAboutRealDevicesWithThePairingReason() {
        #expect(device("a", state: .unavailable, reason: DeviceDescriptor.notPairedReason).isNotPaired)
        #expect(!device("a", state: .unavailable, reason: "Locked").isNotPaired)
        #expect(!device("a", kind: .simulator, state: .unavailable, reason: DeviceDescriptor.notPairedReason).isNotPaired)
        // The sentence names the fix, as the Rust model's does.
        #expect(DeviceDescriptor.notPairedReason.contains("cable"))
        #expect(DeviceDescriptor.notPairedReason.contains("Trust"))
    }

    @Test func theSessionIsClosedBeforeTheBackendUnpairs() async throws {
        let backend = makeBackend()
        let registry = DeviceRegistry(backends: [backend])
        _ = await registry.refresh()
        let session = try await registry.session(for: "PHONE")
        let fake = try #require(session as? FakeSession)
        #expect(!fake.isInvalidated)

        try await registry.unpairDevice("PHONE")

        // The backend saw a closed session when it was asked.
        #expect(backend.unpairings == [FakeBackend.Unpairing(id: "PHONE", sessionWasClosed: true)])
        #expect(fake.isInvalidated)
    }

    @Test func afterUnpairingTheDeviceListsAsNotPaired() async throws {
        let backend = makeBackend()
        let registry = DeviceRegistry(backends: [backend])
        _ = await registry.refresh()

        try await registry.unpairDevice("PAD")

        let listed = try #require(await registry.devices().first { $0.id == "PAD" })
        #expect(listed.state == .unavailable)
        #expect(listed.unavailabilityReason == DeviceDescriptor.notPairedReason)
        #expect(listed.isNotPaired)
        #expect(!listed.canBeUnpaired)
        // The others are as they were.
        #expect(await registry.devices().first { $0.id == "PHONE" }?.canBeUnpaired == true)
    }

    @Test func aDeviceWithoutASessionIsUnpairedToo() async throws {
        let backend = makeBackend()
        let registry = DeviceRegistry(backends: [backend])
        _ = await registry.refresh()
        try await registry.unpairDevice("PAD")
        #expect(backend.unpairings == [FakeBackend.Unpairing(id: "PAD", sessionWasClosed: nil)])
    }

    @Test(arguments: ["STRANGER", "SIM", "EMU", "WATCH"])
    func whatCannotBeUnpairedIsRefused(id: String) async throws {
        let backend = makeBackend()
        let registry = DeviceRegistry(backends: [backend])
        _ = await registry.refresh()
        let before = await registry.devices().first { $0.id == DeviceID(id) }
        await #expect(throws: DeviceError.self) { try await registry.unpairDevice(DeviceID(id)) }
        // Nothing changed.
        #expect(await registry.devices().first { $0.id == DeviceID(id) } == before)
    }

    @Test func aFailureReachesTheCallerAndLeavesTheDevicePaired() async throws {
        let backend = makeBackend()
        backend.failUnpairing(with: .operationFailed("Could not unpair Test PHONE: it is not reachable."))
        let registry = DeviceRegistry(backends: [backend])
        _ = await registry.refresh()
        await #expect(throws: DeviceError.operationFailed("Could not unpair Test PHONE: it is not reachable.")) {
            try await registry.unpairDevice("PHONE")
        }
        #expect(await registry.devices().first { $0.id == "PHONE" }?.canBeUnpaired == true)
    }

    @Test func aBackendThatCannotUnpairSaysSo() async throws {
        // A backend that does not implement unpairing gets the default.
        final class Plain: DeviceBackend {
            let id = "plain"
            let displayName = "Plain"
            func devices() async throws -> [DeviceDescriptor] { [] }
            func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { AsyncStream { $0.finish() } }
            func openSession(for id: DeviceID) async throws -> any DeviceSession { throw DeviceError.unsupported("sessions") }
        }
        await #expect(throws: DeviceError.unsupported("unpairing")) {
            try await Plain().unpairDevice("any")
        }
    }

    @Test func anUnknownDeviceIsNotFound() async throws {
        let registry = DeviceRegistry(backends: [makeBackend()])
        _ = await registry.refresh()
        await #expect(throws: DeviceError.self) { try await registry.unpairDevice("NOPE") }
    }
}

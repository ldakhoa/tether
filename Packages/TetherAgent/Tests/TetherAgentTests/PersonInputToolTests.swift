import Foundation
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting

/// A person's own input, counted in Swift, reaches the core's check of a tap by coordinates.
@Suite("Person input")
struct PersonInputToolTests {
    /// Its own device: the count is kept for the whole process, and other suites run beside this one.
    private static let device = DeviceDescriptor(
        id: "TEST-SHARED", name: "Shared Pixel", kind: .emulator, platform: .android, osVersion: "10",
        modelName: "Pixel 5", modelIdentifier: nil, state: .booted, backendID: "fake"
    )

    @Test func aTapByCoordinatesIsRefusedOnceAPersonUsedTheDevice() async throws {
        let fixture = Fixture(registryBackends: { _ in [FakeBackend(devices: [Self.device])] })
        let client = try await fixture.started()
        defer { client.close() }
        let tap: JSON = ["device": "TEST-SHARED", "x": 100, "y": 150]

        _ = try await client.call("screenshot", ["device": "TEST-SHARED"])
        let first = try await client.call("tap", tap)
        #expect(!first.isError, "\(first.text)")

        PersonInput.shared.note(Self.device.id)
        let refused = try await client.call("tap", tap)
        #expect(refused.isError && refused.text.contains("screen_changed"), "\(refused.text)")

        _ = try await client.call("screenshot", ["device": "TEST-SHARED"])
        let again = try await client.call("tap", tap)
        #expect(!again.isError, "\(again.text)")
    }
}

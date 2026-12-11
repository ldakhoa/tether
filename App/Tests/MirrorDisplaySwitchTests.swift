import Foundation
import Testing
import TetherCore
import TetherCoreTesting
@testable import Tether

/// A real iPhone's mirror changes displays when its cable goes in (screenshots to the live USB
/// stream) or comes out. The window shows whichever display the session reports now.
@MainActor
struct MirrorDisplaySwitchTests {
    @Test func theMirrorFollowsADisplaySwitchOnADeviceThatDoesNotFold() async throws {
        let device = DeviceDescriptor(
            id: "00000000-0000-0000-0000-00000000A001", name: "Test iPhone", kind: .physical, platform: .iOS, osVersion: "27.0",
            modelName: "iPhone", state: .booted, backendID: "test", connection: .wifi)
        let registry = DeviceRegistry(backends: [FakeBackend(id: "test", devices: [device])])
        _ = await registry.refresh()
        let session = try #require(try await registry.session(for: device.id) as? FakeSession)
        session.makeDisplaySwitchable()
        let mirror = MirrorModel(device: device, registry: registry)
        mirror.connect()
        try await waitUntil { mirror.phase == .live }
        #expect(mirror.display === session.fakeDisplay)

        let live = FakeDisplay(pixelSize: CGSize(width: 804, height: 1748), scale: 2)
        session.switchDisplay(to: live)
        try await waitUntil { mirror.display === live }
        #expect(mirror.capabilities == session.capabilities)
        #expect(mirror.phase == .live)
    }

    private func waitUntil(_ condition: () -> Bool) async throws {
        for _ in 0..<300 where !condition() {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(condition())
    }
}

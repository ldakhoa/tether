import Testing
import TetherCore
import TetherCoreTesting

/// `openedSession(for:)` reads a device's shared session without opening one, for state that
/// only matters while the device is in use (the test runner on a real device, say).
@Suite struct OpenedSessionTests {
    @Test func itNeverOpensASession() async throws {
        let device = DeviceDescriptor(
            id: DeviceID("SIM-1"), name: "Test iPhone", kind: .simulator, platform: .iOS, osVersion: "27.0",
            modelName: "iPhone 17", state: .booted, backendID: "fake"
        )
        let registry = DeviceRegistry(backends: [FakeBackend(devices: [device])])
        _ = await registry.refresh()
        #expect(await registry.openedSession(for: device.id) == nil)
        let session = try await registry.session(for: device.id)
        #expect(await registry.openedSession(for: device.id) === session)
        await registry.closeSession(for: device.id)
        #expect(await registry.openedSession(for: device.id) == nil)
    }
}

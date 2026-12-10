import Testing
import TetherCore
@testable import Tether

struct DeviceDebugActionsTests {
    private func device(_ kind: DeviceKind, _ platform: DevicePlatform) -> DeviceDescriptor {
        DeviceDescriptor(
            id: DeviceID("00000000-0000-0000-0000-00000000A001"), name: "Test Device", kind: kind, platform: platform,
            osVersion: "26.0", modelName: "Test Device", state: .booted, backendID: "test"
        )
    }

    @Test func memoryWarningsAndMediaAreOfferedForSimulatorsAndAndroid() {
        #expect(DeviceDebugActions.offered(for: device(.simulator, .iOS)))
        #expect(DeviceDebugActions.offered(for: device(.simulator, .watchOS)))
        #expect(DeviceDebugActions.offered(for: device(.emulator, .android)))
        #expect(DeviceDebugActions.offered(for: device(.physical, .android)))
        #expect(!DeviceDebugActions.offered(for: device(.physical, .iOS)))
    }
}

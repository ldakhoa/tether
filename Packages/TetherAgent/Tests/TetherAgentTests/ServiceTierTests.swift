import Testing
import TetherCore
import TetherCoreTesting

@testable import TetherAgent

struct ServiceTierTests {
    @Test func exactProfileSurvivesTheBridgeButNotTheNextBoot() async throws {
        let backend = FakeBackend()
        let registry = DeviceRegistry(backends: [backend])
        let host = RegistryDeviceHost(registry: registry)
        await registry.refresh()
        let stock = #"{"name":"stock","keep":[]}"#
        let slim = #"{"name":"slim","keep":["contacts","push"]}"#
        let reordered = #"{"name":"slim","keep":["push","contacts"]}"#
        let tablet = "FAKE-IPAD"
        #expect(try await host.servicesMatch(deviceId: "FAKE-IPHONE", profile: stock, running: true))
        #expect(try await !host.servicesMatch(deviceId: tablet, profile: slim, running: false))
        try await host.bootWithServices(deviceId: tablet, profile: slim)
        #expect(backend.bootOptions[DeviceID(tablet)] == BootOptions(serviceTier: .init(.slim, keep: [.push, .contacts])))
        #expect(try await host.servicesMatch(deviceId: tablet, profile: reordered, running: true))
        #expect(try await !host.servicesMatch(deviceId: tablet, profile: stock, running: true))
        #expect(try await !host.servicesMatch(deviceId: tablet, profile: #"{"name":"slim","keep":[]}"#, running: true))
        try await host.shutdown(deviceId: tablet)
        try await host.boot(deviceId: tablet)
        #expect(try await host.servicesMatch(deviceId: tablet, profile: stock, running: true))
        #expect(try await !host.servicesMatch(deviceId: tablet, profile: slim, running: true))
    }

    @Test func invalidOrChangedTargetsNeverReceiveBootOptions() async {
        var devices = FakeBackend.sampleDevices()
        devices[1].osVersion = "18.4.1"
        let backend = FakeBackend(devices: devices)
        let registry = DeviceRegistry(backends: [backend])
        let host = RegistryDeviceHost(registry: registry)
        await registry.refresh()
        for device in ["FAKE-PHONE", "FAKE-IPAD", "FAKE-IPHONE", "Fake iPhone", "missing"] {
            await #expect(throws: (any Error).self) {
                try await host.bootWithServices(deviceId: device, profile: #"{"name":"slim","keep":[]}"#)
            }
        }
        await #expect(throws: (any Error).self) {
            _ = try await host.servicesMatch(deviceId: "FAKE-IPHONE", profile: #"{"name":"slim","keep":["other"]}"#, running: true)
        }
        #expect(backend.bootOptions.isEmpty)
    }
}

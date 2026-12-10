import Foundation
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting

/// Edit… and Duplicate… reach a device's backend through the registry, which lists the result.
struct EmulatorEditingTests {
    private func registry() async -> (DeviceRegistry, FakeBackend) {
        let backend = FakeBackend(devices: [
            DeviceDescriptor(
                id: "Test_Pixel", name: "Test Pixel", kind: .emulator, platform: .android, osVersion: "15",
                modelName: "Pixel 9", state: .shutdown, backendID: "fake"),
            DeviceDescriptor(
                id: "Running_Pixel", name: "Running Pixel", kind: .emulator, platform: .android, osVersion: "15",
                modelName: "Pixel 9", state: .booted, backendID: "fake"),
            DeviceDescriptor(
                id: "SIM", name: "Test iPhone", kind: .simulator, platform: .iOS, osVersion: "26.3",
                modelName: "iPhone", state: .shutdown, backendID: "fake"),
        ])
        let registry = DeviceRegistry(backends: [backend])
        await registry.refresh()
        return (registry, backend)
    }

    @Test func editingKeepsTheSettingsAndRenamesInTheList() async throws {
        let (registry, _) = await registry()
        var configuration = try await registry.emulatorConfiguration("Test_Pixel")
        #expect(configuration.bootOption == .quickBoot)
        configuration.name = "Edited Pixel"
        configuration.memoryMB = 4096
        configuration.bootOption = .coldBoot
        try await registry.configureEmulator("Test_Pixel", configuration)
        #expect(try await registry.emulatorConfiguration("Test_Pixel") == configuration)
        #expect(await registry.devices().first { $0.id == "Test_Pixel" }?.name == "Edited Pixel")

        var running = try await registry.emulatorConfiguration("Running_Pixel")
        running.cores = 2
        await #expect(throws: DeviceError.self) { try await registry.configureEmulator("Running_Pixel", running) }
        await #expect(throws: DeviceError.self) { try await registry.emulatorConfiguration("SIM") }
    }

    @Test func duplicatingListsTheCopyAndReportsProgress() async throws {
        let (registry, _) = await registry()
        let shares = Mutex<[Double]>([])
        let copy = try await registry.duplicateDevice("Test_Pixel", name: "Test Pixel Copy") { share in
            shares.withLock { $0.append(share) }
        }
        #expect(copy.id == "Test_Pixel_Copy")
        #expect(await registry.devices().contains { $0.id == "Test_Pixel_Copy" && $0.state == .shutdown })
        #expect(shares.withLock { $0.last } == 1)
        await #expect(throws: DeviceError.self) { try await registry.duplicateDevice("Test_Pixel", name: "test pixel copy") }
        await #expect(throws: DeviceError.self) { try await registry.duplicateDevice("Running_Pixel", name: "Another") }
        await #expect(throws: DeviceError.self) { try await registry.duplicateDevice("SIM", name: "Another") }
    }
}

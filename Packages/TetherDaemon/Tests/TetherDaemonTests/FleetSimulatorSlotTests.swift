import Foundation
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
import TetherSimulator
@testable import TetherDaemonCore

@Suite("Dedicated simulator ownership")
struct FleetSimulatorSlotTests {
    private func slot(_ source: FakeBackend) async throws -> FleetSimulatorSlot {
        try await FleetSimulatorSlot.create(on: source, templateID: "fake.iphone-17", runtimeID: "fake.ios-26-3", syncs: { false })
    }

    @Test func pasteboardChangesBlockBootAndSessionButNeverCleanup() async throws {
        let syncs = Mutex(false)
        let source = FakeBackend()
        let provider = try await FleetSimulatorSlot.create(
            on: source, templateID: "fake.iphone-17", runtimeID: "fake.ios-26-3",
            syncs: { syncs.withLock { $0 } }
        )
        let id = provider.created.id
        syncs.withLock { $0 = true }
        await #expect(throws: DeviceError.self) { try await provider.boot(id) }
        #expect(try await provider.devices().first?.state == .shutdown)
        syncs.withLock { $0 = false }
        try await provider.boot(id)
        syncs.withLock { $0 = true }
        await #expect(throws: DeviceError.self) { try await provider.openSession(for: id) }
        try await provider.shutdown(id)
        try await provider.retire()
        #expect(try await source.devices().allSatisfy { $0.id != id })
    }

    @Test func unrelatedDevicesRemainHiddenAndUntouched() async throws {
        let source = FakeBackend()
        let original = try await source.devices()
        let developer = try #require(original.first)
        let provider = try await slot(source)
        let inventory = try await provider.devices()
        try #require(inventory.count == 1)
        let device = inventory[0]
        #expect(!original.contains { $0.id == device.id })
        #expect(!provider.supportsDeviceManagement)
        await #expect(throws: DeviceError.self) { try await provider.boot(developer.id) }
        await #expect(throws: DeviceError.self) { try await provider.shutdown(developer.id) }
        await #expect(throws: DeviceError.self) { _ = try await provider.openSession(for: developer.id) }
        await #expect(throws: DeviceError.self) { try await provider.deleteDevice(developer.id) }
        try await provider.boot(device.id)
        #expect(try await provider.devices().first?.state == .booted)
        try await provider.retire()
        try await provider.retire()
        #expect(try await provider.devices().isEmpty)
        await #expect(throws: DeviceError.self) { try await provider.boot(device.id) }
        #expect(try await source.devices() == original)
    }

    @Test func changedIdentityRefusesDeletionAndStaysHidden() async throws {
        let source = FakeBackend()
        let provider = try await slot(source)
        let device = try #require(try await provider.devices().first)
        try await source.renameDevice(device.id, to: "Reassigned")
        #expect(try await provider.devices().isEmpty)
        await #expect(throws: DeviceError.self) { try await provider.retire() }
        #expect(try await source.devices().contains { $0.id == device.id })
        try await source.renameDevice(device.id, to: device.name)
        #expect(try await provider.devices().isEmpty)
        await #expect(throws: DeviceError.self) { try await provider.boot(device.id) }
    }

    @Test func privateSetRejectsConcurrentWorkersAndSymlinks() throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: "FleetLock-" + UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let directory = try withExtendedLifetime(FleetDeviceSet(state: root)) { first in
            #expect(throws: DaemonOptionError.self) { try FleetDeviceSet(state: root) }
            return first.directory
        }
        #expect(try FleetDeviceSet(state: root).directory == directory)
        try manager.removeItem(at: directory)
        try manager.createSymbolicLink(at: directory, withDestinationURL: root)
        #expect(throws: DaemonOptionError.self) { try FleetDeviceSet(state: root) }
    }

    @Test func killedWorkerLeavesAnEmptySetQuarantined() async throws {
        let result = try await #require(processExitsWith: .signal(SIGKILL), observing: [\.standardOutputContent]) {
            let identifier = UUID().uuidString
            let root = FileManager.default.temporaryDirectory.appending(path: "FleetExit-" + identifier)
            try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
            try withExtendedLifetime(FleetDeviceSet(state: root)) { worker in
                try worker.beginProvisioning()
                FileHandle.standardOutput.write(Data(identifier.utf8))
                raise(SIGKILL)
            }
        }
        let identifier = try #require(UUID(uuidString: String(decoding: result.standardOutputContent, as: UTF8.self)))
        let root = FileManager.default.temporaryDirectory.appending(path: "FleetExit-" + identifier.uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let marker = root.appending(path: "FleetDevices/.tether-pending")
        try #require(FileManager.default.fileExists(atPath: marker.path))
        #expect(throws: DaemonOptionError.self) { try FleetDeviceSet(state: root) }
        // Simulate operator recovery after inspecting the empty set. The
        // killed process's file lock must have been released by the OS.
        try FileManager.default.removeItem(at: marker)
        _ = try FleetDeviceSet(state: root)
    }

    @Test func interruptedProvisioningBlocksTheNextWorkerEvenWithoutInventory() throws {
        let manager = FileManager.default
        let state = manager.temporaryDirectory.appending(path: "FleetPending-" + UUID().uuidString)
        try manager.createDirectory(at: state, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: state) }
        try withExtendedLifetime(FleetDeviceSet(state: state)) { worker in
            try worker.beginProvisioning()
            #expect(throws: DaemonOptionError.self) { try worker.beginProvisioning() }
        }
        #expect(throws: DaemonOptionError.self) { try FleetDeviceSet(state: state) }
    }

    @Test func unavailableSimulatorAndReplacedSetBlockRecovery() throws {
        let manager = FileManager.default
        let state = manager.temporaryDirectory.appending(path: "FleetPending-" + UUID().uuidString)
        try manager.createDirectory(at: state, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: state) }
        let worker = try FleetDeviceSet(state: state)
        let unavailable = worker.directory.appending(path: UUID().uuidString)
        try manager.createDirectory(at: unavailable, withIntermediateDirectories: false)
        #expect(throws: DaemonOptionError.self) { try worker.beginProvisioning() }
        try manager.removeItem(at: unavailable)
        try worker.beginProvisioning()
        try manager.createDirectory(at: unavailable, withIntermediateDirectories: false)
        #expect(throws: DaemonOptionError.self) { try worker.confirmRetirement() }
        #expect(manager.fileExists(atPath: unavailable.path))
        try manager.moveItem(at: worker.directory, to: state.appending(path: "old"))
        try manager.createDirectory(at: worker.directory, withIntermediateDirectories: false)
        #expect(throws: DaemonOptionError.self) { try worker.confirmRetirement() }
    }

    @Test func substitutedMarkerCannotDeleteAnotherDirectory() throws {
        let manager = FileManager.default
        let state = manager.temporaryDirectory.appending(path: "FleetPending-" + UUID().uuidString)
        try manager.createDirectory(at: state, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: state) }
        let other = state.appending(path: "other")
        try manager.createDirectory(at: other, withIntermediateDirectories: false)
        try withExtendedLifetime(FleetDeviceSet(state: state)) { worker in
            try worker.beginProvisioning()
            let marker = worker.directory.appending(path: ".tether-pending")
            try manager.removeItem(at: marker)
            try manager.createSymbolicLink(at: marker, withDestinationURL: other)
            #expect(throws: DaemonOptionError.self) { try worker.confirmRetirement() }
        }
        #expect(manager.fileExists(atPath: other.path))
        #expect(throws: DaemonOptionError.self) { try FleetDeviceSet(state: state) }
    }

    @Test func incompatibleCatalogEntriesNeverCreateAnything() async throws {
        let source = FakeBackend(catalog: FakeBackend.sampleCatalogWithAndroid)
        let original = try await source.devices()
        for (model, runtime) in [
            ("fake.iphone-18-pro", "fake.ios-26-3"), ("fake.iphone-17", "unknown"),
            ("pixel-9", "system-images/android-36/google_apis/arm64-v8a/"),
        ] {
            await #expect(throws: DeviceError.self) {
                _ = try await FleetSimulatorSlot.create(on: source, templateID: model, runtimeID: runtime)
            }
        }
        #expect(try await source.devices() == original)
    }
}

@Suite(.enabled(if: ProcessInfo.processInfo.environment["TETHER_TEST_FLEET_RUNTIME"] != nil))
struct FleetSimulatorSlotLiveTests {
    @Test func provisionsAndRetiresInAPrivateSet() async throws {
        let runtime = try #require(ProcessInfo.processInfo.environment["TETHER_TEST_FLEET_RUNTIME"])
        let directory = FileManager.default.temporaryDirectory.appending(path: "FleetDevices-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
        try await provision(in: FleetDeviceSet(state: directory), runtime: runtime)
        _ = try FleetDeviceSet(state: directory)
        try FileManager.default.removeItem(at: directory)
    }

    private func provision(in set: FleetDeviceSet, runtime: String) async throws {
        let source = SimulatorBackend(deviceSetPath: set.directory)
        try #require(try await source.devices().isEmpty)
        let provider = try await FleetSimulatorSlot.create(
            on: source, templateID: "com.apple.CoreSimulator.SimDeviceType.iPhone-17", runtimeID: runtime, deviceSet: set
        )
        let visible = try await provider.devices()
        #expect(visible == [provider.created])
        #expect(provider.created.state == .shutdown)
        try await provider.retire()
        try await provider.retire()
        try #require(try await source.devices().isEmpty)
    }
}

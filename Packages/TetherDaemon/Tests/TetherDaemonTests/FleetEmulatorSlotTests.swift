import Foundation
import Testing
import TetherCore
@testable import TetherDaemonCore

@Suite(.enabled(if: ProcessInfo.processInfo.environment["TETHER_TEST_FLEET_IMAGE"] != nil))
struct FleetEmulatorSlotTests {
    @Test func unconfirmedRetirementBlocksReplenishment() async throws {
        let image = try #require(ProcessInfo.processInfo.environment["TETHER_TEST_FLEET_IMAGE"])
        let manager = FileManager.default
        let state = manager.temporaryDirectory.appending(path: "FleetAVD-" + UUID().uuidString)
        try manager.createDirectory(at: state, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: state) }
        let slot = try await FleetEmulatorSlot.create(in: state, template: "phone", runtime: image)
        let unexpected = state.appending(path: "FleetAVDs/unexpected")
        try Data([42]).write(to: unexpected)
        await #expect(throws: DaemonOptionError.self) { try await slot.retire() }
        #expect(try await slot.devices().isEmpty)
        await #expect(throws: DeviceError.self) { try await slot.boot(slot.created.id) }
        await #expect(throws: DaemonOptionError.self) {
            try await FleetEmulatorSlot.create(in: state, template: "phone", runtime: image)
        }
        #expect(try Data(contentsOf: unexpected) == Data([42]))
        // Only the fixture owner can resolve the unexpected file.
        try manager.removeItem(at: unexpected)
        try await slot.retire()
        #expect(try manager.contentsOfDirectory(atPath: state.path).isEmpty)
    }

    @Test func freshDeviceNeverAdoptsDeveloperFilesOrReturnsAfterRetirement() async throws {
        let image = try #require(ProcessInfo.processInfo.environment["TETHER_TEST_FLEET_IMAGE"])
        let manager = FileManager.default
        let state = manager.temporaryDirectory.appending(path: "FleetAVD-" + UUID().uuidString)
        try manager.createDirectory(at: state, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: state) }
        let developer = state.appending(path: "Developer.avd")
        try manager.createDirectory(at: developer, withIntermediateDirectories: false)
        let sentinel = developer.appending(path: "keep")
        try Data([42]).write(to: sentinel)
        await #expect(throws: DeviceError.self) {
            try await FleetEmulatorSlot.create(in: state, template: "missing", runtime: image)
        }
        let slot = try await FleetEmulatorSlot.create(in: state, template: "phone", runtime: image)
        #expect(!slot.supportsDeviceManagement)
        #expect(try await slot.devices() == [slot.created])
        #expect(slot.created.state == .shutdown)
        let other = DeviceID("Developer")
        await #expect(throws: DeviceError.self) { try await slot.boot(other) }
        await #expect(throws: DeviceError.self) { try await slot.shutdown(other) }
        await #expect(throws: DeviceError.self) { try await slot.openSession(for: other) }
        await #expect(throws: DeviceError.self) { try await slot.openSession(for: slot.created.id) }
        await #expect(throws: DaemonOptionError.self) {
            try await FleetEmulatorSlot.create(in: state, template: "phone", runtime: image)
        }
        try await slot.retire()
        try await slot.retire()
        #expect(try await slot.devices().isEmpty)
        await #expect(throws: DeviceError.self) { try await slot.boot(slot.created.id) }
        let next = try await FleetEmulatorSlot.create(in: state, template: "phone", runtime: image)
        #expect(next.created.id != slot.created.id)
        try await next.retire()
        #expect(try manager.contentsOfDirectory(atPath: state.path) == ["Developer.avd"])
        #expect(try Data(contentsOf: sentinel) == Data([42]))
    }
}

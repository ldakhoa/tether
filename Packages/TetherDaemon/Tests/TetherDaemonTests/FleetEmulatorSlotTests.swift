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
        try slot.verifyForClaim(warm: false)
        #expect(throws: DeviceError.self) { try slot.verifyForClaim(warm: true) }
        let unexpected = state.appending(path: "FleetAVDs/unexpected")
        try Data([42]).write(to: unexpected)
        #expect(throws: DaemonOptionError.self) { try slot.verifyForClaim(warm: false) }
        await #expect(throws: DaemonOptionError.self) { try await slot.retire() }
        #expect(try await slot.devices().isEmpty)
        await #expect(throws: DeviceError.self) { try await slot.boot(slot.created.id) }
        await #expect(throws: DaemonOptionError.self) {
            try await FleetEmulatorSlot.create(in: state, template: "phone", runtime: image)
        }
        #expect(try Data(contentsOf: unexpected) == Data([42]))
        // Only the fixture owner can resolve the unexpected file.
        try manager.removeItem(at: unexpected)
        // Restoring a valid directory only enables cleanup, never a new grant.
        #expect(throws: DeviceError.self) { try slot.verifyForClaim(warm: false) }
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

@Suite(.enabled(if: ProcessInfo.processInfo.environment["TETHER_TEST_FLEET_CLIPBOARD"] != nil))
struct FleetClipboardLiveTests {
    @Test func aReplacementWorkerStartsWithAnEmptyClipboard() async throws {
        let env = ProcessInfo.processInfo.environment
        try #require(env["TETHER_SIM_HELD"] == "1" && env["TETHER_ISOLATED_TEST_DEVICES"] == "1")
        let image = try #require(env["TETHER_TEST_FLEET_CLIPBOARD"])
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: "FleetClipboard-" + UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        // Never recursively remove a home after an unconfirmed retirement.
        let first = try await exercise(root, image: image, marker: UUID().uuidString)
        let second = try await exercise(root, image: image, marker: nil)
        #expect(first != second)
        try #require(manager.contentsOfDirectory(atPath: root.path).isEmpty)
        try manager.removeItem(at: root)
    }

    private func exercise(_ root: URL, image: String, marker: String?) async throws -> DeviceID {
        let slot = try await FleetEmulatorSlot.create(in: root, template: "phone", runtime: image)
        var session: (any DeviceSession)?
        do {
            try await slot.warmUp()
            try slot.verifyForClaim(warm: true)
            let connected = try await slot.openSession(for: slot.created.id)
            session = connected
            // Keep any unexpected contents out of Swift Testing diagnostics.
            let empty = try await connected.clipboardText().isEmpty
            try #require(empty)
            if let marker {
                try await connected.setClipboardText(marker)
                let roundTrip = try await connected.clipboardText() == marker
                try #require(roundTrip)
            }
        } catch {
            await session?.invalidate()
            try await slot.retire()
            throw error
        }
        await session?.invalidate()
        try await slot.retire()
        return slot.created.id
    }
}

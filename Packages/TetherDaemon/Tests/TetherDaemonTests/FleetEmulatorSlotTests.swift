import Foundation
import Testing
import TetherCore
import TetherRemoteHost
@testable import TetherDaemonCore

@Suite(.enabled(if: ProcessInfo.processInfo.environment["TETHER_TEST_FLEET_IMAGE"] != nil))
struct FleetEmulatorSlotTests {
    enum Unexpected: CaseIterable, Sendable {
        case userData, editedConfig, replacedConfig, linkedConfig, sharedConfig
    }

    @Test(arguments: Unexpected.allCases)
    func neverBootedWorkersRefuseUnexpectedContent(_ change: Unexpected) async throws {
        let image = try #require(ProcessInfo.processInfo.environment["TETHER_TEST_FLEET_IMAGE"])
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: "FleetAVD-" + UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let slot = try await FleetEmulatorSlot.create(in: root, template: "phone", runtime: image)
        try slot.verifyForClaim(warm: false)
        let folder = root.appending(path: "FleetAVDs/\(slot.created.name).avd")
        let config = folder.appending(path: "config.ini")
        let imageFile = folder.appending(path: "userdata-qemu.img")
        let saved = root.appending(path: "saved")
        let original = try Data(contentsOf: config)
        switch change {
        case .userData:
            try Data([42]).write(to: imageFile)
        case .editedConfig:
            try (original + Data("disk.dataPartition.path=elsewhere\n".utf8)).write(to: config)
        case .replacedConfig, .linkedConfig:
            try manager.moveItem(at: config, to: saved)
            if change == .linkedConfig {
                try manager.createSymbolicLink(at: config, withDestinationURL: saved)
            } else {
                try manager.copyItem(at: saved, to: config)
            }
        case .sharedConfig:
            try manager.linkItem(at: config, to: saved)
        }
        let before = try Data(contentsOf: config)
        #expect(throws: DaemonOptionError.self) { try slot.verifyForClaim(warm: false) }
        await #expect(throws: DaemonOptionError.self) { try await slot.devices() }
        await #expect(throws: DaemonOptionError.self) { try await slot.retire() }
        try #require(manager.fileExists(atPath: config.path))
        #expect(try Data(contentsOf: config) == before)
        await #expect(throws: DaemonOptionError.self) {
            try await FleetEmulatorSlot.create(in: root, template: "phone", runtime: image)
        }
        switch change {
        case .userData:
            #expect(try Data(contentsOf: imageFile) == Data([42]))
            try manager.removeItem(at: imageFile)
        case .editedConfig:
            try original.write(to: config)
        case .replacedConfig, .linkedConfig:
            try manager.removeItem(at: config)
            try manager.moveItem(at: saved, to: config)
        case .sharedConfig:
            try manager.removeItem(at: saved)
        }
        #expect(throws: DeviceError.self) { try slot.verifyForClaim(warm: false) }
        try await slot.retire()
        #expect(try manager.contentsOfDirectory(atPath: root.path).isEmpty)
    }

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

@Suite(.enabled(if: ProcessInfo.processInfo.environment["TETHER_TEST_FLEET_PRESSURE"] != nil))
struct FleetPressureLiveTests {
    @Test func unusedWarmEmulatorRetiresBeforePoolReuse() async throws {
        let env = ProcessInfo.processInfo.environment
        try #require(env["TETHER_SIM_HELD"] == "1" && env["TETHER_ISOLATED_TEST_DEVICES"] == "1")
        let image = try #require(env["TETHER_TEST_FLEET_PRESSURE"])
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: "FleetPressure-" + UUID().uuidString)
        let state = root.appending(path: "state")
        let pool = root.appending(path: "pool")
        let directory = pool.appending(path: "1")
        for folder in [root, state, pool, directory] {
            try manager.createDirectory(at: folder, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        }
        let reserved = try FleetWorkerPool(pool, state: state)
        let slot = try await FleetEmulatorSlot.create(in: state, template: "phone", runtime: image)
        let registry = DeviceRegistry(backends: [slot])
        var retirement: FleetWorkerCapacity.Retirement?
        do {
            try await slot.warmUp()
            // The ordinary boot check from a borrower must keep the same emulator.
            let processes = await slot.guestProcesses()
            try #require(processes.count == 1)
            try await slot.boot(slot.created.id)
            await #expect(throws: DeviceError.self) {
                try await slot.boot(slot.created.id, options: BootOptions(coldBoot: true))
            }
            await #expect(throws: DeviceError.self) { try await slot.boot(DeviceID("other")) }
            #expect(await slot.guestProcesses() == processes)
            let devices = await registry.refresh()
            try #require(devices.count == 1 && devices.first?.state == .booted)
            let sessions = await DeviceSessions.serving(registry, fleetAgentsOnly: true, afterSingleUse: {})
            await sessions.expireUnusedWorker(after: 120)
            let id = slot.created.id.rawValue
            // Only the pressure reading is synthetic. Never exhaust the host.
            retirement = await FleetWorkerCapacity.reclaimIfNeeded(sessions, device: id, pool: reserved,
                verify: { try slot.verifyForClaim(warm: true) }, pressure: { 4 })
            #expect(retirement?.poolLock != nil)
            #expect(await sessions.fleetInventory().retiring)
            #expect(await !sessions.workerClaimed)
            #expect(await sessions.claimAgent(id, owner: "late") != .granted)
            #expect(try reserved.tryPressureLock() == nil)
            #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(pool, state: root) }
            await sessions.endAll()
        } catch {
            try await slot.retire()
            try reserved.release()
            throw error
        }
        // Keep the state and marker intact if provider cleanup fails.
        try await slot.retire()
        try #require(try await slot.devices().isEmpty)
        try #require(manager.contentsOfDirectory(atPath: state.path).isEmpty)
        try reserved.release()
        try retirement?.poolLock?.close()
        let next = try FleetWorkerPool(pool, state: state)
        #expect(next.generation != reserved.generation)
        try next.release()
        try #require(manager.contentsOfDirectory(atPath: directory.path).isEmpty)
        try manager.removeItem(at: root)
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

import Darwin
import Foundation
import Testing
@testable import TetherDaemonCore

struct FleetWorkerPoolTests {
    private let manager = FileManager.default
    private let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)

    private func create(_ url: URL) throws {
        try manager.createDirectory(at: url, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
    }

    @Test func coldWorkersPreferTheReservedSlotForTheirPlatform() throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        for name in ["1", "2", "2/.tether-ios-only", "3", "3/.tether-android-only",
                     "3/.tether-on-demand", "android", "ios"] {
            try create(root.appending(path: name))
        }
        let android = try #require(try Daemon.reserveWorker(
            pool: root, state: root.appending(path: "android"), simulator: false,
            syncs: { false }, checkCapacity: { _ in }
        ))
        #expect(android.number == 3)
        let ios = try #require(try Daemon.reserveWorker(
            pool: root, state: root.appending(path: "ios"), simulator: true,
            syncs: { false }, checkCapacity: { _ in }
        ))
        #expect(ios.number == 2)
        try android.release()
        try ios.release()
    }

    @Test func aLookSaysWhetherAPlaceIsFreeAndTakesNone() throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        #expect(try !FleetWorkerPool.hasRoom(at: root, simulator: true))
        for name in ["1", "1/.tether-ios-only", "2", "state", "other"] { try create(root.appending(path: name)) }
        #expect(try FleetWorkerPool.hasRoom(at: root, simulator: true))
        #expect(try FleetWorkerPool.hasRoom(at: root, simulator: false))
        let emulator = try FleetWorkerPool(root, state: root.appending(path: "state"), simulator: false)
        #expect(try !FleetWorkerPool.hasRoom(at: root, simulator: false))
        #expect(try FleetWorkerPool.hasRoom(at: root, simulator: true))
        let phone = try FleetWorkerPool(root, state: root.appending(path: "other"), simulator: true)
        #expect(try !FleetWorkerPool.hasRoom(at: root, simulator: true))
        try phone.release()
        try create(root.appending(path: ".tether-drain"))
        #expect(try !FleetWorkerPool.hasRoom(at: root, simulator: true))
        try emulator.release()
    }

    @Test func aReservedSlotRejectsTheWrongPlatformAndInconsistentRules() throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        let slot = root.appending(path: "1")
        try create(slot)
        try create(slot.appending(path: ".tether-ios-only"))
        func denied() {
            #expect(throws: DaemonOptionError.self) {
                try Daemon.reserveWorker(pool: root, state: root, simulator: false,
                                         syncs: { false }, checkCapacity: { _ in })
            }
            #expect(!manager.fileExists(atPath: slot.appending(path: FleetWorkerPool.marker).path))
        }
        denied()
        let other = slot.appending(path: ".tether-android-only")
        try create(other)
        denied()
        try manager.removeItem(at: other)
        try manager.createSymbolicLink(at: other, withDestinationURL: root)
        denied()
    }

    @Test func warmingLeavesCapacityForAColdWorkerAndCannotReuseItsState() throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        for name in ["1", "1/.tether-on-demand", "2", "warm", "cold", "other"] {
            try create(root.appending(path: name))
        }
        func reserve(_ name: String, warm: Bool) throws -> FleetWorkerPool {
            try #require(try Daemon.reserveWorker(
                pool: root, state: root.appending(path: name), simulator: false, warm: warm,
                syncs: { false }, checkCapacity: { _ in }
            ))
        }
        let warm = try reserve("warm", warm: true)
        #expect(warm.number == 2)
        #expect(throws: DaemonOptionError.self) { try reserve("other", warm: true) }
        let cold = try reserve("cold", warm: false)
        #expect(cold.number == 1)
        try warm.release()
        // Even an ineligible slot must be checked for an existing reservation.
        #expect(throws: DaemonOptionError.self) { try reserve("cold", warm: true) }
        try cold.release()
        let next = try reserve("other", warm: true)
        #expect(next.number == 2)
        try next.release()
    }

    @Test func aPolicyChangeBlocksAdmissionButAllowsConfirmedRetirement() async throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        let slot = root.appending(path: "1")
        try create(slot)
        let worker = try FleetWorkerPool(root, state: root, warm: true)
        try worker.verifyAdmission()
        try create(slot.appending(path: ".tether-on-demand"))
        #expect(throws: DaemonOptionError.self) { try worker.verifyAdmission() }
        await #expect(throws: DaemonOptionError.self) { try await worker.acquireWarmBoot() }
        try worker.release()
        #expect(!manager.fileExists(atPath: slot.appending(path: FleetWorkerPool.marker).path))
        #expect(manager.fileExists(atPath: slot.appending(path: ".tether-on-demand").path))
    }

    @Test func invalidWarmBootLimitDoesNotReserveAGuest() throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        let slot = root.appending(path: "1")
        let limit = root.appending(path: ".tether-warm-boots")
        try create(slot)
        try create(limit)
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root, state: root) }
        try manager.createSymbolicLink(at: limit.appending(path: "1"), withDestinationURL: slot)
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root, state: root) }
        #expect(try manager.contentsOfDirectory(atPath: slot.path).isEmpty)
    }

    @Test func warmBootWaitRespectsCapacityCancellationAndDrain() async throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        let limit = root.appending(path: ".tether-warm-boots")
        let other = root.appending(path: "other")
        for path in [root.appending(path: "1"), root.appending(path: "2"), other, limit, limit.appending(path: "3")] {
            try create(path)
        }
        let first = try FleetWorkerPool(root, state: root)
        let second = try FleetWorkerPool(root, state: other)
        let held = try await first.acquireWarmBoot()
        try #require(held != nil)
        await #expect(throws: DaemonOptionError.self) { try await second.acquireWarmBoot(timeout: .zero) }
        let waiting = Task { try await second.acquireWarmBoot() }
        waiting.cancel()
        await #expect(throws: CancellationError.self) { try await waiting.value }
        try first.verifyAdmission()
        try second.verifyAdmission()
        let next = Task { try await second.acquireWarmBoot(timeout: .seconds(2)) }
        try held?.close()
        let permit = try await next.value
        try #require(permit != nil)
        let queued = Task { try await first.acquireWarmBoot(timeout: .seconds(2)) }
        let drain = root.appending(path: ".tether-drain")
        try create(drain)
        await #expect(throws: DaemonOptionError.self) { try await queued.value }
        try permit?.close()
        try manager.removeItem(at: drain)
        // Replacing a boot directory must not allow a parallel boot.
        try manager.moveItem(at: limit, to: root.appending(path: "moved"))
        try create(limit)
        try create(limit.appending(path: "3"))
        await #expect(throws: DaemonOptionError.self) { try await first.acquireWarmBoot() }
        try first.release()
        try second.release()
    }

    @Test func noWarmBootLimitByDefault() async throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        try create(root.appending(path: "1"))
        let worker = try FleetWorkerPool(root, state: root)
        let lock = try await worker.acquireWarmBoot()
        #expect(lock == nil)
        try worker.release()
        await #expect(throws: DaemonOptionError.self) { try await worker.acquireWarmBoot() }
    }

    @Test func failedPreflightDoesNotConsumeTheLastSlot() throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        let slot = root.appending(path: "1")
        try create(slot)
        #expect(throws: DaemonOptionError.self) {
            try Daemon.reserveWorker(pool: root, state: root, simulator: true, syncs: { true }, checkCapacity: { _ in })
        }
        #expect(try manager.contentsOfDirectory(atPath: slot.path).isEmpty)
        for simulator in [false, true] {
            #expect(throws: (any Error).self) {
                try Daemon.reserveWorker(pool: root, state: root, simulator: simulator, syncs: { false }) { _ in
                    try FleetWorkerCapacity.require(available: 0, pressure: 1)
                }
            }
            #expect(try manager.contentsOfDirectory(atPath: slot.path).isEmpty)
        }
        let worker = try Daemon.reserveWorker(pool: root, state: root, simulator: false, syncs: { true }, checkCapacity: { _ in })
        try #require(worker).release()
    }

    @Test func concurrentReservationsAndStaleRelease() async throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root, state: root) }
        for index in [1, 3, 16] { try create(root.appending(path: String(index))) }
        let states = (0..<64).map { root.appending(path: "state-\($0)") }
        for state in states { try create(state) }
        let winners = await withTaskGroup(of: FleetWorkerPool?.self) { group in
            for state in states { group.addTask { [root] in try? FleetWorkerPool(root, state: state) } }
            var slots = [FleetWorkerPool]()
            for await slot in group { if let slot { slots.append(slot) } }
            return slots
        }
        #expect(winners.map(\.number).sorted() == [1, 3, 16])
        let first = try #require(winners.first)
        try first.release()
        let next = try FleetWorkerPool(root, state: root)
        #expect(next.number == first.number)
        #expect(throws: DaemonOptionError.self) { try first.release() }
        try next.verify()
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root, state: root) }
        try next.release()
        for other in winners.dropFirst() { try other.release() }
    }

    @Test func pressureUnlockDoesNotWaitForInheritedDescriptors() throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        func directory() throws -> FileHandle {
            let descriptor = open(root.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
            try #require(descriptor >= 0)
            return FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
        }
        for explicit in [false, true] {
            let original = try directory()
            let inherited = fcntl(original.fileDescriptor, F_DUPFD_CLOEXEC, 0)
            try #require(inherited >= 0)
            defer { close(inherited) }
            var first = try FleetWorkerPool.DirectoryLock(acquiring: original)
            try #require(first != nil)
            #expect(try FleetWorkerPool.DirectoryLock(acquiring: directory()) == nil)
            if explicit { try first?.close() } else { first = nil }
            let next = try #require(try FleetWorkerPool.DirectoryLock(acquiring: directory()))
            try first?.close()
            first = nil
            #expect(try FleetWorkerPool.DirectoryLock(acquiring: directory()) == nil)
            try next.close()
        }
    }

    @Test func pressureLockSerializesGenerationsWithoutBlockingReservations() throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        let pool = root.appending(path: "pool")
        let other = root.appending(path: "other")
        let firstState = root.appending(path: "first")
        let secondState = root.appending(path: "second")
        for directory in [pool, pool.appending(path: "1"), pool.appending(path: "2"),
                          other, other.appending(path: "1"), firstState, secondState] {
            try create(directory)
        }
        let first = try FleetWorkerPool(pool, state: firstState)
        let lock = try #require(try first.tryPressureLock())
        #expect(try first.tryPressureLock() == nil)
        let second = try FleetWorkerPool(pool, state: secondState)
        #expect(try second.tryPressureLock() == nil)
        let independent = try FleetWorkerPool(other, state: root)
        let separate = try #require(try independent.tryPressureLock())
        try separate.close()
        try independent.release()

        // Even replacing the occupant must not release a still-held pool lock.
        try first.release()
        let replacement = try FleetWorkerPool(pool, state: firstState)
        #expect(replacement.number == first.number)
        #expect(throws: DaemonOptionError.self) { try first.tryPressureLock() }
        #expect(try replacement.tryPressureLock() == nil)
        try lock.close()
        // Pressure cleanup must not inspect or traverse other slots.
        try manager.createSymbolicLink(at: pool.appending(path: "16"), withDestinationURL: root)
        do {
            let next = try #require(try second.tryPressureLock())
            defer { withExtendedLifetime(next) {} }
            #expect(try replacement.tryPressureLock() == nil)
        }
        // Releasing the last reference also unlocks the pool.
        let retry = try #require(try replacement.tryPressureLock())
        try retry.close()
        try replacement.release()
        try second.release()
    }

    @Test func pressureLockRequiresTheOriginalPoolAndSlot() throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        let pool = root.appending(path: "pool")
        let slot = pool.appending(path: "1")
        let saved = root.appending(path: "saved")
        let moved = root.appending(path: "moved")
        try create(pool)
        try create(slot)
        let worker = try FleetWorkerPool(pool, state: root)
        try manager.moveItem(at: pool, to: saved)
        try create(pool)
        // The original descriptor still contains the right slot, but the
        // configured pool now names a different directory.
        #expect(throws: DaemonOptionError.self) { try worker.tryPressureLock() }
        // Moving the original slot and marker into that replacement must
        // not authorize the old worker to lock the new pool.
        try manager.moveItem(at: saved.appending(path: "1"), to: slot)
        #expect(throws: DaemonOptionError.self) { try worker.tryPressureLock() }
        try manager.moveItem(at: slot, to: moved)
        try manager.removeItem(at: pool)
        try manager.moveItem(at: saved, to: pool)
        try create(slot)
        let replacement = try FleetWorkerPool(pool, state: root)
        #expect(throws: DaemonOptionError.self) { try worker.tryPressureLock() }
        let lock = try #require(try replacement.tryPressureLock())
        try lock.close()
        try replacement.release()
        try manager.removeItem(at: slot)
        try manager.moveItem(at: moved, to: slot)
        let restored = try #require(try worker.tryPressureLock())
        try restored.close()
        try worker.release()
    }

    @Test func interruptedPreparationDoesNotPublishOrDestroyCapacity() throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        let slot = root.appending(path: "1")
        let staging = slot.appending(path: ".tether-preparing-" + UUID().uuidString)
        try create(slot)
        try create(staging)
        let active = try FleetWorkerPool(root, state: root)
        let names = try manager.contentsOfDirectory(atPath: slot.path)
        #expect(Set(names) == [FleetWorkerPool.marker, staging.lastPathComponent])
        try active.verify()
        try active.release()
        #expect(try manager.contentsOfDirectory(atPath: slot.path) == [staging.lastPathComponent])
        // A marker with unknown ownership must never be overwritten.
        let marker = slot.appending(path: FleetWorkerPool.marker)
        try create(marker)
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root, state: root) }
        #expect(manager.fileExists(atPath: marker.path))
    }

    @Test func orphanBeforeGuestCreationBlocksOnlyItsOriginalState() throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        let state = root.appending(path: "state")
        let renamed = root.appending(path: "renamed")
        let spare = root.appending(path: "1")
        let later = root.appending(path: "16")
        try create(state)
        try create(later)
        // Drop the reservation without creating any guest files or retiring.
        _ = try FleetWorkerPool(root, state: state)
        try manager.moveItem(at: state, to: renamed)
        try create(spare)
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root, state: renamed) }
        try #require(manager.contentsOfDirectory(atPath: spare.path).isEmpty)
        try create(state)
        let independent = try FleetWorkerPool(root, state: state)
        #expect(independent.number == 1)
        try independent.release()
        #expect(manager.fileExists(atPath: later.appending(path: FleetWorkerPool.marker).path))
    }

    @Test func processLossBetweenReservationAndProviderSetupKeepsCapacityClosed() async throws {
        let result = try await #require(processExitsWith: .signal(SIGKILL), observing: [\.standardOutputContent]) {
            let id = UUID().uuidString
            let pool = FileManager.default.temporaryDirectory.appending(path: "FleetLease-" + id)
            let state = pool.appending(path: "state")
            for directory in [pool, state, pool.appending(path: "16")] {
                try FileManager.default.createDirectory(
                    at: directory, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700]
                )
            }
            let lock = try FleetWorkerRoot(state)
            let lease = try FleetWorkerPool(pool, state: state)
            try lease.verify()
            withExtendedLifetime((lock, lease)) {
                FileHandle.standardOutput.write(Data((id + ":" + lease.generation).utf8))
                guard kill(getpid(), SIGKILL) == 0 else { _exit(EXIT_FAILURE) }
                sleep(2)
                _exit(EXIT_FAILURE)
            }
        }
        let parts = String(decoding: result.standardOutputContent, as: UTF8.self).split(separator: ":")
        try #require(parts.count == 2)
        let id = try #require(UUID(uuidString: String(parts[0])))
        let generation = try #require(UUID(uuidString: String(parts[1])))
        let pool = manager.temporaryDirectory.appending(path: "FleetLease-" + id.uuidString)
        defer { try? manager.removeItem(at: pool) }
        let state = pool.appending(path: "state")
        let original = pool.appending(path: "16")
        let spare = pool.appending(path: "1")
        try create(spare)
        try #require(manager.contentsOfDirectory(atPath: state.path).isEmpty)
        // Kernel locks have gone away. Durable occupancy must survive.
        try withExtendedLifetime(FleetWorkerRoot(state)) { lock in
            try lock.verify(simulator: true)
            try lock.verify(simulator: false)
            checkWorkerDoctor(state: state, slot: original, occupied: true, generation: generation.uuidString)
            checkWorkerDoctor(state: state, slot: spare, occupied: true)
            #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(pool, state: state) }
            #expect(try manager.contentsOfDirectory(atPath: spare.path).isEmpty)
            #expect(manager.fileExists(atPath: original.appending(path: FleetWorkerPool.marker).path))
        }
    }

    @Test func movedOccupancyStillFencesItsStateAfterProcessLoss() throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        let state = root.appending(path: "state")
        let independent = root.appending(path: "independent")
        let original = root.appending(path: "16")
        let renamed = root.appending(path: "2")
        let spare = root.appending(path: "1")
        for directory in [state, independent, original] { try create(directory) }
        _ = try FleetWorkerPool(root, state: state)
        try manager.moveItem(at: original, to: renamed)
        try create(spare)
        // Renumbering a slot after a crash is not a release.
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root, state: state) }
        try #require(manager.contentsOfDirectory(atPath: spare.path).isEmpty)
        checkWorkerDoctor(state: state, slot: spare, occupied: true)
        checkWorkerDoctor(state: state, slot: renamed, occupied: true)
        // Nor is moving just its occupied directory into another numbered slot.
        try create(original)
        let marker = original.appending(path: FleetWorkerPool.marker)
        try manager.moveItem(at: renamed.appending(path: FleetWorkerPool.marker), to: marker)
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root, state: state) }
        try #require(manager.contentsOfDirectory(atPath: spare.path).isEmpty)
        checkWorkerDoctor(state: state, slot: spare, occupied: true)
        checkWorkerDoctor(state: independent, slot: spare, occupied: false)
        let other = try FleetWorkerPool(root, state: independent)
        #expect(other.number == 1)
        try other.release()
        #expect(manager.fileExists(atPath: marker.path))
    }

    @Test func unconfirmedExitAndUnexpectedContentBlockReuse() throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        let slot = root.appending(path: "1")
        try create(slot)
        _ = try FleetWorkerPool(root, state: root)
        // After the owner leaves, only its durable marker should exclude a
        // replacement. A transient lock must not be hiding a marker failure.
        let probe = open(slot.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        try #require(probe >= 0)
        defer { close(probe) }
        try #require(flock(probe, LOCK_EX | LOCK_NB) == 0)
        try #require(flock(probe, LOCK_UN) == 0)
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root, state: root) }
        let marker = slot.appending(path: FleetWorkerPool.marker)
        try manager.removeItem(at: marker)
        let active = try FleetWorkerPool(root, state: root)
        let extra = marker.appending(path: "unexpected")
        try Data().write(to: extra)
        #expect(throws: DaemonOptionError.self) { try active.release() }
        #expect(manager.fileExists(atPath: extra.path))
        try manager.removeItem(at: marker)
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root, state: root) }
        try create(marker)
        #expect(throws: DaemonOptionError.self) { try active.verify() }
        try manager.moveItem(at: slot, to: root.appending(path: "old"))
        try create(slot)
        try create(marker)
        #expect(throws: DaemonOptionError.self) { try active.release() }
        #expect(manager.fileExists(atPath: marker.path))
    }

    @Test func replacedStateAndMissingOrAlteredRecordBlockRelease() throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        let state = root.appending(path: "state")
        let previous = root.appending(path: "previous")
        let slot = root.appending(path: "1")
        let marker = slot.appending(path: FleetWorkerPool.marker)
        try create(slot)
        try create(state)
        let active = try FleetWorkerPool(root, state: state)
        try manager.moveItem(at: state, to: previous)
        try create(state)
        #expect(throws: DaemonOptionError.self) { try active.release() }
        try manager.removeItem(at: state)
        try manager.moveItem(at: previous, to: state)
        try active.verify()
        let record = [UInt8](repeating: 65, count: 512)
        let result = record.withUnsafeBytes {
            setxattr(marker.path, FleetWorkerPool.attribute, $0.baseAddress, $0.count, 0, XATTR_REPLACE)
        }
        try #require(result == 0)
        #expect(throws: DaemonOptionError.self) { try active.tryPressureLock() }
        #expect(throws: DaemonOptionError.self) { try active.verify() }
        #expect(throws: DaemonOptionError.self) { try active.release() }
        try #require(removexattr(marker.path, FleetWorkerPool.attribute, 0) == 0)
        #expect(throws: DaemonOptionError.self) { try active.release() }
        #expect(manager.fileExists(atPath: marker.path))
    }

    @Test func refusesPublicDirectoriesAndSymlinks() throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        let slot = root.appending(path: "1")
        try manager.createSymbolicLink(at: slot, withDestinationURL: root)
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root, state: root) }
        try manager.removeItem(at: slot)
        try create(slot)
        let alias = root.appending(path: "alias")
        try manager.createSymbolicLink(at: alias, withDestinationURL: root)
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(alias, state: root) }
        for path in [root, slot] {
            try manager.setAttributes([.posixPermissions: 0o755], ofItemAtPath: path.path)
            #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root, state: root) }
            try manager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: path.path)
        }
    }
}

@Suite(.enabled(if: ProcessInfo.processInfo.environment["TETHER_TEST_FLEET_IMAGE"] != nil))
struct FleetWorkerPoolLiveTests {
    @Test func separateDaemonsShareCapacityBeforeProvisioning() async throws {
        let image = try #require(ProcessInfo.processInfo.environment["TETHER_TEST_FLEET_IMAGE"])
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: UUID().uuidString)
        let pool = root.appending(path: "pool")
        let slot = pool.appending(path: "1")
        try manager.createDirectory(at: slot, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? manager.removeItem(at: root) }
        func launch(_ name: String) throws -> TestDaemon {
            try TestDaemon(arguments: [
                "--no-real-devices", "--hub", "http://127.0.0.1:1", "--state-dir", root.appending(path: name).path,
                "--fleet-agent-access", "--fleet-agents-only", "--fleet-worker-pool", pool.path,
                "--fleet-emulator", "phone@" + image,
            ], demo: false, environment: ["TETHER_HUB_TOKEN": "thub_host_test", "TETHER_SIM_DEVICE_SET": ""])
        }
        func expectFull(_ name: String) async throws {
            let refused = try launch(name)
            let event = try await refused.event("error")
            #expect(event["message"]?.contains("No free Fleet worker slot") == true)
            #expect(!refused.output.contains("provisioned"))
            #expect(!manager.fileExists(atPath: root.appending(path: name + "/FleetAVDs").path))
        }
        let first = try launch("a")
        _ = try await first.event("started")
        let claimed = try await first.event("pool_reserved")
        #expect(claimed["pool_slot"] == "1")
        let initial = try #require(claimed["worker_generation"])
        checkWorkerDoctor(state: root.appending(path: "a"), slot: slot, occupied: true, generation: initial)
        try await expectFull("b")
        try await first.stop()
        let retired = try await first.event("retired")
        #expect(retired["worker_generation"] == claimed["worker_generation"])
        #expect(retired["pool_slot"] == "1")
        #expect(try manager.contentsOfDirectory(atPath: slot.path).isEmpty)
        checkWorkerDoctor(state: root.appending(path: "a"), slot: slot, occupied: false)
        let replacement: String
        do {
            let interrupted = try launch("c")
            _ = try await interrupted.event("started")
            let reserved = try await interrupted.event("pool_reserved")
            replacement = try #require(reserved["worker_generation"])
            #expect(initial != replacement)
            // TestDaemon sends SIGKILL and waits on deinit. No AVD is booted.
        }
        #expect(manager.fileExists(atPath: slot.appending(path: FleetWorkerPool.marker).path))
        checkWorkerDoctor(state: root.appending(path: "c"), slot: slot, occupied: true, generation: replacement)
        // A prior occupant used the same slot with a different state directory.
        checkWorkerDoctor(state: root.appending(path: "a"), slot: slot, occupied: true)
        try await expectFull("d")
        let spare = pool.appending(path: "2")
        try manager.createDirectory(at: spare, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        let retry = try launch("c")
        _ = try await retry.event("error")
        #expect(retry.output.contains("Cannot create a fresh Android home"))
        #expect(!retry.output.contains("pool_reserved"))
        #expect(try manager.contentsOfDirectory(atPath: spare.path).isEmpty)
        let other = try launch("e")
        _ = try await other.event("started")
        let second = try await other.event("pool_reserved")
        #expect(second["pool_slot"] == "2")
        try await other.stop()
        #expect(try manager.contentsOfDirectory(atPath: spare.path).isEmpty)
        checkWorkerDoctor(state: root.appending(path: "c"), slot: slot, occupied: true, generation: replacement)
    }
}

extension FleetWorkerPoolTests {
    @Test func aDrainedPoolRefusesNewGenerationsWithoutInterferingWithRetirement() throws {
        try create(root)
        defer { try? manager.removeItem(at: root) }
        for path in ["1", "2", "first", "second"] { try create(root.appending(path: path)) }
        let first = try FleetWorkerPool(root, state: root.appending(path: "first"))
        let second = root.appending(path: "second")
        let drain = root.appending(path: ".tether-drain")
        try create(drain)
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root, state: second) }
        #expect(try manager.contentsOfDirectory(atPath: root.appending(path: "2").path).isEmpty)
        try first.verify()
        try first.release()
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root, state: second) }
        try manager.removeItem(at: drain)
        try manager.createSymbolicLink(at: drain, withDestinationURL: root.appending(path: "absent"))
        #expect(throws: DaemonOptionError.self) { try FleetWorkerPool(root, state: second) }
        try manager.removeItem(at: drain)
        let next = try FleetWorkerPool(root, state: second)
        try next.release()
    }
}

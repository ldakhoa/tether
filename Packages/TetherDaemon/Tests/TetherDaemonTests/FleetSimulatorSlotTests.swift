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
        try provider.verifyForClaim(warm: false)
        syncs.withLock { $0 = true }
        #expect(throws: DeviceError.self) { try provider.verifyForClaim(warm: false) }
        await #expect(throws: DeviceError.self) { try await provider.warmUp() }
        #expect(try await provider.devices().first?.state == .shutdown)
        syncs.withLock { $0 = false }
        try await provider.boot(id)
        syncs.withLock { $0 = true }
        await #expect(throws: DeviceError.self) { try await provider.openSession(for: id) }
        #expect(throws: DeviceError.self) { try provider.verifyForClaim(warm: true) }
        try await provider.shutdown(id)
        try await provider.retire()
        #expect(try await source.devices().allSatisfy { $0.id != id })
    }

    @Test func lateSessionCannotSurviveRetirement() async throws {
        let source = DelayedInventory(loseReply: false)
        let provider = try await FleetSimulatorSlot.create(
            on: source, templateID: "fake.iphone-17", runtimeID: "fake.ios-26-3", syncs: { false }
        )
        let id = provider.created.id
        try await provider.boot(id)
        await source.beforeReturningSession { session in
            await #expect(throws: DeviceError.self) { try await provider.retire() }
            #expect(await source.deletions == 0)
            #expect(throws: DeviceError.self) { try provider.verifyForClaim(warm: false) }
            #expect(!session.isInvalidated)
        }
        await #expect(throws: DeviceError.self) { try await provider.openSession(for: id) }
        let opened = try #require(await source.opened)
        #expect(opened.isInvalidated)
        try await provider.retire()
        #expect(await source.deletions == 1)
        #expect(throws: DeviceError.self) { try provider.verifyForClaim(warm: true) }
    }

    @Test func lateSessionRechecksPrivacyAndCancellation() async throws {
        let source = DelayedInventory(loseReply: false)
        let syncs = Mutex(false)
        let provider = try await FleetSimulatorSlot.create(
            on: source, templateID: "fake.iphone-17", runtimeID: "fake.ios-26-3",
            syncs: { syncs.withLock { $0 } }
        )
        let id = provider.created.id
        try await provider.boot(id)
        await source.beforeReturningSession { _ in syncs.withLock { $0 = true } }
        await #expect(throws: DeviceError.self) { try await provider.openSession(for: id) }
        let denied = try #require(await source.opened)
        #expect(denied.isInvalidated)

        syncs.withLock { $0 = false }
        await source.beforeReturningSession { _ in withUnsafeCurrentTask { $0?.cancel() } }
        let opening = Task { try await provider.openSession(for: id) }
        await #expect(throws: CancellationError.self) { try await opening.value }
        let cancelled = try #require(await source.opened)
        #expect(cancelled !== denied)
        #expect(cancelled.isInvalidated)
        try await provider.retire()
        #expect(await source.deletions == 1)
    }

    @Test func lateBootCannotPublishAfterRetirement() async throws {
        let source = DelayedInventory(loseReply: false)
        let provider = try await FleetSimulatorSlot.create(
            on: source, templateID: "fake.iphone-17", runtimeID: "fake.ios-26-3", syncs: { false }
        )
        await source.beforeReturningBoot {
            await #expect(throws: DeviceError.self) { try await provider.retire() }
            #expect(await source.deletions == 0)
        }
        await #expect(throws: DeviceError.self) { try await provider.boot(provider.created.id) }
        #expect(try await provider.devices().isEmpty)
        try await provider.retire()
        #expect(await source.deletions == 1)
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
        try await provider.warmUp()
        #expect(try await provider.devices().first?.state == .booted)
        try await provider.retire()
        try await provider.retire()
        #expect(try await provider.devices().isEmpty)
        await #expect(throws: DeviceError.self) { try await provider.boot(device.id) }
        #expect(try await source.devices() == original)
    }

    @Test func unlistedDeviceAfterProvisioningBlocksClaimsButAllowsCleanup() async throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: "FleetClaim-" + UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let set = try FleetDeviceSet(state: root)
        let source = FakeBackend(devices: [], useSimulatorUUIDs: true)
        let provider = try await FleetSimulatorSlot.create(
            on: source, templateID: "fake.iphone-17", runtimeID: "fake.ios-26-3", deviceSet: set, syncs: { false }
        )
        let id = provider.created.id
        let own = set.directory.appending(path: id.rawValue)
        #expect(throws: DaemonOptionError.self) { try set.verifyForAccess(deviceID: "invalid") }
        #expect(throws: DaemonOptionError.self) { try provider.verifyForClaim(warm: false) }
        try manager.createSymbolicLink(at: own, withDestinationURL: root)
        #expect(throws: DaemonOptionError.self) { try provider.verifyForClaim(warm: false) }
        try manager.removeItem(at: own)
        try manager.createDirectory(at: own, withIntermediateDirectories: false)
        try provider.verifyForClaim(warm: false)
        let extra = set.directory.appending(path: UUID().uuidString)
        try manager.createDirectory(at: extra, withIntermediateDirectories: false)
        #expect(throws: DaemonOptionError.self) { try provider.verifyForClaim(warm: false) }
        await #expect(throws: DaemonOptionError.self) { try await provider.boot(id) }
        try manager.removeItem(at: extra)
        try await provider.boot(id)
        try manager.createSymbolicLink(at: extra, withDestinationURL: root.appending(path: "missing"))
        #expect(throws: DaemonOptionError.self) { try provider.verifyForClaim(warm: true) }
        await #expect(throws: DaemonOptionError.self) { try await provider.openSession(for: id) }
        try await provider.shutdown(id)
        try manager.removeItem(at: own)
        await #expect(throws: DaemonOptionError.self) { try await provider.retire() }
        #expect(try manager.destinationOfSymbolicLink(atPath: extra.path) == root.appending(path: "missing").path)
        try manager.removeItem(at: extra)
        try await provider.retire()
    }

    @Test func redirectedSimulatorDataBlocksUseAndDeletion() async throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: "FleetData-" + UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let set = try FleetDeviceSet(state: root)
        let source = FakeBackend(devices: [], useSimulatorUUIDs: true)
        let provider = try await FleetSimulatorSlot.create(
            on: source, templateID: "fake.iphone-17", runtimeID: "fake.ios-26-3", deviceSet: set, syncs: { false }
        )
        let id = provider.created.id.rawValue
        let data = set.directory.appending(path: id).appending(path: "data")
        let moved = root.appending(path: "moved")
        try manager.createDirectory(at: data, withIntermediateDirectories: true)
        try set.bindDevice(id)
        try provider.verifyForClaim(warm: false)
        try manager.moveItem(at: data, to: moved)
        try manager.createSymbolicLink(at: data, withDestinationURL: moved)
        #expect(throws: DaemonOptionError.self) { try provider.verifyForClaim(warm: true) }
        #expect(try await provider.devices().isEmpty)
        try manager.removeItem(at: data)
        try manager.createDirectory(at: data, withIntermediateDirectories: false)
        #expect(throws: DaemonOptionError.self) { try provider.verifyForClaim(warm: false) }
        await #expect(throws: DaemonOptionError.self) { try await provider.retire() }
        #expect(try await source.devices() == [provider.created])
        #expect(manager.fileExists(atPath: set.directory.appending(path: ".tether-pending").path))
    }

    @Test func replacedSimulatorDirectoryBlocksUseAndDeletion() async throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: "FleetMove-" + UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let set = try FleetDeviceSet(state: root)
        let source = FakeBackend(devices: [], useSimulatorUUIDs: true)
        let provider = try await FleetSimulatorSlot.create(
            on: source, templateID: "fake.iphone-17", runtimeID: "fake.ios-26-3", deviceSet: set, syncs: { false }
        )
        let id = provider.created.id.rawValue
        let own = set.directory.appending(path: id)
        try manager.createDirectory(at: own.appending(path: "data"), withIntermediateDirectories: true)
        try set.bindDevice(id)
        try provider.verifyForClaim(warm: false)
        try manager.moveItem(at: own, to: root.appending(path: "original"))
        try manager.createDirectory(at: own, withIntermediateDirectories: false)
        #expect(throws: DaemonOptionError.self) { try set.bindDevice(id) }
        #expect(throws: DaemonOptionError.self) { try provider.verifyForClaim(warm: true) }
        #expect(try await provider.devices().isEmpty)
        await #expect(throws: DaemonOptionError.self) { try await provider.retire() }
        #expect(try await source.devices() == [provider.created])
        #expect(manager.fileExists(atPath: set.directory.appending(path: ".tether-pending").path))
    }

    @Test(arguments: [true, false])
    func interruptedRemovalWaitKeepsMarkerAndDoesNotRepeatDeletion(cancel: Bool) async throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: "FleetRemoval-" + UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let set = try FleetDeviceSet(state: root)
        let source = FakeBackend(devices: [], useSimulatorUUIDs: true)
        let provider = try await FleetSimulatorSlot.create(
            on: source, templateID: "fake.iphone-17", runtimeID: "fake.ios-26-3", deviceSet: set, syncs: { false }
        )
        let id = provider.created.id.rawValue
        let original = set.directory.appending(path: id)
        let marker = set.directory.appending(path: ".tether-pending")
        try manager.createDirectory(at: original.appending(path: "data"), withIntermediateDirectories: true)
        try set.bindDevice(id)
        let timeout: Duration = cancel ? .seconds(10) : .milliseconds(500)
        let wait = Task { try await provider.retire(removalTimeout: timeout) }
        defer { wait.cancel() }
        let deadline = ContinuousClock.now + .seconds(3)
        while try await !source.devices().isEmpty, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        try #require(try await source.devices().isEmpty)
        if cancel {
            wait.cancel()
            await #expect(throws: CancellationError.self) { try await wait.value }
        } else {
            // Let the real deadline expire with an empty inventory but a
            // directory still present outside CoreSimulator's set.
            let moved = root.appending(path: "delayed")
            try manager.moveItem(at: original, to: moved)
            await #expect(throws: DaemonOptionError.self) { try await wait.value }
            try manager.moveItem(at: moved, to: original)
        }
        #expect(manager.fileExists(atPath: marker.path))
        #expect(try await provider.devices().isEmpty)
        try manager.removeItem(at: original)
        // The fake backend rejects another delete of the already retired ID.
        try await provider.retire()
        #expect(!manager.fileExists(atPath: marker.path))
    }

    @Test func lateProviderCleanupStillRequiresBothOriginalDirectories() async throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: "FleetLate-" + UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let set = try FleetDeviceSet(state: root)
        let source = FakeBackend(devices: [], useSimulatorUUIDs: true)
        let provider = try await FleetSimulatorSlot.create(
            on: source, templateID: "fake.iphone-17", runtimeID: "fake.ios-26-3", deviceSet: set, syncs: { false }
        )
        let original = set.directory.appending(path: provider.created.id.rawValue)
        let moved = root.appending(path: "moved")
        let data = original.appending(path: "data")
        let marker = set.directory.appending(path: ".tether-pending")
        try manager.createDirectory(at: data, withIntermediateDirectories: true)
        try set.bindDevice(provider.created.id.rawValue)
        let retirement = Task { try await provider.retire() }
        defer { retirement.cancel() }
        let deadline = ContinuousClock.now + .seconds(3)
        while try await !source.devices().isEmpty, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        try #require(try await source.devices().isEmpty)
        try manager.moveItem(at: data, to: moved)
        try manager.removeItem(at: original)
        // The live slot job waits past 45 seconds, which a hosted CoreSimulator can
        // take. The ordinary unit suite waits for a few polls of the same guard.
        let live = ProcessInfo.processInfo.environment["TETHER_TEST_FLEET_RUNTIME"] != nil
        try await Task.sleep(for: live ? .seconds(47) : .milliseconds(300))
        #expect(manager.fileExists(atPath: marker.path))
        try manager.removeItem(at: moved)
        try await retirement.value
        #expect(!manager.fileExists(atPath: marker.path))
    }

    @Test func removingParentAloneCannotConfirmDataRemoval() throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: "FleetDetached-" + UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let set = try FleetDeviceSet(state: root)
        try set.beginProvisioning()
        let id = UUID().uuidString
        let original = set.directory.appending(path: id)
        let data = original.appending(path: "data")
        let moved = root.appending(path: "moved")
        try manager.createDirectory(at: original, withIntermediateDirectories: false)
        #expect(throws: DaemonOptionError.self) { try set.bindDevice(id) }
        try manager.createDirectory(at: moved, withIntermediateDirectories: false)
        try manager.createSymbolicLink(at: data, withDestinationURL: moved)
        #expect(throws: DaemonOptionError.self) { try set.bindDevice(id) }
        try manager.removeItem(at: data)
        try manager.moveItem(at: moved, to: data)
        try set.bindDevice(id)
        try manager.moveItem(at: data, to: moved)
        try manager.removeItem(at: original)
        let error = #expect(throws: DaemonOptionError.self) { try set.confirmRetirement() }
        #expect(error?.message == "Fleet simulator removal unconfirmed (root: deleted, data: linked).")
        #expect(manager.fileExists(atPath: set.directory.appending(path: ".tether-pending").path))
        try manager.removeItem(at: moved)
        try set.confirmRetirement()
    }

    @Test func renamedSimulatorDoesNotProveRetirement() throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: "FleetMoved-" + UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let set = try FleetDeviceSet(state: root)
        try set.beginProvisioning()
        let id = UUID().uuidString
        let original = set.directory.appending(path: id)
        let moved = root.appending(path: "moved")
        let marker = set.directory.appending(path: ".tether-pending")
        try manager.createDirectory(at: original.appending(path: "data"), withIntermediateDirectories: true)
        try Data("synthetic".utf8).write(to: original.appending(path: "session"))
        try set.bindDevice(id)
        try manager.moveItem(at: original, to: moved)
        // Removing a replacement at the old path cannot confirm deletion of the original.
        try manager.createDirectory(at: original, withIntermediateDirectories: false)
        try manager.removeItem(at: original)
        let error = #expect(throws: DaemonOptionError.self) { try set.confirmRetirement() }
        #expect(error?.message == "Fleet simulator removal unconfirmed (root: linked, data: linked).")
        try #require(manager.fileExists(atPath: marker.path))
        #expect(manager.fileExists(atPath: moved.appending(path: "session").path))
        try manager.removeItem(at: moved)
        try set.confirmRetirement()
        #expect(!manager.fileExists(atPath: marker.path))
    }

    @Test func retryAfterDeletionOnlyConfirmsTheOriginalEmptySet() async throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: "FleetRetry-" + UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let set = try FleetDeviceSet(state: root)
        let source = FakeBackend(devices: [])
        let provider = try await FleetSimulatorSlot.create(
            on: source, templateID: "fake.iphone-17", runtimeID: "fake.ios-26-3", deviceSet: set
        )
        let leftover = set.directory.appending(path: UUID().uuidString)
        let marker = set.directory.appending(path: ".tether-pending")
        try manager.createDirectory(at: leftover, withIntermediateDirectories: false)
        await #expect(throws: DaemonOptionError.self) { try await provider.retire() }
        #expect(try await source.devices().isEmpty)
        #expect(manager.fileExists(atPath: marker.path))
        try manager.removeItem(at: leftover)

        // A stale inventory or a replacement with identical metadata must
        // never trigger a second deletion after the first was acknowledged.
        source.setDevices([provider.created])
        await #expect(throws: DeviceError.self) {
            try await provider.retire(removalTimeout: .seconds(120), pollDelay: .zero)
        }
        #expect(try await source.devices() == [provider.created])
        #expect(try await provider.devices().isEmpty)
        #expect(manager.fileExists(atPath: marker.path))
        source.setDevices([])
        try await provider.retire()
        try await provider.retire()
        #expect(!manager.fileExists(atPath: marker.path))
    }

    @Test(arguments: [false, true])
    func deletionRequiresAcknowledgementAndFreshInventory(loseReply: Bool) async throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: "FleetAck-" + UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let source = DelayedInventory(loseReply: loseReply)
        let provider = try await FleetSimulatorSlot.create(
            on: source, templateID: "fake.iphone-17", runtimeID: "fake.ios-26-3",
            deviceSet: FleetDeviceSet(state: root)
        )
        if loseReply {
            await #expect(throws: DeviceError.self) { try await provider.retire() }
            await #expect(throws: DeviceError.self) { try await provider.retire() }
        } else {
            try await provider.retire()
            try await provider.retire()
        }
        #expect(await source.deletions == 1)
        #expect(manager.fileExists(atPath: root.appending(path: "FleetDevices/.tether-pending").path) == loseReply)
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
                // A thread-directed raise can return before termination on Darwin.
                // Keep the worker alive with its lock until the process dies.
                guard kill(getpid(), SIGKILL) == 0 else { _exit(EXIT_FAILURE) }
                sleep(2)
                _exit(EXIT_FAILURE)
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

    @Test func unavailableSimulatorAndReplacedSetBlockRecovery() async throws {
        let manager = FileManager.default
        let state = manager.temporaryDirectory.appending(path: "FleetPending-" + UUID().uuidString)
        try manager.createDirectory(at: state, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: state) }
        let worker = try FleetDeviceSet(state: state)
        let unavailable = worker.directory.appending(path: UUID().uuidString)
        try manager.createDirectory(at: unavailable, withIntermediateDirectories: false)
        #expect(throws: DaemonOptionError.self) { try worker.beginProvisioning() }
        let source = FakeBackend(devices: [])
        await #expect(throws: DaemonOptionError.self) {
            _ = try await FleetSimulatorSlot.create(
                on: source, templateID: "fake.iphone-17", runtimeID: "fake.ios-26-3", deviceSet: worker,
                beforeProvisioning: { Issue.record("Unavailable simulator consumed capacity") }
            )
        }
        #expect(try await source.devices().isEmpty)
        try manager.removeItem(at: unavailable)
        try worker.beginProvisioning()
        try manager.createDirectory(at: unavailable, withIntermediateDirectories: false)
        #expect(throws: DaemonOptionError.self) { try worker.confirmRetirement() }
        #expect(manager.fileExists(atPath: unavailable.path))
        try manager.moveItem(at: worker.directory, to: state.appending(path: "old"))
        try manager.createDirectory(at: worker.directory, withIntermediateDirectories: false)
        #expect(throws: DaemonOptionError.self) { try worker.confirmRetirement() }
    }

    @Test func aReplacementDirectoryCannotStandInForTheProvisioningMarker() async throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: "FleetSwapped-" + UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let set = try FleetDeviceSet(state: root)
        let source = FakeBackend(devices: [])
        let slot = try await FleetSimulatorSlot.create(
            on: source, templateID: "fake.iphone-17", runtimeID: "fake.ios-26-3", deviceSet: set
        )
        let marker = set.directory.appending(path: ".tether-pending")
        try manager.moveItem(at: marker, to: root.appending(path: "original"))
        try manager.createDirectory(at: marker, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        await #expect(throws: DaemonOptionError.self) { try await slot.retire() }
        #expect(try await source.devices() == [slot.created])
        #expect(throws: DaemonOptionError.self) { try set.confirmRetirement() }
        #expect(manager.fileExists(atPath: marker.path))
    }

    @Test(arguments: [false, true])
    func privacyMustSurviveUntilRetirement(changeMarker: Bool) throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: "FleetPrivacy-" + UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let set = try FleetDeviceSet(state: root)
        try set.beginProvisioning()
        let marker = set.directory.appending(path: ".tether-pending")
        let changed = changeMarker ? marker : set.directory
        try manager.setAttributes([.posixPermissions: 0o750], ofItemAtPath: changed.path)
        #expect(throws: DaemonOptionError.self) { try set.verifyIdentity() }
        #expect(throws: DaemonOptionError.self) { try set.confirmRetirement() }
        #expect(manager.fileExists(atPath: marker.path))
        try manager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: changed.path)
        try set.confirmRetirement()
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
                _ = try await FleetSimulatorSlot.create(
                    on: source, templateID: model, runtimeID: runtime,
                    beforeProvisioning: { Issue.record("Invalid catalog selection consumed capacity") }
                )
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
        try FileManager.default.createDirectory(
            at: directory, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700]
        )
        try await provision(in: FleetDeviceSet(state: directory), runtime: runtime)
        _ = try FleetDeviceSet(state: directory)
        try FileManager.default.removeItem(at: directory)
    }

    // Optional cross-check against the separately built CLI. A failed
    // diagnostic must still let this test retire its own stopped simulator.
    private func checkDoctor(_ set: FleetDeviceSet, occupied: Bool) {
        checkWorkerDoctor(state: set.directory.deletingLastPathComponent(), occupied: occupied)
    }

    private func provision(in set: FleetDeviceSet, runtime: String) async throws {
        let source = SimulatorBackend(dedicatedSet: set)
        try #require(try await source.devices().isEmpty)
        let provider = try await FleetSimulatorSlot.create(
            on: source, templateID: "com.apple.CoreSimulator.SimDeviceType.iPhone-17", runtimeID: runtime, deviceSet: set
        )
        let visible = try await provider.devices()
        #expect(visible == [provider.created])
        #expect(provider.created.state == .shutdown)
        let data = set.directory.appending(path: provider.created.id.rawValue).appending(path: "data")
        #expect(try data.resourceValues(forKeys: [.isDirectoryKey]).isDirectory == true)
        try set.bindDevice(provider.created.id.rawValue)
        try set.verifyForAccess(deviceID: provider.created.id.rawValue)
        checkDoctor(set, occupied: true)
        let alias = set.directory.deletingLastPathComponent().appending(path: "alias")
        try FileManager.default.createSymbolicLink(at: alias, withDestinationURL: set.directory)
        for path in [set.directory, alias] {
            let shared = SimulatorBackend(deviceSetPath: path)
            await #expect(throws: DeviceError.self) { try await shared.devices() }
        }
        let start = ContinuousClock.now
        try await provider.retire()
        print("Stopped Fleet simulator retirement took \(ContinuousClock.now - start)")
        try await provider.retire()
        try #require(try await source.devices().isEmpty)
        checkDoctor(set, occupied: false)
    }
}

private actor DelayedInventory: DeviceBackend {
    nonisolated let id = "fake"
    nonisolated let displayName = "Delayed inventory"
    private let backend = FakeBackend(devices: [])
    private let loseReply: Bool
    private var stale: [DeviceDescriptor]?
    private(set) var deletions = 0

    init(loseReply: Bool) { self.loseReply = loseReply }

    func catalog() async throws -> DeviceCatalog { try await backend.catalog() }
    func createDevice(name: String, templateID: DeviceTemplate.ID, runtimeID: OSRuntime.ID) async throws -> DeviceDescriptor {
        try await backend.createDevice(name: name, templateID: templateID, runtimeID: runtimeID)
    }

    func devices() async throws -> [DeviceDescriptor] {
        if let stale {
            self.stale = nil
            return stale
        }
        return try await backend.devices()
    }

    func deleteDevice(_ id: DeviceID) async throws {
        deletions += 1
        stale = try await backend.devices()
        try await backend.deleteDevice(id)
        if loseReply { throw DeviceError.operationFailed("Lost delete acknowledgement") }
    }

    nonisolated func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { backend.deviceChanges() }
    private var interruptBoot: (@Sendable () async -> Void)?

    func beforeReturningBoot(_ body: @escaping @Sendable () async -> Void) {
        interruptBoot = body
    }

    func boot(_ id: DeviceID) async throws {
        try await backend.boot(id)
        let callback = interruptBoot
        interruptBoot = nil
        await callback?()
    }

    func shutdown(_ id: DeviceID) async throws { try await backend.shutdown(id) }
    private(set) var opened: FakeSession?
    private var interrupt: (@Sendable (FakeSession) async -> Void)?

    func beforeReturningSession(_ body: @escaping @Sendable (FakeSession) async -> Void) {
        interrupt = body
    }

    func openSession(for id: DeviceID) async throws -> any DeviceSession {
        let session = try #require(try await backend.openSession(for: id) as? FakeSession)
        opened = session
        let callback = interrupt
        interrupt = nil
        await callback?(session)
        return session
    }
}

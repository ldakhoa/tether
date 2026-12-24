import Foundation
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
@testable import TetherDaemonCore

/// How a preparation ends: its device is shut down and stays, and only a complete one is offered
/// for saving.
@Suite("Ending a preparation")
struct FleetPreparationTests {
    private func booted() async throws -> PreparedSlot {
        let slot = try await PreparedSlot(FleetSimulatorSlot.create(
            on: FakeBackend(devices: [], useSimulatorUUIDs: true), templateID: "fake.iphone-17", runtimeID: "fake.ios-26-3",
            syncs: { false }))
        try await slot.boot(slot.created.id)
        return slot
    }

    private func state(_ slot: PreparedSlot) async throws -> DeviceState? { try await slot.devices().first?.state }

    @Test func aSaveWaitsUntilQuietWritesTheGuestsDataAndThenShutsDown() async throws {
        let slot = try await booted()
        let saved = try await Daemon.keepPrepared(slot, saving: true, output: DaemonOutput(json: true), shutdown: DaemonShutdown()) {
            slot.note("settled")
            return .init(seconds: 21, quiet: true)
        }
        #expect(saved)
        #expect(slot.steps == ["settled", "flushed", "shut down"])
        #expect(try await state(slot) == .shutdown)
    }

    @Test func endingWithoutASaveKeepsTheDeviceAndOffersNothing() async throws {
        let slot = try await booted()
        let saved = try await Daemon.keepPrepared(slot, saving: false, output: DaemonOutput(json: true), shutdown: DaemonShutdown()) {
            Issue.record("Waited although nothing is saved")
            return .init(seconds: 0, quiet: true)
        }
        #expect(!saved)
        #expect(try await state(slot) == .shutdown)
    }

    @Test func aGuestThatCouldNotWriteItsDataIsShutDownButNotOffered() async throws {
        let slot = try await booted()
        slot.failFlush()
        await #expect(throws: DeviceError.self) {
            try await Daemon.keepPrepared(slot, saving: true, output: DaemonOutput(json: true), shutdown: DaemonShutdown()) {
                .init(seconds: 21, quiet: true)
            }
        }
        #expect(try await state(slot) == .shutdown)
    }

    @Test func aSaveThatIsInterruptedKeepsTheDeviceWithoutOfferingIt() async throws {
        let slot = try await booted()
        let shutdown = DaemonShutdown()
        let saved = try await Daemon.keepPrepared(slot, saving: true, output: DaemonOutput(json: true), shutdown: shutdown) {
            shutdown.request()
            throw CancellationError()
        }
        #expect(!saved)
        #expect(try await state(slot) == .shutdown)
    }
}

/// How a worker's device ends when its holder asked for it to be saved.
@Suite("Shutting a held device down for its save")
struct FleetSaveEndTests {
    private func booted() async throws -> PreparedSlot {
        let slot = try await PreparedSlot(FleetSimulatorSlot.create(
            on: FakeBackend(devices: [], useSimulatorUUIDs: true), templateID: "fake.iphone-17", runtimeID: "fake.ios-26-3",
            syncs: { false }))
        try await slot.boot(slot.created.id)
        return slot
    }

    @Test func aQuietDeviceIsWrittenAndShutDownInThatOrder() async throws {
        let slot = try await booted()
        let failure = await Daemon.shutDownForSaving(slot, shutdown: DaemonShutdown()) {
            slot.note("settled")
            return .init(seconds: 21, quiet: true)
        }
        #expect(failure == nil)
        #expect(slot.steps == ["settled", "flushed", "shut down"])
        #expect(try await slot.devices().first?.state == .shutdown)
    }

    @Test func aDeviceThatStaysBusyIsNotSaved() async throws {
        let slot = try await booted()
        let failure = await Daemon.shutDownForSaving(slot, shutdown: DaemonShutdown()) { .init(seconds: 300, quiet: false) }
        #expect(failure == .notQuiet)
        #expect(slot.steps.isEmpty)
    }

    @Test func missingWritesOrAStoppedDeviceAreNotSaved() async throws {
        let slot = try await booted()
        slot.failFlush()
        #expect(await Daemon.shutDownForSaving(slot, shutdown: DaemonShutdown()) { .init(seconds: 21, quiet: true) } == .notShutDown)
        let off = try await booted()
        try await off.shutdown(off.created.id)
        let failure = await Daemon.shutDownForSaving(off, shutdown: DaemonShutdown()) {
            Issue.record("Waited for a device that is off")
            return .init(seconds: 0, quiet: true)
        }
        #expect(failure == .notShutDown)
    }

    @Test func aWorkerAskedToStopSavesNothing() async throws {
        let slot = try await booted()
        let shutdown = DaemonShutdown()
        let failure = await Daemon.shutDownForSaving(slot, shutdown: shutdown) {
            shutdown.request()
            throw CancellationError()
        }
        #expect(failure == .interrupted)
        #expect(slot.steps.isEmpty)
    }
}

private final class PreparedSlot: FleetWorkerSlot {
    private struct State {
        var steps: [String] = []
        var flushFails = false
    }

    let id = "fake"
    let displayName = "Prepared device"
    private let slot: FleetSimulatorSlot
    private let state = Mutex(State())

    init(_ slot: FleetSimulatorSlot) { self.slot = slot }

    var steps: [String] { state.withLock { $0.steps } }
    func note(_ step: String) { state.withLock { $0.steps.append(step) } }
    func failFlush() { state.withLock { $0.flushFails = true } }

    var created: DeviceDescriptor { slot.created }
    func verifyForClaim(warm: Bool) throws { try slot.verifyForClaim(warm: warm) }
    func retire() async throws { try await slot.retire() }
    func guestStopped() async -> Bool { await slot.guestStopped() }
    func guestProcesses() async -> [pid_t] { [] }
    func flushGuest() async throws {
        if state.withLock({ $0.flushFails }) { throw DeviceError.operationFailed("Android could not write its data.") }
        note("flushed")
    }
    func devices() async throws -> [DeviceDescriptor] { try await slot.devices() }
    func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { slot.deviceChanges() }
    func boot(_ id: DeviceID) async throws { try await slot.boot(id) }
    func shutdown(_ id: DeviceID) async throws {
        try await slot.shutdown(id)
        note("shut down")
    }
    func openSession(for id: DeviceID) async throws -> any DeviceSession { try await slot.openSession(for: id) }
}

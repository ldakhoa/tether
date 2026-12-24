import Foundation
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
import TetherHubLink
@testable import TetherDaemonCore

/// A worker that starts without a device and makes one when a booking asks for it.
@Suite("Making a device for a booking")
struct FleetCreationTests {
    private static let phone = (template: "fake.iphone-17", runtime: "fake.ios-26-3")

    /// A worker with a pool of one place on made-up devices.
    private final class Bench: Sendable {
        let root: URL
        let source = FakeBackend()
        let slot = FleetOpenSlot(id: "fake")
        let place: FleetWorkerPlace
        let creation: FleetCreation
        let output = DaemonOutput(json: true)
        let ended = Mutex(0)

        /// - Parameters:
        ///   - overloaded: what the Mac says of its load, one answer for each look.
        ///   - making: runs right before the device is made, after its place was taken.
        init(
            draining: Bool = false, shortage: HubCreationFailure? = nil, overloaded: [Bool] = [],
            patience: Duration = .seconds(30), usual: Duration = .seconds(60), making: @escaping @Sendable () async throws -> Void = {}
        ) throws {
            let root = FileManager.default.temporaryDirectory.appending(path: "FleetCreation-" + UUID().uuidString)
            for folder in [root, root.appending(path: "pool"), root.appending(path: "pool/1"), root.appending(path: "state")] {
                try FileManager.default.createDirectory(
                    at: folder, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
            }
            self.root = root
            place = FleetWorkerPlace(taking: {
                try FleetWorkerPool(root.appending(path: "pool"), state: root.appending(path: "state"), simulator: true)
            }, reserved: { _ in })
            let registry = DeviceRegistry(backends: [slot])
            let looks = Mutex(overloaded)
            let wake = Mutex<(@Sendable () -> Void)?>(nil)
            creation = FleetCreation(slot: slot, place: place, steps: .init(
                blueprints: { [] },
                make: { [source] template, runtime, reserve in
                    try reserve()
                    try await making()
                    return try await FleetSimulatorSlot.create(
                        on: source, templateID: template, runtimeID: runtime, syncs: { false })
                },
                draining: { draining }, shortage: { shortage },
                isListed: { id in
                    let rows = await registry.refresh()
                    return rows.count == 1 && rows[0].id == id && rows[0].state == .booted
                },
                isOverloaded: { looks.withLock { $0.isEmpty ? false : $0.removeFirst() } },
                end: { wake.withLock { $0 }?() }, usual: usual,
                patience: patience, interval: .milliseconds(20)
            ), output: output)
            wake.withLock { wake in
                wake = { [weak self] in self?.ended.withLock { $0 += 1 } }
            }
        }

        deinit { try? FileManager.default.removeItem(at: root) }

        /// Whether a marker holds the pool's place.
        var isPlaceTaken: Bool {
            let found = try? FileManager.default.contentsOfDirectory(atPath: root.appending(path: "pool/1").path)
            return found?.isEmpty == false
        }

        func create() async throws(HubCreationFailure) -> DeviceID {
            try await creation.create(template: FleetCreationTests.phone.template, runtime: FleetCreationTests.phone.runtime)
        }

        /// What the worker does at its end.
        func retire() async throws {
            guard case .made(let made) = await creation.finish() else { return }
            try await made.retire()
            try place.release()
        }
    }

    private func isNothingMade(_ ending: FleetCreation.Ending) -> Bool {
        if case .nothingMade = ending { true } else { false }
    }

    @Test func aDeviceIsHiddenUntilItRunsAndGoneAfterwards() async throws {
        let bench = try Bench(overloaded: [true, true])
        let before = try await bench.source.devices()
        #expect(try await bench.slot.devices().isEmpty)
        #expect(!bench.isPlaceTaken)
        #expect(throws: DeviceError.self) { try bench.slot.verifyForClaim(warm: false) }

        let id = try await bench.create()
        #expect(bench.isPlaceTaken)
        #expect(try await bench.slot.devices().isEmpty)
        await #expect(throws: DeviceError.self) { try await bench.slot.boot(id) }

        try await bench.creation.boot(serviceTier: nil)
        let rows = try await bench.slot.devices()
        #expect(rows.map(\.id) == [id])
        #expect(rows.first?.state == .booted)
        try bench.slot.verifyForClaim(warm: false)
        #expect(bench.ended.withLock { $0 } == 0)

        try await bench.retire()
        #expect(!bench.isPlaceTaken)
        #expect(try await bench.source.devices() == before)
    }

    @Test func aWorkerTakesOneOrderInItsLife() async throws {
        let bench = try Bench()
        _ = try await bench.create()
        await #expect(throws: HubCreationFailure.busy) { _ = try await bench.create() }
        #expect(await bench.creation.blueprints() == nil)
        // Its device is somebody's, so neither a drain nor the supervisor ends it.
        #expect(!bench.creation.close())
        try await bench.retire()
    }

    @Test(arguments: [HubCreationFailure.lowDisk, .lowMemory])
    func aMacWithoutRoomBeginsNothing(reason: HubCreationFailure) async throws {
        let bench = try Bench(shortage: reason)
        await #expect(throws: reason) { _ = try await bench.create() }
        #expect(!bench.isPlaceTaken)
        #expect(await isNothingMade(bench.creation.finish()))
    }

    @Test func aPoolWithoutAPlaceBeginsNothing() async throws {
        let draining = try Bench(draining: true)
        await #expect(throws: HubCreationFailure.poolFull) { _ = try await draining.create() }
        #expect(await isNothingMade(draining.creation.finish()))

        let full = try Bench()
        let other = full.root.appending(path: "other")
        try FileManager.default.createDirectory(
            at: other, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        let taken = try FleetWorkerPool(full.root.appending(path: "pool"), state: other, simulator: true)
        await #expect(throws: HubCreationFailure.poolFull) { _ = try await full.create() }
        #expect(await isNothingMade(full.creation.finish()))
        try taken.release()
    }

    @Test func aFailureHalfwayIsNotCalledClean() async throws {
        let bench = try Bench { throw DeviceError.operationFailed("simctl failed") }
        await #expect(throws: HubCreationFailure.create) { _ = try await bench.create() }
        guard case .unconfirmed = await bench.creation.finish() else {
            Issue.record("Something may be left, and the worker must say so")
            return
        }
        #expect(bench.isPlaceTaken)
    }

    @Test func whatIsUndoneAgainGivesItsPlaceBack() async throws {
        let bench = try Bench { throw FleetProvisioningUndone(cause: DeviceError.operationFailed("no copy")) }
        await #expect(throws: HubCreationFailure.create) { _ = try await bench.create() }
        #expect(!bench.isPlaceTaken)
        #expect(await isNothingMade(bench.creation.finish()))
    }

    @Test func aDeviceNobodyWantsAnyMoreIsFinishedAndThenDeleted() async throws {
        let (asked, begun) = AsyncStream<Void>.makeStream()
        let (allowed, allow) = AsyncStream<Void>.makeStream()
        let bench = try Bench {
            begun.yield(())
            for await _ in allowed { break }
        }
        let before = try await bench.source.devices()
        let making = Task { try await bench.create() }
        for await _ in asked { break }
        bench.creation.discard()
        #expect(bench.ended.withLock { $0 } == 1)
        let retiring = Task { try await bench.retire() }
        // The worker waits for the tool instead of leaving what it makes behind.
        allow.yield(())
        try await retiring.value
        _ = try await making.value
        await #expect(throws: HubCreationFailure.cancelled) { try await bench.creation.boot(serviceTier: nil) }
        #expect(try await bench.source.devices() == before)
        #expect(!bench.isPlaceTaken)
    }

    @Test func aSlowCreationIsToldLikeAnyOtherAndGoesOn() async throws {
        let quick = try Bench()
        _ = try await quick.create()
        #expect(!quick.output.hub.pending.contains { $0.event == "creation_stalled" })
        try await quick.retire()

        let slow = try Bench(usual: .milliseconds(20)) { try await Task.sleep(for: .milliseconds(400)) }
        _ = try await slow.create()
        let told = slow.output.hub.pending.filter { $0.event == "creation_stalled" }
        #expect(told.count == 1)
        #expect(told.first?.device == nil && told.first?.reason == "create")
        try await slow.retire()
        #expect(!slow.isPlaceTaken)
    }

    @Test func aMacThatStaysTooBusySaysSo() async throws {
        let bench = try Bench(overloaded: Array(repeating: true, count: 10_000), patience: .milliseconds(100))
        _ = try await bench.create()
        await #expect(throws: HubCreationFailure.busy) { try await bench.creation.boot(serviceTier: nil) }
        try await bench.retire()
        #expect(!bench.isPlaceTaken)
    }

    @Test func aCancelledStartEndsAtOnce() async throws {
        let bench = try Bench(overloaded: Array(repeating: true, count: 1_000_000), patience: .seconds(600))
        _ = try await bench.create()
        let starting = Task { () async -> HubCreationFailure? in
            do throws(HubCreationFailure) {
                try await bench.creation.boot(serviceTier: nil)
                return nil
            } catch { return error }
        }
        try await Task.sleep(for: .milliseconds(200))
        bench.creation.discard()
        #expect(await starting.value == .cancelled)
        try await bench.retire()
        #expect(!bench.isPlaceTaken)
    }

    @Test func aDrainOrTheSupervisorEndsAWorkerNobodyAsked() async throws {
        for draining in [true, false] {
            let bench = try Bench(draining: draining)
            await bench.creation.watch(releasesBefore: 3, interval: .milliseconds(10), releases: { 4 }).value
            #expect(bench.ended.withLock { $0 } == 1)
            await #expect(throws: HubCreationFailure.busy) { _ = try await bench.create() }
            #expect(await isNothingMade(bench.creation.finish()))
        }
        let bench = try Bench()
        let watch = bench.creation.watch(releasesBefore: 3, interval: .milliseconds(10), releases: { 3 })
        try await Task.sleep(for: .milliseconds(100))
        #expect(bench.creation.isOpen)
        // Once it took an order, the watch is over.
        _ = try await bench.create()
        await watch.value
        #expect(bench.ended.withLock { $0 } == 0)
        try await bench.retire()
    }

    @Test func theMacsOwnLimitsAreNamed() throws {
        let folder = FileManager.default.temporaryDirectory
        var limits = FleetWorkerCapacity.Limits()
        limits.freeDisk = 1
        #expect(FleetWorkerCapacity.shortage(at: folder, limits: limits, pressure: .normal) == nil)
        #expect(FleetWorkerCapacity.shortage(at: folder, limits: limits, pressure: .critical) == .lowMemory)
        #expect(FleetWorkerCapacity.shortage(at: folder, limits: limits, pressure: nil) == .lowMemory)
        limits.pressure = .off
        #expect(FleetWorkerCapacity.shortage(at: folder, limits: limits, pressure: .critical) == nil)
        limits.freeDisk = .max
        #expect(FleetWorkerCapacity.shortage(at: folder, limits: limits, pressure: .normal) == .lowDisk)
        #expect(FleetWorkerCapacity.shortage(
            at: folder.appending(path: UUID().uuidString), limits: limits, pressure: .normal) == .lowDisk)
    }
}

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

    /// A worker with a pool of one place, unless told otherwise, on made-up devices.
    private final class Bench: Sendable {
        let root: URL
        let source = FakeBackend()
        let slot = FleetOpenSlot(id: "fake")
        let place: FleetWorkerPlace
        let creation: FleetCreation
        let output: DaemonOutput
        let ended = Mutex(0)

        /// - Parameters:
        ///   - places: the pool's folders below its numbered places.
        ///   - overloaded: what the Mac says of its load, one answer for each look.
        ///   - making: runs right before the device is made, after its place was taken.
        init(
            places: [String] = ["1"], draining: Bool = false, shortage: HubCreationFailure? = nil, overloaded: [Bool] = [],
            patience: Duration = .seconds(30), usual: Duration = .seconds(60),
            output: DaemonOutput = DaemonOutput(json: true), making: @escaping @Sendable () async throws -> Void = {}
        ) throws {
            let root = FileManager.default.temporaryDirectory.appending(path: "FleetCreation-" + UUID().uuidString)
            let folders = ["", "pool", "state"] + places.map { "pool/" + $0 }
            for folder in folders.map({ $0.isEmpty ? root : root.appending(path: $0) }) {
                try FileManager.default.createDirectory(
                    at: folder, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
            }
            self.root = root
            self.output = output
            place = FleetWorkerPlace(taking: { simulator in
                try FleetWorkerPool(root.appending(path: "pool"), state: root.appending(path: "state"), simulator: simulator)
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
                draining: { draining },
                hasRoom: { (try? FleetWorkerPool.hasRoom(at: root.appending(path: "pool"), simulator: $0)) == true },
                shortage: { shortage },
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
        // Asked first, it says so and still takes the next order.
        #expect(bench.creation.noRoom(emulator: false) == reason)
        #expect(bench.creation.isOpen)
        await #expect(throws: reason) { _ = try await bench.create() }
        #expect(!bench.isPlaceTaken)
        #expect(await isNothingMade(bench.creation.finish()))
    }

    @Test func aPoolWithoutAPlaceBeginsNothing() async throws {
        let draining = try Bench(draining: true)
        #expect(draining.creation.isFull(emulator: false))
        #expect(draining.creation.noRoom(emulator: false) == .poolFull)
        await #expect(throws: HubCreationFailure.poolFull) { _ = try await draining.create() }
        #expect(await isNothingMade(draining.creation.finish()))

        let full = try Bench()
        let other = full.root.appending(path: "other")
        try FileManager.default.createDirectory(
            at: other, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        let taken = try FleetWorkerPool(full.root.appending(path: "pool"), state: other, simulator: true)
        #expect(full.creation.isFull(emulator: false))
        #expect(full.creation.noRoom(emulator: false) == .poolFull)
        // It heard so before it began, and takes the next order.
        #expect(full.creation.isOpen)
        await #expect(throws: HubCreationFailure.poolFull) { _ = try await full.create() }
        #expect(await isNothingMade(full.creation.finish()))
        try taken.release()
    }

    @Test func aWorkerForEitherPlatformTakesThePlaceTheRequestNeeds() async throws {
        let bench = try Bench(places: ["1", "1/.tether-ios-only", "2"])
        #expect(!bench.creation.isFull(emulator: true) && !bench.creation.isFull(emulator: false))
        #expect(bench.creation.noRoom(emulator: false) == nil)
        // The place no emulator could use goes first, so there is still one for either.
        #expect(bench.place.pool?.number == 1)
        #expect(bench.place.fields["platform"] == "ios")
        #expect(!bench.creation.isFull(emulator: true) && !bench.creation.isFull(emulator: false))
        // An emulator on the last general place leaves none for another emulator.
        let other = bench.root.appending(path: "other")
        try FileManager.default.createDirectory(
            at: other, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        let emulator = try FleetWorkerPool(bench.root.appending(path: "pool"), state: other, simulator: false)
        #expect(emulator.number == 2)
        #expect(bench.creation.isFull(emulator: true))

        let id = try await bench.create()
        try await bench.creation.boot(serviceTier: nil)
        #expect(try await bench.slot.devices().map(\.id) == [id])
        try await bench.retire()
        #expect(!bench.creation.isFull(emulator: false))
        #expect(bench.creation.isFull(emulator: true))
        try emulator.release()
        #expect(!bench.creation.isFull(emulator: true))
    }

    @Test func aRefusedPlatformLeavesTheWorkerOpenForTheOther() async throws {
        let bench = try Bench(places: ["1", "1/.tether-ios-only"])
        #expect(bench.creation.isFull(emulator: true) && !bench.creation.isFull(emulator: false))
        #expect(bench.creation.noRoom(emulator: true) == .poolFull)
        #expect(bench.creation.isOpen && bench.place.pool == nil)
        _ = try await bench.create()
        try await bench.retire()
    }

    @Test func aPlaceTakenForAnOrderThatNeverCameGoesBack() async throws {
        let bench = try Bench()
        #expect(bench.creation.noRoom(emulator: false) == nil)
        #expect(bench.isPlaceTaken)
        // Asked again for the other platform, it changes its place instead of taking two.
        #expect(bench.creation.noRoom(emulator: true) == nil)
        #expect(bench.place.fields["platform"] == "android")
        #expect(await isNothingMade(bench.creation.finish()))
        #expect(!bench.isPlaceTaken)
        #expect(bench.creation.noRoom(emulator: false) == .busy)
        #expect(!bench.isPlaceTaken)
    }

    @Test func aDeviceIsShownUnderTheBackendTheRegistryKnows() async throws {
        let slot = FleetOpenSlot(id: "simulator")
        let source = FakeBackend()
        let made = try await FleetSimulatorSlot.create(
            on: source, templateID: Self.phone.template, runtimeID: Self.phone.runtime, syncs: { false })
        let registry = DeviceRegistry(backends: [slot])
        slot.fill(made)
        try await made.warmUp()
        slot.offer()
        let rows = await registry.refresh()
        #expect(rows.map(\.backendID) == ["simulator"])
        #expect(slot.created.backendID == "simulator" && slot.created.id == made.created.id)
        try await registry.shutdown(made.created.id)
        try await made.retire()
    }

    @Test func theSystemSaysWhichPlatformADeviceIs() {
        #expect(FleetCreation.isEmulator("system-images/android-35/google_apis/arm64-v8a/"))
        #expect(!FleetCreation.isEmulator("com.apple.CoreSimulator.SimRuntime.iOS-26-3"))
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

        // Keep the make step open until the watch has reported it. On a busy Mac both timers
        // could wake together and creation could finish before the watch even ran.
        let output = DaemonOutput(json: true)
        let slow = try Bench(usual: .milliseconds(20), output: output) {
            let deadline = ContinuousClock.now + .seconds(10)
            while !output.hub.pending.contains(where: { $0.event == "creation_stalled" }) {
                guard ContinuousClock.now < deadline else {
                    Issue.record("The worker did not report the stall while making the device.")
                    return
                }
                try await Task.sleep(for: .milliseconds(5))
            }
        }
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

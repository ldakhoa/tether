import Foundation
import Synchronization
import TetherRemoteHost
import Testing
@testable import TetherDaemonCore

@Suite("Worker preparation shutdown")
struct DaemonShutdownTests {
    @Test func enablingSyncAfterAdmissionStopsTheGenerationAndBlocksReplenishment() async {
        let shutdown = DaemonShutdown()
        let (events, stop) = AsyncStream<Void>.makeStream()
        let first = Mutex(true)
        let monitor = shutdown.monitorPasteboard(stop: stop) {
            first.withLock { initial in
                defer { initial = false }
                return !initial
            }
        }
        #expect(await monitor.value)
        #expect(shutdown.requested)
        if case .terminated = stop.yield(()) {} else { Issue.record("Worker still accepting events") }
        var iterator = events.makeAsyncIterator()
        #expect(await iterator.next() == nil)
        await #expect(throws: CancellationError.self) {
            try await shutdown.prepare { Issue.record("Worker replenished after sync was enabled") }
        }
    }

    private func warmWorker(_ name: String) async -> DeviceSessions {
        let worker = DeviceSessions(fleetAgentsOnly: true, afterSingleUse: {}) { _ in
            Issue.record("Private provider must handle retirement")
        }
        await worker.update(devices: [SessionDevice(id: name, name: name, isRunning: true, isReal: false)])
        await worker.expireUnusedWorker(after: 120)
        return worker
    }

    @Test func recheckPressureAndProviderBeforeSealingAnUnusedGuest() async throws {
        struct ChangedProvider: Error {}
        let worker = await warmWorker("one")
        for level: Int32? in [nil, 1, 2, 3, 5] {
            let denied = await FleetWorkerCapacity.reclaimIfNeeded(worker, device: "one", pool: nil,
                verify: { Issue.record("Noncritical sample reached the provider") }, pressure: { level })
            #expect(denied == nil)
        }
        let critical = Mutex(true)
        let recovered = await FleetWorkerCapacity.reclaimIfNeeded(worker, device: "one", pool: nil,
            verify: { critical.withLock { $0 = false } }, pressure: { critical.withLock { $0 ? 4 : 1 } })
        #expect(recovered == nil)
        let replaced = await FleetWorkerCapacity.reclaimIfNeeded(worker, device: "one", pool: nil,
            verify: { throw ChangedProvider() }, pressure: { 4 })
        #expect(replaced == nil)
        #expect(await !worker.fleetInventory().retiring)
        let ended = await FleetWorkerCapacity.reclaimIfNeeded(worker, device: "one", pool: nil,
            verify: {}, pressure: { 4 })
        #expect(ended != nil)
        #expect(await worker.fleetInventory().retiring)
        #expect(await !worker.workerClaimed)
        #expect(await worker.claimAgent("one", owner: "late") != .granted)
        await worker.endAll()
    }

    @Test func pressureRetiresOnlyOnePoolGuestUntilProviderCleanup() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: root) }
        for name in ["1", "2", "a", "b"] {
            try FileManager.default.createDirectory(at: root.appending(path: name), withIntermediateDirectories: false,
                                                    attributes: [.posixPermissions: 0o700])
        }
        let pools = try ["a", "b"].map { try FleetWorkerPool(root, state: root.appending(path: $0)) }
        let workers = [await warmWorker("a"), await warmWorker("b")]
        async let first = FleetWorkerCapacity.reclaimIfNeeded(workers[0], device: "a", pool: pools[0], verify: {}, pressure: { 4 })
        async let second = FleetWorkerCapacity.reclaimIfNeeded(workers[1], device: "b", pool: pools[1], verify: {}, pressure: { 4 })
        let outcomes = await [first, second]
        try #require(outcomes.compactMap { $0 }.count == 1)
        let spent = outcomes[0] == nil ? 1 : 0
        let idle = 1 - spent
        let name = idle == 0 ? "a" : "b"
        #expect(await workers[spent].fleetInventory().retiring)
        #expect(await !workers[idle].fleetInventory().retiring)
        let lock = try #require(outcomes[spent]?.poolLock)
        let blocked = await FleetWorkerCapacity.reclaimIfNeeded(workers[idle], device: name, pool: pools[idle],
            verify: { Issue.record("Retirement already in progress") }, pressure: { 4 })
        #expect(blocked == nil)
        try pools[spent].release()
        try lock.close()
        let recovered = await FleetWorkerCapacity.reclaimIfNeeded(workers[idle], device: name, pool: pools[idle],
            verify: {}, pressure: { 1 })
        #expect(recovered == nil)
        try #require(await workers[idle].claimAgent(name, owner: "ci") == .granted)
        let active = await FleetWorkerCapacity.reclaimIfNeeded(workers[idle], device: name, pool: pools[idle],
            verify: { Issue.record("Claimed worker must stay put") }, pressure: { 4 })
        #expect(active == nil)
        #expect(await workers[idle].renewAgent(name, owner: "ci") == nil)
        for worker in workers { await worker.endAll() }
        try pools[idle].release()
    }

    @Test func normalRetirementCancelsOnlyItsOwnMonitor() async {
        let shutdown = DaemonShutdown()
        let (events, stop) = AsyncStream<Void>.makeStream()
        let monitor = shutdown.monitorPasteboard(stop: stop) { false }
        monitor.cancel()
        #expect(await monitor.value == false)
        #expect(!shutdown.requested)
        stop.yield(())
        stop.finish()
        var iterator = events.makeAsyncIterator()
        #expect(await iterator.next() != nil)
    }

    @Test func stoppedBeforeBootNeverStartsAProvider() async {
        let shutdown = DaemonShutdown()
        shutdown.request()
        await #expect(throws: CancellationError.self) {
            try await shutdown.prepare { Issue.record("Provider started after shutdown.") }
        }
    }

    @Test func stoppingJoinsACancelledProviderEvenWhenItSwallowsCancellation() async throws {
        let shutdown = DaemonShutdown()
        let completed = Mutex(false)
        let (started, signal) = AsyncStream<Void>.makeStream()
        let boot = Task {
            try await shutdown.prepare {
                signal.yield(())
                try? await Task.sleep(for: .seconds(10))
                #expect(Task.isCancelled)
                completed.withLock { $0 = true }
            }
        }
        var iterator = started.makeAsyncIterator()
        _ = await iterator.next()
        shutdown.request()
        shutdown.request()
        await #expect(throws: CancellationError.self) { try await boot.value }
        #expect(completed.withLock { $0 })
        #expect(!Task.isCancelled)
    }

    @Test func shutdownNeverMasksAProviderFailure() async {
        struct ProviderFailure: Error {}
        let shutdown = DaemonShutdown()
        await #expect(throws: ProviderFailure.self) {
            try await shutdown.prepare {
                shutdown.request()
                throw ProviderFailure()
            }
        }
    }
}

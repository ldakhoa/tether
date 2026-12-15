import Synchronization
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

import Synchronization
import Testing
@testable import TetherDaemonCore

@Suite("Worker preparation shutdown")
struct DaemonShutdownTests {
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

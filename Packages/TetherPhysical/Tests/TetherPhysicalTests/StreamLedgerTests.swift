import Foundation
import Synchronization
import Testing

@testable import TetherPhysical

/// The ledger of started streams, which the stream helper is built with as well. An entry's lock
/// belongs to the open file and not to the process, so a second `StreamLedger` on the same folder
/// is to the first what another helper is, and letting go is what the kernel does for one that dies.
@Suite("Streams left behind")
final class StreamLedgerTests {
    private typealias State = StreamLedger.ServerState
    private struct Failure: Error {}

    private let folder = FileManager.default.temporaryDirectory.appending(path: "tether-ledger-\(UUID().uuidString)/device")
    private var ledger: StreamLedger { StreamLedger(folder: folder) }
    private var other: StreamLedger { StreamLedger(folder: folder) }

    deinit { try? FileManager.default.removeItem(at: folder.deletingLastPathComponent()) }

    private var names: [String] {
        ((try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? []).sorted()
    }

    /// Leaves an entry behind as a helper does that was killed.
    private func leave(_ identifier: UInt32) throws {
        try #require(other.claim(identifier)).letGo()
    }

    @Test func aLedgerWithoutAFolderHasNoStreams() {
        #expect(ledger.stale().isEmpty)
        #expect(!ledger.hasStale)
    }

    @Test func streamsOfRunningHelpersAreLeftAlone() async throws {
        let entries = [try #require(other.claim(11)), try #require(other.claim(22))]
        let asked = Mutex<[[UInt32]]>([])
        let result = try await ledger.reclaim(status: { State(running: true, streams: [11, 22]) },
                                              stop: { ids in asked.withLock { $0.append(ids) }; return ids })
        #expect(asked.withLock { $0 }.isEmpty)
        #expect(result.state.running)
        #expect(names == ["11", "22"])
        withExtendedLifetime(entries) {}
    }

    @Test func onlyAStreamLeftBehindIsStoppedAndItIsKeptWhenTheRequestFails() async throws {
        let running = try #require(other.claim(22))
        try leave(11)
        let asked = Mutex<[[UInt32]]>([])
        _ = try await ledger.reclaim(status: { State(running: true, streams: [11, 22]) },
                                     stop: { ids in asked.withLock { $0.append(ids) }; throw Failure() })
        #expect(asked.withLock { $0 } == [[11]])
        #expect(names == ["11", "22"])
        #expect(ledger.hasStale)
        withExtendedLifetime(running) {}
    }

    @Test func aStreamTheServerDoesNotAccountForIsKept() async throws {
        try leave(11)
        _ = try await ledger.reclaim(status: { State(running: true, streams: nil) }, stop: { _ in [] })
        #expect(names == ["11"])
    }

    @Test func twoHelpersNeverStopTheSameStream() throws {
        try leave(11)
        let held = ledger.stale()
        #expect(held.map(\.identifier) == [11])
        #expect(!other.hasStale)
        for entry in held { entry.letGo() }
        #expect(other.hasStale)
    }

    @Test func aStoppedStreamIsForgotten() async throws {
        let entry = try #require(other.claim(22))
        try leave(11)
        let running = Mutex<[UInt32]>([11, 22])
        let result = try await ledger.reclaim(
            status: { State(running: true, streams: running.withLock { $0 }) },
            stop: { ids in running.withLock { $0.removeAll { ids.contains($0) } }; return ids })
        #expect(result.stopped == [11])
        #expect(result.state.streams == [22])
        #expect(names == ["22"])
        withExtendedLifetime(entry) {}
    }

    @Test func allIsForgottenWhenTheServerRunsNothing() async throws {
        try leave(11)
        try leave(22)
        let asked = Mutex(false)
        _ = try await ledger.reclaim(status: { State(running: false, streams: nil) },
                                     stop: { ids in asked.withLock { $0 = true }; return ids })
        #expect(!asked.withLock { $0 })
        #expect(names.isEmpty)
    }

    /// The server's answer is from before another helper started this stream.
    @Test func aStreamLetGoOfWhileTheServerAnswersIsKept() async throws {
        try leave(11)
        let other = other
        let result = try await ledger.reclaim(status: {
            other.claim(22)?.letGo()
            return State(running: false, streams: [])
        }, stop: { $0 })
        #expect(result.stopped.isEmpty)
        #expect(names == ["22"])
    }

    /// A helper that was asked to stop lets go first: the next one need not wait for it.
    @Test func theNextHelperStopsAStreamThatWasLetGoOf() async throws {
        let entry = try #require(other.claim(11))
        #expect(!ledger.hasStale)
        entry.letGo()
        #expect(names == ["11"])
        let result = try await ledger.reclaim(status: { State(running: true, streams: [11]) }, stop: { $0 })
        #expect(result.stopped == [11])
        // The first helper gets through after all, and there is nothing left to remove.
        entry.remove()
        #expect(names.isEmpty)
    }

    /// A process that is started just then has a copy of every open descriptor until it runs its own program.
    @Test func anEntryIsLetGoOfAlthoughAnotherProcessStillHasItsDescriptor() throws {
        let entry = try #require(other.claim(11))
        let file = try #require(realpath(folder.appending(path: "11").path, nil).map { path in
            defer { free(path) }
            return String(cString: path)
        })
        let copies = (0..<getdtablesize()).filter { descriptor in
            var path = [CChar](repeating: 0, count: Int(MAXPATHLEN))
            return fcntl(descriptor, F_GETPATH, &path) == 0 && strcmp(path, file) == 0
        }.map { dup($0) }
        defer { copies.forEach { close($0) } }
        #expect(copies.count == 1)
        #expect(!ledger.hasStale)
        entry.letGo()
        #expect(ledger.hasStale)
    }

    @Test func removingAnEntryLeavesANewStreamOfTheSameNameAlone() throws {
        let first = try #require(other.claim(11))
        first.letGo()
        let second = try #require(ledger.claim(11))
        first.remove()
        #expect(names == ["11"])
        second.remove()
        #expect(names.isEmpty)
    }

    @Test func endingAStreamLetsGoBeforeItAsksAndTriesAgain() async throws {
        let entry = try #require(ledger.claim(11))
        let folder = folder
        let tries = Mutex(0)
        let ended = await StreamLedger.end(11, entry: entry, tries: 5, pause: .milliseconds(1), status: { throw Failure() }, stop: { ids in
            #expect(StreamLedger(folder: folder).hasStale)
            guard tries.withLock({ $0 += 1; return $0 }) == 3 else { throw Failure() }
            return ids
        })
        #expect(ended)
        #expect(tries.withLock { $0 } == 3)
        #expect(names.isEmpty)
    }

    @Test func aStreamAnotherHelperStoppedCountsAsEnded() async throws {
        let entry = try #require(ledger.claim(11))
        let ended = await StreamLedger.end(11, entry: entry, tries: 1, status: { State(running: true, streams: [22]) }, stop: { _ in [] })
        #expect(ended)
        #expect(names.isEmpty)
    }

    @Test func aStreamThatCannotBeStoppedStaysForTheNextHelper() async throws {
        let entry = try #require(ledger.claim(11))
        let tries = Mutex(0)
        let ended = await StreamLedger.end(11, entry: entry, tries: 3, pause: .milliseconds(1), status: { throw Failure() }, stop: { _ in
            tries.withLock { $0 += 1 }
            throw Failure()
        })
        #expect(!ended)
        #expect(tries.withLock { $0 } == 3)
        #expect(names == ["11"])
        #expect(other.hasStale)
    }
}

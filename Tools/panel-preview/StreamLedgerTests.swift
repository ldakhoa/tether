import Foundation

/// Checks `StreamLedger` with real processes and no device: `test-ledger.sh` builds and runs it.
@main struct StreamLedgerTests {
    typealias State = StreamLedger.ServerState
    struct Failure: Error {}

    nonisolated(unsafe) static var failures = 0

    static func expect(_ condition: Bool, _ what: String) {
        print(condition ? "ok      \(what)" : "FAILED  \(what)")
        if !condition { failures += 1 }
    }

    /// Another helper: this program, holding the entry of one stream until it is killed or its
    /// standard input closes.
    static func holder(_ identifier: UInt32, in folder: URL) throws -> (process: Process, input: Pipe) {
        let process = Process()
        process.executableURL = Bundle.main.executableURL
        process.arguments = ["hold", folder.path, String(identifier)]
        let input = Pipe()
        let output = Pipe()
        process.standardInput = input
        process.standardOutput = output
        try process.run()
        guard output.fileHandleForReading.availableData == Data("held\n".utf8) else { throw Failure() }
        return (process, input)
    }

    static func names(_ folder: URL) -> [String] {
        ((try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? []).sorted()
    }

    static func main() async throws { try await run() }

    /// Off the main actor, so that the closures handed to the ledger stay where they were made.
    static func run() async throws {
        let arguments = CommandLine.arguments
        if arguments.count == 4, arguments[1] == "hold", let identifier = UInt32(arguments[3]) {
            let entry = StreamLedger(folder: URL(filePath: arguments[2])).claim(identifier)
            print(entry == nil ? "refused" : "held")
            fflush(stdout)
            while readLine() != nil {}
            withExtendedLifetime(entry) {}
            return
        }
        let folder = FileManager.default.temporaryDirectory.appending(path: "tether-ledger-\(UUID().uuidString)/device")
        defer { try? FileManager.default.removeItem(at: folder.deletingLastPathComponent()) }
        let ledger = StreamLedger(folder: folder)
        expect(ledger.stale().isEmpty, "a ledger without a folder has no stale streams")

        let first = try holder(11, in: folder)
        let second = try holder(22, in: folder)
        var asked: [[UInt32]] = []
        var result = try await ledger.reclaim(status: { State(running: true, streams: [11, 22]) },
                                              stop: { asked.append($0); return $0 })
        expect(asked.isEmpty && result.state.running && names(folder) == ["11", "22"],
               "streams of two running helpers are left alone")

        kill(first.process.processIdentifier, SIGKILL)
        first.process.waitUntilExit()
        result = try await ledger.reclaim(status: { State(running: true, streams: [11, 22]) },
                                          stop: { asked.append($0); throw Failure() })
        expect(asked == [[11]] && names(folder) == ["11", "22"],
               "only the killed helper's stream is stopped, and it is kept when the request fails")

        result = try await ledger.reclaim(status: { State(running: true, streams: nil) }, stop: { _ in [] })
        expect(names(folder) == ["11", "22"], "a stream the server neither stopped nor accounts for is kept")

        do {
            let held = ledger.stale()
            expect(held.map(\.identifier) == [11] && ledger.stale().isEmpty, "two helpers never clean up the same stream")
        }
        expect(ledger.stale().map(\.identifier) == [11], "a stream that was looked at and kept is still stale")

        var running: [UInt32] = [11, 22]
        result = try await ledger.reclaim(status: { State(running: true, streams: running) },
                                          stop: { stopped in running.removeAll { stopped.contains($0) }; return stopped })
        expect(result.stopped == [11] && result.state.streams == [22] && names(folder) == ["22"], "a stopped stream is forgotten")

        try second.input.fileHandleForWriting.close()
        second.process.waitUntilExit()
        asked = []
        result = try await ledger.reclaim(status: { State(running: false, streams: nil) }, stop: { asked.append($0); return $0 })
        expect(asked.isEmpty && names(folder).isEmpty, "nothing is stopped, and all is forgotten, when the server runs nothing")

        let entry = ledger.claim(33)
        expect(entry != nil && ledger.stale().isEmpty, "a claimed stream is not stale to its own process")
        entry?.remove()
        expect(names(folder).isEmpty, "a removed entry leaves no file")
        if failures > 0 { exit(1) }
    }
}

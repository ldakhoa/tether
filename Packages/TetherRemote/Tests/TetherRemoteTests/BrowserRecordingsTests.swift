import Foundation
import Network
import Synchronization
import TetherCore
import TetherCoreTesting
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// Answers `start_recording` and `stop_recording` as the core answers a browser, with a movie it
/// writes into `folder`, `movieBytes` long.
private final class RecordingRunner: RemoteToolRunner {
    let folder: URL
    let movieBytes: Int

    init(folder: URL, movieBytes: Int) {
        self.folder = folder
        self.movieBytes = movieBytes
    }

    func tools() async -> [RemoteTool] {
        [RemoteTool(name: "start_recording", title: "Start recording"), RemoteTool(name: "stop_recording", title: "Stop recording")]
    }

    func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        guard call.tool == "stop_recording" else { return RemoteToolOutput(text: "Recording Test iPhone.") }
        let file = folder.appending(path: "Test iPhone 2026-12-10 at 10.00.00.mp4")
        // Bytes that differ from one offset to the next, so a piece sent twice or out of order shows.
        try Data((0..<movieBytes).map { UInt8(truncatingIfNeeded: $0 &* 31 &+ $0 >> 8) }).write(to: file)
        return RemoteToolOutput(text: #"{"file":"\#(file.path)","message":"Saved the recording of Test iPhone."}"#)
    }
}

/// A second paired browser with credentials of its own.
private func otherBrowser(_ loop: BrowserLoopback) async throws -> RemoteSession {
    guard case .open(let code, _, _, _) = try loop.server.beginPairing() else { throw TestFailure("pairing did not open") }
    let credentials = try ClientCredentials(store: MemorySecureStore(), deviceName: "Other Browser")
    let connection = try RemoteClientConnection.pair(config: credentials.config, code: code)
    return try await RemoteSession.open(
        endpoint: .hostPort(host: "127.0.0.1", port: NWEndpoint.Port(rawValue: loop.httpPort)!),
        connection: connection, credentials: credentials, timeout: .seconds(10),
        channel: loop.webSocketChannel(origin: loop.origin)
    )
}

private func download(of result: RemoteToolResult) throws -> (path: String, name: String, size: Int) {
    let reply = try #require(try JSONSerialization.jsonObject(with: Data(result.text.utf8)) as? [String: Any])
    let offer = try #require(reply["download"] as? [String: Any])
    return (try #require(offer["path"] as? String), try #require(offer["name"] as? String), try #require(offer["size"] as? Int))
}

@Suite(.serialized, .timeLimit(.minutes(1)))
struct BrowserRecordingsTests {
    private static func folder() throws -> URL {
        let folder = FileManager.default.temporaryDirectory.appending(path: "BrowserRecordingsTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder
    }

    private final class RecordingLookup: RemoteRecordingLookup {
        let movie = URL(filePath: "/Users/someone/Movies/Session.mov")
        let replacement = URL(filePath: "/Users/someone/Movies/Window.mov")
        let changed = Mutex(false)
        let stopped = Mutex<URL?>(nil)

        func runningRecording(on deviceID: String) async throws -> URL? {
            changed.withLock { $0 } ? replacement : movie
        }

        func finish(_ expected: URL? = nil) -> RemoteToolOutput {
            changed.withLock { $0 = true }
            if expected == nil || expected == replacement { stopped.withLock { $0 = replacement } }
            return RemoteToolOutput(text: "Finished.")
        }
    }

    @Test func browserCleanupCannotStopAReplacementBetweenLookupAndFinish() async throws {
        let lookup = RecordingLookup()
        let store = BrowserRecordings(downloads: BrowserDownloads())
        let session = UUID()
        let start = RemoteToolCall(
            clientID: "client", clientName: "Browser", deviceID: "phone", tool: "start_recording", argumentsJSON: "{}")
        _ = try await store.run(start, session: UUID(), deviceSession: session, lookup: lookup) {
            RemoteToolOutput(text: "Recording Test iPhone.")
        }
        try await store.stopLeftRunning(on: "phone", by: session, lookup: lookup) { lookup.finish($0) }
        #expect(lookup.changed.withLock { $0 })
        #expect(lookup.stopped.withLock { $0 } == nil)
    }

    @Test(arguments: [false, true])
    func aReplacementBetweenStartingAndAnsweringIsNotTheBrowsersMovie(withdrawn: Bool) async throws {
        let lookup = RecordingLookup()
        let store = BrowserRecordings(downloads: BrowserDownloads())
        let session = UUID()
        let receipt = RemoteStartReceipt()
        var start = RemoteToolCall(
            clientID: "client", clientName: "Browser", deviceID: "phone", tool: "start_recording", argumentsJSON: "{}")
        start.startReceipt = receipt
        do {
            _ = try await store.run(start, session: UUID(), deviceSession: session, lookup: lookup) {
                receipt.confirm(movie: lookup.movie, captureID: nil)
                lookup.changed.withLock { $0 = true }
                if withdrawn { throw CancellationError() }
                return RemoteToolOutput(text: "Started.")
            }
            #expect(!withdrawn)
        } catch is CancellationError { #expect(withdrawn) }
        try await store.stopLeftRunning(on: "phone", by: session, lookup: lookup) { lookup.finish($0) }
        #expect(lookup.stopped.withLock { $0 } == nil)
    }

    @Test func aRefusalBeforeRecordingCannotClaimTheMovieThatStartedOnTheMac() async throws {
        let lookup = RecordingLookup()
        let store = BrowserRecordings(downloads: BrowserDownloads())
        let session = UUID()
        let receipt = RemoteStartReceipt()
        var start = RemoteToolCall(
            clientID: "client", clientName: "Browser", deviceID: "phone", tool: "start_recording", argumentsJSON: "{}")
        start.startReceipt = receipt
        do {
            _ = try await store.run(start, session: UUID(), deviceSession: session, lookup: lookup) {
                receipt.confirm(movie: nil, captureID: nil)
                lookup.changed.withLock { $0 = true }
                throw RemoteToolRefusal("Refused.")
            }
            Issue.record("Expected a refusal")
        } catch is RemoteToolRefusal {}
        try await store.stopLeftRunning(on: "phone", by: session, lookup: lookup) { lookup.finish($0) }
        #expect(lookup.stopped.withLock { $0 } == nil)
    }

    /// The first finish fails. On retry, the Mac can replace the movie in the small window
    /// between checking what is running and asking the recorder to finish it.
    private actor RetryingRecorder: RemoteToolRunner, RemoteRecordingLookup {
        let original = URL(filePath: "/Users/someone/Movies/Session.mov")
        let replacement = URL(filePath: "/Users/someone/Movies/Window.mov")
        private(set) var requested: [URL?] = []
        private(set) var current: URL?
        let replace: Bool

        init(replace: Bool) { self.replace = replace }

        func tools() async -> [RemoteTool] {
            ["start_recording", "stop_recording"].map { RemoteTool(name: $0, title: $0) }
        }

        func runningRecording(on deviceID: String) async throws -> URL? { current }

        func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
            switch call.tool {
            case "start_recording":
                current = original
                call.startReceipt?.confirm(movie: original, captureID: nil)
                return RemoteToolOutput(text: "Recording.")
            case "stop_recording":
                requested.append(call.recordingCleanup)
                if requested.count == 1 { throw RemoteToolRefusal("Could not finish the movie.") }
                if replace { current = replacement }
                if call.recordingCleanup == nil || call.recordingCleanup == current { current = nil }
                return RemoteToolOutput(text: "Checked the recording.")
            default:
                throw RemoteToolRefusal("Unexpected tool.")
            }
        }
    }

    @Test(arguments: [false, true])
    func aRetriedBrowserCleanupTargetsTheOriginalMovie(replace: Bool) async throws {
        let phone = "FAKE-IPHONE"
        let runner = RetryingRecorder(replace: replace)
        let clock = ManualSessionClock()
        let sessions = DeviceSessions(clock: clock) { _ in }
        let loop = try await BrowserLoopback(toolRunner: runner, deviceSessions: sessions)
        defer { loop.cleanUp() }
        let browser = try await loop.pairedSession()
        defer { browser.close() }
        // The browser hears that it is paired a moment before the Mac lists it.
        try await eventually("the Mac to list Test Browser") { loop.server.pairedClients.contains { $0.name == "Test Browser" } }
        let firstClient = try #require(loop.server.pairedClients.first { $0.name == "Test Browser" })
        let firstKey = SessionPerson.pairing(clientID: firstClient.id, name: firstClient.name).key
        browser.show([phone])
        try await HostSessionsTests.eventuallyAsync("the browser to hold the phone") {
            await sessions.state(of: phone)?.holder.person?.key == firstKey
        }
        _ = try await browser.callTool("start_recording", on: phone)
        try await browser.endSession(on: phone)
        try await HostSessionsTests.eventuallyAsync("the first finish to fail") {
            await sessions.cleanupRefusal(phone) == .cleanupFailed
        }
        #expect(await runner.requested == [runner.original])
        #expect(await runner.current == runner.original)
        await sessions.retryFailedCleanups(of: phone)
        await sessions.finishCleanup(phone)
        #expect(await runner.requested == [runner.original, runner.original])
        #expect(await runner.current == (replace ? runner.replacement : nil))
        #expect(await sessions.cleanupRefusal(phone) == nil)
        let other = try await otherBrowser(loop)
        defer { other.close() }
        // The browser hears that it is paired a moment before the Mac lists it.
        try await eventually("the Mac to list Other Browser") { loop.server.pairedClients.contains { $0.name == "Other Browser" } }
        let secondClient = try #require(loop.server.pairedClients.first { $0.name == "Other Browser" })
        let secondKey = SessionPerson.pairing(clientID: secondClient.id, name: secondClient.name).key
        #expect(secondKey != firstKey)
        other.show([phone])
        try await HostSessionsTests.eventuallyAsync("the next browser to hold the phone") {
            await sessions.state(of: phone)?.holder.person?.key == secondKey
        }
        #expect(await runner.current == (replace ? runner.replacement : nil))
        await sessions.endAll()
        #expect(clock.sleeperCount == 0)
    }

    @Test func recordingOperationsAreExclusiveOnlyForTheSameDevice() throws {
        let store = BrowserRecordings(downloads: BrowserDownloads())
        try store.beginOperation(on: "phone")
        #expect(throws: RemoteToolRefusal.self) { try store.beginOperation(on: "phone") }
        try store.beginOperation(on: "tablet")
        store.endOperation(on: "tablet")
        store.endOperation(on: "phone")
        try store.beginOperation(on: "phone")
        store.endOperation(on: "phone")
    }

    @Test func theBrowserThatRecordedDownloadsTheMovieOnceAndTheMacKeepsIt() async throws {
        let folder = try Self.folder()
        defer { try? FileManager.default.removeItem(at: folder) }
        // Several pieces of `downloadChunkBytes`, and a last one that is not whole.
        let bytes = 5 * WebClientServer.downloadChunkBytes + 12_345
        let loop = try await BrowserLoopback(toolRunner: RecordingRunner(folder: folder, movieBytes: bytes))
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }

        _ = try await session.callTool("start_recording", on: "FAKE-IPHONE")
        let stopped = try await session.callTool("stop_recording", on: "FAKE-IPHONE")
        #expect(!stopped.text.contains(folder.path), "the browser is never told the path on the Mac")
        let offer = try download(of: stopped)
        #expect(offer.name == "Test iPhone 2026-12-10 at 10.00.00.mp4")
        #expect(offer.size == bytes)
        #expect(offer.path.hasPrefix("downloads/"))

        let reply = try await loop.get("/" + offer.path)
        #expect(reply.status == 200)
        #expect(reply.headers["content-type"] == "video/mp4")
        #expect(reply.headers["content-length"] == "\(bytes)")
        #expect(reply.headers["cache-control"] == "no-store")
        #expect(reply.headers["content-disposition"]?.hasPrefix(#"attachment; filename="Test iPhone 2026-12-10 at 10.00.00.mp4""#) == true)
        let movie = folder.appending(path: offer.name)
        #expect(reply.body == (try Data(contentsOf: movie)))

        // Used once; the movie stays where Tether keeps recordings.
        #expect(try await loop.get("/" + offer.path).status == 404)
        #expect(FileManager.default.fileExists(atPath: movie.path))
    }

    @Test func anotherBrowserIsToldOnlyThatTheRecordingWasSaved() async throws {
        let folder = try Self.folder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let loop = try await BrowserLoopback(toolRunner: RecordingRunner(folder: folder, movieBytes: 1000))
        defer { loop.cleanUp() }
        let recorder = try await loop.pairedSession()
        defer { recorder.close() }
        let other = try await otherBrowser(loop)
        defer { other.close() }

        _ = try await recorder.callTool("start_recording", on: "FAKE-IPHONE")
        let stopped = try await other.callTool("stop_recording", on: "FAKE-IPHONE")
        #expect(stopped.text == #"{"message":"Saved the recording of Test iPhone on the Mac."}"#)
        #expect(loop.server.browserDownloads.count == 0)

        // Nor is a recording nobody in the browser started handed out.
        let unowned = try await recorder.callTool("stop_recording", on: "FAKE-IPHONE")
        #expect(!unowned.text.contains("download") && !unowned.text.contains(folder.path))
    }

    @Test func aReferenceDiesWithItsConnection() async throws {
        let folder = try Self.folder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let loop = try await BrowserLoopback(toolRunner: RecordingRunner(folder: folder, movieBytes: 1000))
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        _ = try await session.callTool("start_recording", on: "FAKE-IPHONE")
        let offer = try download(of: try await session.callTool("stop_recording", on: "FAKE-IPHONE"))
        session.close()
        for _ in 0..<200 where loop.server.browserDownloads.count > 0 {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(try await loop.get("/" + offer.path).status == 404)
    }

    @Test func onlyReferencesItGaveOutAreServed() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }
        let file = loop.folder.appending(path: "secret.txt")
        let offer = try #require(loop.server.browserDownloads.offer(file, to: UUID()))
        let reference = String(offer.path.dropFirst(BrowserDownloads.pathPrefix.count))
        let other = String(repeating: "A", count: BrowserDownloads.referenceLength)
        for target in [
            "/downloads/", "/downloads/\(other)", "/downloads/\(reference)x", "/downloads/\(reference.dropLast())",
            "/downloads/../secret.txt", "/downloads/%2e%2e/secret.txt", "/downloads/\(file.path)",
            "/downloads//\(reference)", "/downloads/\(reference)/../index.html", "/Downloads/\(reference)",
        ] {
            #expect(try await loop.get(target).status == 404, "\(target)")
        }
        #expect(try await loop.get("/downloads/\(reference)", method: "HEAD").status == 405)
        #expect(try await loop.get("/downloads/\(reference)", host: "example.com").status == 403)
        // None of that used the reference up.
        let reply = try await loop.get("/downloads/\(reference)?x=1")
        #expect(reply.status == 200 && reply.text == "secret")
    }

    @Test func referencesAreRandomAndExpire() throws {
        let now = Mutex(ContinuousClock.now)
        let downloads = BrowserDownloads(clock: { now.withLock { $0 } })
        let file = FileManager.default.temporaryDirectory.appending(path: "BrowserDownloads-\(UUID().uuidString)")
        try Data("movie".utf8).write(to: file)
        defer { try? FileManager.default.removeItem(at: file) }
        let session = UUID()

        let first = try #require(downloads.offer(file, to: session))
        let second = try #require(downloads.offer(file, to: session))
        #expect(first.path != second.path)
        let reference = String(first.path.dropFirst(BrowserDownloads.pathPrefix.count))
        #expect(BrowserDownloads.isReference(reference))

        now.withLock { $0 += BrowserDownloads.lifetime + .seconds(1) }
        #expect(downloads.claim(reference) == nil)

        // A folder or a missing file is never offered.
        #expect(downloads.offer(file.deletingLastPathComponent(), to: session) == nil)
        #expect(downloads.offer(file.appendingPathExtension("missing"), to: session) == nil)
    }

    @Test func aConnectionKeepsOnlyItsNewestDownloads() throws {
        let downloads = BrowserDownloads()
        let file = FileManager.default.temporaryDirectory.appending(path: "BrowserDownloads-\(UUID().uuidString)")
        try Data("movie".utf8).write(to: file)
        defer { try? FileManager.default.removeItem(at: file) }
        let session = UUID()
        let offers = try (0...BrowserDownloads.maxPerSession).map { _ in try #require(downloads.offer(file, to: session)) }
        let other = try #require(downloads.offer(file, to: UUID()))
        #expect(downloads.count == BrowserDownloads.maxPerSession + 1)
        let reference = { (offer: BrowserDownloads.Offer) in String(offer.path.dropFirst(BrowserDownloads.pathPrefix.count)) }
        #expect(downloads.claim(reference(offers[0])) == nil)
        #expect(downloads.claim(reference(offers[1])) != nil)
        downloads.sessionEnded(session)
        #expect(downloads.count == 1)
        #expect(downloads.claim(reference(other)) != nil)
    }

    @Test func aDownloadIsReadInPiecesUpToTheAnnouncedLength() throws {
        let file = FileManager.default.temporaryDirectory.appending(path: "DownloadReader-\(UUID().uuidString)")
        try Data(count: 10_000).write(to: file)
        defer { try? FileManager.default.removeItem(at: file) }
        let reader = DownloadReader(file: try FileHandle(forReadingFrom: file), remaining: 7_000)
        // The file grows after the head went out; the extra bytes are not sent.
        let writer = try FileHandle(forWritingTo: file)
        try writer.seekToEnd()
        try writer.write(contentsOf: Data(count: 5_000))
        try writer.close()
        var pieces: [Int] = []
        while let piece = reader.next(3_000) { pieces.append(piece.count) }
        #expect(pieces == [3_000, 3_000, 1_000])
        reader.close()
        #expect(reader.next(3_000) == nil)
    }

    @Test func theFileNameIsQuotedSafely() {
        #expect(BrowserDownloads.contentDisposition("Test iPhone.mp4") == #"attachment; filename="Test iPhone.mp4"; filename*=UTF-8''Test%20iPhone.mp4"#)
        #expect(BrowserDownloads.contentDisposition("Ünï \"x\"\r\n.mov") == #"attachment; filename="_n_ _x___.mov"; filename*=UTF-8''%C3%9Cn%C3%AF%20%22x%22%0D%0A.mov"#)
    }

    @Test func anAnswerWithoutAFileNamesNoPath() {
        let recordings = BrowserRecordings(downloads: BrowserDownloads())
        #expect(recordings.answer("Saved the recording of A to /Users/someone/a.mp4.", owned: true, session: UUID()).text
            == #"{"message":"Saved the recording on the Mac."}"#)
        #expect(recordings.answer(#"{"file":"/Users/someone/missing.mp4","message":"Saved the recording of A."}"#, owned: true, session: UUID()).text
            == #"{"message":"Saved the recording of A on the Mac."}"#)
    }
}

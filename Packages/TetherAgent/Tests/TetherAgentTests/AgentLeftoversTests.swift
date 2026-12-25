import Foundation
import Synchronization
import Testing
@testable import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreFFI
import TetherCoreTesting

/// Device sessions that let every call through and keep what the agents leave running, so a test
/// can run its cleanup as the end of the agents' session would.
final class RecordedDeviceHolds: AgentDeviceHolds {
    private struct State {
        var cleanups: [String: @Sendable () async throws -> Void] = [:]
        var removed: [String] = []
    }

    private let state = Mutex(State())
    /// Whether what the agents leave running is stopped at once, as when their session on the
    /// device ended while the call ran.
    private let stopsAtOnce: Bool

    init(stopsAtOnce: Bool = false) {
        self.stopsAtOnce = stopsAtOnce
    }

    /// What the agents stopped themselves, as "device kind".
    var removed: [String] { state.withLock { $0.removed } }

    func cleanup(_ kind: String, on deviceID: String) -> (@Sendable () async throws -> Void)? {
        state.withLock { $0.cleanups["\(deviceID) \(kind)"] }
    }

    /// The kind a recording's cleanup is kept under: its movie.
    static func recording(_ movie: URL) -> String {
        "recording \(movie.standardizedFileURL.path(percentEncoded: false))"
    }

    func agentCall(deviceID: String) async -> String? { nil }

    func release(deviceID: String) async -> Bool { true }

    func claimWork(deviceID: String) async -> AgentWorkAdmission {
        .allowed(AgentWorkPermit(renew: { nil }) { [self] in
            { [self] change in
                switch change {
                case .started(let kind, let cleanup):
                    state.withLock { $0.cleanups["\(deviceID) \(kind)"] = cleanup }
                    return !stopsAtOnce
                case .stopped(let kind):
                    state.withLock {
                        $0.cleanups["\(deviceID) \(kind)"] = nil
                        $0.removed.append("\(deviceID) \(kind)")
                    }
                case .unchanged: break
                }
                return true
            }
        })
    }
}

/// A rolling frame buffer that only notes what it was asked.
final class RecordedBuffers: RollingBufferService {
    private let actions = Mutex<[String]>([])

    var asked: [String] { actions.withLock { $0 } }

    func buffer(
        _ action: RollingBufferRequest.Action, request: RollingBufferRequest, deviceID: DeviceID
    ) async throws -> RollingBufferResult {
        actions.withLock { $0.append("\(deviceID) \(action.rawValue)") }
        return RollingBufferResult(json: #"{"running":\#(action == .start)}"#)
    }
}

/// A recording of the phone writing `movie` that its service cannot finish. With `endsAnyway`, it
/// ends all the same, as a recording that stopped another way meanwhile.
final class StuckRecording: RecordingService {
    let movie: URL
    private let endsAnyway: Bool
    private let running = Mutex(true)

    init(movie: URL, endsAnyway: Bool = false) {
        self.movie = movie
        self.endsAnyway = endsAnyway
    }

    func startRecording(of session: any DeviceSession, to url: URL?) async throws -> Recording {
        throw DeviceError.unsupported("starting a recording")
    }

    func stopRecording(deviceID: DeviceID) async throws -> URL {
        if endsAnyway { running.withLock { $0 = false } }
        throw DeviceError.operationFailed("The movie could not be finished.")
    }

    func finishRecording(deviceID: DeviceID, ifWriting file: URL) async throws {
        if file == movie { _ = try await stopRecording(deviceID: deviceID) }
    }

    func activeRecordings() async -> [Recording] {
        running.withLock { $0 } ? [Recording(deviceID: "FAKE-IPHONE", url: movie)] : []
    }

    func recordingUpdates() -> AsyncStream<[Recording]> { AsyncStream { $0.finish() } }
}

/// A network capture on the phone whose stop fails. With `endsAnyway`, the capture goes off all
/// the same.
final class StuckCapture: NetworkCaptureService {
    private let endsAnyway: Bool
    private let capturing = Mutex(true)

    init(endsAnyway: Bool = false) {
        self.endsAnyway = endsAnyway
    }

    func status(for deviceID: DeviceID) async -> NetworkCaptureStatus {
        NetworkCaptureStatus(deviceID: deviceID, isCapturing: capturing.withLock { $0 })
    }

    func statusUpdates(for deviceID: DeviceID) -> AsyncStream<NetworkCaptureStatus> { AsyncStream { $0.finish() } }

    func startCaptureReporting(on session: any DeviceSession) async throws -> (status: NetworkCaptureStatus, started: Bool) {
        throw DeviceError.unsupported("starting a capture")
    }

    func stopCapture(deviceID: DeviceID) async throws {
        if endsAnyway { capturing.withLock { $0 = false } }
        throw DeviceError.operationFailed("The proxy did not answer.")
    }

    func requests(for deviceID: DeviceID) async -> [NetworkRequest] { [] }

    func events(for deviceID: DeviceID) -> AsyncStream<NetworkEvent> { AsyncStream { $0.finish() } }

    func body(_ part: NetworkBodyPart, of requestID: NetworkRequest.ID) async throws -> NetworkBody? { nil }

    func clear(deviceID: DeviceID) async {}

    func exportHAR(deviceID: DeviceID, requestIDs: [NetworkRequest.ID]?, to file: URL) async throws -> Int { 0 }

    func curlCommand(for requestID: NetworkRequest.ID) async throws -> String { "" }

    func rootCertificateURL() async throws -> URL { URL(filePath: "/Users/someone/Tether.pem") }
}

/// What an agent's call leaves running on a device is handed to the device sessions with what
/// stops it, so the end of the agents' session there stops it (see `AgentDeviceHolds`).
@Suite("Agent leftovers")
struct AgentLeftoversTests {
    @Test func theRecordingReceiptBelongsOnlyToTheCallThatStartedTheMovie() async throws {
        let fixture = Fixture()
        await fixture.registry.refresh()
        let receipt = Mutex<[URL?]>([])
        func start(_ device: String) async throws -> AgentRemoteToolOutput {
            try await fixture.server.callRemoteTool(
                clientID: "browser", clientName: "Test Browser", deviceID: device, tool: "start_recording",
                argumentsJSON: "{}", timeout: .seconds(10), reportStart: { movie, _ in
                    receipt.withLock { $0.append(movie) }
                })
        }
        let output = try await start("FAKE-IPHONE")
        let movie = try #require(fixture.recording.started.first?.url)
        #expect(!output.text.contains(movie.path))
        #expect(receipt.withLock { $0 } == [movie])
        _ = try? await start("FAKE-IPHONE")
        _ = try? await start("MISSING")
        #expect(receipt.withLock { $0 } == [movie, nil, nil])
        #expect(fixture.recording.started.count == 1)
        try await fixture.server.stopRecording(on: "FAKE-IPHONE", writing: movie)
        #expect(await fixture.recording.activeRecordings().isEmpty)
    }

    /// Finishes A and starts B at the Mac just before the session's finish reaches the recorder.
    private final class SwitchingRecorder: RecordingService {
        let first = URL(filePath: "/Users/someone/Movies/Session.mov")
        let second = URL(filePath: "/Users/someone/Movies/Window.mov")
        private let stopped = Mutex<URL?>(nil)
        private let replaced = Mutex(false)
        var finished: URL? { stopped.withLock { $0 } }

        func startRecording(of session: any DeviceSession, to url: URL?) async throws -> Recording {
            throw DeviceError.unsupported("starting a recording")
        }

        func stopRecording(deviceID: DeviceID) async throws -> URL {
            stopped.withLock { $0 = second }
            return second
        }

        func finishRecording(deviceID: DeviceID, ifWriting movie: URL) async throws {
            replaced.withLock { $0 = true }
            if movie == second { stopped.withLock { $0 = second } }
        }

        func activeRecordings() async -> [Recording] {
            [Recording(deviceID: "FAKE-IPHONE", url: replaced.withLock { $0 } ? second : first)]
        }

        func recordingUpdates() -> AsyncStream<[Recording]> { AsyncStream { $0.finish() } }
    }

    @Test func aReplacementBetweenRecordingLookupAndFinishKeepsRunning() async throws {
        let service = SwitchingRecorder()
        try await DeviceHoldsAdapter.stopRecording(writing: service.first, on: "FAKE-IPHONE", service)
        #expect(service.finished == nil)
        #expect(await service.activeRecordings().first?.url == service.second)
    }

    @Test func aRecordingAnAgentLeavesRunningIsFinishedWithTheAgentsSession() async throws {
        let holds = RecordedDeviceHolds()
        let fixture = Fixture(options: { $0.deviceHolds = holds })
        let client = try await fixture.started()
        defer { client.close() }

        let start = try await client.call("start_recording")
        #expect(!start.isError, "\(start.text)")
        let movie = try #require(fixture.recording.started.first?.url)
        let cleanup = try #require(holds.cleanup(RecordedDeviceHolds.recording(movie), on: "FAKE-IPHONE"))
        try await cleanup()
        #expect(await fixture.recording.activeRecordings().isEmpty)
        // The movie stays on the Mac, and the agent's own stop finds nothing to stop.
        #expect(FileManager.default.fileExists(atPath: movie.path(percentEncoded: false)))
        let stop = try await client.call("stop_recording")
        #expect(stop.isError, "\(stop.text)")
        #expect(holds.removed.isEmpty)
    }

    @Test func aRecordingTheAgentStopsItselfIsTakenOffItsSession() async throws {
        let holds = RecordedDeviceHolds()
        let fixture = Fixture(options: { $0.deviceHolds = holds })
        let client = try await fixture.started()
        defer { client.close() }

        let start = try await client.call("start_recording")
        #expect(!start.isError, "\(start.text)")
        let first = RecordedDeviceHolds.recording(try #require(fixture.recording.started.first?.url))
        let cleanup = try #require(holds.cleanup(first, on: "FAKE-IPHONE"))
        let stop = try await client.call("stop_recording")
        #expect(!stop.isError, "\(stop.text)")
        #expect(holds.cleanup(first, on: "FAKE-IPHONE") == nil)
        #expect(holds.removed == ["FAKE-IPHONE \(first)"])

        // Someone at the Mac records the phone next: a late cleanup leaves their recording alone.
        let theirs = try await fixture.recording.startRecording(of: try await fixture.phone(), to: nil)
        try await cleanup()
        #expect(await fixture.recording.activeRecordings() == [theirs])
    }

    /// Each recording's cleanup is kept under its movie, so a stop that reports late takes off
    /// only its own recording's, never that of the recording the agents started since.
    @Test func aStopTakesOffOnlyItsOwnRecordingsCleanup() async throws {
        let holds = RecordedDeviceHolds()
        let fixture = Fixture(options: { $0.deviceHolds = holds })
        let client = try await fixture.started()
        defer { client.close() }

        for _ in 0..<2 {
            let start = try await client.call("start_recording")
            #expect(!start.isError, "\(start.text)")
            let stop = try await client.call("stop_recording")
            #expect(!stop.isError, "\(stop.text)")
        }
        let start = try await client.call("start_recording")
        #expect(!start.isError, "\(start.text)")
        let movies = fixture.recording.started.map { RecordedDeviceHolds.recording($0.url) }
        #expect(Set(movies).count == 3)
        #expect(holds.removed == movies.prefix(2).map { "FAKE-IPHONE \($0)" })
        #expect(holds.cleanup(movies[2], on: "FAKE-IPHONE") != nil)
    }

    /// A start that comes back after the agents' session on the device ended is stopped at once,
    /// and the agent is told so rather than how to stop it.
    @Test func aStartTheMacStopsAtOnceIsNotSaidToRun() async throws {
        let holds = RecordedDeviceHolds(stopsAtOnce: true)
        let fixture = Fixture(options: { $0.deviceHolds = holds })
        let client = try await fixture.started()
        defer { client.close() }

        let start = try await client.call("start_recording")
        #expect(!start.isError, "\(start.text)")
        #expect(start.text.hasPrefix("The recording on Fake iPhone is scheduled to stop"), "\(start.text)")
        #expect(!start.text.contains("stop_recording"), "\(start.text)")
    }

    /// A cleanup that cannot stop what still runs fails, which keeps the device from the next
    /// person (see `DeviceSessions.cleanupRefusal`); one whose work ended another way meanwhile
    /// does not.
    @Test(arguments: [false, true])
    func aRecordingsCleanupFailsOnlyWhileTheRecordingStillRuns(endsAnyway: Bool) async throws {
        let movie = URL(filePath: "/Users/someone/Movies/Test iPhone.mov")
        let service = StuckRecording(movie: movie, endsAnyway: endsAnyway)
        let stop = { try await DeviceHoldsAdapter.stopRecording(writing: movie, on: "FAKE-IPHONE", service) }
        if endsAnyway {
            try await stop()
        } else {
            await #expect(throws: DeviceError.self) { try await stop() }
        }
    }

    @Test(arguments: [false, true])
    func aCapturesCleanupFailsOnlyWhileTheCaptureStillRuns(endsAnyway: Bool) async throws {
        let service = StuckCapture(endsAnyway: endsAnyway)
        let stop = { try await DeviceHoldsAdapter.stopCapture(nil, on: "FAKE-IPHONE", service) }
        if endsAnyway {
            try await stop()
        } else {
            await #expect(throws: DeviceError.self) { try await stop() }
        }
    }

    /// An adapter without the service that started the work cannot stop it: it keeps no cleanup
    /// for it, and says the work runs on rather than that it was stopped at once.
    @Test func anAdapterWithoutTheServiceKeepsNoCleanupAndSaysTheWorkRunsOn() async throws {
        let holds = RecordedDeviceHolds(stopsAtOnce: true)
        let adapter = DeviceHoldsAdapter(holds)
        let movie = URL(filePath: "/Users/someone/Movies/Test iPhone.mov")
        let work: [FfiLeftRunning] = [.recording(path: movie.path), .networkCapture(capture: nil), .networkRouteReset, .rollingBuffer]
        for each in work {
            guard case .allowed(let permit) = await adapter.claimWork(deviceId: "FAKE-IPHONE") else {
                Issue.record("The test device should admit the call")
                return
            }
            let ticket = try #require(await permit.begin().ticket)
            #expect(await ticket.finish(change: .started(work: each)), "\(each)")
        }
        for kind in [RecordedDeviceHolds.recording(movie), "network", "buffer"] {
            #expect(holds.cleanup(kind, on: "FAKE-IPHONE") == nil, "\(kind)")
        }
    }

    @Test func aRollingBufferAnAgentLeavesRunningIsStoppedWithTheAgentsSession() async throws {
        let holds = RecordedDeviceHolds()
        let buffers = RecordedBuffers()
        let fixture = Fixture(options: { $0.deviceHolds = holds }, rollingBuffer: buffers)
        let client = try await fixture.started()
        defer { client.close() }

        let start = try await client.call("buffer_start", ["seconds": 5])
        #expect(!start.isError, "\(start.text)")
        let cleanup = try #require(holds.cleanup("buffer", on: "FAKE-IPHONE"))
        try await cleanup()
        #expect(buffers.asked == ["FAKE-IPHONE buffer_start", "FAKE-IPHONE buffer_stop"])

        let stop = try await client.call("buffer_stop")
        #expect(!stop.isError, "\(stop.text)")
        #expect(holds.cleanup("buffer", on: "FAKE-IPHONE") == nil)
        #expect(holds.removed == ["FAKE-IPHONE buffer"])
    }
}

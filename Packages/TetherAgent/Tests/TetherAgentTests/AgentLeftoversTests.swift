import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting

/// Device sessions that let every call through and keep what the agents leave running, so a test
/// can run its cleanup as the end of the agents' session would.
final class RecordedDeviceHolds: AgentDeviceHolds {
    private struct State {
        var cleanups: [String: @Sendable () async throws -> Void] = [:]
        var removed: [String] = []
    }

    private let state = Mutex(State())

    /// What the agents stopped themselves, as "device kind".
    var removed: [String] { state.withLock { $0.removed } }

    func cleanup(_ kind: String, on deviceID: String) -> (@Sendable () async throws -> Void)? {
        state.withLock { $0.cleanups["\(deviceID) \(kind)"] }
    }

    func agentCall(deviceID: String) async -> String? { nil }

    func release(deviceID: String) async -> Bool { true }

    func leaveCleanup(deviceID: String, kind: String, _ cleanup: @escaping @Sendable () async throws -> Void) async {
        state.withLock { $0.cleanups["\(deviceID) \(kind)"] = cleanup }
    }

    func removeCleanup(deviceID: String, kind: String) async {
        state.withLock {
            $0.cleanups["\(deviceID) \(kind)"] = nil
            $0.removed.append("\(deviceID) \(kind)")
        }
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

/// What an agent's call leaves running on a device is handed to the device sessions with what
/// stops it, so the end of the agents' session there stops it (see `AgentDeviceHolds`).
@Suite("Agent leftovers")
struct AgentLeftoversTests {
    @Test func aRecordingAnAgentLeavesRunningIsFinishedWithTheAgentsSession() async throws {
        let holds = RecordedDeviceHolds()
        let fixture = Fixture(options: { $0.deviceHolds = holds })
        let client = try await fixture.started()
        defer { client.close() }

        let start = try await client.call("start_recording")
        #expect(!start.isError, "\(start.text)")
        let movie = try #require(fixture.recording.started.first?.url)
        let cleanup = try #require(holds.cleanup("recording", on: "FAKE-IPHONE"))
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
        let cleanup = try #require(holds.cleanup("recording", on: "FAKE-IPHONE"))
        let stop = try await client.call("stop_recording")
        #expect(!stop.isError, "\(stop.text)")
        #expect(holds.cleanup("recording", on: "FAKE-IPHONE") == nil)
        #expect(holds.removed == ["FAKE-IPHONE recording"])

        // Someone at the Mac records the phone next: a late cleanup leaves their recording alone.
        let theirs = try await fixture.recording.startRecording(of: try await fixture.phone(), to: nil)
        try await cleanup()
        #expect(await fixture.recording.activeRecordings() == [theirs])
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

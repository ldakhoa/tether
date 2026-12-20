import Foundation
import TetherCore
internal import TetherCoreFFI

/// One person per device, as agents meet it. The program serving remote control implements this
/// over its device sessions when it keeps them; every agent connection to this server is one
/// holder, "an agent", and its calls on a device ask here first. With it, `release_device` is
/// offered and the server's instructions tell agents how sessions work.
public protocol AgentDeviceHolds: Sendable {
    /// An agent's call on the device with `deviceID`: takes it for the agents when it is free and
    /// keeps their session going. Returns the sentence the agent is refused with when a person
    /// holds the device or is coming back to it, naming no more than a browser would see.
    func agentCall(deviceID: String) async -> String?

    /// The agents are done with the device: ends their session at once. Returns whether they held
    /// it.
    func release(deviceID: String) async -> Bool

    /// An agent is about to start the device with `deviceID` (boot it, or restart or erase it):
    /// waits for the Mac's turn, one device starting at a time. Returns `.go` with a sentence on
    /// how long it waited, if it did, or `.refused` with why nothing may start. Every `.go` is
    /// followed by `endStart(deviceID:)`.
    func beginStart(deviceID: String) async -> AgentStartAnswer

    /// The start of the device is over, done or failed.
    func endStart(deviceID: String) async

    /// An agent's call left something running on the device with `deviceID` after it (a
    /// recording or a rolling frame buffer it started, or a network capture it started or found
    /// on), and `cleanup` stops it if it still runs. Keep `cleanup`, under `kind`, for the end of the agents' session on the
    /// device: run it then, before anyone else gets the device, or at once when that session
    /// already ended while the call ran. It replaces the agents' earlier cleanup of the same
    /// kind. A recording's kind names its movie, so that the agents' stop of one recording never
    /// takes off the cleanup of the next. Called once the start is over, even when the call was
    /// cancelled meanwhile.
    ///
    /// Returns whether the work runs on: `false` when `cleanup` runs at once.
    func leaveCleanup(deviceID: String, kind: String, _ cleanup: @escaping @Sendable () async throws -> Void) async -> Bool

    /// The agents stopped what they had left running under `kind` on the device themselves: the
    /// end of their session stops nothing of that kind.
    func removeCleanup(deviceID: String, kind: String) async
}

/// Whether an agent may start a device now.
public enum AgentStartAnswer: Sendable, Equatable {
    /// It may; `note`, when there is one, says how long it waited, for the agent's answer.
    case go(note: String?)
    /// It may not, for the reason given.
    case refused(String)
}

extension AgentDeviceHolds {
    /// Starts are not taken in turn: every start goes at once.
    public func beginStart(deviceID: String) async -> AgentStartAnswer { .go(note: nil) }

    public func endStart(deviceID: String) async {}
}

/// `AgentDeviceHolds` as the core's device holds. What an agent's call leaves running on a device
/// is stopped through the same services the call started it with.
final class DeviceHoldsAdapter: FfiDeviceHolds {
    private let holds: any AgentDeviceHolds
    private let recording: (any RecordingService)?
    private let network: (any NetworkCaptureService)?
    private let buffers: (any RollingBufferService)?

    init(
        _ holds: any AgentDeviceHolds, recording: (any RecordingService)? = nil,
        network: (any NetworkCaptureService)? = nil, buffers: (any RollingBufferService)? = nil
    ) {
        self.holds = holds
        self.recording = recording
        self.network = network
        self.buffers = buffers
    }

    func agentCall(deviceId: String) async -> String? {
        await holds.agentCall(deviceID: deviceId)
    }

    func release(deviceId: String) async -> Bool {
        await holds.release(deviceID: deviceId)
    }

    func beginStart(deviceId: String) async -> FfiStartAnswer {
        switch await holds.beginStart(deviceID: deviceId) {
        case .go(let note): .go(note: note)
        case .refused(let sentence): .refused(sentence: sentence)
        }
    }

    func endStart(deviceId: String) async {
        await holds.endStart(deviceID: deviceId)
    }

    func leftRunning(deviceId: String, work: FfiLeftRunning) async -> Bool {
        let device = DeviceID(deviceId)
        let cleanup: @Sendable () async throws -> Void
        switch work {
        case .recording(let path):
            // Without the service nothing here started it, and nothing here could stop it.
            guard let recording else { return true }
            let movie = URL(filePath: path)
            cleanup = { try await Self.stopRecording(writing: movie, on: device, recording) }
        case .networkCapture:
            guard let network else { return true }
            cleanup = { try await Self.stopCapture(on: device, network) }
        case .rollingBuffer:
            guard let buffers else { return true }
            cleanup = { try await Self.stopBuffer(on: device, buffers) }
        }
        return await holds.leaveCleanup(deviceID: deviceId, kind: Self.kind(of: work), cleanup)
    }

    func stoppedRunning(deviceId: String, work: FfiLeftRunning) async {
        await holds.removeCleanup(deviceID: deviceId, kind: Self.kind(of: work))
    }

    /// What the agents' session keeps `work`'s cleanup under. A recording's names its movie: a
    /// stop that reports late takes off only its own recording's cleanup, never that of a
    /// recording the agents started since.
    private static func kind(of work: FfiLeftRunning) -> String {
        switch work {
        case .recording(let path): "recording \(URL(filePath: path).standardizedFileURL.path(percentEncoded: false))"
        case .networkCapture: "network"
        case .rollingBuffer: "buffer"
        }
    }

    /// Finishes the recording of `device` that writes `movie`, if it still runs. The movie stays
    /// on the Mac and is offered to no one. A recording of the device that writes another movie
    /// was started since by someone else, and goes on. Throws when the recording still runs.
    static func stopRecording(writing movie: URL, on device: DeviceID, _ service: any RecordingService) async throws {
        func running() async -> Bool {
            await service.activeRecordings().contains {
                $0.deviceID == device && $0.url.standardizedFileURL.path == movie.standardizedFileURL.path
            }
        }
        guard await running() else { return }
        do {
            _ = try await service.finishRecording(deviceID: device)
        } catch {
            // It may have stopped another way meanwhile.
            if await running() { throw error }
        }
    }

    /// Stops the network capture of `device`, if it still runs, which puts the device's network
    /// settings back and lifts its network conditions. What it recorded stays. Throws when the
    /// capture still runs.
    static func stopCapture(on device: DeviceID, _ service: any NetworkCaptureService) async throws {
        guard await service.status(for: device).isCapturing else { return }
        // As after a browser's capture: the cleanup failed only if the capture still runs.
        try? await service.stopCapture(deviceID: device)
        if await service.status(for: device).isCapturing {
            throw DeviceError.operationFailed("The network capture still runs.")
        }
    }

    /// Stops the rolling frame buffer of `device`, which drops its frames. Does nothing when none
    /// runs.
    static func stopBuffer(on device: DeviceID, _ service: any RollingBufferService) async throws {
        let request = try JSONDecoder().decode(RollingBufferRequest.self, from: Data("{}".utf8))
        _ = try await service.buffer(.stop, request: request, deviceID: device)
    }
}

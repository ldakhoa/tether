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

    /// Claim the session before waiting. Every check renews only that session.
    /// A later start or stop must reserve that same session and return its ticket
    /// with the result even if the caller has gone away.
    func claimWork(deviceID: String) async -> AgentWorkAdmission

    /// How much runs on the Mac, with what the agents keep started. Nil when these sessions
    /// cannot say; the device registry then answers without the agents.
    func capacity() async -> MacCapacityReport?

    /// Who uses the device, for a list the person at the Mac reads. Nil when nobody does.
    func use(of deviceID: String) async -> DeviceUse?

    /// Runs `stop`, which shuts the device down, while nobody can take it. Throws
    /// `DeviceKept.inUse` when somebody uses it, unless `useID` names that use, which then ends
    /// first, and `DeviceKept.takenOver` when it names another one.
    func closing(_ deviceID: String, ending useID: String?, stop: @Sendable () async throws -> Void) async throws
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

    public func capacity() async -> MacCapacityReport? { nil }

    public func use(of deviceID: String) async -> DeviceUse? { nil }

    public func closing(_ deviceID: String, ending useID: String?, stop: @Sendable () async throws -> Void) async throws {
        try await stop()
    }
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

    func claimWork(deviceId: String) async -> FfiWorkAdmission {
        switch await holds.claimWork(deviceID: deviceId) {
        case .refused(let sentence): return .refused(sentence: sentence)
        case .allowed(let reserve):
            return .allowed(permit: Permit(renew: reserve.renew) { [self] in
                guard let finish = await reserve() else { return FfiWorkReservation(ticket: nil) }
                return FfiWorkReservation(ticket: Ticket { [self] change in
                    await finish(report(change, on: DeviceID(deviceId)))
                })
            })
        }
    }

    private final class Permit: FfiWorkPermit {
        let check: @Sendable () async -> String?
        let reserve: @Sendable () async -> FfiWorkReservation
        init(renew: @escaping @Sendable () async -> String?, reserve: @escaping @Sendable () async -> FfiWorkReservation) {
            self.check = renew
            self.reserve = reserve
        }
        func renew() async -> String? { await check() }
        func begin() async -> FfiWorkReservation { await reserve() }
    }

    private final class Ticket: FfiAgentWork {
        let complete: @Sendable (FfiWorkChange) async -> Bool
        init(_ complete: @escaping @Sendable (FfiWorkChange) async -> Bool) { self.complete = complete }
        func finish(change: FfiWorkChange) async -> Bool { await complete(change) }
    }

    private func report(_ change: FfiWorkChange, on device: DeviceID) -> AgentWorkChange {
        switch change {
        case .unchanged: return .unchanged
        case .stopped(let work): return .stopped(kind: Self.kind(of: work))
        case .started(let work):
            let cleanup: @Sendable () async throws -> Void
            switch work {
            case .recording(let path):
                guard let recording else { return .unchanged }
                let movie = URL(filePath: path)
                cleanup = { try await Self.stopRecording(writing: movie, on: device, recording) }
            case .networkCapture(let capture):
                guard let network else { return .unchanged }
                cleanup = { try await Self.stopCapture(capture, on: device, network) }
            case .networkRouteReset:
                guard let network else { return .unchanged }
                cleanup = { try await network.retryPendingRouteReset(deviceID: device) }
            case .rollingBuffer:
                guard let buffers else { return .unchanged }
                cleanup = { try await Self.stopBuffer(on: device, buffers) }
            }
            return .started(kind: Self.kind(of: work), cleanup: cleanup)
        }
    }

    /// What the agents' session keeps `work`'s cleanup under. A recording's names its movie: a
    /// stop that reports late takes off only its own recording's cleanup, never that of a
    /// recording the agents started since.
    private static func kind(of work: FfiLeftRunning) -> String {
        switch work {
        case .recording(let path): "recording \(URL(filePath: path).standardizedFileURL.path(percentEncoded: false))"
        case .networkCapture, .networkRouteReset: "network"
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
            try await service.finishRecording(deviceID: device, ifWriting: movie)
        } catch {
            // It may have stopped another way meanwhile.
            if await running() { throw error }
            return
        }
        if await running() { throw DeviceError.operationFailed("The recording still runs.") }
    }

    /// Stops the capture the agents left on, named by `capture`, and puts the device's proxy
    /// setting back. A capture with another id was started since theirs stopped (at the Mac, say)
    /// and goes on: its start already put the old route back, so nothing is left to clean up.
    /// Without an id (a service that cannot tell captures apart) whatever capture runs is
    /// stopped. An error is harmless only if the agents' capture and its routing are confirmed
    /// off.
    static func stopCapture(_ capture: UInt64?, on device: DeviceID, _ service: any NetworkCaptureService) async throws {
        let before = await service.status(for: device)
        guard before.isCapturing || before.routeResetPending else { return }
        if let capture {
            try? await service.stopCapture(deviceID: device, captureID: capture)
        } else {
            try? await service.stopCapture(deviceID: device)
        }
        let after = await service.status(for: device)
        if after.isCapturing, capture == nil || after.captureID == capture {
            throw DeviceError.operationFailed("The network capture still runs.")
        }
        if !after.isCapturing, after.routeResetPending {
            throw DeviceError.operationFailed("The device's proxy setting could not be restored.")
        }
    }

    /// Stops the rolling frame buffer of `device`, which drops its frames. Does nothing when none
    /// runs.
    static func stopBuffer(on device: DeviceID, _ service: any RollingBufferService) async throws {
        let request = try JSONDecoder().decode(RollingBufferRequest.self, from: Data("{}".utf8))
        _ = try await service.buffer(.stop, request: request, deviceID: device)
    }
}

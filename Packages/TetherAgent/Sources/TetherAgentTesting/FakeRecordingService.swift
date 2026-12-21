import Foundation
import Synchronization
import TetherCore

/// A recording service that writes nothing: it remembers what is "recording" and, on stop,
/// creates an empty movie file so callers can check the path.
public final class FakeRecordingService: RecordingService {
    private struct State {
        var active: [DeviceID: Recording] = [:]
        var started: [Recording] = []
    }

    private let state = Mutex(State())
    private let updates = Broadcaster<[Recording]>(delivery: .latestOnly, replaysLatest: true, initial: [])
    private let folder: URL

    /// - Parameter folder: Where recordings without a path go.
    public init(folder: URL) {
        self.folder = folder
    }

    /// Every recording started so far.
    public var started: [Recording] { state.withLock { $0.started } }

    public func startRecording(of session: any DeviceSession, to url: URL?) async throws -> Recording {
        let id = session.device.id
        let recording = try state.withLock { state -> Recording in
            guard state.active[id] == nil else {
                throw DeviceError.operationFailed("\(session.device.name) is already being recorded.")
            }
            let url = url ?? folder.appending(path: "\(session.device.name) \(state.started.count + 1).mov")
            let recording = Recording(deviceID: id, url: url)
            state.active[id] = recording
            state.started.append(recording)
            return recording
        }
        publish()
        return recording
    }

    public func stopRecording(deviceID: DeviceID) async throws -> URL {
        guard let url = try finish(deviceID: deviceID, matching: nil) else {
            throw DeviceError.operationFailed("Nothing is being recorded on \(deviceID).")
        }
        return url
    }

    public func finishRecording(deviceID: DeviceID, ifWriting movie: URL) async throws {
        _ = try finish(deviceID: deviceID, matching: movie)
    }

    private func finish(deviceID: DeviceID, matching movie: URL?) throws -> URL? {
        let recording = state.withLock { state -> Recording? in
            if let movie, state.active[deviceID]?.url.standardizedFileURL.path != movie.standardizedFileURL.path { return nil }
            return state.active.removeValue(forKey: deviceID)
        }
        guard let recording else { return nil }
        publish()
        try FileManager.default.createDirectory(at: recording.url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data().write(to: recording.url)
        return recording.url
    }

    public func activeRecordings() async -> [Recording] {
        state.withLock { Array($0.active.values) }
    }

    public func recordingUpdates() -> AsyncStream<[Recording]> {
        updates.stream()
    }

    private func publish() {
        updates.send(state.withLock { Array($0.active.values) })
    }
}

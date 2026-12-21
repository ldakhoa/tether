import Foundation
import TetherCore

/// Uses the same recorder and output reservations for interactive UI and agent recording calls,
/// enabling opt-in `.index.jsonl` sidecars per recording.
public actor IndexedRecordingService: RecordingService {
    @TaskLocal public static var writesIndex = false

    private let recorder: SurfaceRecorder
    private var indexed: [DeviceID: URL] = [:]
    private var pending: Set<DeviceID> = []

    public init(_ recorder: SurfaceRecorder) {
        self.recorder = recorder
    }

    public func startRecording(of session: any DeviceSession, to url: URL?) async throws -> Recording {
        try await startRecording(of: session, to: url, writeIndex: false)
    }

    public func startRecording(of session: any DeviceSession, to url: URL?, writeIndex: Bool) async throws -> Recording {
        let deviceID = session.device.id
        try reserve(deviceID)
        defer { pending.remove(deviceID) }
        let recording = try await Self.$writesIndex.withValue(writeIndex) {
            try await recorder.startRecording(of: session, to: url)
        }
        indexed[deviceID] = writeIndex ? recording.url : nil
        return recording
    }

    public func stopRecording(deviceID: DeviceID) async throws -> URL {
        try await finishRecording(deviceID: deviceID).url
    }

    public func finishRecording(deviceID: DeviceID) async throws -> RecordingResult {
        try reserve(deviceID)
        defer {
            pending.remove(deviceID)
            indexed[deviceID] = nil
        }
        let url = try await recorder.stopRecording(deviceID: deviceID)
        let sidecar = RecordingIndex.sidecarURL(for: url)
        let hasIndex = indexed[deviceID] == url && FileManager.default.fileExists(atPath: sidecar.path)
        return RecordingResult(url: url, indexURL: hasIndex ? sidecar : nil)
    }

    public func finishRecording(deviceID: DeviceID, ifWriting movie: URL) async throws {
        try reserve(deviceID)
        defer { pending.remove(deviceID) }
        try await recorder.finishRecording(deviceID: deviceID, ifWriting: movie)
        if indexed[deviceID]?.standardizedFileURL.path == movie.standardizedFileURL.path {
            indexed[deviceID] = nil
        }
    }

    private func reserve(_ deviceID: DeviceID) throws {
        guard pending.insert(deviceID).inserted else {
            throw DeviceError.operationFailed("A recording is already starting or stopping for this device.")
        }
    }

    public func activeRecordings() async -> [Recording] {
        await recorder.activeRecordings()
    }

    public nonisolated func recordingUpdates() -> AsyncStream<[Recording]> {
        recorder.recordingUpdates()
    }
}

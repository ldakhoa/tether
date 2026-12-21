import Foundation
import Synchronization
import TetherCore

/// A recording service for `--demo` and tests. It keeps track of recordings like the real one
/// but writes an empty placeholder file instead of a movie.
final class DemoRecordingService: RecordingService {
    private let recordings = Mutex<[DeviceID: Recording]>([:])
    private let updates = Broadcaster<[Recording]>(delivery: .latestOnly, replaysLatest: true, initial: [])
    private let defaultFolder: @Sendable () -> URL

    init(defaultFolder: @escaping @Sendable () -> URL = { Preferences.recordingFolder() }) {
        self.defaultFolder = defaultFolder
    }

    @discardableResult
    func startRecording(of session: any DeviceSession, to url: URL?) async throws -> Recording {
        guard session.display != nil else { throw DeviceError.unsupported("screen recording") }
        let device = session.device
        let destination = url ?? CaptureFiles.uniqueURL(
            in: defaultFolder(),
            name: CaptureFiles.recordingName(deviceName: device.name, date: .now, format: Preferences.recordingFormat())
        )
        let recording = Recording(deviceID: device.id, url: destination)
        let all = try recordings.withLock { recordings -> [Recording] in
            guard recordings[device.id] == nil else {
                throw DeviceError.operationFailed("\(device.name) is already being recorded.")
            }
            recordings[device.id] = recording
            return Array(recordings.values)
        }
        updates.send(all)
        return recording
    }

    @discardableResult
    func stopRecording(deviceID: DeviceID) async throws -> URL {
        guard let url = try finish(deviceID: deviceID, matching: nil) else {
            throw DeviceError.operationFailed("That device is not being recorded.")
        }
        return url
    }

    func finishRecording(deviceID: DeviceID, ifWriting movie: URL) async throws {
        _ = try finish(deviceID: deviceID, matching: movie)
    }

    private func finish(deviceID: DeviceID, matching movie: URL?) throws -> URL? {
        let result = recordings.withLock { recordings -> (Recording, [Recording])? in
            if let movie, recordings[deviceID]?.url.standardizedFileURL.path != movie.standardizedFileURL.path { return nil }
            guard let recording = recordings.removeValue(forKey: deviceID) else { return nil }
            return (recording, Array(recordings.values))
        }
        guard let (recording, all) = result else { return nil }
        try FileManager.default.createDirectory(at: recording.url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data().write(to: recording.url)
        updates.send(all)
        return recording.url
    }

    func activeRecordings() async -> [Recording] {
        recordings.withLock { Array($0.values) }
    }

    func recordingUpdates() -> AsyncStream<[Recording]> {
        updates.stream()
    }
}

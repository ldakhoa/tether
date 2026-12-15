import Foundation
import Synchronization
import TetherCameraFeed
import TetherCore

/// One simulator's inputs. The original camera controls share a single producer between both
/// lenses, including when it owns the Mac camera. Per-position files can play independently.
final class SimulatorMediaFeed: Sendable {
    let shared: SimulatorCameraFeed
    let back: SimulatorCameraFeed
    let front: SimulatorCameraFeed
    let microphoneURL: URL

    // Prepare files outside the lock, then serialize changes with other sessions and shutdown.
    private let closed = Mutex(false)

    init(fileURL: URL, width: Int, height: Int) {
        let folder = fileURL.deletingLastPathComponent()
        shared = SimulatorCameraFeed(fileURL: fileURL, width: width, height: height)
        back = SimulatorCameraFeed(fileURL: folder.appending(path: TCF_BACK_FILE), width: width, height: height)
        front = SimulatorCameraFeed(fileURL: folder.appending(path: TCF_FRONT_FILE), width: width, height: height)
        microphoneURL = folder.appending(path: TCF_MICROPHONE_FILE)
    }

    /// The inspector has one preview. Prefer the rear camera when both lenses are playing.
    var primary: SimulatorCameraFeed {
        if back.isActive { return back }
        if front.isActive { return front }
        return shared
    }

    func setMirrorMode(_ mode: CameraMirrorMode) throws {
        try change {
            for feed in [shared, back, front] { try feed.setMirrorMode(mode) }
        }
    }

    func setShared(_ source: CameraFeedSource?, placeholder: Bool = false) async throws {
        let producer = placeholder ? PlaceholderFrameProducer() : source.map(SimulatorCameraFeed.producer(for:))
        try await producer?.prepare()
        try change {
            try back.install(nil, producer: nil)
            try front.install(nil, producer: nil)
            try shared.install(source, producer: producer)
        }
    }

    private static func file(_ path: String) throws -> URL {
        guard path.hasPrefix("/"), !path.utf8.contains(0) else {
            throw DeviceError.operationFailed("Media files need absolute paths on the Mac.")
        }
        let url = URL(filePath: path)
        guard (try? url.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true else {
            throw DeviceError.operationFailed("\(url.lastPathComponent) isn’t a readable file on this Mac.")
        }
        return url
    }

    private static func camera(_ path: String?) async throws -> (CameraFeedSource, any CameraFrameProducer)? {
        guard let path else { return nil }
        let url = try file(path)
        guard let source = CameraFeedSource.file(url) else {
            throw DeviceError.operationFailed("Use an image or a MOV, MP4 or M4V video for the simulator camera.")
        }
        let producer = SimulatorCameraFeed.producer(for: source)
        try await producer.prepare()
        return (source, producer)
    }

    func configure(back backPath: String?, front frontPath: String?, audio: String?, stop: Bool) async throws {
        let cameras = backPath != nil || frontPath != nil
        guard [stop, cameras, audio != nil].filter({ $0 }).count == 1 else {
            throw DeviceError.operationFailed("Choose one or both cameras, a microphone file, or stop by itself.")
        }
        if stop {
            try change {
                // A filesystem error on one input must not leave the other producers running.
                var failure: (any Error)?
                do { try removeMicrophone() } catch { failure = error }
                for feed in [shared, back, front] {
                    do { try feed.install(nil, producer: nil) } catch { failure = failure ?? error }
                }
                if let failure { throw failure }
            }
            return
        }
        if let audio {
            let folder = microphoneURL.deletingLastPathComponent()
            let pcm = try await runBlocking { try MicrophoneFile.prepare(Self.file(audio), in: folder) }
            defer { try? FileManager.default.removeItem(at: pcm) }
            try Task.checkCancellation()
            try change {
                guard rename(pcm.path, microphoneURL.path) == 0 else { throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO) }
            }
            return
        }

        let backSource = try await Self.camera(backPath)
        let frontSource = try await Self.camera(frontPath)
        try Task.checkCancellation()
        try change {
            try shared.install(nil, producer: nil)
            if let (source, producer) = backSource { try back.install(source, producer: producer) }
            if let (source, producer) = frontSource { try front.install(source, producer: producer) }
        }
    }

    private func change(_ body: () throws -> Void) throws {
        try closed.withLock { closed in
            guard !closed else { throw DeviceError.operationFailed("The simulator session was closed.") }
            try body()
        }
    }

    private func removeMicrophone() throws {
        if unlink(microphoneURL.path) != 0 && errno != ENOENT { throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO) }
    }

    func stop() {
        closed.withLock { closed in
            closed = true
            for feed in [shared, back, front] { feed.stop() }
            try? removeMicrophone()
        }
    }
}

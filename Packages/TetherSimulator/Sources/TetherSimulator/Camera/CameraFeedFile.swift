import Foundation
import TetherCameraFeed

/// Controls horizontal mirroring of the simulator app's camera preview.
public enum CameraMirrorMode: String, Sendable {
    /// Mirrors the front camera preview.
    case auto
    /// Mirrors both camera previews.
    case on
    /// Keeps both camera previews unmirrored.
    case off

    fileprivate var fileValue: tcf_mirror_mode {
        switch self {
        case .auto: TCF_MIRROR_AUTO
        case .on: TCF_MIRROR_ON
        case .off: TCF_MIRROR_OFF
        }
    }
}

/// The writing end of a camera feed file (see TetherCameraFeed.h): Tether's side of what the
/// camera library in a simulator app reads.
///
/// Not safe to share between threads; `SimulatorCameraFeed` calls it from one queue.
final class CameraFeedFile {
    let url: URL
    private(set) var mirrorMode: CameraMirrorMode
    private var writer: OpaquePointer?
    /// The file the writer has open, to notice when it is deleted or replaced (an erased
    /// simulator, a cleaned temporary folder) and start a new one.
    private var identity: (device: dev_t, inode: ino_t)?

    init(url: URL, mirrorMode: CameraMirrorMode = .auto) {
        self.url = url
        self.mirrorMode = mirrorMode
    }

    deinit {
        close()
    }

    /// The sequence number of the last complete frame or stop.
    var sequence: UInt64 { writer.map { tcf_writer_sequence($0) } ?? 0 }

    /// Updates the preview even when the current source only wrote a single frame.
    func setMirrorMode(_ mode: CameraMirrorMode) throws {
        if FileManager.default.fileExists(atPath: url.path) {
            try Self.apply(mode, to: openWriter())
        }
        mirrorMode = mode
    }

    /// Whether the file at `url` is the one being written.
    var isIntact: Bool {
        guard let identity else { return false }
        var info = stat()
        guard stat(url.path, &info) == 0 else { return false }
        return info.st_dev == identity.device && info.st_ino == identity.inode
    }

    /// Writes one frame of BGRA pixels and marks the feed live.
    func write(_ pixels: UnsafeRawPointer, width: Int, height: Int, bytesPerRow: Int) throws {
        let writer = try openWriter()
        let status = tcf_writer_write(writer, pixels, UInt32(width), UInt32(height), UInt32(bytesPerRow))
        if status != 0 { throw Self.error(status, "writing a camera frame") }
    }

    /// Marks the feed stopped, so apps reading it show black. Does nothing when there is no file.
    func stop() throws {
        guard FileManager.default.fileExists(atPath: url.path) else { return }
        let writer = try openWriter()
        let status = tcf_writer_stop(writer)
        if status != 0 { throw Self.error(status, "stopping the camera feed") }
    }

    func close() {
        if let writer { tcf_writer_close(writer) }
        writer = nil
        identity = nil
    }

    private func openWriter() throws -> OpaquePointer {
        if let writer, isIntact { return writer }
        close()
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        var status: Int32 = 0
        guard let opened = tcf_writer_open(url.path, &status) else { throw Self.error(status, "opening the camera feed") }
        do {
            try Self.apply(mirrorMode, to: opened)
        } catch {
            tcf_writer_close(opened)
            throw error
        }
        var info = stat()
        if stat(url.path, &info) == 0 { identity = (info.st_dev, info.st_ino) }
        writer = opened
        return opened
    }

    private static func apply(_ mode: CameraMirrorMode, to writer: OpaquePointer) throws {
        let status = tcf_writer_set_mirror_mode(writer, mode.fileValue)
        if status != 0 { throw error(status, "setting the camera preview mirroring") }
    }

    private static func error(_ status: Int32, _ operation: String) -> NSError {
        NSError(domain: NSPOSIXErrorDomain, code: Int(status), userInfo: [
            NSLocalizedDescriptionKey: "Failed \(operation): \(String(cString: strerror(status))).",
        ])
    }
}

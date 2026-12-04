import Foundation
import TetherCameraFeed

/// The writing end of a camera feed file (see TetherCameraFeed.h): Tether's side of what the
/// camera library in a simulator app reads.
///
/// Not safe to share between threads; `SimulatorCameraFeed` calls it from one queue.
final class CameraFeedFile {
    let url: URL
    private var writer: OpaquePointer?
    /// The file the writer has open, to notice when it is deleted or replaced (an erased
    /// simulator, a cleaned temporary folder) and start a new one.
    private var identity: (device: dev_t, inode: ino_t)?

    init(url: URL) {
        self.url = url
    }

    deinit {
        close()
    }

    /// The sequence number of the last complete frame or stop.
    var sequence: UInt64 { writer.map { tcf_writer_sequence($0) } ?? 0 }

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
        var info = stat()
        if stat(url.path, &info) == 0 { identity = (info.st_dev, info.st_ino) }
        writer = opened
        return opened
    }

    private static func error(_ status: Int32, _ operation: String) -> NSError {
        NSError(domain: NSPOSIXErrorDomain, code: Int(status), userInfo: [
            NSLocalizedDescriptionKey: "Failed \(operation): \(String(cString: strerror(status))).",
        ])
    }
}

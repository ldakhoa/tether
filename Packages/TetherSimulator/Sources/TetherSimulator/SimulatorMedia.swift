import Foundation
import TetherCore
import UniformTypeIdentifiers

enum SimulatorMedia {
    static func add(_ fileURLs: [URL], to udid: String, using simctl: Simctl, sandboxed: Bool = false) async throws {
        guard !sandboxed else { throw DeviceError.unsupported("importing media in the simulator sandbox") }
        guard !fileURLs.isEmpty else {
            throw DeviceError.operationFailed("Provide at least one image or video to import.")
        }
        let files = try fileURLs.map { url in
            guard url.isFileURL, FileManager.default.isReadableFile(atPath: url.path),
                (try? url.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true
            else {
                throw DeviceError.operationFailed("Media import needs a readable file. Could not open \(url.lastPathComponent).")
            }
            guard let type = UTType(filenameExtension: url.pathExtension),
                type.conforms(to: .image) || type.conforms(to: .movie) || type.conforms(to: .video)
            else {
                throw DeviceError.operationFailed("Media import only accepts images and videos. Unsupported file: \(url.lastPathComponent).")
            }
            return url
        }
        try await simctl.check(["addmedia", udid] + files.map(\.path), timeout: .seconds(120), operation: "to add media to the simulator")
    }
}

extension SimulatorSession {
    /// Imports image and video files into the simulator's photo library.
    public func addMedia(_ fileURLs: [URL]) async throws {
        try checkOpen()
        try await SimulatorMedia.add(fileURLs, to: device.id.rawValue, using: simctl, sandboxed: capabilities.contains(.sandboxed))
    }
}

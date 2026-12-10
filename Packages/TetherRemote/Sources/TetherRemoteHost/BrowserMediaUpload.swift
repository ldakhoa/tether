#if os(macOS)
import Foundation
import ImageIO
import TetherCore
import UniformTypeIdentifiers

/// One bounded upload per paired browser. The host never uses a client-supplied filename.
struct BrowserMediaUpload {
    static let maxBytes = 25 * 1024 * 1024
    static let maxChunkBytes = 256 * 1024
    private static let imageExtensions: Set<String> = ["png", "jpg", "jpeg", "heic", "heif", "tif", "tiff", "gif", "bmp", "webp"]
    private static let videoExtensions: Set<String> = ["mov", "mp4", "m4v"]

    let deviceID: String
    let fileExtension: String
    let totalBytes: Int
    private let isImage: Bool
    private(set) var data = Data()
    var isComplete: Bool { data.count == totalBytes }

    init(deviceID: String, fileExtension: String, totalBytes: Int) throws {
        guard !deviceID.isEmpty, deviceID.utf8.count <= RemoteToolLimits.maxDeviceID,
              (1...Self.maxBytes).contains(totalBytes)
        else {
            throw RemoteToolRefusal("Media must be between 1 byte and 25 MiB and target a simulator.")
        }
        let isImage = Self.imageExtensions.contains(fileExtension)
        guard isImage || Self.videoExtensions.contains(fileExtension),
              let type = UTType(filenameExtension: fileExtension),
              (isImage && type.conforms(to: .image))
                || (!isImage && (type.conforms(to: .movie) || type.conforms(to: .video)))
        else {
            throw RemoteToolRefusal("Only supported image and video files can be imported.")
        }
        self.deviceID = deviceID
        self.fileExtension = fileExtension
        self.totalBytes = totalBytes
        self.isImage = isImage
    }

    mutating func append(deviceID: String, fileExtension: String, offset: Int, totalBytes: Int, chunk: Data) throws {
        guard deviceID == self.deviceID, fileExtension == self.fileExtension,
              totalBytes == self.totalBytes, offset == data.count,
              (1...Self.maxChunkBytes).contains(chunk.count), chunk.count <= self.totalBytes - data.count
        else {
            throw RemoteToolRefusal("The media upload arrived out of order or exceeded its declared size.")
        }
        data.append(chunk)
    }

    /// A browser may import photos and videos into an iPhone or iPad simulator or an Android
    /// emulator, never a real device.
    static func accepts(_ device: DeviceDescriptor) -> Bool {
        (device.kind == .simulator && (device.platform == .iOS || device.platform == .iPadOS))
            || (device.kind == .emulator && device.platform == .android)
    }

    func importMedia(using session: any DeviceSession) async throws {
        guard Self.accepts(session.device), session.device.id.rawValue == deviceID else {
            throw RemoteToolRefusal("Media import requires the mirrored iPhone or iPad simulator or Android emulator.")
        }
        guard isComplete, matchesMediaType() else {
            throw RemoteToolRefusal("The uploaded file does not contain a supported image or video.")
        }
        try Task.checkCancellation()
        let files = FileManager.default
        let directory = files.temporaryDirectory.appendingPathComponent("TetherMedia-\(UUID())", isDirectory: true)
        try files.createDirectory(at: directory, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer { try? files.removeItem(at: directory) }

        let file = directory.appendingPathComponent("Media").appendingPathExtension(fileExtension)
        try data.write(to: file)
        try await session.addMedia([file])
    }

    private func matchesMediaType() -> Bool {
        if isImage {
            guard let expected = UTType(filenameExtension: fileExtension),
                  let source = CGImageSourceCreateWithData(data as CFData, nil),
                  let identifier = CGImageSourceGetType(source),
                  let actual = UTType(identifier as String)
            else { return false }
            return CGImageSourceGetCount(source) > 0 && (actual.conforms(to: expected) || expected.conforms(to: actual))
        }
        // ISO base media and QuickTime files begin with a typed atom.
        let atom = data.dropFirst(4).prefix(4)
        return data.count >= 12 && ["ftyp", "moov", "mdat", "wide", "free"].contains(String(decoding: atom, as: UTF8.self))
    }
}
#endif

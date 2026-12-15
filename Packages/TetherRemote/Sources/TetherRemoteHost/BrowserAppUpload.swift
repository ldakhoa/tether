#if os(macOS)
import CryptoKit
import Darwin
import Foundation
import Synchronization
import TetherCore

/// One app file a paired browser is sending, written as its chunks arrive into a private folder of
/// its own under the file's name, which is what the person asked to install it is shown.
///
/// Nothing here unpacks the file. The folder is removed when the upload is let go of, and at once
/// when the server stops.
final class BrowserAppUpload {
    /// What `listTools` adds to a browser's tools while the host takes app uploads. It is not a
    /// tool that can be called.
    static let capability = "install_uploaded_app"
    static let maxBytes = 512 * 1024 * 1024
    /// The most of a file's name that is kept, in bytes of UTF-8, its extension aside.
    static let maxStemBytes = 100
    private static let zipSignature: [UInt8] = [0x50, 0x4b, 0x03, 0x04]

    let deviceID: String
    let sessionID: UUID?
    private let buildID: Int64?
    private var digest = SHA256()
    private(set) var installation: String?
    /// The sanitized name the file is kept under.
    let fileName: String
    /// The name as the browser gave it, which every chunk repeats.
    private let sentName: String
    private let totalBytes: Int
    private let folder: URL
    let file: URL
    private let folders: BrowserUploadFolders
    private var handle: FileHandle?
    private var writtenBytes = 0
    var isComplete: Bool { writtenBytes == totalBytes }

    /// What a device installs from a browser: an Android package, or an iOS app archive. A `.app`
    /// bundle is a folder, which a browser cannot send as one file.
    static func fileExtension(for device: DeviceDescriptor) -> String {
        device.platform == .android ? "apk" : "ipa"
    }

    init(device: DeviceDescriptor, fileName: String, totalBytes: Int, folders: BrowserUploadFolders, sessionID: UUID? = nil) throws {
        let kept = try Self.keptName(fileName)
        let wanted = Self.fileExtension(for: device)
        guard kept.hasSuffix("." + wanted) else {
            throw RemoteToolRefusal("Choose an .\(wanted) file for \(device.name).")
        }
        guard (1...Self.maxBytes).contains(totalBytes) else {
            throw RemoteToolRefusal("An app file must be between 1 byte and \(Self.maxBytes / (1024 * 1024)) MB.")
        }
        let folder = try folders.make()
        let file = folder.appendingPathComponent(kept, isDirectory: false)
        do {
            guard FileManager.default.createFile(atPath: file.path, contents: nil, attributes: [.posixPermissions: 0o600])
            else { throw RemoteToolRefusal("The host could not save the uploaded app.") }
            handle = try FileHandle(forWritingTo: file)
        } catch {
            folders.remove(folder)
            throw error
        }
        self.deviceID = device.id.rawValue
        self.sessionID = sessionID
        if sessionID != nil, fileName.utf8.count <= 29, let number = Int64(fileName.dropFirst(6).dropLast(4)),
           number > 0, fileName == "build-\(number).\(wanted)" {
            buildID = number
        } else {
            buildID = nil
        }
        self.fileName = kept
        self.sentName = fileName
        self.totalBytes = totalBytes
        self.folder = folder
        self.file = file
        self.folders = folders
    }

    deinit {
        try? handle?.close()
        folders.remove(folder)
    }

    func append(deviceID: String, fileName: String, offset: Int, totalBytes: Int, chunk: Data) throws {
        guard let handle, deviceID == self.deviceID, fileName == sentName,
              totalBytes == self.totalBytes, offset == writtenBytes,
              (1...BrowserMediaUpload.maxChunkBytes).contains(chunk.count), chunk.count <= totalBytes - writtenBytes
        else {
            throw RemoteToolRefusal("The app upload arrived out of order or exceeded its declared size.")
        }
        // Both formats are ZIP archives. A page sends the start of the file in one chunk.
        if offset == 0, !chunk.starts(with: Self.zipSignature) {
            throw RemoteToolRefusal("\(self.fileName) is not an app package: it is not a ZIP archive.")
        }
        do {
            try handle.write(contentsOf: chunk)
        } catch let error as CocoaError where error.code == .fileWriteOutOfSpace {
            throw RemoteToolRefusal("The host Mac does not have enough free disk space for this app.")
        }
        writtenBytes += chunk.count
        if buildID != nil { digest.update(data: chunk) }
    }

    /// Closes the file for the installer. The folder stays while this object does.
    func finish() throws -> URL {
        guard isComplete, let handle else { throw RemoteToolRefusal("The app upload is incomplete.") }
        try handle.close()
        self.handle = nil
        if let buildID {
            let hash = digest.finalize().map { String(format: "%02x", $0) }.joined()
            installation = "\(buildID):\(hash)"
        }
        return file
    }

    /// The file name to keep for what a browser sent: its last component, without control and
    /// invisible characters (which could disguise it in a terminal or a dialog), without what
    /// `unzip` would read as a pattern, and short enough for the file system.
    static func keptName(_ sent: String) throws -> String {
        let last = sent.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init) ?? ""
        var visible = String.UnicodeScalarView()
        for scalar in last.unicodeScalars {
            switch scalar.properties.generalCategory {
            case .control, .format, .lineSeparator, .paragraphSeparator, .privateUse, .unassigned, .surrogate:
                continue
            default:
                visible.append(":*?[]".unicodeScalars.contains(scalar) ? "-" : scalar)
            }
        }
        let name = String(visible)
        let fileExtension = (name as NSString).pathExtension.lowercased()
        guard fileExtension == "apk" || fileExtension == "ipa" else {
            throw RemoteToolRefusal("Only .apk and .ipa files can be installed from a browser.")
        }
        var stem = Substring((name as NSString).deletingPathExtension)
            .drop { $0 == "." || $0.isWhitespace }
        while stem.utf8.count > maxStemBytes { stem = stem.dropLast() }
        return "\(stem.isEmpty ? "App" : String(stem)).\(fileExtension)"
    }
}

/// The folders that hold uploaded apps, so a host that stops can remove them all without waiting
/// for the sessions that made them.
final class BrowserUploadFolders: Sendable {
    private static let prefix = "TetherApp-"
    /// How long a folder must have been left untouched to count as abandoned, well past the time
    /// an install may take.
    static let abandonedAfter: TimeInterval = 60 * 60

    /// Where the folders are made: the temporary directory, which the user's hosts share.
    private let root: URL
    private let folders = Mutex<Set<URL>>([])

    init(root: URL = FileManager.default.temporaryDirectory) {
        self.root = root
    }

    /// The folders there are now.
    var current: Set<URL> { folders.withLock { $0 } }

    func make() throws -> URL {
        let folder = root.appendingPathComponent(Self.prefix + UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(
            at: folder, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        folders.withLock { _ = $0.insert(folder) }
        return folder
    }

    func remove(_ folder: URL) {
        guard folders.withLock({ $0.remove(folder) }) != nil else { return }
        try? FileManager.default.removeItem(at: folder)
    }

    func removeAll() {
        for folder in current { remove(folder) }
    }

    /// Removes the folders a host left behind when it crashed or was killed. Another host may be
    /// running (the app and a `tether serve`, say), so a folder goes only once nothing has touched
    /// it for `abandonedAfter`: a younger one may hold that host's upload in progress.
    func removeAbandoned(now: Date = Date()) {
        // The shared temporary directory can contain hundreds of thousands
        // of unrelated entries. Materialize only our UUID folder names, and
        // finish reading before removing anything from the directory.
        guard let directory = opendir(root.path) else { return }
        var candidates: [String] = []
        let length = Self.prefix.utf8.count + 36
        while let entry = readdir(directory) {
            guard Int(entry.pointee.d_namlen) == length else { continue }
            let name = withUnsafeBytes(of: &entry.pointee.d_name) { bytes in
                String(decoding: bytes.prefix(length), as: UTF8.self)
            }
            guard name.hasPrefix(Self.prefix), UUID(uuidString: String(name.dropFirst(Self.prefix.count))) != nil
            else { continue }
            candidates.append(name)
        }
        closedir(directory)
        let held = current
        for name in candidates {
            let folder = root.appendingPathComponent(name, isDirectory: true)
            guard !held.contains(folder), let changed = Self.lastChange(of: folder),
                  now.timeIntervalSince(changed) > Self.abandonedAfter
            else { continue }
            try? FileManager.default.removeItem(at: folder)
        }
    }

    /// When the folder or a file in it last changed, since writing to a file leaves its folder's
    /// time alone. Nil when it is not a folder (a link is not followed) or cannot be read.
    private static func lastChange(of folder: URL) -> Date? {
        let manager = FileManager.default
        guard let attributes = try? manager.attributesOfItem(atPath: folder.path),
              attributes[.type] as? FileAttributeType == .typeDirectory,
              var newest = attributes[.modificationDate] as? Date,
              let names = try? manager.contentsOfDirectory(atPath: folder.path)
        else { return nil }
        for name in names {
            let file = folder.appendingPathComponent(name)
            guard let changed = (try? manager.attributesOfItem(atPath: file.path))?[.modificationDate] as? Date
            else { return nil }
            newest = max(newest, changed)
        }
        return newest
    }
}
#endif

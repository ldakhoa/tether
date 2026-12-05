import CryptoKit
import Foundation

/// The environment that loads the view probe into an app, and the variables the probe reads.
public enum ViewProbeEnvironment {
    /// The loader's list of libraries to insert, colon-separated.
    public static let insertLibraries = "DYLD_INSERT_LIBRARIES"
    /// The folder the probe creates its socket in (`<pid>.sock`, with `<pid>.json` beside it).
    public static let socketDirectory = "TETHER_VIEWPROBE_DIR"
    /// The bundle id the probe must find itself in; any other process stays untouched.
    public static let bundleIdentifier = "TETHER_VIEWPROBE_BUNDLE_ID"

    /// `environment` with the probe added: `library` appended to the inserted libraries (after
    /// any already there, without duplicating it) and the probe's two variables set.
    public static func merged(
        _ environment: [String: String], library: URL, socketDirectory: URL, bundleIdentifier: String
    ) -> [String: String] {
        var environment = environment
        let inserted = environment[insertLibraries].map { $0.split(separator: ":").map(String.init) } ?? []
        environment[insertLibraries] = (inserted.filter { $0 != library.path } + [library.path]).joined(separator: ":")
        environment[Self.socketDirectory] = socketDirectory.path
        environment[Self.bundleIdentifier] = bundleIdentifier
        return environment
    }
}

/// Where probes put their sockets on this Mac: `<root>/<device>/<pid>.sock`, where `<device>` is
/// a short hash of the simulator's UDID. Simulator apps are processes of this Mac and see its
/// file system, so the probe can listen there. Each folder is private to the user (mode 0700).
public struct ViewProbeSocketFolder: Sendable, Hashable {
    /// The longest path a Unix socket address holds (`sockaddr_un.sun_path` is 104 bytes).
    public static let maximumSocketPathLength = 103
    /// `<pid>.sock` for the largest process id macOS assigns (99998).
    static let longestSocketName = "99999.sock"

    public var root: URL

    public init(root: URL = Self.defaultRoot) {
        self.root = root
    }

    /// `tether-viewprobe` in this user's temporary folder (`/var/folders/…/T/`).
    public static var defaultRoot: URL {
        URL(filePath: NSTemporaryDirectory(), directoryHint: .isDirectory)
            .appending(path: "tether-viewprobe", directoryHint: .isDirectory)
    }

    /// The first 8 hex digits of the SHA-256 of the uppercased UDID: short, so socket paths stay
    /// well under the limit.
    public static func deviceFolderName(for device: ViewProbeDevice) -> String {
        let digest = SHA256.hash(data: Data(device.id.uppercased().utf8))
        return digest.prefix(4).map { String(format: "%02x", $0) }.joined()
    }

    public func directory(for device: ViewProbeDevice) -> URL {
        root.appending(path: Self.deviceFolderName(for: device), directoryHint: .isDirectory)
    }

    /// The socket of process `processID` on `device`.
    public func socketPath(for device: ViewProbeDevice, processID: Int32) -> String {
        directory(for: device).appending(path: "\(processID).sock").path
    }

    /// Throws when the longest socket path in the device's folder would not fit a Unix socket.
    public func checkLength(for device: ViewProbeDevice) throws {
        let longest = directory(for: device).appending(path: Self.longestSocketName).path
        if longest.utf8.count > Self.maximumSocketPathLength { throw ViewProbeError.socketPathTooLong(longest) }
    }

    /// Creates the root and the device's folder, private to this user, and checks that they are.
    @discardableResult
    public func prepare(for device: ViewProbeDevice) throws -> URL {
        try checkLength(for: device)
        let directory = directory(for: device)
        for folder in [root, directory] {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            try Self.checkPrivate(folder)
        }
        // Marks the folder as in use: listing another device leaves recently prepared folders
        // alone, since the app being launched has not made its socket in it yet.
        try? FileManager.default.setAttributes([.modificationDate: Date()], ofItemAtPath: directory.path)
        return directory
    }

    /// Throws unless `folder` is a real directory owned by this user and closed to others. A folder
    /// of this user's with looser permissions is tightened.
    static func checkPrivate(_ folder: URL) throws {
        var info = stat()
        guard lstat(folder.path, &info) == 0, (info.st_mode & S_IFMT) == S_IFDIR, info.st_uid == geteuid() else {
            throw ViewProbeError.unsafeDirectory(folder.path)
        }
        if info.st_mode & 0o077 != 0, chmod(folder.path, 0o700) != 0 {
            throw ViewProbeError.unsafeDirectory(folder.path)
        }
    }
}

/// Where the probe library is.
public enum ViewProbeLibrary {
    public static let fileName = "TetherViewProbe.dylib"
    /// An environment variable naming the library's path, for tests and tools that are not
    /// Tether.app (Scripts/build-view-probe.sh builds it into Packages/TetherViewProbe/Probe/build).
    public static let pathVariable = "TETHER_VIEWPROBE_LIBRARY"

    /// The library: the path in `pathVariable`, else in the app's resources, else next to the
    /// executable. Nil when it is in none of them.
    public static func locate(environment: [String: String] = ProcessInfo.processInfo.environment, bundle: Bundle = .main)
        -> URL?
    {
        var candidates: [URL] = []
        if let path = environment[pathVariable], !path.isEmpty { candidates.append(URL(filePath: path)) }
        if let resources = bundle.resourceURL { candidates.append(resources.appending(path: fileName)) }
        if let executable = bundle.executableURL {
            candidates.append(executable.deletingLastPathComponent().appending(path: fileName))
        }
        return candidates.first { FileManager.default.fileExists(atPath: $0.path) }
    }
}

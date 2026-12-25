import Darwin
import Foundation
import TetherCore
import TetherSimulator

/// The app registry on a simulator copy may still name the deleted preparation.
/// Use the worker's checked, never booted FleetSeed copy. It already has all the
/// files, and worker recovery knows how to remove it if the worker stops.
struct FleetSavedApps: Sendable {
    private static let refused = DeviceError.operationFailed("Cannot verify the apps in the saved simulator. Prepare the device again.")
    private static let folderFlags = O_DIRECTORY | O_RDONLY | O_NOFOLLOW_ANY | O_CLOEXEC
    private static let root = "data/Containers/Bundle/Application"
    private let device: URL
    private let bound: FileHandle
    private let bundles: [String: Bundle]

    private struct Bundle: Sendable {
        let location: URL
        let bytes: UInt64
        let directory: FileHandle
    }

    init?(device: URL) throws {
        self.device = device
        let fd = open(device.path, O_DIRECTORY | O_RDONLY | O_NOFOLLOW | O_CLOEXEC)
        guard fd >= 0 else { throw Self.refused }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        bound = handle
        let root = openat(fd, Self.root, Self.folderFlags)
        if root < 0, errno == ENOENT { return nil }
        guard root >= 0 else { throw Self.refused }
        defer { close(root) }
        var apps: [String: Bundle] = [:]
        for parent in try Self.entries(root) where UUID(uuidString: parent) != nil {
            let container = openat(root, parent, Self.folderFlags)
            guard container >= 0 else { throw Self.refused }
            defer { close(container) }
            let names = try Self.entries(container).filter { $0.lowercased().hasSuffix(".app") }
            guard names.count == 1, let name = names.first else { throw Self.refused }
            let folder = openat(container, name, Self.folderFlags)
            guard folder >= 0 else { throw Self.refused }
            let directory = FileHandle(fileDescriptor: folder, closeOnDealloc: true)
            let id = try Self.identifier(in: folder)
            guard apps[id] == nil else { throw Self.refused }
            let url = device.appending(path: "\(Self.root)/\(parent)/\(name)", directoryHint: .isDirectory)
            apps[id] = try Bundle(location: url, bytes: Self.inspect(folder, depth: 0), directory: directory)
        }
        guard !apps.isEmpty else { return nil }
        bundles = apps
    }

    func register(in session: any DeviceSession, freeDisk: UInt64, verify: @Sendable () throws -> Void) async throws {
        try verify()
        let users = try await session.installedApps().filter { !$0.isSystemApp }.map(\.bundleID)
        guard users.count == bundles.count, Set(users) == Set(bundles.keys) else { throw Self.refused }
        for id in users {
            try verify()
            guard let app = bundles[id] else { throw Self.refused }
            try checkLocation(app)
            // Room for the sandbox's staging copy and the installation, even without APFS clones.
            guard app.bytes <= (UInt64.max - freeDisk) / 2 else { throw Self.refused }
            try DiskFloor(minimum: freeDisk + 2 * app.bytes, folders: [device]).check()
            if let simulator = session as? SimulatorSession {
                try await simulator.restoreApp(at: app.location, bundleID: id)
            } else {
                try await session.installApp(at: app.location)
            }
        }
    }

    private func checkLocation(_ app: Bundle) throws {
        var held = stat()
        var current = stat()
        guard fstat(bound.fileDescriptor, &held) == 0, lstat(device.path, &current) == 0,
              current.st_uid == geteuid(), held.st_dev == current.st_dev, held.st_ino == current.st_ino,
              app.location.path.hasPrefix(device.path + "/") else { throw Self.refused }
        let suffix = app.location.path.dropFirst(device.path.count + 1)
        let reopened = openat(bound.fileDescriptor, String(suffix), Self.folderFlags)
        guard reopened >= 0 else { throw Self.refused }
        defer { close(reopened) }
        guard fstat(app.directory.fileDescriptor, &held) == 0, fstat(reopened, &current) == 0,
              held.st_dev == current.st_dev, held.st_ino == current.st_ino else { throw Self.refused }
    }

    private static func identifier(in folder: Int32) throws -> String {
        let fd = openat(folder, "Info.plist", O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
        guard fd >= 0 else { throw refused }
        let file = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        var info = stat()
        guard fstat(fd, &info) == 0, info.st_uid == geteuid(), info.st_nlink == 1,
              info.st_mode & S_IFMT == S_IFREG, info.st_size > 0, info.st_size <= 4 * 1024 * 1024,
              let data = try file.read(upToCount: Int(info.st_size)), data.count == info.st_size,
              let plist = try PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any],
              let id = plist["CFBundleIdentifier"] as? String, !id.isEmpty else { throw refused }
        return id
    }

    private static func entries(_ folder: Int32) throws -> [String] {
        let fd = openat(folder, ".", folderFlags)
        guard fd >= 0 else { throw refused }
        guard let stream = fdopendir(fd) else {
            close(fd)
            throw refused
        }
        defer { closedir(stream) }
        var names: [String] = []
        while true {
            errno = 0
            guard let entry = readdir(stream) else {
                guard errno == 0 else { throw refused }
                return names
            }
            let count = Int(entry.pointee.d_namlen)
            guard let name = withUnsafeBytes(of: &entry.pointee.d_name, { String(bytes: $0.prefix(count), encoding: .utf8) })
            else { throw refused }
            if name != ".", name != ".." { names.append(name) }
        }
    }

    // The baseline copier has already bounded the tree and checked it against
    // its manifest. Apply the narrower boundary of an individual app here.
    private static func inspect(_ folder: Int32, depth: Int) throws -> UInt64 {
        var dir = stat()
        guard depth < 64, fstat(folder, &dir) == 0, dir.st_uid == geteuid() else { throw refused }
        var bytes: UInt64 = 0
        for name in try entries(folder) {
            try Task.checkCancellation()
            var info = stat()
            guard fstatat(folder, name, &info, AT_SYMLINK_NOFOLLOW) == 0, info.st_uid == geteuid(), info.st_dev == dir.st_dev else { throw refused }
            let size: UInt64
            switch info.st_mode & S_IFMT {
            case S_IFDIR:
                let child = openat(folder, name, folderFlags)
                guard child >= 0 else { throw refused }
                defer { close(child) }
                size = try inspect(child, depth: depth + 1)
            case S_IFREG:
                guard info.st_nlink == 1, info.st_size >= 0 else { throw refused }
                size = UInt64(info.st_size)
            case S_IFLNK:
                try checkLink(name, parent: folder, depth: depth)
                continue
            default: throw refused
            }
            guard size <= UInt64.max - bytes else { throw refused }
            bytes += size
        }
        return bytes
    }

    // Allow framework aliases within the bundle. Ascend only from a real
    // directory, never from a component that might itself be a link.
    private static func checkLink(_ name: String, parent: Int32, depth: Int) throws {
        var buffer = [UInt8](repeating: 0, count: Int(MAXPATHLEN))
        let count = readlinkat(parent, name, &buffer, buffer.count)
        guard count > 0, count < buffer.count, let target = String(bytes: buffer.prefix(count), encoding: .utf8),
              !target.hasPrefix("/") else { throw refused }
        var remaining = depth
        for part in target.split(separator: "/") where part != "." {
            if part == ".." {
                guard remaining > 0 else { throw refused }
                remaining -= 1
            } else {
                remaining = 0
            }
        }
    }
}

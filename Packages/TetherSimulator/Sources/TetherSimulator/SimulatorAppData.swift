import Darwin
import Foundation
import TetherCore

final class SimulatorAppData: Sendable {
    private let directory: Int32
    private let path: String
    private let bundleID: String
    private static let refused = DeviceError.operationFailed("Cannot verify the simulator’s private development app container.")
    private static let incomplete = DeviceError.operationFailed("Could not clear all app data. Check the app before retrying.")

    init(app: AppInfo, device: DeviceDescriptor, dataPath: String, container: URL) throws {
        let identifier = container.lastPathComponent
        guard device.kind == .simulator, app.isDeveloperApp, !app.isSystemApp,
            UUID(uuidString: device.id.rawValue) != nil, UUID(uuidString: identifier) != nil,
            dataPath.hasPrefix("/"), dataPath.hasSuffix("/\(device.id.rawValue)/data"),
            container.isFileURL, container.path == "\(dataPath)/Containers/Data/Application/\(identifier)"
        else { throw Self.refused }
        let descriptor = open(container.path, O_DIRECTORY | O_RDONLY | O_NOFOLLOW_ANY | O_CLOEXEC)
        guard descriptor >= 0 else { throw Self.refused }
        guard Self.belongs(descriptor, to: app.bundleID) else {
            close(descriptor)
            throw Self.refused
        }
        directory = descriptor
        path = container.path
        bundleID = app.bundleID
    }

    deinit { close(directory) }

    private static func belongs(_ directory: Int32, to bundleID: String) -> Bool {
        let file = openat(directory, AppDataPackage.containerMetadata, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK)
        guard file >= 0 else { return false }
        let handle = FileHandle(fileDescriptor: file, closeOnDealloc: true)
        var info = stat()
        guard fstat(file, &info) == 0, info.st_mode & S_IFMT == S_IFREG, info.st_size > 0, info.st_size <= 1_048_576,
            let data = try? handle.read(upToCount: Int(info.st_size)), data.count == info.st_size,
            let metadata = try? PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any]
        else { return false }
        return metadata["MCMMetadataIdentifier"] as? String == bundleID
    }

    func clear() throws {
        let current = open(path, O_DIRECTORY | O_RDONLY | O_NOFOLLOW_ANY | O_CLOEXEC)
        guard current >= 0 else { throw Self.refused }
        defer { close(current) }
        var root = stat()
        var resolved = stat()
        guard fstat(directory, &root) == 0, fstat(current, &resolved) == 0,
            root.st_dev == resolved.st_dev, root.st_ino == resolved.st_ino, Self.belongs(directory, to: bundleID)
        else { throw Self.refused }
        try Self.empty(directory, volume: root.st_dev, depth: 0)
        for name in ["Documents", "Library", "tmp"] {
            guard mkdirat(directory, name, 0o700) == 0 else { throw Self.incomplete }
        }
    }

    private static func empty(_ parent: Int32, volume: dev_t, depth: Int) throws {
        guard depth < 128 else { throw incomplete }
        let copy = dup(parent)
        guard copy >= 0 else { throw incomplete }
        guard let stream = fdopendir(copy) else {
            close(copy)
            throw incomplete
        }
        defer { closedir(stream) }
        var names: [String] = []
        while true {
            errno = 0
            guard let entry = readdir(stream) else {
                guard errno == 0 else { throw incomplete }
                break
            }
            let length = Int(entry.pointee.d_namlen)
            guard let name = withUnsafeBytes(of: &entry.pointee.d_name, { String(bytes: $0.prefix(length), encoding: .utf8) }) else { throw incomplete }
            if name == "." || name == ".." || (depth == 0 && name == AppDataPackage.containerMetadata) { continue }
            names.append(name)
        }
        for name in names {
            var info = stat()
            guard fstatat(parent, name, &info, AT_SYMLINK_NOFOLLOW) == 0, info.st_dev == volume else { throw incomplete }
            if info.st_mode & S_IFMT == S_IFDIR {
                let child = openat(parent, name, O_DIRECTORY | O_RDONLY | O_NOFOLLOW | O_CLOEXEC)
                guard child >= 0 else { throw incomplete }
                defer { close(child) }
                var opened = stat()
                guard fstat(child, &opened) == 0, opened.st_dev == volume, opened.st_ino == info.st_ino else { throw incomplete }
                try empty(child, volume: volume, depth: depth + 1)
                guard unlinkat(parent, name, AT_REMOVEDIR) == 0 else { throw incomplete }
            } else if unlinkat(parent, name, 0) != 0 {
                throw incomplete
            }
        }
    }
}

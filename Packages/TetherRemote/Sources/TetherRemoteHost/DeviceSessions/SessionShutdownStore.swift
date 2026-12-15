import CryptoKit
import Darwin
import Foundation

/// A process restart must not turn an unconfirmed shutdown into an idle device.
/// The directory contains only empty markers keyed by a digest of the device ID.
public struct SessionShutdownStore: Sendable {
    private let directory: FileHandle

    public init(state: URL) throws {
        let root = try Self.openDirectory(AT_FDCWD, state.path, follow: true)
        defer { withExtendedLifetime(root) {} }
        let name = "FleetShutdown"
        guard mkdirat(root.fileDescriptor, name, 0o700) == 0 || errno == EEXIST else {
            throw CocoaError(.fileWriteNoPermission)
        }
        directory = try Self.openDirectory(root.fileDescriptor, name)
    }

    private static func openDirectory(_ parent: Int32, _ name: String, follow: Bool = false) throws -> FileHandle {
        let fd = openat(parent, name, O_RDONLY | O_DIRECTORY | O_CLOEXEC | (follow ? 0 : O_NOFOLLOW))
        guard fd >= 0 else { throw CocoaError(.fileReadNoPermission) }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        var info = stat()
        guard fstat(fd, &info) == 0, info.st_uid == geteuid(), follow || info.st_mode & 0o077 == 0 else {
            throw CocoaError(.fileReadNoPermission)
        }
        return handle
    }

    private func name(_ id: String) -> String {
        SHA256.hash(data: Data(id.precomposedStringWithCanonicalMapping.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    func pending(_ id: String) -> Bool {
        var info = stat()
        return fstatat(directory.fileDescriptor, name(id), &info, AT_SYMLINK_NOFOLLOW) == 0 || errno != ENOENT
    }

    func begin(_ id: String) throws -> Marker {
        let key = name(id)
        guard mkdirat(directory.fileDescriptor, key, 0o700) == 0 else {
            throw CocoaError(.fileWriteUnknown)
        }
        let marker = try Self.openDirectory(directory.fileDescriptor, key)
        return Marker(directory: directory, original: marker, key: key)
    }

    struct Marker: Sendable {
        let directory: FileHandle
        let original: FileHandle
        let key: String

        func finish() throws {
            var before = stat()
            var current = stat()
            let fd = directory.fileDescriptor
            guard fstat(original.fileDescriptor, &before) == 0,
                  fstatat(fd, key, &current, AT_SYMLINK_NOFOLLOW) == 0,
                  before.st_dev == current.st_dev, before.st_ino == current.st_ino,
                  unlinkat(fd, key, AT_REMOVEDIR) == 0 else {
                throw CocoaError(.fileWriteUnknown)
            }
        }
    }
}

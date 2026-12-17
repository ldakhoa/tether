import CryptoKit
import Darwin
import Foundation

/// A process restart must not turn an unconfirmed shutdown into an idle device.
/// The directory contains only empty markers keyed by a digest of the device ID.
public struct SessionShutdownStore: Sendable {
    private let directory: FileHandle
    private let path: String

    public init(state: URL) throws {
        let root = try Self.openDirectory(AT_FDCWD, state.path, follow: true)
        defer { withExtendedLifetime(root) {} }
        let name = "FleetShutdown"
        guard mkdirat(root.fileDescriptor, name, 0o700) == 0 || errno == EEXIST else {
            throw CocoaError(.fileWriteNoPermission)
        }
        directory = try Self.openDirectory(root.fileDescriptor, name)
        path = (state.path as NSString).appendingPathComponent(name)
        try verifyDirectory()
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

    // The descriptor stays open across a rename. A replacement process will
    // open the configured path, so writes to the old descriptor alone are unsafe.
    private func verifyDirectory() throws {
        try Self.verify(directory, parent: AT_FDCWD, name: path)
    }

    private static func verify(_ handle: FileHandle, parent: Int32, name: String) throws {
        var before = stat()
        var current = stat()
        guard fstat(handle.fileDescriptor, &before) == 0,
              fstatat(parent, name, &current, AT_SYMLINK_NOFOLLOW) == 0,
              before.st_dev == current.st_dev, before.st_ino == current.st_ino,
              current.st_uid == geteuid(), current.st_mode & 0o777 == 0o700 else {
            throw CocoaError(.fileWriteUnknown)
        }
    }

    func pending(_ id: String) -> Bool {
        do { try verifyDirectory() } catch { return true }
        var info = stat()
        return fstatat(directory.fileDescriptor, name(id), &info, AT_SYMLINK_NOFOLLOW) == 0 || errno != ENOENT
    }

    func begin(_ id: String) throws -> Marker {
        try verifyDirectory()
        let key = name(id)
        guard mkdirat(directory.fileDescriptor, key, 0o700) == 0 else {
            throw CocoaError(.fileWriteUnknown)
        }
        let original = try Self.openDirectory(directory.fileDescriptor, key)
        let marker = Marker(store: self, original: original, key: key)
        try marker.verify()
        return marker
    }

    struct Marker: Sendable {
        let store: SessionShutdownStore
        let original: FileHandle
        let key: String

        func verify() throws {
            try store.verifyDirectory()
            try SessionShutdownStore.verify(original, parent: store.directory.fileDescriptor, name: key)
        }

        func finish() throws {
            try verify()
            guard unlinkat(store.directory.fileDescriptor, key, AT_REMOVEDIR) == 0 else {
                throw CocoaError(.fileWriteUnknown)
            }
        }
    }
}

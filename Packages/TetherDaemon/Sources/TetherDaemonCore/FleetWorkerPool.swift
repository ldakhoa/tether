import Darwin
import Foundation
import Synchronization

/// Each numbered directory is one operator-provisioned local worker slot.
/// A successful mkdirat is the reservation. Closing a descriptor or losing
/// the process never frees capacity while its guest might still be running.
final class FleetWorkerPool: Sendable {
    static let marker = ".tether-occupied"
    private let released = Mutex(false)
    let number: Int
    private let root: URL
    private let slot: FileHandle
    private let marker: FileHandle

    private static func openDirectory(_ parent: Int32, _ path: String) throws -> FileHandle {
        let fd = openat(parent, path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard fd >= 0 else { throw DaemonOptionError(message: "Cannot open the Fleet worker pool or slot.") }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        var info = stat()
        guard fstat(fd, &info) == 0, info.st_uid == geteuid(), info.st_mode & 0o077 == 0 else {
            throw DaemonOptionError(message: "Fleet pool directories must be private and owned by this user.")
        }
        return handle
    }

    init(_ root: URL) throws {
        self.root = root
        let pool = try Self.openDirectory(AT_FDCWD, root.path)
        defer { withExtendedLifetime(pool) {} }
        for index in 1...16 {
            let name = String(index)
            var info = stat()
            if fstatat(pool.fileDescriptor, name, &info, AT_SYMLINK_NOFOLLOW) != 0 {
                if errno == ENOENT { continue }
                throw DaemonOptionError(message: "Cannot inspect the Fleet worker pool.")
            }
            let candidate = try Self.openDirectory(pool.fileDescriptor, name)
            // Keep an independent live lock even if the marker gets removed.
            guard flock(candidate.fileDescriptor, LOCK_EX | LOCK_NB) == 0 else {
                if errno == EWOULDBLOCK { continue }
                throw DaemonOptionError(message: "Cannot lock the Fleet worker slot.")
            }
            if mkdirat(candidate.fileDescriptor, Self.marker, 0o700) != 0 {
                if errno == EEXIST { continue }
                throw DaemonOptionError(message: "Cannot reserve Fleet worker capacity.")
            }
            number = index
            slot = candidate
            marker = try Self.openDirectory(candidate.fileDescriptor, Self.marker)
            try verify()
            return
        }
        throw DaemonOptionError(message: "No free Fleet worker slot. Check capacity and unconfirmed cleanup.")
    }

    func verify() throws {
        let pool = try Self.openDirectory(AT_FDCWD, root.path)
        defer { withExtendedLifetime(pool) {} }
        let current = try Self.openDirectory(pool.fileDescriptor, String(number))
        let occupant = try Self.openDirectory(current.fileDescriptor, Self.marker)
        for (original, found) in [(slot, current), (marker, occupant)] {
            var a = stat()
            var b = stat()
            guard fstat(original.fileDescriptor, &a) == 0, fstat(found.fileDescriptor, &b) == 0,
                  a.st_dev == b.st_dev, a.st_ino == b.st_ino else {
                throw DaemonOptionError(message: "Fleet worker slot changed. Inspect the pool before reuse.")
            }
        }
    }

    /// Called only after successful provider retirement. Never recursively
    /// remove unexpected content or release another generation's marker.
    func release() throws {
        try released.withLock { done in
            guard !done else { throw DaemonOptionError(message: "Fleet worker slot was already released.") }
            try verify()
            guard unlinkat(slot.fileDescriptor, Self.marker, AT_REMOVEDIR) == 0 else {
                throw DaemonOptionError(message: "Cannot release the Fleet worker slot. Inspect it before reuse.")
            }
            done = true
            _ = flock(slot.fileDescriptor, LOCK_UN)
        }
    }
}

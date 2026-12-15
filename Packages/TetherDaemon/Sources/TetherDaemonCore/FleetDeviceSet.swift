import Darwin
import Foundation

/// A private CoreSimulator set per dedicated daemon state directory. The lock
/// covers the inventory check, creation, service and retirement. A crash drops
/// the lock but leaves any orphan visible for operator review on next launch.
final class FleetDeviceSet: Sendable {
    private static let pending = ".tether-pending"
    let directory: URL
    private let descriptor: Int32

    init(state: URL) throws {
        directory = state.appending(path: "FleetDevices", directoryHint: .isDirectory)
        if mkdir(directory.path, 0o700) != 0 && errno != EEXIST {
            throw DaemonOptionError(message: "Cannot create the dedicated simulator directory.")
        }
        let fd = open(directory.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard fd >= 0 else { throw DaemonOptionError(message: "Cannot open the private Fleet device set.") }
        var info = stat()
        guard fstat(fd, &info) == 0, info.st_uid == geteuid(), info.st_mode & 0o077 == 0 else {
            close(fd)
            throw DaemonOptionError(message: "The Fleet device set must be private to this user.")
        }
        guard flock(fd, LOCK_EX | LOCK_NB) == 0 else {
            close(fd)
            throw DaemonOptionError(message: "Cannot lock the Fleet device set. Check for another worker.")
        }
        // Inventory alone is insufficient during a CoreSimulator restart.
        // A previous worker must have positively confirmed its retirement.
        var marker = stat()
        guard fstatat(fd, Self.pending, &marker, AT_SYMLINK_NOFOLLOW) == -1, errno == ENOENT else {
            close(fd)
            throw DaemonOptionError(message: "Unconfirmed Fleet cleanup. Inspect \(directory.path) before restarting.")
        }
        descriptor = fd
    }

    func verifyIdentity() throws {
        var current = stat()
        var locked = stat()
        guard fstat(descriptor, &locked) == 0, lstat(directory.path, &current) == 0,
              current.st_dev == locked.st_dev, current.st_ino == locked.st_ino else {
            throw DaemonOptionError(message: "The Fleet device set was replaced.")
        }
    }

    // CoreSimulator omits devices with missing runtimes from the usable
    // inventory. Refuse their UUID directories too, including symlinks.
    private func requireEmptySet() throws {
        try verifyIdentity()
        let names = try FileManager.default.contentsOfDirectory(atPath: directory.path)
        guard !names.contains(where: { UUID(uuidString: $0) != nil }) else {
            throw DaemonOptionError(message: "Inspect leftover simulator files in \(directory.path).")
        }
    }

    /// Create before the first provider mutation. A process exit releases
    /// flock, but cannot clear this marker. Never follow a substituted link.
    func beginProvisioning() throws {
        try requireEmptySet()
        guard mkdirat(descriptor, Self.pending, 0o700) == 0 else {
            throw DaemonOptionError(message: "Cannot mark this Fleet device set in use.")
        }
    }

    func confirmRetirement() throws {
        try requireEmptySet()
        guard unlinkat(descriptor, Self.pending, AT_REMOVEDIR) == 0 else {
            throw DaemonOptionError(message: "Cannot clear the Fleet cleanup marker. Inspect \(directory.path).")
        }
    }

    deinit {
        // A concurrent process launch can hold a duplicate until exec.
        // Release ownership here instead of waiting for the final close.
        // The on-disk marker still fences an interrupted retirement.
        _ = flock(descriptor, LOCK_UN)
        close(descriptor)
    }
}

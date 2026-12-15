import Darwin
import Foundation

/// Serialize dedicated workers across both providers and all generations.
/// The provider-specific fences still handle process death and retirement.
final class FleetWorkerRoot: Sendable {
    private let descriptor: Int32
    private let directory: URL

    init(_ directory: URL) throws {
        let fd = open(directory.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard fd >= 0 else { throw DaemonOptionError(message: "Cannot open the private worker state directory.") }
        guard flock(fd, LOCK_EX | LOCK_NB) == 0 else {
            close(fd)
            throw DaemonOptionError(message: "Cannot lock the worker state directory. Use a separate directory per worker.")
        }
        descriptor = fd
        self.directory = directory
    }

    func verify(simulator: Bool) throws {
        var original = stat()
        var current = stat()
        guard fstat(descriptor, &original) == 0, original.st_uid == geteuid(), original.st_mode & 0o077 == 0,
              lstat(directory.path, &current) == 0, original.st_dev == current.st_dev, original.st_ino == current.st_ino else {
            throw DaemonOptionError(message: "Worker state must remain private, owned by this user and in its original location.")
        }
        let other = simulator ? "FleetAVDs" : "FleetDevices"
        guard fstatat(descriptor, other, &current, AT_SYMLINK_NOFOLLOW) == -1, errno == ENOENT else {
            throw DaemonOptionError(message: "Cannot exclude existing \(other) state. Use a separate worker directory.")
        }
    }

    deinit {
        _ = flock(descriptor, LOCK_UN)
        close(descriptor)
    }
}

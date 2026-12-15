import Darwin
import Foundation

/// A private CoreSimulator set per dedicated daemon state directory. The lock
/// covers the inventory check, creation, service and retirement. A crash drops
/// the lock but leaves any orphan visible for operator review on next launch.
final class FleetDeviceSet {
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
        guard fstat(fd, &info) == 0, info.st_uid == geteuid(), info.st_mode & 0o077 == 0,
              flock(fd, LOCK_EX | LOCK_NB) == 0 else {
            close(fd)
            throw DaemonOptionError(message: "The Fleet device set must be private to this user and free of other workers.")
        }
        descriptor = fd
    }

    deinit { close(descriptor) }
}

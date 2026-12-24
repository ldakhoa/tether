import Darwin
import Foundation

/// Ordinary daemons can coexist. Dedicated workers exclude every other
/// daemon in the same state directory across both providers and all generations.
/// The provider-specific fences still handle process death and retirement.
final class FleetWorkerRoot: Sendable {
    private let descriptor: Int32
    private let directory: URL

    /// Match the supervisor's test namespace on shared machines. Each worker
    /// still generates its own ID and verifies its private device directory.
    static func deviceName(environment: [String: String] = ProcessInfo.processInfo.environment) -> String {
        let name = "Fleet-CI-" + UUID().uuidString
        #if DEBUG
        if environment["TETHER_FLEET_TEST_NAMES"] != nil { return "TetherTest-" + name }
        #endif
        return name
    }

    init(_ directory: URL, dedicated: Bool = true) throws {
        // Preserve existing developer symlink paths but lock the actual directory.
        let flags = O_RDONLY | O_DIRECTORY | O_CLOEXEC
        let fd = open(directory.path, dedicated ? flags | O_NOFOLLOW : flags)
        guard fd >= 0 else {
            let refusal = dedicated ? HostRefusal.root.ifUntrusted(errno) : nil
            throw DaemonOptionError(message: dedicated
                ? "Cannot open the private worker state directory."
                : "Cannot open the daemon state directory.", refusal: refusal)
        }
        guard flock(fd, (dedicated ? LOCK_EX : LOCK_SH) | LOCK_NB) == 0 else {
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
            throw DaemonOptionError(message: "Worker state must remain private, owned by this user and in its original location.", refusal: .root)
        }
        let other = simulator ? "FleetAVDs" : "FleetDevices"
        // A copy of a saved device lives only while a worker makes its own from it.
        guard fstatat(descriptor, FleetSimulatorSeed.component, &current, AT_SYMLINK_NOFOLLOW) == -1, errno == ENOENT else {
            throw DaemonOptionError(message: "A killed worker left copied device files. Run tether-fleet worker recover before restarting.")
        }
        guard fstatat(descriptor, other, &current, AT_SYMLINK_NOFOLLOW) == -1, errno == ENOENT else {
            throw DaemonOptionError(message: "Cannot exclude existing \(other) state. Use a separate worker directory.")
        }
    }

    deinit {
        _ = flock(descriptor, LOCK_UN)
        close(descriptor)
    }
}

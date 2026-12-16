import Darwin
import Foundation

/// The provisioning daemon holds the exclusive directory lock from before
/// inventory until retirement. A device-set path alone conveys no ownership.
public protocol DedicatedSimulatorSet: AnyObject, Sendable {
    var directory: URL { get }
    func verifyDirectory() throws
    func bootStage(_ stage: SimulatorBootStage)
}

public enum SimulatorBootStage: String, Sendable {
    case starting, state, bootstatus, display, interface, ready
}

public extension DedicatedSimulatorSet {
    func bootStage(_ stage: SimulatorBootStage) {}
}

/// Coordinate custom device sets with Fleet workers across processes.
/// The default CoreSimulator set never participates in worker provisioning.
final class SharedSimulatorSet: Sendable {
    private let descriptor: Int32

    init(directory: URL) throws {
        let error = SetupFailure(
            reason: "The custom simulator device set is locked, awaiting Fleet cleanup or inaccessible.",
            recovery: "Choose an accessible developer set. Keep dedicated Fleet device sets private.")
        let fd = open(directory.path, O_RDONLY | O_DIRECTORY | O_CLOEXEC)
        guard fd >= 0 else { throw error }
        var info = stat()
        guard flock(fd, LOCK_SH | LOCK_NB) == 0,
              fstatat(fd, ".tether-pending", &info, AT_SYMLINK_NOFOLLOW) == -1, errno == ENOENT else {
            close(fd)
            throw error
        }
        descriptor = fd
    }

    deinit {
        _ = flock(descriptor, LOCK_UN)
        close(descriptor)
    }
}

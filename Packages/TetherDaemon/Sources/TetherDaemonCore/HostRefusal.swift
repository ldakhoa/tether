import Darwin
import Synchronization

/// Something on this Mac that Tether refused to trust, as the host's log names it. The sentences
/// are fixed and name no folder: the error that ends the worker says what to look at.
enum HostRefusal: String, CaseIterable, Sendable {
    /// A worker's state folder or its pool belongs to somebody else, is open to others or was
    /// replaced.
    case root = "root_rejected"
    /// What keeps a worker's device apart from every other device failed its check.
    case sandbox = "sandbox_rejected"
    /// What answers on adb's port is no adb server.
    case adbServer = "adb_server_rejected"

    var sentence: String {
        switch self {
        case .root:
            "Refused a folder of this worker: it must be a private folder of this account, in its original place."
        case .sandbox:
            "Refused the private device storage of this worker: it was changed, or it holds something else."
        case .adbServer:
            "Refused the program on adb's port: it does not answer like an adb server. Real Android devices are not listed."
        }
    }

    /// This refusal when `openat` failed because of what is there, and nil when there is nothing.
    func ifUntrusted(_ code: Int32) -> Self? {
        [ELOOP, ENOTDIR, EACCES, EPERM].contains(code) ? self : nil
    }
}

/// The refusals a host has already written, so that a check that repeats writes one line.
final class HostRefusals: Sendable {
    private let said = Mutex<Set<HostRefusal>>([])

    func isFirst(_ refusal: HostRefusal) -> Bool { said.withLock { $0.insert(refusal).inserted } }
}

extension DaemonOutput {
    /// Writes the refusal behind `error`, if it is one: once for each kind.
    func refused(_ error: any Error) {
        guard let refusal = (error as? DaemonOptionError)?.refusal, refusals.isFirst(refusal) else { return }
        emit(refusal.rawValue, refusal.sentence)
    }

    func tellingRefusals<T>(_ check: () throws -> T) throws -> T {
        do { return try check() } catch {
            refused(error)
            throw error
        }
    }
}

import Darwin
import Foundation

/// Keeps a console port for one emulator from the moment it is chosen. An emulator listens only
/// seconds after its start, and until then its ports look free to whoever chooses next, in this
/// process or in another worker's. Released with the last reference, also by a crash.
final class EmulatorPortLock: Sendable {
    private let descriptor: Int32

    /// Nil when another emulator that is starting or running has the port.
    init?(console: Int, folder: URL = AndroidBackend.logURL(port: 0).deletingLastPathComponent()) {
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let path = folder.appending(path: "emulator-\(console).lock").path
        let descriptor = open(path, O_RDWR | O_CREAT | O_CLOEXEC, 0o600)
        guard descriptor >= 0 else { return nil }
        guard flock(descriptor, LOCK_EX | LOCK_NB) == 0 else {
            Darwin.close(descriptor)
            return nil
        }
        self.descriptor = descriptor
    }

    deinit {
        // Closing alone leaves it locked while a process that is being started still has a copy of the descriptor.
        flock(descriptor, LOCK_UN)
        Darwin.close(descriptor)
    }
}

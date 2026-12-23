import Foundation

/// The streams that helpers have started on one device, kept in a folder until they are stopped, so
/// that a stream left running by a helper that was killed is stopped before the next one starts.
///
/// Each stream has a file named after its identifier, which the helper that started it keeps locked
/// for as long as it runs. The Mac app and `tether serve` share the folder, and the lock tells a
/// stream someone is watching from one that was left behind: the kernel lets go of it however the
/// helper ends, so only an entry whose lock can be taken is stale. A helper that was asked to stop
/// lets go of its entry before it stops the stream, so that the next one can stop it too when the
/// first one's connection to the device is dead.
///
/// This file is part of the helper as well (`Tools/panel-preview/build.sh`).
struct StreamLedger {
    let folder: URL

    /// One stream's file, locked until this is let go of or goes away.
    final class Entry {
        let identifier: UInt32
        private let url: URL
        private var descriptor: Int32
        private let file: ino_t

        fileprivate init(identifier: UInt32, url: URL, descriptor: Int32) {
            self.identifier = identifier
            self.url = url
            self.descriptor = descriptor
            var opened = stat()
            fstat(descriptor, &opened)
            file = opened.st_ino
        }

        deinit { letGo() }

        /// Unlocks the entry and leaves its file: from now on any helper may stop the stream.
        func letGo() {
            guard descriptor >= 0 else { return }
            // Closing it is not enough while another process is being started: until that one runs its own
            // program it has a copy of the descriptor, and the lock with it.
            flock(descriptor, LOCK_UN)
            close(descriptor)
            descriptor = -1
        }

        /// Forgets the stream: it no longer runs. Another helper may have done so since this one let
        /// go, and even recorded a new stream under the same name, which stays.
        func remove() {
            var current = stat()
            guard stat(url.path, &current) == 0, current.st_ino == file else { return }
            unlink(url.path)
        }
    }

    /// What a device's stream server says about itself.
    struct ServerState {
        var running: Bool
        /// The identifiers of the running streams; nil when the server did not name them all.
        var streams: [UInt32]?

        func mayRun(_ identifier: UInt32) -> Bool {
            running && streams?.contains(identifier) ?? true
        }
    }

    /// Records a stream this process started. Its file appears under its name already locked, so no
    /// other helper ever sees it without its lock.
    func claim(_ identifier: UInt32) -> Entry? {
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let unnamed = folder.appending(path: ".\(UUID().uuidString)")
        let named = folder.appending(path: String(identifier))
        let descriptor = open(unnamed.path, O_CREAT | O_EXCL | O_RDWR | O_CLOEXEC, 0o600)
        guard descriptor >= 0 else { return nil }
        guard flock(descriptor, LOCK_EX | LOCK_NB) == 0, rename(unnamed.path, named.path) == 0 else {
            close(descriptor)
            unlink(unnamed.path)
            return nil
        }
        return Entry(identifier: identifier, url: named, descriptor: descriptor)
    }

    /// The streams whose helper is gone, locked so that no other helper deals with them meanwhile.
    func stale() -> [Entry] {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? []
        return names.compactMap { name in
            guard let identifier = UInt32(name) else { return nil }
            let url = folder.appending(path: name)
            let descriptor = open(url.path, O_RDWR | O_CLOEXEC)
            guard descriptor >= 0 else { return nil }
            var opened = stat()
            var current = stat()
            // Another helper may have removed or replaced the file before the lock was taken.
            guard flock(descriptor, LOCK_EX | LOCK_NB) == 0, fstat(descriptor, &opened) == 0,
                  stat(url.path, &current) == 0, opened.st_ino == current.st_ino else {
                close(descriptor)
                return nil
            }
            return Entry(identifier: identifier, url: url, descriptor: descriptor)
        }
    }

    /// Stops the streams that killed helpers left running. An entry goes only when its stream was
    /// stopped or the server says it does not run; after a failed request it stays for next time.
    ///
    /// - Returns: The server's state afterwards, and the identifiers of the streams it stopped.
    func reclaim(status: () async throws -> ServerState,
                 stop: ([UInt32]) async throws -> [UInt32]) async throws -> (state: ServerState, stopped: [UInt32]) {
        // Locked before the server is asked: a stream that another helper starts and lets go of while
        // the answer is on its way is missing from it, and is not one of these.
        var left = stale()
        var state = try await status()
        func forget(where gone: (UInt32) -> Bool) {
            left.removeAll { entry in
                guard gone(entry.identifier) else { return false }
                entry.remove()
                return true
            }
        }
        forget { !state.mayRun($0) }
        guard !left.isEmpty, let stopped = try? await stop(left.map(\.identifier)) else { return (state, []) }
        forget { stopped.contains($0) }
        state = try await status()
        forget { !state.mayRun($0) }
        return (state, stopped)
    }

    /// Stops a stream this process started, once it is no longer wanted. Lets go of its entry
    /// first, so that the next helper need not wait for this one, then asks up to `tries` times.
    /// The entry goes when the stream no longer runs; otherwise it stays for the next helper.
    ///
    /// - Returns: Whether the stream is known to have stopped.
    @discardableResult
    static func end(_ identifier: UInt32, entry: Entry?, tries: Int = 5, pause: Duration = .seconds(1),
                    status: () async throws -> ServerState, stop: ([UInt32]) async throws -> [UInt32]) async -> Bool {
        entry?.letGo()
        for attempt in 0..<tries {
            if attempt > 0 { try? await Task.sleep(for: pause) }
            // Another helper may have stopped it: then the server does not name it, and says it is gone.
            var gone = (try? await stop([identifier]))?.contains(identifier) ?? false
            if !gone, let state = try? await status() { gone = !state.mayRun(identifier) }
            guard gone else { continue }
            entry?.remove()
            return true
        }
        return false
    }

    /// Whether a stream was left behind: its entry is there and nobody holds it.
    var hasStale: Bool { !stale().isEmpty }
}

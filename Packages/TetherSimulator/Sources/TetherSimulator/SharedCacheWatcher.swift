import CoreServices
import Foundation

/// Watches the folders shared caches are built in (`SimulatorSharedCache.Locations.cacheRoots`)
/// and calls `changed` soon after something in them changes: a cache built by Tether, by `simctl`
/// in a terminal or by Xcode, or one deleted. Without it a status stays as read for up to the
/// lifetime of `SharedCacheFindings`.
///
/// A root that does not exist yet is watched through its parent (`.../CoreSimulator/Caches`), and
/// only changes inside the root count. When the parent does not exist either, that root is not
/// watched: climbing further would reach `.../CoreSimulator`, whose `Devices` folder changes all
/// the time while simulators run. A build by Tether refreshes the list by itself, and the
/// findings' lifetime covers a cache built elsewhere there. Changes within `coalescing` of each
/// other call `changed` once.
final class SharedCacheWatcher: @unchecked Sendable {
    private let roots: [String]
    private let changed: @Sendable () -> Void
    private let queue = DispatchQueue(label: "dev.tether.simulator.shared-cache-watcher")
    // FSEventStreamRef is not Sendable, so it sits behind a lock rather than in a Mutex.
    private let lock = NSLock()
    private var stream: FSEventStreamRef?

    init(roots: [URL], coalescing: TimeInterval = 1, changed: @escaping @Sendable () -> Void) {
        self.roots = roots.map(Self.realPath)
        self.changed = changed
        start(latency: coalescing)
    }

    deinit {
        stop()
    }

    func stop() {
        lock.lock()
        defer { lock.unlock() }
        guard let current = stream else { return }
        FSEventStreamStop(current)
        FSEventStreamInvalidate(current)
        FSEventStreamRelease(current)
        stream = nil
    }

    /// Whether a changed path lies in one of the watched roots (or is a root itself).
    func concerns(_ path: String) -> Bool {
        Self.concerns(path, roots: roots)
    }

    static func concerns(_ path: String, roots: [String]) -> Bool {
        let path = path.hasSuffix("/") ? String(path.dropLast()) : path
        return roots.contains { root in
            let root = root.hasSuffix("/") ? String(root.dropLast()) : root
            return path == root || path.hasPrefix(root + "/")
        }
    }

    /// `url`'s path as FSEvents reports it: symbolic links in its existing part resolved (such
    /// as `/var` to `/private/var`), the rest kept as written.
    static func realPath(_ url: URL) -> String {
        var existing = url.standardizedFileURL
        var rest: [String] = []
        while !FileManager.default.fileExists(atPath: existing.path(percentEncoded: false)), existing.pathComponents.count > 1 {
            rest.insert(existing.lastPathComponent, at: 0)
            existing.deleteLastPathComponent()
        }
        var base = existing.path(percentEncoded: false)
        if let resolved = realpath(base, nil) {
            base = String(cString: resolved)
            free(resolved)
        }
        return ([base.hasSuffix("/") ? String(base.dropLast()) : base] + rest).joined(separator: "/")
    }

    /// The folder to watch for each root: the root itself, or its parent while the root does not
    /// exist yet; none when neither exists. Without repeats.
    static func watchedFolders(for roots: [String]) -> [String] {
        var folders: [String] = []
        for root in roots {
            let url = URL(filePath: root, directoryHint: .isDirectory)
            let candidates = [url, url.deletingLastPathComponent()]
            guard let existing = candidates.first(where: { Self.isFolder($0.path(percentEncoded: false)) }) else { continue }
            var folder = existing.path(percentEncoded: false)
            if folder.count > 1, folder.hasSuffix("/") { folder.removeLast() }
            if !folders.contains(folder) { folders.append(folder) }
        }
        return folders
    }

    private static func isFolder(_ path: String) -> Bool {
        var isDirectory: ObjCBool = false
        return FileManager.default.fileExists(atPath: path, isDirectory: &isDirectory) && isDirectory.boolValue
    }

    /// What the stream's callback reads; the stream holds its own reference, so a callback that
    /// runs while the watcher goes away still has it.
    private final class Receiver {
        let concerns: (String) -> Bool
        let changed: @Sendable () -> Void
        init(concerns: @escaping (String) -> Bool, changed: @escaping @Sendable () -> Void) {
            self.concerns = concerns
            self.changed = changed
        }
    }

    private func start(latency: TimeInterval) {
        let folders = Self.watchedFolders(for: roots)
        guard !folders.isEmpty else { return }
        let roots = roots
        let receiver = Receiver(
            concerns: { path in Self.concerns(path, roots: roots) }, changed: changed)
        var context = FSEventStreamContext(
            version: 0, info: Unmanaged.passRetained(receiver).toOpaque(), retain: nil,
            release: { info in
                if let info { Unmanaged<Receiver>.fromOpaque(info).release() }
            }, copyDescription: nil)
        let callback: FSEventStreamCallback = { _, info, count, paths, _, _ in
            guard let info else { return }
            let receiver = Unmanaged<Receiver>.fromOpaque(info).takeUnretainedValue()
            let list = Unmanaged<CFArray>.fromOpaque(paths).takeUnretainedValue() as? [String] ?? []
            if list.prefix(count).contains(where: receiver.concerns) {
                receiver.changed()
            }
        }
        let flags = FSEventStreamCreateFlags(
            kFSEventStreamCreateFlagUseCFTypes | kFSEventStreamCreateFlagFileEvents | kFSEventStreamCreateFlagNoDefer)
        guard let created = FSEventStreamCreate(
            kCFAllocatorDefault, callback, &context, folders as CFArray,
            FSEventStreamEventId(kFSEventStreamEventIdSinceNow), latency, flags)
        else {
            Unmanaged<Receiver>.fromOpaque(context.info!).release()
            return
        }
        FSEventStreamSetDispatchQueue(created, queue)
        guard FSEventStreamStart(created) else {
            FSEventStreamInvalidate(created)
            FSEventStreamRelease(created)
            return
        }
        lock.lock()
        stream = created
        lock.unlock()
    }
}

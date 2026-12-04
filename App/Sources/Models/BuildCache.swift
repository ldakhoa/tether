import AppKit
import Foundation
import Observation
import TetherCore

/// The folder Build & Run (and the `build_and_run` agent tool) builds into: one derived data
/// folder per project. The app passes it to both, so this is the one place that names it.
enum BuildCache {
    /// `~/Library/Caches/dev.tether.Tether/Builds` (the release's).
    static var defaultFolder: URL { folder(for: Tether.identity) }

    static func folder(for identity: TetherIdentity, caches: URL = .cachesDirectory) -> URL {
        identity.cachesDirectory(base: caches).appending(path: "Builds", directoryHint: .isDirectory)
    }

    /// The bytes the folder's files take on disk; zero when it does not exist.
    nonisolated static func size(of folder: URL) -> Int64 {
        let keys: [URLResourceKey] = [.totalFileAllocatedSizeKey, .fileAllocatedSizeKey, .isRegularFileKey]
        guard let enumerator = FileManager.default.enumerator(at: folder, includingPropertiesForKeys: keys) else { return 0 }
        var total: Int64 = 0
        for case let url as URL in enumerator {
            guard let values = try? url.resourceValues(forKeys: Set(keys)), values.isRegularFile == true else { continue }
            total += Int64(values.totalFileAllocatedSize ?? values.fileAllocatedSize ?? 0)
        }
        return total
    }

    /// Removes everything inside the folder and keeps the folder.
    nonisolated static func removeContents(of folder: URL) throws {
        let files = FileManager.default
        guard files.fileExists(atPath: folder.path(percentEncoded: false)) else { return }
        for item in try files.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil) {
            try files.removeItem(at: item)
        }
    }
}

/// Settings ▸ Advanced ▸ Build Cache: the folder's size, worked out off the main thread, and
/// clearing it.
@MainActor
@Observable
final class BuildCacheModel {
    let folder: URL
    /// Nil while it is being worked out.
    private(set) var size: Int64?
    private(set) var isClearing = false
    /// Why the last clear failed.
    private(set) var errorMessage: String?

    init(folder: URL) {
        self.folder = folder
    }

    /// "Calculating…" until the size is known, then e.g. "1.2 GB" or "Zero KB".
    var sizeText: String {
        size.map { ByteCountFormatter.string(fromByteCount: $0, countStyle: .file) } ?? "Calculating…"
    }

    /// Works the size out again. A size already shown stays until the new one is known.
    func refresh() async {
        let folder = folder
        size = await Task.detached(priority: .utility) { BuildCache.size(of: folder) }.value
    }

    func clear() async {
        guard !isClearing else { return }
        isClearing = true
        defer { isClearing = false }
        let folder = folder
        let result = await Task.detached(priority: .userInitiated) {
            Result { try BuildCache.removeContents(of: folder) }
        }.value
        if case .failure(let error) = result {
            errorMessage = error.localizedDescription
        } else {
            errorMessage = nil
        }
        await refresh()
    }

    func showInFinder() {
        let path = folder.path(percentEncoded: false)
        if FileManager.default.fileExists(atPath: path) {
            NSWorkspace.shared.activateFileViewerSelecting([folder])
        } else {
            // Nothing built yet: show the folder it will be in.
            NSWorkspace.shared.activateFileViewerSelecting([folder.deletingLastPathComponent()])
        }
    }
}

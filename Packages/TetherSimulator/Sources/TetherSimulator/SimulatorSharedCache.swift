import Foundation
import Synchronization
import TetherCore

/// Whether a simulator runtime has a dyld shared cache: its system libraries prepared once, in a
/// form every process maps instead of loading its own copy. Without one a simulator uses several
/// times the memory and starts more slowly.
///
/// A cache is in one of two places. Some runtimes ship with it, in
/// `<runtime root>/System/Library/Caches/com.apple.dyld/`. For the others the Mac builds one with
/// `xcrun simctl runtime dyld_shared_cache update <runtime>`, into
/// `<cache root>/<macOS build>/<runtime id>.<runtime build>/`, where the cache root is
/// `/Library/Developer/CoreSimulator/Caches/dyld` (or the same folder in the user's Library). A
/// cache built there belongs to one macOS build, so a macOS update can mean building again.
///
/// The status is read from those folders alone, with no process started, so it can be asked on
/// every refresh of the device list; results are kept for a short while all the same. When it
/// cannot be told (the runtime's root is unreadable, or this Mac has no folder for its macOS
/// build, so the layout is not the one described here) the status is nil and Tether says nothing.
public enum SimulatorSharedCache {
    /// The start of every cache file's name, such as `dyld_sim_shared_cache_arm64`.
    static let fileNamePrefix = "dyld_sim_shared_cache_"
    /// The folder inside a runtime's root that holds a cache shipped with the runtime.
    static let runtimeCacheFolder = "System/Library/Caches/com.apple.dyld"

    /// Where to look for caches built on this Mac.
    public struct Locations: Hashable, Sendable {
        /// The folders that hold one folder per macOS build.
        public var cacheRoots: [URL]
        /// This Mac's macOS build, such as "26B131"; nil when it cannot be read.
        public var macOSBuild: String?

        public init(cacheRoots: [URL], macOSBuild: String?) {
            self.cacheRoots = cacheRoots
            self.macOSBuild = macOSBuild
        }

        /// The system folder and the user's, and the running macOS build.
        public static let standard = Locations(
            cacheRoots: [
                URL(filePath: "/Library/Developer/CoreSimulator/Caches/dyld", directoryHint: .isDirectory),
                FileManager.default.homeDirectoryForCurrentUser
                    .appending(path: "Library/Developer/CoreSimulator/Caches/dyld", directoryHint: .isDirectory),
            ],
            macOSBuild: SimulatorSharedCache.runningMacOSBuild()
        )
    }

    /// What the folders say about one runtime image.
    public struct Finding: Hashable, Sendable {
        public var status: SharedCacheStatus?
        /// When a cache built on this Mac was last written; nil for a cache shipped with the
        /// runtime, which was there before any simulator on it started.
        public var builtAt: Date?

        public init(status: SharedCacheStatus?, builtAt: Date? = nil) {
            self.status = status
            self.builtAt = builtAt
        }
    }

    /// Whether the runtime image has a cache: `.present`, `.missing`, or nil when that cannot be
    /// told. Reads folders only.
    public static func finding(
        runtimeRoot: String?, runtimeIdentifier: String?, runtimeBuild: String?,
        locations: Locations, fileManager: FileManager = .default
    ) -> Finding {
        guard let runtimeRoot, !runtimeRoot.isEmpty, fileManager.isReadableFile(atPath: runtimeRoot) else {
            return Finding(status: nil)
        }
        let shipped = URL(filePath: runtimeRoot, directoryHint: .isDirectory).appending(path: runtimeCacheFolder, directoryHint: .isDirectory)
        if !cacheFiles(in: shipped, fileManager: fileManager).isEmpty {
            return Finding(status: .present)
        }
        guard let build = locations.macOSBuild, !build.isEmpty else { return Finding(status: nil) }
        var thisBuildHasAFolder = false
        for root in locations.cacheRoots {
            let buildFolder = root.appending(path: build, directoryHint: .isDirectory)
            var isFolder: ObjCBool = false
            guard fileManager.fileExists(atPath: buildFolder.path, isDirectory: &isFolder), isFolder.boolValue else { continue }
            thisBuildHasAFolder = true
            guard let runtimeIdentifier, let runtimeBuild else { continue }
            let folder = buildFolder.appending(path: "\(runtimeIdentifier).\(runtimeBuild)", directoryHint: .isDirectory)
            let files = cacheFiles(in: folder, fileManager: fileManager)
            if !files.isEmpty {
                let dates = files.compactMap { try? $0.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate }
                return Finding(status: .present, builtAt: dates.max())
            }
        }
        // Without this build's folder the layout may be another one, so nothing is said.
        guard thisBuildHasAFolder, runtimeIdentifier != nil, runtimeBuild != nil else { return Finding(status: nil) }
        return Finding(status: .missing)
    }

    /// What a simulator shows: its runtime's status, or `.restartNeeded` when it is running and
    /// the cache was written after it started (`bootedAt`), so it does not use it yet.
    public static func status(of finding: Finding, state: DeviceState, bootedAt: Date?) -> SharedCacheStatus? {
        guard finding.status == .present, state == .booted || state == .booting,
            let builtAt = finding.builtAt, let bootedAt, builtAt > bootedAt
        else { return finding.status }
        return .restartNeeded
    }

    /// When the simulator whose data folder is `dataPath` last started: launchd_sim writes
    /// `var/run/launchd_bootstrap.plist` as it boots.
    static func bootDate(dataPath: String?, fileManager: FileManager = .default) -> Date? {
        guard let dataPath else { return nil }
        let path = URL(filePath: dataPath, directoryHint: .isDirectory).appending(path: "var/run/launchd_bootstrap.plist").path
        return (try? fileManager.attributesOfItem(atPath: path))?[.modificationDate] as? Date
    }

    /// This Mac's macOS build, such as "26B131".
    static func runningMacOSBuild() -> String? {
        var size = 0
        guard sysctlbyname("kern.osversion", nil, &size, nil, 0) == 0, size > 1 else { return nil }
        var buffer = [CChar](repeating: 0, count: size)
        guard sysctlbyname("kern.osversion", &buffer, &size, nil, 0) == 0 else { return nil }
        let build = String(decoding: buffer.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
        return build.isEmpty ? nil : build
    }

    private static func cacheFiles(in folder: URL, fileManager: FileManager) -> [URL] {
        let names = (try? fileManager.contentsOfDirectory(atPath: folder.path)) ?? []
        return names.filter { $0.hasPrefix(fileNamePrefix) }.map { folder.appending(path: $0) }
    }
}

/// Recent findings by runtime image, so a refresh of the device list reads the folders at most
/// once in `lifetime` for each runtime. A build forgets them.
final class SharedCacheFindings: Sendable {
    struct Key: Hashable, Sendable {
        var runtimeRoot: String?
        var runtimeIdentifier: String?
        var runtimeBuild: String?
    }

    private struct Entry {
        var finding: SimulatorSharedCache.Finding
        var readAt: ContinuousClock.Instant
    }

    static let shared = SharedCacheFindings()

    private let entries = Mutex<[Key: Entry]>([:])
    private let lifetime: Duration
    private let locations: @Sendable () -> SimulatorSharedCache.Locations

    init(lifetime: Duration = .seconds(30), locations: @escaping @Sendable () -> SimulatorSharedCache.Locations = { .standard }) {
        self.lifetime = lifetime
        self.locations = locations
    }

    func finding(for key: Key) -> SimulatorSharedCache.Finding {
        let now = ContinuousClock.now
        if let entry = entries.withLock({ $0[key] }), now - entry.readAt < lifetime {
            return entry.finding
        }
        let finding = SimulatorSharedCache.finding(
            runtimeRoot: key.runtimeRoot, runtimeIdentifier: key.runtimeIdentifier, runtimeBuild: key.runtimeBuild,
            locations: locations())
        entries.withLock { $0[key] = Entry(finding: finding, readAt: now) }
        return finding
    }

    /// Forgets every finding, so the next refresh reads the folders again.
    func forget() {
        entries.withLock { $0.removeAll() }
    }
}

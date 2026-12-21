import Foundation
import Synchronization
import Testing
import TetherCore

@testable import TetherSimulator

/// Whether a runtime has a shared cache, told from made-up folder layouts.
struct SimulatorSharedCacheTests {
    private static let runtimeID = "com.apple.CoreSimulator.SimRuntime.iOS-26-3"
    private static let macOSBuild = "25Z100"

    /// A runtime root and a cache root for one test, removed by `defer`.
    private struct Layout {
        let folder: URL
        var runtimeRoot: URL { folder.appending(path: "Runtime", directoryHint: .isDirectory) }
        var cacheRoot: URL { folder.appending(path: "Caches/dyld", directoryHint: .isDirectory) }
        var locations: SimulatorSharedCache.Locations { .init(cacheRoots: [cacheRoot], macOSBuild: SimulatorSharedCacheTests.macOSBuild) }

        init() throws {
            folder = FileManager.default.temporaryDirectory.appending(path: "shared-cache-\(UUID().uuidString)", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: runtimeRoot, withIntermediateDirectories: true)
        }

        func makeFolder(_ url: URL) throws {
            try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        }

        func write(_ url: URL, modified: Date? = nil) throws {
            try makeFolder(url.deletingLastPathComponent())
            try Data([0]).write(to: url)
            if let modified {
                try FileManager.default.setAttributes([.modificationDate: modified], ofItemAtPath: url.path)
            }
        }

        /// The folder a cache built on this Mac goes in.
        func builtFolder(build: String) -> URL {
            cacheRoot.appending(path: "\(SimulatorSharedCacheTests.macOSBuild)/\(SimulatorSharedCacheTests.runtimeID).\(build)", directoryHint: .isDirectory)
        }

        func finding(build: String = "23A000", root: String? = nil) -> SimulatorSharedCache.Finding {
            SimulatorSharedCache.finding(
                runtimeRoot: root ?? runtimeRoot.path, runtimeIdentifier: SimulatorSharedCacheTests.runtimeID,
                runtimeBuild: build, locations: locations)
        }

        func remove() { try? FileManager.default.removeItem(at: folder) }
    }

    @Test func aCacheShippedInsideTheRuntimeIsPresent() throws {
        let layout = try Layout()
        defer { layout.remove() }
        try layout.write(layout.runtimeRoot.appending(path: "System/Library/Caches/com.apple.dyld/dyld_sim_shared_cache_arm64"))
        #expect(layout.finding() == .init(status: .present))
    }

    @Test func aCacheBuiltOnThisMacForThisMacOSBuildIsPresent() throws {
        let layout = try Layout()
        defer { layout.remove() }
        let built = Date(timeIntervalSince1970: 1_800_000_000)
        try layout.write(layout.builtFolder(build: "23A000").appending(path: "dyld_sim_shared_cache_arm64"), modified: built)
        #expect(layout.finding() == .init(status: .present, builtAt: built))
    }

    @Test func noCacheAnywhereIsMissingWhenThisMacOSBuildHasAFolder() throws {
        let layout = try Layout()
        defer { layout.remove() }
        try layout.makeFolder(layout.cacheRoot.appending(path: "\(Self.macOSBuild)/inc"))
        #expect(layout.finding() == .init(status: .missing))
        // A cache built for another macOS build is not this Mac's.
        try layout.write(layout.cacheRoot.appending(path: "25Y000/\(Self.runtimeID).23A000/dyld_sim_shared_cache_arm64"))
        #expect(layout.finding() == .init(status: .missing))
        // Files without the cache's name are not a cache.
        try layout.write(layout.builtFolder(build: "23A000").appending(path: "notes.txt"))
        #expect(layout.finding() == .init(status: .missing))
    }

    @Test func withoutAFolderForThisMacOSBuildNothingIsSaid() throws {
        let layout = try Layout()
        defer { layout.remove() }
        #expect(layout.finding().status == nil)
        var unknownBuild = layout.locations
        unknownBuild.macOSBuild = nil
        try layout.makeFolder(layout.cacheRoot.appending(path: Self.macOSBuild))
        #expect(SimulatorSharedCache.finding(
            runtimeRoot: layout.runtimeRoot.path, runtimeIdentifier: Self.runtimeID, runtimeBuild: "23A000",
            locations: unknownBuild).status == nil)
    }

    @Test func anUnreadableOrUnknownRuntimeRootSaysNothing() throws {
        let layout = try Layout()
        defer { layout.remove() }
        try layout.makeFolder(layout.cacheRoot.appending(path: Self.macOSBuild))
        #expect(layout.finding(root: layout.folder.appending(path: "Gone").path).status == nil)
        #expect(SimulatorSharedCache.finding(
            runtimeRoot: nil, runtimeIdentifier: Self.runtimeID, runtimeBuild: "23A000", locations: layout.locations).status == nil)
        // A root that can't be read, as a cryptex mount sometimes is.
        try FileManager.default.setAttributes([.posixPermissions: 0o000], ofItemAtPath: layout.runtimeRoot.path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: layout.runtimeRoot.path) }
        #expect(layout.finding().status == nil)
    }

    @Test func eachImageOfOneRuntimeIdHasItsOwnStatus() throws {
        let layout = try Layout()
        defer { layout.remove() }
        try layout.write(layout.builtFolder(build: "23A001").appending(path: "dyld_sim_shared_cache_arm64"))
        #expect(layout.finding(build: "23A001").status == .present)
        #expect(layout.finding(build: "23A000").status == .missing)
    }

    @Test func aRunningSimulatorStartedBeforeTheBuildNeedsARestart() {
        let built = Date(timeIntervalSince1970: 1_800_000_000)
        let finding = SimulatorSharedCache.Finding(status: .present, builtAt: built)
        let before = built.addingTimeInterval(-60)
        let after = built.addingTimeInterval(60)
        #expect(SimulatorSharedCache.status(of: finding, state: .booted, bootedAt: before) == .restartNeeded)
        #expect(SimulatorSharedCache.status(of: finding, state: .booted, bootedAt: after) == .present)
        #expect(SimulatorSharedCache.status(of: finding, state: .shutdown, bootedAt: before) == .present)
        #expect(SimulatorSharedCache.status(of: finding, state: .booted, bootedAt: nil) == .present)
        // A shipped cache has no build date, so a running simulator always uses it.
        #expect(SimulatorSharedCache.status(of: .init(status: .present), state: .booted, bootedAt: before) == .present)
        #expect(SimulatorSharedCache.status(of: .init(status: .missing), state: .booted, bootedAt: before) == .missing)
        #expect(SimulatorSharedCache.status(of: .init(status: nil), state: .booted, bootedAt: before) == nil)
    }

    @Test func theBootDateIsWhenLaunchdWroteItsBootstrapFile() throws {
        let layout = try Layout()
        defer { layout.remove() }
        let booted = Date(timeIntervalSince1970: 1_800_000_000)
        #expect(SimulatorSharedCache.bootDate(dataPath: layout.folder.path) == nil)
        try layout.write(layout.folder.appending(path: "var/run/launchd_bootstrap.plist"), modified: booted)
        #expect(SimulatorSharedCache.bootDate(dataPath: layout.folder.path) == booted)
    }

    @Test func findingsAreKeptForAWhileAndForgottenAfterABuild() throws {
        let layout = try Layout()
        defer { layout.remove() }
        try layout.makeFolder(layout.cacheRoot.appending(path: Self.macOSBuild))
        let locations = layout.locations
        let findings = SharedCacheFindings(lifetime: .seconds(3600), locations: { locations })
        let key = SharedCacheFindings.Key(runtimeRoot: layout.runtimeRoot.path, runtimeIdentifier: Self.runtimeID, runtimeBuild: "23A000")
        #expect(findings.finding(for: key).status == .missing)
        try layout.write(layout.builtFolder(build: "23A000").appending(path: "dyld_sim_shared_cache_arm64"))
        #expect(findings.finding(for: key).status == .missing)
        findings.forget()
        #expect(findings.finding(for: key).status == .present)
    }

    @Test func aSecondBuildOfARuntimeJoinsTheFirst() async throws {
        let builds = SharedCacheBuilds()
        let started = Mutex(0)
        let (gate, open) = AsyncStream<Void>.makeStream()
        let work: @Sendable () async throws -> Void = {
            started.withLock { $0 += 1 }
            for await _ in gate { break }
        }
        async let first: Void = builds.build(Self.runtimeID, work)
        while started.withLock({ $0 }) == 0 { try await Task.sleep(for: .milliseconds(5)) }
        #expect(builds.isBuilding(Self.runtimeID))
        // Opens the gate only once the second call has found the first build and waits for it.
        let (joins, joined) = AsyncStream<Void>.makeStream()
        async let second: Void = builds.build(Self.runtimeID, joined: { joined.yield() }, work)
        for await _ in joins { break }
        open.yield()
        open.finish()
        _ = try await (first, second)
        #expect(started.withLock { $0 } == 1)
        #expect(!builds.isBuilding(Self.runtimeID))
    }

    @Test func ofTwoImagesOfOneRuntimeTheFirstListedIsTheOneUsed() throws {
        let layout = try Layout()
        defer { layout.remove() }
        try layout.makeFolder(layout.cacheRoot.appending(path: Self.macOSBuild))
        let missing = InstalledRuntime(
            identifier: Self.runtimeID, name: "iOS 26.3", platform: .iOS, version: "26.3", build: "23A000",
            root: layout.runtimeRoot.path)
        // A second image of the same identifier, with its cache shipped inside it.
        let other = layout.runtimeRoot.deletingLastPathComponent().appending(path: "OtherRuntimeRoot")
        try layout.write(other.appending(path: "System/Library/Caches/com.apple.dyld/dyld_sim_shared_cache_arm64"))
        var present = missing
        present.build = "23A001"
        present.root = other.path
        let watch = InstalledRuntime(
            identifier: "com.apple.CoreSimulator.SimRuntime.watchOS-12-0", name: "watchOS 12.0", platform: .watchOS,
            version: "12.0", build: "23R000", root: nil)
        let inUse = InstalledRuntime.inUse([missing, present, watch])
        #expect(inUse == [missing, watch])
        let locations = layout.locations
        let findings = SharedCacheFindings(locations: { locations })
        #expect(findings.finding(for: inUse[0].findingKey).status == .missing)
        #expect(findings.finding(for: present.findingKey).status == .present)
    }

    @Test func theWatcherCallsSoonAfterACacheFolderChanges() async throws {
        let layout = try Layout()
        defer { layout.remove() }
        // The root does not exist yet: the watcher watches its parent and counts only the root.
        try layout.makeFolder(layout.cacheRoot)
        let root = layout.cacheRoot.appending(path: "not-yet")
        let (changes, changed) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let watcher = SharedCacheWatcher(roots: [root], coalescing: 0.1) { changed.yield() }
        defer { watcher.stop() }
        let real = SharedCacheWatcher.realPath(root)
        #expect(watcher.concerns(real + "/26B131/x"))
        #expect(watcher.concerns(real))
        #expect(!watcher.concerns(SharedCacheWatcher.realPath(layout.cacheRoot) + "/elsewhere"))
        #expect(!watcher.concerns(real + "-sibling"))
        try await Task.sleep(for: .milliseconds(300))
        try layout.write(root.appending(path: "\(Self.macOSBuild)/dyld_sim_shared_cache_arm64"))
        let arrived = await withTaskGroup(of: Bool.self) { group in
            group.addTask { for await _ in changes { return true }; return false }
            group.addTask { try? await Task.sleep(for: .seconds(10)); return false }
            let first = await group.next() ?? false
            group.cancelAll()
            return first
        }
        #expect(arrived)
    }

    @Test func theWatcherClimbsNoHigherThanARootsParent() throws {
        let layout = try Layout()
        defer { layout.remove() }
        let caches = SharedCacheWatcher.realPath(layout.folder.appending(path: "CoreSimulator/Caches"))
        let root = caches + "/dyld"
        // Neither the root nor its parent: nothing is watched, not CoreSimulator or above.
        try layout.makeFolder(layout.folder.appending(path: "CoreSimulator/Devices"))
        #expect(SharedCacheWatcher.watchedFolders(for: [root]).isEmpty)
        // The parent only: the parent.
        try layout.makeFolder(URL(filePath: caches))
        #expect(SharedCacheWatcher.watchedFolders(for: [root]) == [caches])
        // The root: the root, once however often it is given.
        try layout.makeFolder(URL(filePath: root))
        #expect(SharedCacheWatcher.watchedFolders(for: [root, root + "/"]) == [root])
    }

    @Test func installedRuntimesAreReadFromSimctlsListing() throws {
        let json = Data("""
            {"runtimes": [
              {"identifier": "\(Self.runtimeID)", "name": "iOS 26.3", "version": "26.3.1", "buildversion": "23A000",
               "runtimeRoot": "/Library/Developer/CoreSimulator/Volumes/iOS_23A000/RuntimeRoot",
               "platform": "iOS", "isAvailable": true},
              {"identifier": "com.apple.CoreSimulator.SimRuntime.watchOS-12-0", "name": "watchOS 12.0", "version": "12.0",
               "buildversion": "23R000", "platform": "watchOS", "isAvailable": false}
            ]}
            """.utf8)
        let runtimes = InstalledRuntime.parse(json)
        #expect(runtimes == [InstalledRuntime(
            identifier: Self.runtimeID, name: "iOS 26.3", platform: .iOS, version: "26.3.1", build: "23A000",
            root: "/Library/Developer/CoreSimulator/Volumes/iOS_23A000/RuntimeRoot")])
        #expect(InstalledRuntime.parse(Data("not json".utf8)).isEmpty)
    }
}

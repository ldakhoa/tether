import Foundation
import Synchronization
import TetherCore

/// The shared-cache builds under way in this process, one per runtime: a second request for a
/// runtime joins the first instead of starting another. A build runs in a task of its own, so a
/// caller that stops waiting (a closed popover, a timed-out call) does not stop it.
final class SharedCacheBuilds: Sendable {
    static let shared = SharedCacheBuilds()

    private let running = Mutex<[String: Task<Void, any Error>]>([:])

    func isBuilding(_ runtimeID: String) -> Bool {
        running.withLock { $0[runtimeID] != nil }
    }

    /// Runs `build` for `runtimeID`, or waits for the build already running for it.
    /// `started` runs once the build is registered, only when this call started it; `joined`
    /// runs instead when this call waits for a build already running.
    func build(
        _ runtimeID: String, started: @Sendable () -> Void = {}, joined: @Sendable () -> Void = {},
        _ build: @escaping @Sendable () async throws -> Void
    ) async throws {
        let (task, isNew) = running.withLock { running in
            if let current = running[runtimeID] { return (current, false) }
            let task = Task<Void, any Error> {
                defer { _ = self.running.withLock { $0.removeValue(forKey: runtimeID) } }
                try await build()
            }
            running[runtimeID] = task
            return (task, true)
        }
        if isNew { started() } else { joined() }
        try await task.value
    }
}

/// An installed runtime as `simctl list -j runtimes` describes it.
struct InstalledRuntime: Hashable, Sendable {
    var identifier: String
    var name: String
    var platform: DevicePlatform
    var version: String
    var build: String
    var root: String?

    /// The runtimes in `simctl list -j runtimes` output that are available.
    static func parse(_ json: Data) -> [InstalledRuntime] {
        guard let root = try? JSONSerialization.jsonObject(with: json) as? [String: Any],
            let runtimes = root["runtimes"] as? [[String: Any]]
        else { return [] }
        return runtimes.compactMap { runtime in
            guard runtime["isAvailable"] as? Bool ?? true,
                let identifier = runtime["identifier"] as? String,
                let platform = SimulatorMapping.platform(
                    runtimeIdentifier: identifier, platformIdentifier: runtime["platform"] as? String, productFamily: nil)
            else { return nil }
            let version = runtime["version"] as? String ?? SimulatorMapping.osVersion(fromRuntimeIdentifier: identifier) ?? ""
            return InstalledRuntime(
                identifier: identifier,
                name: runtime["name"] as? String ?? identifier,
                platform: platform,
                version: version,
                build: runtime["buildversion"] as? String ?? "",
                root: runtime["runtimeRoot"] as? String
            )
        }
    }

    /// The image CoreSimulator uses for each runtime identifier: the first one listed, should
    /// several images share an identifier. Status, build and the wait after it all read this one.
    static func inUse(_ runtimes: [InstalledRuntime]) -> [InstalledRuntime] {
        var seen = Set<String>()
        return runtimes.filter { seen.insert($0.identifier).inserted }
    }

    var findingKey: SharedCacheFindings.Key {
        .init(runtimeRoot: root, runtimeIdentifier: identifier, runtimeBuild: build.isEmpty ? nil : build)
    }
}

extension SimulatorBackend {
    /// The installed runtime images and their shared caches. Starts `simctl` once; the caches are
    /// read from their folders.
    public func simulatorRuntimes() async throws -> [SimulatorRuntimeCache] {
        try await installedRuntimes().map { runtime in
            SimulatorRuntimeCache(
                runtimeID: runtime.identifier, name: runtime.name, platform: runtime.platform, version: runtime.version,
                build: runtime.build, status: SharedCacheFindings.shared.finding(for: runtime.findingKey).status,
                isBuilding: SharedCacheBuilds.shared.isBuilding(runtime.identifier))
        }
    }

    /// Builds the shared cache of `runtimeID` with `simctl runtime dyld_shared_cache update`, or
    /// joins the build already running for it, and returns the runtime's state after. `simctl`
    /// may hand the work to CoreSimulator and return before the files are written, so the build
    /// counts as done only once they are there.
    public func buildSharedCache(runtimeID: String) async throws -> SimulatorRuntimeCache {
        guard let runtime = try await installedRuntimes().first(where: { $0.identifier == runtimeID }) else {
            throw DeviceError.operationFailed("No installed simulator runtime is called \(runtimeID).")
        }
        let simctl = try await simctlOrThrow()
        // The device list carries whether a build is running, so it is read again when one starts
        // and when it ends, wherever it was asked for.
        defer { Task { await self.refreshSoon() } }
        try await SharedCacheBuilds.shared.build(runtimeID, started: { Task { await self.refreshSoon() } }) {
            try await simctl.check(
                ["runtime", "dyld_shared_cache", "update", runtimeID], timeout: Self.sharedCacheBuildTimeout,
                operation: "to build the shared cache of \(runtime.name)")
            SharedCacheFindings.shared.forget()
            let deadline = ContinuousClock.now + Self.sharedCacheAppearTimeout
            while SimulatorSharedCache.finding(
                runtimeRoot: runtime.root, runtimeIdentifier: runtime.identifier, runtimeBuild: runtime.build,
                locations: .standard
            ).status == .missing, ContinuousClock.now < deadline {
                try await Task.sleep(for: .seconds(5))
            }
            SharedCacheFindings.shared.forget()
        }
        await refreshSoon()
        let status = SharedCacheFindings.shared.finding(for: runtime.findingKey).status
        return SimulatorRuntimeCache(
            runtimeID: runtime.identifier, name: runtime.name, platform: runtime.platform, version: runtime.version,
            build: runtime.build, status: status)
    }

    /// How long `simctl` may take to build a cache: a few minutes usually, more on a busy Mac.
    /// With `sharedCacheAppearTimeout` it stays under the 30 minutes a remote call may wait
    /// (`RemoteTools`) and the `tether` command's own limit.
    static let sharedCacheBuildTimeout: Duration = .seconds(20 * 60)
    /// How long to wait for the files after `simctl` returns, should it only have asked for them.
    static let sharedCacheAppearTimeout: Duration = .seconds(5 * 60)

    private func installedRuntimes() async throws -> [InstalledRuntime] {
        let simctl = try await simctlOrThrow()
        let output = try await simctl.check(["list", "-j", "runtimes"], timeout: .seconds(60), operation: "to list the simulator runtimes")
        return InstalledRuntime.inUse(InstalledRuntime.parse(Data(output.standardOutput.utf8)))
    }
}

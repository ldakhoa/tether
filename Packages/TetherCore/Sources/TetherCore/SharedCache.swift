import Foundation

/// Whether a simulator runtime's system libraries come from a dyld shared cache on this Mac.
/// Without one, every process in a simulator loads its own copy of each library, so the
/// simulator uses several times the memory and starts more slowly.
public enum SharedCacheStatus: String, Hashable, Sendable, Codable, CaseIterable {
    /// The runtime has a cache, inside the runtime or built on this Mac.
    case present
    /// The runtime has no cache, and this Mac can build one.
    case missing
    /// The cache was built after the running simulator started, so the simulator uses it only
    /// after a restart. Said of a running simulator only.
    case restartNeeded = "restart_needed"
}

/// One installed simulator runtime image and whether it has a shared cache on this Mac. One
/// runtime identifier may have several images, each with its own build.
public struct SimulatorRuntimeCache: Hashable, Sendable, Codable, Identifiable {
    /// Such as `com.apple.CoreSimulator.SimRuntime.iOS-26-3`.
    public var runtimeID: String
    /// Such as "iOS 26.3".
    public var name: String
    public var platform: DevicePlatform
    /// Such as "26.3".
    public var version: String
    /// The runtime's build, such as "23D8133".
    public var build: String
    /// `.present` or `.missing`; nil when it cannot be told.
    public var status: SharedCacheStatus?
    /// A build of this runtime's cache is under way.
    public var isBuilding: Bool

    public var id: String { "\(runtimeID)/\(build)" }

    public init(
        runtimeID: String,
        name: String,
        platform: DevicePlatform,
        version: String,
        build: String,
        status: SharedCacheStatus?,
        isBuilding: Bool = false
    ) {
        self.runtimeID = runtimeID
        self.name = name
        self.platform = platform
        self.version = version
        self.build = build
        self.status = status
        self.isBuilding = isBuilding
    }
}

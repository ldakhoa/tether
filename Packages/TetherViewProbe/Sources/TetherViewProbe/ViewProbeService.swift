import Foundation

/// Reads the live view hierarchy of simulator apps that Tether launched with its view probe.
/// `ViewProbeClient` talks to real apps; `TetherViewProbeTesting.FakeViewProbeService` is scripted.
///
/// To inspect an app: launch it with `launchEnvironment(for:bundleIdentifier:library:merging:)`
/// added to its environment (through `simctl launch`, which passes variables prefixed
/// `SIMCTL_CHILD_` to the app), then find it with `app(_:on:)`. A 3D inspector reads
/// `hierarchy(of:)`, places nodes with `ViewProbeHierarchy.flattened()`, and textures each with
/// `layerImage(of:layerID:)`.
public protocol ViewProbeService: Sendable {
    /// The variables that load the probe into an app launched on `device`, merged into
    /// `environment` (a library it already inserts stays first). Creates the device's socket
    /// folder. Pass the result, unprefixed, as the launch environment.
    ///
    /// - Parameter library: The probe library, `TetherViewProbe.dylib` (see `ViewProbeLibrary`).
    func launchEnvironment(
        for device: ViewProbeDevice, bundleIdentifier: String, library: URL, merging environment: [String: String]
    ) throws -> [String: String]

    /// Running apps on `device` that carry the probe, including ones that do not answer (their
    /// state says so; operations on those throw).
    func apps(on device: ViewProbeDevice) async throws -> [ViewProbeApp]
    func hierarchy(of app: ViewProbeApp) async throws -> ViewProbeHierarchy
    /// The view's or layer's properties and, for a view, its Auto Layout state and constraints.
    func details(of app: ViewProbeApp, id: UInt64) async throws -> ViewProbeDetails
    /// The layer drawn alone, without its sublayers, at the screen's scale (capped in size).
    /// Pass a node's `layerID`; a view's id also works.
    func layerImage(of app: ViewProbeApp, layerID: UInt64) async throws -> ViewProbeImage
    /// With `sublayers`, the layer drawn with everything inside it (a group image), except what
    /// secure text inputs hold; without, the same as `layerImage(of:layerID:)`. The result's
    /// `includesSublayers` says whether the sublayers were drawn: a probe from before the flag
    /// ignores it and draws the layer alone.
    func layerImage(of app: ViewProbeApp, layerID: UInt64, sublayers: Bool) async throws -> ViewProbeImage
    /// The app's screen as it draws it: its windows back to front.
    func screenshot(of app: ViewProbeApp) async throws -> ViewProbeImage
}

extension ViewProbeService {
    /// A service that cannot draw groups: the layer alone, with `includesSublayers` false.
    public func layerImage(of app: ViewProbeApp, layerID: UInt64, sublayers: Bool) async throws -> ViewProbeImage {
        try await layerImage(of: app, layerID: layerID)
    }

    /// `launchEnvironment(for:bundleIdentifier:library:merging:)` with nothing to merge.
    public func launchEnvironment(for device: ViewProbeDevice, bundleIdentifier: String, library: URL) throws
        -> [String: String]
    {
        try launchEnvironment(for: device, bundleIdentifier: bundleIdentifier, library: library, merging: [:])
    }

    /// The most recently started app with this bundle id on `device`.
    public func app(_ bundleIdentifier: String, on device: ViewProbeDevice) async throws -> ViewProbeApp {
        let matches = try await apps(on: device).filter {
            $0.bundleIdentifier.caseInsensitiveCompare(bundleIdentifier) == .orderedSame
        }
        guard let app = matches.max(by: { ($0.startedAt ?? .distantPast) < ($1.startedAt ?? .distantPast) }) else {
            throw ViewProbeError.notLaunchedWithProbe(bundleIdentifier)
        }
        return app
    }

    /// Each node's own image (without sublayers), for stacking in 3D, by layer id. Nodes with no
    /// area, or whose image fails, are left out.
    public func layerImages(of app: ViewProbeApp, nodes: [ViewProbeNode], concurrency: Int = 4) async
        -> [UInt64: ViewProbeImage]
    {
        await withTaskGroup(of: (UInt64, ViewProbeImage?).self) { group in
            var result: [UInt64: ViewProbeImage] = [:]
            var iterator = nodes.filter { $0.frame.width >= 0.5 && $0.frame.height >= 0.5 }.makeIterator()
            func add(_ node: ViewProbeNode) {
                group.addTask { (node.layerID, try? await layerImage(of: app, layerID: node.layerID)) }
            }
            for _ in 0..<max(1, concurrency) { if let node = iterator.next() { add(node) } }
            for await (id, image) in group {
                if let image { result[id] = image }
                if let node = iterator.next() { add(node) }
            }
            return result
        }
    }
}

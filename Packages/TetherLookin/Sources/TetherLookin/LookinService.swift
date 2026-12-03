import Foundation

/// A getter to call on one object.
public struct LookinPropertyRequest: Hashable, Sendable {
    public var oid: UInt64
    public var property: LookinReadableProperty

    public init(oid: UInt64, property: LookinReadableProperty) {
        self.oid = oid
        self.property = property
    }
}

/// Reads and changes the live view hierarchy of apps that embed LookinServer. `LookinClient`
/// talks to real apps; `TetherLookinTesting.FakeLookinService` is scripted.
///
/// A 3D inspector reads `hierarchy(of:)`, places nodes with `LookinHierarchy.flattened()`, and
/// textures each with `image(of:layerOID:scope: .layerOnly)`.
public protocol LookinService: Sendable {
    /// Apps on `device` that expose LookinServer and answered, including ones whose protocol
    /// version is unsupported or that are in the background (operations on those throw).
    func apps(on device: LookinDevice) async throws -> [LookinApp]
    func hierarchy(of app: LookinApp) async throws -> LookinHierarchy
    /// The attribute groups Lookin shows for a layer (pass the layer's oid, not the view's).
    func attributes(of app: LookinApp, layerOID: UInt64) async throws -> [LookinAttributeGroup]
    func image(of app: LookinApp, layerOID: UInt64, scope: LookinImageScope) async throws -> LookinImage
    /// The whole screen as the app draws it: the key window with everything in it, at full scale.
    func screenshot(of app: LookinApp) async throws -> LookinImage
    /// Calls each getter; nil where the object does not respond or returned nil.
    func read(_ requests: [LookinPropertyRequest], in app: LookinApp) async throws -> [String?]
    func modify(_ modification: LookinModification, in app: LookinApp) async throws -> LookinModificationResult
}

extension LookinService {
    /// The app with this bundle id on `device`.
    public func app(_ bundleIdentifier: String, on device: LookinDevice) async throws -> LookinApp {
        let apps = try await apps(on: device)
        guard let app = apps.first(where: { $0.bundleIdentifier?.caseInsensitiveCompare(bundleIdentifier) == .orderedSame })
        else { throw LookinError.appNotFound(bundleIdentifier) }
        return app
    }

    /// Each node's own image (without sublayers), for stacking in 3D. Nodes LookinServer does not
    /// render, or whose image fails, are left out.
    public func layerImages(of app: LookinApp, nodes: [LookinViewNode], concurrency: Int = 8) async
        -> [UInt64: LookinImage]
    {
        await withTaskGroup(of: (UInt64, LookinImage?).self) { group in
            var result: [UInt64: LookinImage] = [:]
            var iterator = nodes.filter(\.canCaptureImage).makeIterator()
            func add(_ node: LookinViewNode) {
                group.addTask { (node.layerOID, try? await image(of: app, layerOID: node.layerOID, scope: .layerOnly)) }
            }
            for _ in 0..<max(1, concurrency) { if let node = iterator.next() { add(node) } }
            for await (oid, image) in group {
                if let image { result[oid] = image }
                if let node = iterator.next() { add(node) }
            }
            return result
        }
    }
}

import CoreGraphics
import Foundation
import Synchronization
public import TetherLookin

/// A scripted `LookinService` for tests: apps, hierarchies, attributes, images and property
/// values are set up front; modifications are recorded and applied to the stored attributes.
public final class FakeLookinService: LookinService {
    public struct Call: Equatable, Sendable {
        public var name: String
        public var oid: UInt64?

        public init(_ name: String, oid: UInt64? = nil) {
            self.name = name
            self.oid = oid
        }
    }

    private struct State {
        var apps: [String: [LookinApp]] = [:]
        var hierarchies: [String: [LookinViewNode]] = [:]
        var attributes: [UInt64: [LookinAttributeGroup]] = [:]
        var images: [UInt64: LookinImage] = [:]
        var screenshot: LookinImage?
        var properties: [LookinPropertyRequest: String] = [:]
        var failure: LookinError?
        var modifications: [LookinModification] = []
        var calls: [Call] = []
    }

    private let state = Mutex(State())

    public init() {}

    /// A 1×1 PNG.
    public static let samplePNG = Data(
        base64Encoded:
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYPj/HwADAgH/eL9GtQAAAABJRU5ErkJggg==")!

    // MARK: Setup

    public func add(_ app: LookinApp, windows: [LookinViewNode] = []) {
        state.withLock {
            $0.apps[app.device.id, default: []].append(app)
            $0.hierarchies[app.id] = windows
        }
    }

    public func setWindows(_ windows: [LookinViewNode], for app: LookinApp) {
        state.withLock { $0.hierarchies[app.id] = windows }
    }

    public func setAttributes(_ groups: [LookinAttributeGroup], layerOID: UInt64) {
        state.withLock { $0.attributes[layerOID] = groups }
    }

    public func setImage(_ image: LookinImage, layerOID: UInt64) {
        state.withLock { $0.images[layerOID] = image }
    }

    public func setScreenshot(_ image: LookinImage) {
        state.withLock { $0.screenshot = image }
    }

    public func setProperty(_ property: LookinReadableProperty, of oid: UInt64, to value: String?) {
        state.withLock { $0.properties[LookinPropertyRequest(oid: oid, property: property)] = value }
    }

    /// Every following call throws `error` (nil: calls succeed again).
    public func fail(with error: LookinError?) {
        state.withLock { $0.failure = error }
    }

    public var modifications: [LookinModification] { state.withLock { $0.modifications } }
    public var calls: [Call] { state.withLock { $0.calls } }

    // MARK: LookinService

    private func record(_ call: Call) throws {
        let failure = state.withLock { state -> LookinError? in
            state.calls.append(call)
            return state.failure
        }
        if let failure { throw failure }
    }

    public func apps(on device: LookinDevice) async throws -> [LookinApp] {
        try record(Call("apps"))
        return state.withLock { $0.apps[device.id] ?? [] }
    }

    public func hierarchy(of app: LookinApp) async throws -> LookinHierarchy {
        try record(Call("hierarchy"))
        try check(app)
        return LookinHierarchy(app: app, windows: state.withLock { $0.hierarchies[app.id] ?? [] })
    }

    public func attributes(of app: LookinApp, layerOID: UInt64) async throws -> [LookinAttributeGroup] {
        try record(Call("attributes", oid: layerOID))
        try check(app)
        guard let groups = state.withLock({ $0.attributes[layerOID] }) else { throw LookinError.objectNotFound(layerOID) }
        return groups
    }

    public func image(of app: LookinApp, layerOID: UInt64, scope: LookinImageScope) async throws -> LookinImage {
        try record(Call(scope == .layerOnly ? "image.layer" : "image.group", oid: layerOID))
        try check(app)
        return state.withLock { $0.images[layerOID] }
            ?? LookinImage(png: Self.samplePNG, pixelWidth: 1, pixelHeight: 1)
    }

    public func screenshot(of app: LookinApp) async throws -> LookinImage {
        try record(Call("screenshot"))
        try check(app)
        return state.withLock { $0.screenshot } ?? LookinImage(png: Self.samplePNG, pixelWidth: 1, pixelHeight: 1)
    }

    public func read(_ requests: [LookinPropertyRequest], in app: LookinApp) async throws -> [String?] {
        try record(Call("read"))
        try check(app)
        return state.withLock { state in requests.map { state.properties[$0] } }
    }

    public func modify(_ modification: LookinModification, in app: LookinApp) async throws -> LookinModificationResult {
        try record(Call("modify", oid: modification.targetOID))
        try check(app)
        return state.withLock { state in
            state.modifications.append(modification)
            // Apply to the stored attribute with the same setter's value type, when there is one.
            var groups = state.attributes[modification.targetOID] ?? []
            for g in groups.indices {
                for s in groups[g].sections.indices {
                    for a in groups[g].sections[s].attributes.indices
                    where groups[g].sections[s].attributes[a].type == modification.type {
                        let identifier = groups[g].sections[s].attributes[a].identifier
                        if Self.setters[identifier] == modification.setter {
                            groups[g].sections[s].attributes[a].value = modification.value
                        }
                    }
                }
            }
            state.attributes[modification.targetOID] = groups
            return LookinModificationResult(attributes: groups)
        }
    }

    private func check(_ app: LookinApp) throws {
        if app.isInBackground { throw LookinError.appInBackground(app.name ?? "The app") }
        if !LookinProtocol.supportedVersions.contains(app.protocolVersion) {
            throw LookinError.versionMismatch(server: app.protocolVersion, supported: LookinProtocol.supportedVersions)
        }
    }

    /// The setters the fake applies to stored attributes.
    static let setters: [String: String] = [
        "vl_v_h": "setHidden:", "vl_v_o": "setOpacity:", "lb_t_t": "setText:", "vl_b_b": "setLks_backgroundColor:",
        "l_f_f": "setFrame:", "vl_c_r": "setCornerRadius:",
    ]
}

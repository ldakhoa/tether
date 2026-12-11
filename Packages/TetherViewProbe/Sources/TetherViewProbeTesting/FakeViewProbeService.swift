import CoreGraphics
import Foundation
import Synchronization
public import TetherViewProbe

/// A scripted `ViewProbeService` for tests: apps, hierarchies, details and images are set up
/// front; calls, and the launch environments asked for, are recorded.
///
/// Layer images asked for with their sublayers are recorded as "layerImage.sublayers". By default
/// the fake draws them like a current probe; `setDrawsSublayers(false)` makes it answer like a
/// probe from before the flag, with the layer alone.
public final class FakeViewProbeService: ViewProbeService {
    public struct Call: Equatable, Sendable {
        public var name: String
        public var id: UInt64?

        public init(_ name: String, id: UInt64? = nil) {
            self.name = name
            self.id = id
        }
    }

    /// A launch environment that was asked for.
    public struct Launch: Equatable, Sendable {
        public var device: ViewProbeDevice
        public var bundleIdentifier: String
        public var library: URL
    }

    private struct State {
        var apps: [String: [ViewProbeApp]] = [:]
        var windows: [String: [ViewProbeNode]] = [:]
        var details: [UInt64: ViewProbeDetails] = [:]
        var images: [UInt64: ViewProbeImage] = [:]
        var groupImages: [UInt64: ViewProbeImage] = [:]
        var drawsSublayers = true
        var screenshot: ViewProbeImage?
        var failure: ViewProbeError?
        var calls: [Call] = []
        var launches: [Launch] = []
    }

    private let state = Mutex(State())
    /// The folder the fake's launch environments name; nothing is created there.
    public let socketFolder: ViewProbeSocketFolder

    public init(socketFolder: ViewProbeSocketFolder = ViewProbeSocketFolder(root: URL(filePath: "/tmp/tether-viewprobe-fake"))) {
        self.socketFolder = socketFolder
    }

    /// A 1×1 PNG.
    public static let samplePNG = Data(
        base64Encoded:
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYPj/HwADAgH/eL9GtQAAAABJRU5ErkJggg==")!

    /// An app as `apps(on:)` would list it.
    public static func app(
        _ bundleIdentifier: String = "dev.tether.fixture", on device: ViewProbeDevice, processID: Int32 = 4242,
        name: String? = "Fixture", state: ViewProbeApp.State = .active
    ) -> ViewProbeApp {
        ViewProbeApp(
            device: device, processID: processID, bundleIdentifier: bundleIdentifier, name: name,
            socketPath: "/tmp/tether-viewprobe-fake/\(processID).sock", screenSize: CGSize(width: 402, height: 874),
            screenScale: 3, state: state, startedAt: Date(timeIntervalSince1970: TimeInterval(processID)))
    }

    // MARK: Setup

    public func add(_ app: ViewProbeApp, windows: [ViewProbeNode] = []) {
        state.withLock {
            $0.apps[app.device.id, default: []].append(app)
            $0.windows[app.id] = windows
        }
    }

    public func remove(_ app: ViewProbeApp) {
        state.withLock { $0.apps[app.device.id]?.removeAll { $0.id == app.id } }
    }

    public func setWindows(_ windows: [ViewProbeNode], for app: ViewProbeApp) {
        state.withLock { $0.windows[app.id] = windows }
    }

    public func setDetails(_ details: ViewProbeDetails) {
        state.withLock { $0.details[details.id] = details }
    }

    public func setImage(_ image: ViewProbeImage, layerID: UInt64) {
        state.withLock { $0.images[layerID] = image }
    }

    /// What a layer image with its sublayers returns for `layerID` (else the layer's own image,
    /// else a 1×1 PNG).
    public func setGroupImage(_ image: ViewProbeImage, layerID: UInt64) {
        state.withLock { $0.groupImages[layerID] = image }
    }

    /// False: answer layer images asked for with their sublayers like a probe from before the
    /// flag, with the layer's own image and `includesSublayers` false.
    public func setDrawsSublayers(_ draws: Bool) {
        state.withLock { $0.drawsSublayers = draws }
    }

    public func setScreenshot(_ image: ViewProbeImage) {
        state.withLock { $0.screenshot = image }
    }

    /// Every following call throws `error` (nil: calls succeed again).
    public func fail(with error: ViewProbeError?) {
        state.withLock { $0.failure = error }
    }

    public var calls: [Call] { state.withLock { $0.calls } }
    public var launches: [Launch] { state.withLock { $0.launches } }

    // MARK: ViewProbeService

    private func record(_ call: Call) throws {
        let failure = state.withLock { state -> ViewProbeError? in
            state.calls.append(call)
            return state.failure
        }
        if let failure { throw failure }
    }

    public func launchEnvironment(
        for device: ViewProbeDevice, bundleIdentifier: String, library: URL, merging environment: [String: String]
    ) throws -> [String: String] {
        try record(Call("launchEnvironment"))
        try socketFolder.checkLength(for: device)
        state.withLock { $0.launches.append(Launch(device: device, bundleIdentifier: bundleIdentifier, library: library)) }
        return ViewProbeEnvironment.merged(
            environment, library: library, socketDirectory: socketFolder.directory(for: device), bundleIdentifier: bundleIdentifier)
    }

    public func apps(on device: ViewProbeDevice) async throws -> [ViewProbeApp] {
        try record(Call("apps"))
        return state.withLock { $0.apps[device.id] ?? [] }
    }

    public func hierarchy(of app: ViewProbeApp) async throws -> ViewProbeHierarchy {
        try record(Call("hierarchy"))
        try check(app)
        return ViewProbeHierarchy(app: app, windows: state.withLock { $0.windows[app.id] ?? [] })
    }

    public func details(of app: ViewProbeApp, id: UInt64) async throws -> ViewProbeDetails {
        try record(Call("details", id: id))
        try check(app)
        guard let details = state.withLock({ $0.details[id] }) else { throw ViewProbeError.objectNotFound(id) }
        return details
    }

    public func layerImage(of app: ViewProbeApp, layerID: UInt64) async throws -> ViewProbeImage {
        try record(Call("layerImage", id: layerID))
        try check(app)
        return state.withLock { $0.images[layerID] } ?? ViewProbeImage(png: Self.samplePNG, pixelWidth: 1, pixelHeight: 1)
    }

    public func layerImage(of app: ViewProbeApp, layerID: UInt64, sublayers: Bool) async throws -> ViewProbeImage {
        guard sublayers else { return try await layerImage(of: app, layerID: layerID) }
        try record(Call("layerImage.sublayers", id: layerID))
        try check(app)
        return state.withLock { state in
            let drawn = state.drawsSublayers ? state.groupImages[layerID] ?? state.images[layerID] : state.images[layerID]
            var image = drawn ?? ViewProbeImage(png: Self.samplePNG, pixelWidth: 1, pixelHeight: 1)
            image.includesSublayers = state.drawsSublayers
            return image
        }
    }

    public func screenshot(of app: ViewProbeApp) async throws -> ViewProbeImage {
        try record(Call("screenshot"))
        try check(app)
        return state.withLock { $0.screenshot } ?? ViewProbeImage(png: Self.samplePNG, pixelWidth: 1, pixelHeight: 1)
    }

    /// Fails like the real client for apps that would not answer.
    private func check(_ app: ViewProbeApp) throws {
        let listed = state.withLock { $0.apps[app.device.id]?.contains { $0.id == app.id } ?? false }
        if !listed { throw ViewProbeError.appNotRunning(app.displayName) }
        if app.state == .notResponding { throw ViewProbeError.appNotResponding(app.displayName) }
        if !ViewProbeProtocol.supportedVersions.overlaps(app.probeProtocols) {
            throw ViewProbeError.versionMismatch(probe: app.probeProtocols, supported: ViewProbeProtocol.supportedVersions)
        }
    }
}

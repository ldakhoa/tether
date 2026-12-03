import CoreGraphics
import Foundation
import TetherCore

/// Where a running driver listens and the token it accepts. The CLI keeps one in a file
/// readable only by the user, so `driver tap` can reach the driver `driver start` launched.
public struct DriverEndpoint: Codable, Hashable, Sendable {
    public var host: String
    public var port: UInt16
    public var token: String
    /// The xcodebuild process that hosts the runner.
    public var processID: Int32?

    public init(host: String, port: UInt16, token: String, processID: Int32? = nil) {
        self.host = host
        self.port = port
        self.token = token
        self.processID = processID
    }
}

extension DriverClient {
    public convenience init(endpoint: DriverEndpoint) {
        self.init(host: endpoint.host, port: endpoint.port, token: endpoint.token)
    }

    /// Screen size in points, scale, orientation and OS version, as the runner sees them.
    public func describe() async throws -> String {
        let info = try await info()
        return "\(Int(info.screenSize.width))×\(Int(info.screenSize.height)) pt @\(info.scale)x, \(info.orientation), iOS \(info.systemVersion)\(info.isSimulator ? " (simulator)" : "")"
    }

    public func tap(_ point: CGPoint, count: Int = 1) async throws {
        try await perform(.tap, DriverWire.Tap(point: DriverInput.wire(point), count: count))
    }

    public func longPress(_ point: CGPoint, seconds: Double) async throws {
        try await perform(.press, DriverWire.Press(point: DriverInput.wire(point), seconds: seconds))
    }

    /// A straight drag at `velocity` points per second.
    public func swipe(from start: CGPoint, to end: CGPoint, velocity: Double = 1500, pressSeconds: Double = 0) async throws {
        try await perform(
            .drag,
            DriverWire.Drag(points: [DriverInput.wire(start), DriverInput.wire(end)], pressSeconds: pressSeconds, velocity: velocity, holdSeconds: 0)
        )
    }

    public func pinch(at point: CGPoint, scale: Double, velocity: Double? = nil) async throws {
        try await perform(.pinch, DriverWire.Pinch(point: DriverInput.wire(point), scale: scale, velocity: velocity ?? (scale >= 1 ? 2 : -2)))
    }

    public func typeText(_ text: String) async throws {
        try await perform(.typeText, DriverWire.TypeText(text: text, bundleID: nil))
    }

    /// `name` is a `HIDKey` name ("return", "escape", "a"…).
    public func key(_ name: String, modifiers: KeyModifiers = []) async throws {
        guard let key = HIDKey(name: name), let wire = DriverInput.keyName(key) else {
            throw DeviceError.unsupported("the key \(name)")
        }
        try await perform(.key, DriverWire.Key(key: wire, modifiers: DriverInput.modifierNames(modifiers), bundleID: nil))
    }

    /// "home", "volumeUp", "volumeDown", "action" or "camera".
    public func pressButton(_ name: String) async throws {
        try await perform(.button, DriverWire.Button(button: name))
    }

    public func foregroundBundleID(candidates: [String] = []) async throws -> String? {
        let result: DriverWire.ForegroundResult = try await call(.foreground, DriverWire.Foreground(candidates: candidates))
        return result.bundleID
    }

    /// The accessibility tree of the foreground app (or `bundleID`) and which app it is.
    public func tree(bundleID: String? = nil, candidates: [String] = []) async throws -> (bundleID: String, root: UIElement) {
        let result: DriverWire.TreeResult = try await call(.tree, DriverWire.Tree(bundleID: bundleID, candidates: candidates))
        return (result.bundleID, DriverInput.element(from: result.root))
    }

    public func screenshotData(jpegQuality: Double? = nil, scale: Double = 1) async throws -> Data {
        try await screenshot(DriverWire.Screenshot(format: jpegQuality == nil ? "png" : "jpeg", quality: jpegQuality ?? 1, scale: scale))
    }

    /// Ends the runner's test, which ends xcodebuild.
    public func shutdown() async throws {
        _ = try await send(.shutdown, body: Data("{}".utf8), timeout: .seconds(5))
    }
}

extension DriverManager {
    /// The endpoint of the running driver, for handing to another process.
    public func endpoint() -> DriverEndpoint? {
        guard let client = runningClient else { return nil }
        return DriverEndpoint(host: client.host, port: client.port, token: client.token, processID: hostProcessID)
    }
}

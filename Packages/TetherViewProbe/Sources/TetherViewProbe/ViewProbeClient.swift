import CoreGraphics
import Foundation

/// Talks to the view probe in apps Tether launched on a simulator. One client keeps one
/// connection per app and shares it between callers.
public final class ViewProbeClient: ViewProbeService {
    public struct Configuration: Sendable {
        /// Where probes put their sockets; must match the folder passed at launch.
        public var socketFolder: ViewProbeSocketFolder
        public var connectTimeout: Duration
        public var requestTimeout: Duration
        /// Rendering images takes longer.
        public var imageTimeout: Duration
        /// How long `apps(on:)` waits for each app to say hello. A probe answers a hello within a
        /// quarter of a second even when the app's main thread is busy.
        public var discoveryTimeout: Duration
        /// The largest message accepted from a probe.
        public var maximumFrameLength: Int
        /// The longer side of a layer image, in pixels.
        public var layerImageMaxPixels: Int
        /// The longer side of a screenshot, in pixels.
        public var screenshotMaxPixels: Int
        /// Nodes read per hierarchy, at most.
        public var hierarchyMaxNodes: Int

        public init(
            socketFolder: ViewProbeSocketFolder = ViewProbeSocketFolder(), connectTimeout: Duration = .seconds(2),
            requestTimeout: Duration = .seconds(10), imageTimeout: Duration = .seconds(20),
            discoveryTimeout: Duration = .seconds(2), maximumFrameLength: Int = 64 << 20, layerImageMaxPixels: Int = 2048,
            screenshotMaxPixels: Int = 4096, hierarchyMaxNodes: Int = 10000
        ) {
            self.socketFolder = socketFolder
            self.connectTimeout = connectTimeout
            self.requestTimeout = requestTimeout
            self.imageTimeout = imageTimeout
            self.discoveryTimeout = discoveryTimeout
            self.maximumFrameLength = maximumFrameLength
            self.layerImageMaxPixels = layerImageMaxPixels
            self.screenshotMaxPixels = screenshotMaxPixels
            self.hierarchyMaxNodes = hierarchyMaxNodes
        }
    }

    public let configuration: Configuration
    private let discovery: ProbeDiscovery
    private let pool = ConnectionPool()

    public init(configuration: Configuration = Configuration()) {
        self.configuration = configuration
        discovery = ProbeDiscovery(folder: configuration.socketFolder)
    }

    init(configuration: Configuration, isProcessAlive: @escaping @Sendable (Int32) -> Bool) {
        self.configuration = configuration
        discovery = ProbeDiscovery(folder: configuration.socketFolder, isProcessAlive: isProcessAlive)
    }

    /// Closes every connection.
    public func disconnectAll() async {
        await pool.closeAll()
    }

    // MARK: Launching

    public func launchEnvironment(
        for device: ViewProbeDevice, bundleIdentifier: String, library: URL, merging environment: [String: String]
    ) throws -> [String: String] {
        guard FileManager.default.fileExists(atPath: library.path) else { throw ViewProbeError.libraryMissing(library.path) }
        let directory = try configuration.socketFolder.prepare(for: device)
        return ViewProbeEnvironment.merged(
            environment, library: library, socketDirectory: directory, bundleIdentifier: bundleIdentifier)
    }

    // MARK: Discovery

    public func apps(on device: ViewProbeDevice) async throws -> [ViewProbeApp] {
        var apps: [ViewProbeApp] = []
        for entry in discovery.entries(on: device) {
            var app = entry.info.map { info in
                ViewProbeApp(
                    device: device, processID: entry.processID, bundleIdentifier: info.bundleIdentifier, name: info.name,
                    version: info.version, socketPath: entry.socketPath,
                    probeProtocols: info.protocol?.range ?? ViewProbeProtocol.supportedVersions, osVersion: info.osVersion,
                    deviceModel: info.deviceModel, state: .notResponding,
                    startedAt: info.startedAt.map(Date.init(timeIntervalSince1970:)))
            }
            do {
                let (connection, hello) = try await connection(
                    path: entry.socketPath, appName: app?.displayName ?? "The app", timeout: configuration.discoveryTimeout)
                await pool.store(connection)
                var answered = app ?? ViewProbeApp(
                    device: device, processID: hello.processID, bundleIdentifier: hello.bundleIdentifier,
                    socketPath: entry.socketPath)
                Self.apply(hello, to: &answered)
                app = answered
            } catch let error as ViewProbeError {
                if case .versionMismatch(let probe, _) = error { app?.probeProtocols = probe }
                // Otherwise it is alive but did not answer: listed as not responding.
            }
            if let app { apps.append(app) }
        }
        return apps
    }

    static func apply(_ hello: WireHello, to app: inout ViewProbeApp) {
        app.bundleIdentifier = hello.bundleIdentifier
        app.name = hello.name ?? app.name
        app.version = hello.version ?? app.version
        app.osVersion = hello.osVersion ?? app.osVersion
        app.deviceModel = hello.deviceModel ?? app.deviceModel
        if let supported = hello.supported { app.probeProtocols = supported.range }
        if let screen = hello.screen, let width = screen.width, let height = screen.height {
            app.screenSize = CGSize(width: width, height: height)
            app.screenScale = screen.scale
        }
        app.state = Wire.state(hello.state)
    }

    // MARK: Reading

    public func hierarchy(of app: ViewProbeApp) async throws -> ViewProbeHierarchy {
        let response = try await exchange(
            "hierarchy", ["maxNodes": .int(Int64(configuration.hierarchyMaxNodes))], with: app, timeout: configuration.requestTimeout,
            operation: "reading the hierarchy")
        let wire = try response.result(WireHierarchy.self)
        var current = app
        current.state = wire.state.map { Wire.state($0) } ?? app.state
        if let screen = wire.screen, let width = screen.width, let height = screen.height {
            current.screenSize = CGSize(width: width, height: height)
            current.screenScale = screen.scale
        }
        return ViewProbeHierarchy(
            app: current, windows: wire.windows.map(\.model), nodeCount: wire.nodeCount, isTruncated: wire.truncated ?? false)
    }

    public func details(of app: ViewProbeApp, id: UInt64) async throws -> ViewProbeDetails {
        let response = try await exchange(
            "details", ["id": .int(Int64(bitPattern: id))], with: app, timeout: configuration.requestTimeout,
            operation: "reading the details of \(id)")
        return try response.result(WireDetails.self).model
    }

    public func layerImage(of app: ViewProbeApp, layerID: UInt64) async throws -> ViewProbeImage {
        try await layerImage(of: app, layerID: layerID, sublayers: false)
    }

    public func layerImage(of app: ViewProbeApp, layerID: UInt64, sublayers: Bool) async throws -> ViewProbeImage {
        var params: [String: ProbeJSON] = [
            "id": .int(Int64(bitPattern: layerID)), "maxPixels": .int(Int64(configuration.layerImageMaxPixels)),
        ]
        // Sent only when wanted, so a plain layer image is the same request as before the flag.
        if sublayers { params["sublayers"] = .bool(true) }
        let response = try await exchange(
            "layerImage", params, with: app, timeout: configuration.imageTimeout,
            operation: sublayers ? "drawing layer \(layerID) with its sublayers" : "drawing layer \(layerID)")
        return try image(from: response)
    }

    public func screenshot(of app: ViewProbeApp) async throws -> ViewProbeImage {
        let response = try await exchange(
            "screenshot", ["maxPixels": .int(Int64(configuration.screenshotMaxPixels))], with: app,
            timeout: configuration.imageTimeout, operation: "taking a screenshot")
        return try image(from: response)
    }

    /// Sends any request and returns the probe's raw JSON and attachment, for diagnostics (the
    /// live check uses it to search everything the probe sends).
    public func rawRequest(_ method: String, parameters: [String: Int64] = [:], in app: ViewProbeApp) async throws
        -> (json: Data, attachment: Data)
    {
        let response = try await exchange(
            method, parameters.mapValues { .int($0) }, with: app, timeout: configuration.imageTimeout, operation: method)
        return (response.json, response.attachment)
    }

    private func image(from response: ProbeResponse) throws -> ViewProbeImage {
        let wire = try response.result(WireImage.self)
        guard !response.attachment.isEmpty else { throw ViewProbeError.malformedResponse("an image without PNG data") }
        return ViewProbeImage(
            png: response.attachment, pixelWidth: wire.width, pixelHeight: wire.height, scale: wire.scale ?? 1,
            includesSublayers: wire.sublayers ?? false)
    }

    // MARK: Connections

    /// Sends one request on the app's shared connection, opening it first when needed.
    private func exchange(
        _ method: String, _ params: [String: ProbeJSON], with app: ViewProbeApp, timeout: Duration, operation: String
    ) async throws -> ProbeResponse {
        let connection: ProbeConnection
        if let open = await pool.connection(for: app.socketPath) {
            connection = open
        } else {
            do {
                connection = try await self.connection(path: app.socketPath, appName: app.displayName, timeout: configuration.connectTimeout).0
            } catch let error as ViewProbeError {
                throw await refine(error, for: app)
            }
            await pool.store(connection)
        }
        let response: ProbeResponse
        do {
            response = try await connection.request(method, params: params, timeout: timeout, operation: operation)
        } catch let error as ViewProbeError {
            // A connection that timed out or broke is not reused: the next call starts afresh.
            await pool.remove(connection)
            connection.close()
            throw await refine(error, for: app)
        }
        if let error = response.error {
            var requestedID: UInt64?
            if case .int(let value)? = params["id"] { requestedID = UInt64(bitPattern: value) }
            throw Self.map(error, operation: operation, appName: app.displayName, id: requestedID)
        }
        return response
    }

    /// Opens a connection to `path` and says hello. Throws `ViewProbeError`.
    private func connection(path: String, appName: String, timeout: Duration) async throws -> (ProbeConnection, WireHello) {
        let connection: ProbeConnection
        do {
            connection = try await ProbeConnection.open(path: path, timeout: timeout, maximumFrameLength: configuration.maximumFrameLength)
        } catch let failure as ProbeConnectFailure {
            switch failure {
            case .missing: throw ViewProbeError.appNotRunning(appName)
            case .refused, .timedOut: throw ViewProbeError.appNotResponding(appName)
            case .pathTooLong: throw ViewProbeError.socketPathTooLong(path)
            case .system(let code): throw ViewProbeError.probe(code: "connect", message: String(cString: strerror(code)))
            }
        }
        do {
            let supported = ViewProbeProtocol.supportedVersions
            let response = try await connection.request(
                "hello",
                params: [
                    "protocol": .object(["min": .int(Int64(supported.lowerBound)), "max": .int(Int64(supported.upperBound))]),
                    "client": .string("tether"),
                ], timeout: timeout, operation: "hello")
            if let error = response.error { throw Self.map(error, operation: "hello", appName: appName) }
            let hello = try response.result(WireHello.self)
            guard let version = hello.protocol, supported.contains(version) else {
                throw ViewProbeError.versionMismatch(probe: hello.supported?.range ?? (hello.protocol ?? 0)...(hello.protocol ?? 0), supported: supported)
            }
            return (connection, hello)
        } catch {
            connection.close()
            if case ViewProbeError.timedOut = error { throw ViewProbeError.appNotResponding(appName) }
            throw error
        }
    }

    /// A transport error, made specific: a timeout from an app that has quit says so.
    private func refine(_ error: ViewProbeError, for app: ViewProbeApp) async -> ViewProbeError {
        switch error {
        case .timedOut, .disconnected, .appNotResponding:
            if !discovery.isProcessAlive(app.processID) { return .appNotRunning(app.displayName) }
            return error
        default:
            return error
        }
    }

    /// The error a probe's error code stands for.
    static func map(_ error: ProbeWireError, operation: String, appName: String, id: UInt64? = nil) -> ViewProbeError {
        switch error.code {
        case "versionMismatch":
            return .versionMismatch(probe: error.supported?.range ?? 0...0, supported: ViewProbeProtocol.supportedVersions)
        case "objectNotFound":
            return .objectNotFound(id ?? 0)
        case "nothingToDraw": return .nothingToDraw(error.message)
        case "mainThreadBusy": return .mainThreadBusy(appName)
        default: return .probe(code: error.code, message: error.message)
        }
    }
}

/// Open connections by socket path.
private actor ConnectionPool {
    private var connections: [String: ProbeConnection] = [:]

    func connection(for path: String) -> ProbeConnection? {
        guard let connection = connections[path] else { return nil }
        if connection.isClosed {
            connections[path] = nil
            return nil
        }
        return connection
    }

    func store(_ connection: ProbeConnection) {
        if let previous = connections[connection.path], previous !== connection { previous.close() }
        connections[connection.path] = connection
    }

    func remove(_ connection: ProbeConnection) {
        if connections[connection.path] === connection { connections[connection.path] = nil }
    }

    func closeAll() {
        for connection in connections.values { connection.close() }
        connections.removeAll()
    }
}

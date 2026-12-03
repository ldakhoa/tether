import CoreGraphics
import Foundation

/// Talks to LookinServer in running apps. One client keeps one connection per app and shares it
/// between callers; LookinServer accepts a single client, so share one `LookinClient` across
/// the app (agent tools and any inspector UI) rather than making several.
public final class LookinClient: LookinService {
    public struct Configuration: Sendable {
        public var connectTimeout: Duration
        public var requestTimeout: Duration
        /// Rendering images and screenshots takes longer.
        public var imageTimeout: Duration
        /// How many property reads may be in flight at once.
        public var readConcurrency: Int

        public init(
            connectTimeout: Duration = .seconds(2), requestTimeout: Duration = .seconds(10),
            imageTimeout: Duration = .seconds(20), readConcurrency: Int = 16
        ) {
            self.connectTimeout = connectTimeout
            self.requestTimeout = requestTimeout
            self.imageTimeout = imageTimeout
            self.readConcurrency = readConcurrency
        }
    }

    private let configuration: Configuration
    private let scanner: any LookinListenerScanner
    private let forwarder: (any LookinPortForwarder)?
    private let host: String
    private let pool: ConnectionPool

    /// - Parameters:
    ///   - scanner: Finds simulator apps listening on Lookin ports.
    ///   - forwarder: Reaches apps on physical devices. Nil: physical devices are unsupported.
    ///   - host: Where forwarded and simulator ports are, 127.0.0.1 unless testing.
    public init(
        configuration: Configuration = Configuration(),
        scanner: any LookinListenerScanner = ProcessListenerScanner(),
        forwarder: (any LookinPortForwarder)? = nil,
        host: String = "127.0.0.1"
    ) {
        self.configuration = configuration
        self.scanner = scanner
        self.forwarder = forwarder
        self.host = host
        pool = ConnectionPool(host: host, timeout: configuration.connectTimeout)
    }

    /// Closes every connection, freeing the apps for the Lookin app or another client.
    public func disconnectAll() async {
        await pool.closeAll()
    }

    // MARK: Discovery

    public func apps(on device: LookinDevice) async throws -> [LookinApp] {
        var candidates: [(port: UInt16, listener: LookinListener?)] = []
        switch device.kind {
        case .simulator:
            candidates = scanner.listeners(on: LookinProtocol.simulatorPorts)
                .filter { $0.simulatorUDID?.caseInsensitiveCompare(device.id) == .orderedSame }
                .map { ($0.port, $0) }
        case .physical:
            guard let forwarder else {
                throw LookinError.unsupportedDevice(
                    "Tether cannot reach LookinServer on physical devices yet: it needs a USB port forward to ports \(LookinProtocol.devicePorts.lowerBound)–\(LookinProtocol.devicePorts.upperBound). Use a simulator.")
            }
            let forwarded = try await forwarder.forward(deviceID: device.id, devicePorts: LookinProtocol.devicePorts)
            candidates = forwarded.sorted { $0.key < $1.key }.map { ($0.value, nil) }
        }
        var apps: [LookinApp] = []
        for candidate in candidates {
            var app = LookinApp(
                device: device, port: candidate.port, processID: candidate.listener?.processID,
                bundleIdentifier: candidate.listener?.bundleIdentifier, name: candidate.listener?.bundleName)
            do {
                let ping = try await exchange(.ping, nil, with: app, operation: "a ping", checks: [])
                app.protocolVersion = ping.protocolVersion
                app.isInBackground = ping.appIsInBackground
                if LookinProtocol.supportedVersions.contains(ping.protocolVersion), !ping.appIsInBackground {
                    let info = try await exchange(
                        .app, ["needImages": false, "local": [Int]()], with: app, operation: "the app info")
                    _ = Decode.apply(appInfo: info.data, to: &app)
                }
                apps.append(app)
            } catch is CancellationError {
                throw CancellationError()
            } catch {
                // Quit, busy or someone else's client: not available to us now.
                continue
            }
        }
        return apps
    }

    // MARK: Reading

    public func hierarchy(of app: LookinApp) async throws -> LookinHierarchy {
        let response = try await exchange(
            .hierarchy, ["clientVersion": LookinProtocol.clientReadableVersion], with: app,
            operation: "the hierarchy request")
        guard let info = response.data.object else {
            throw LookinError.malformedResponse("the hierarchy is missing")
        }
        var described = app
        _ = Decode.apply(appInfo: info["2"], to: &described)
        let windows = (info["1"]?.array ?? []).compactMap { Decode.node($0) }
        return LookinHierarchy(app: described, windows: windows)
    }

    public func attributes(of app: LookinApp, layerOID: UInt64) async throws -> [LookinAttributeGroup] {
        let response = try await exchange(
            .allAttributeGroups, NSNumber(value: layerOID), with: app, operation: "the attributes request",
            target: layerOID)
        return Decode.attributeGroups(response.data)
    }

    public func image(of app: LookinApp, layerOID: UInt64, scope: LookinImageScope) async throws -> LookinImage {
        let kind: LookinProtocol.ScreenshotTask = scope == .layerOnly ? .solo : .group
        let task = UpdateTaskObject([
            ("oid", .object(NSNumber(value: layerOID))),
            ("taskType", .integer(kind.rawValue)),
            ("clientReadableVersion", .object(LookinProtocol.clientReadableVersion)),
            ("attrRequest", .integer(2)),  // attributes not needed
            ("needBasisVisualInfo", .bool(false)),
            ("needSubitems", .bool(false)),
        ])
        let response = try await exchange(
            .attributeModificationPatch, [task], with: app, timeout: configuration.imageTimeout,
            operation: "the image request", target: layerOID)
        let detail = response.data.object ?? response.data.array?.first?.object
        let key = scope == .layerOnly ? "soloScreenshot" : "groupScreenshot"
        guard let png = detail?[key]?.data, !png.isEmpty else {
            throw LookinError.server(
                code: 0,
                message: "No image of \(layerOID): it may be gone, have no size, or be one LookinServer does not render.")
        }
        return try Self.image(png)
    }

    public func screenshot(of app: LookinApp) async throws -> LookinImage {
        // The app info carries only a small preview, so render the key window and what is in it.
        let windows = try await hierarchy(of: app).windows.filter { !$0.isHidden && $0.canCaptureImage }
        if let window = windows.first(where: \.isKeyWindow) ?? windows.first {
            return try await image(of: app, layerOID: window.layerOID, scope: .withSublayers)
        }
        let response = try await exchange(
            .app, ["needImages": true, "local": [Int]()], with: app, timeout: configuration.imageTimeout,
            operation: "the screenshot request")
        var described = app
        guard let png = Decode.apply(appInfo: response.data, to: &described), !png.isEmpty else {
            throw LookinError.malformedResponse("the screenshot is missing")
        }
        return try Self.image(png)
    }

    public func read(_ requests: [LookinPropertyRequest], in app: LookinApp) async throws -> [String?] {
        try await withThrowingTaskGroup(of: (Int, String?).self) { group in
            var results = [String?](repeating: nil, count: requests.count)
            var next = 0
            func add() {
                guard next < requests.count else { return }
                let index = next
                let request = requests[index]
                next += 1
                group.addTask {
                    do {
                        let response = try await self.exchange(
                            .invokeMethod, ["oid": NSNumber(value: request.oid), "text": request.property.rawValue],
                            with: app, operation: "a property read", target: request.oid)
                        // A nil result comes back as the text "nil" with no object.
                        let description = response.data["description"]?.string
                        let object = response.data["object"]
                        if description == "nil", object == nil || object?.isNull == true { return (index, nil) }
                        return (index, description)
                    } catch let error as LookinError {
                        switch error {
                        // The object does not respond to the getter, or is gone: no value.
                        case .server, .objectNotFound: return (index, nil)
                        default: throw error
                        }
                    }
                }
            }
            for _ in 0..<max(1, configuration.readConcurrency) { add() }
            while let (index, value) = try await group.next() {
                results[index] = value
                add()
            }
            return results
        }
    }

    // MARK: Changing

    public func modify(_ modification: LookinModification, in app: LookinApp) async throws -> LookinModificationResult {
        let value = try Self.encode(modification.value, as: modification.type)
        let object = AttributeModificationObject([
            ("targetOid", .object(NSNumber(value: modification.targetOID))),
            ("setterSelector", .object(modification.setter)),
            ("attrType", .integer(modification.type.rawValue)),
            ("value", .object(value)),
            ("clientReadableVersion", .object(LookinProtocol.clientReadableVersion)),
        ])
        let response = try await exchange(
            .inbuiltAttributeModification, object, with: app, operation: "the change",
            target: modification.targetOID)
        let detail = response.data.object
        return LookinModificationResult(
            attributes: Decode.attributeGroups(detail?["attributesGroupList"] ?? .null),
            frame: Decode.rect(detail?["frameValue"]),
            isHidden: detail?["hiddenValue"]?.bool,
            alpha: detail?["alphaValue"]?.double)
    }

    /// A value as LookinServer's setter invocation expects it for `type`.
    static func encode(_ value: LookinValue, as type: LookinAttributeType) throws -> Any {
        func number() -> Double? {
            switch value {
            case .integer(let number): Double(number)
            case .number(let number): number
            case .bool(let flag): flag ? 1 : 0
            default: nil
            }
        }
        let unsupported = LookinError.unsupportedValue(
            "\(value.summary) cannot be sent as a value of LookinServer type \(type.rawValue).")
        switch type {
        case .bool:
            guard let number = number() else { throw unsupported }
            return NSNumber(value: number != 0)
        case _ where type.isInteger:
            guard let number = number(), number.rounded() == number else { throw unsupported }
            return NSNumber(value: Int64(number))
        case .float, .double:
            guard let number = number() else { throw unsupported }
            return NSNumber(value: number)
        case .string, .enumString:
            guard case .string(let text) = value else { throw unsupported }
            return text as NSString
        case .color:
            guard case .color(let color) = value else { throw unsupported }
            return [color.red, color.green, color.blue, color.alpha].map { NSNumber(value: $0) } as NSArray
        case .rect:
            guard case .rect(let rect) = value else { throw unsupported }
            return NSValue(rect: rect)
        case .point:
            guard case .point(let point) = value else { throw unsupported }
            return NSValue(point: point)
        case .size:
            guard case .size(let size) = value else { throw unsupported }
            return NSValue(size: size)
        default:
            throw LookinError.unsupportedValue(
                "Tether cannot send values of LookinServer type \(type.rawValue) yet; it changes numbers, flags, text, colours, rects, points and sizes.")
        }
    }

    // MARK: Exchange

    enum Check {
        case version
        case foreground
    }

    private func exchange(
        _ type: LookinProtocol.RequestType, _ data: Any?, with app: LookinApp, timeout: Duration? = nil,
        operation: String, target: UInt64? = nil, checks: Set<Check> = [.version, .foreground]
    ) async throws -> ResponseEnvelope {
        let attachment = ConnectionAttachmentObject([("0", .object(data)), ("1", .integer(0))])
        let payload = try KeyedArchiveWriter.archive(attachment)
        let raw = try await send(type.rawValue, payload, to: app.port, timeout: timeout ?? configuration.requestTimeout, operation: operation)
        let envelope: ResponseEnvelope
        do {
            envelope = try ResponseEnvelope(payload: raw)
        } catch let error as LookinError {
            throw error
        } catch {
            throw LookinError.malformedResponse("\(error)")
        }
        if checks.contains(.version), envelope.protocolVersion != 0,
            !LookinProtocol.supportedVersions.contains(envelope.protocolVersion)
        {
            throw LookinError.versionMismatch(server: envelope.protocolVersion, supported: LookinProtocol.supportedVersions)
        }
        if checks.contains(.foreground), envelope.appIsInBackground {
            throw LookinError.appInBackground(app.name ?? app.bundleIdentifier ?? "The app")
        }
        if let error = envelope.error {
            switch error.code {
            case LookinProtocol.ErrorCode.objectNotFound: throw LookinError.objectNotFound(target ?? 0)
            case LookinProtocol.ErrorCode.serverVersionTooHigh, LookinProtocol.ErrorCode.serverVersionTooLow:
                throw LookinError.versionMismatch(server: envelope.protocolVersion, supported: LookinProtocol.supportedVersions)
            default: throw LookinError.server(code: error.code, message: error.message)
            }
        }
        return envelope
    }

    /// Sends on the app's connection, reconnecting once when a kept connection turned out closed.
    private func send(_ type: UInt32, _ payload: Data, to port: UInt16, timeout: Duration, operation: String) async throws -> Data {
        for attempt in 0..<2 {
            let connection = try await pool.connection(port)
            do {
                return try await connection.request(type, payload: payload, timeout: timeout, operation: operation)
            } catch LookinError.disconnected where attempt == 0 {
                await pool.drop(port, connection)
            } catch LookinError.timedOut(let what) {
                // A server that missed one answer may have stopped reading; start afresh next time.
                await pool.drop(port, connection)
                throw LookinError.timedOut(what)
            }
        }
        throw LookinError.disconnected
    }

    static func image(_ png: Data) throws -> LookinImage {
        // PNG: 8-byte signature, then IHDR whose data starts with width and height.
        let bytes = [UInt8](png.prefix(24))
        guard bytes.count == 24, bytes.starts(with: [0x89, 0x50, 0x4E, 0x47]) else {
            throw LookinError.malformedResponse("the image is not a PNG")
        }
        func word(_ offset: Int) -> Int { bytes[offset..<(offset + 4)].reduce(0) { $0 << 8 | Int($1) } }
        return LookinImage(png: png, pixelWidth: word(16), pixelHeight: word(20))
    }
}

/// One connection per port, opened once even when several callers ask at the same time.
private actor ConnectionPool {
    private let host: String
    private let timeout: Duration
    private var connections: [UInt16: Task<LookinConnection, any Error>] = [:]

    init(host: String, timeout: Duration) {
        self.host = host
        self.timeout = timeout
    }

    func connection(_ port: UInt16) async throws -> LookinConnection {
        if let existing = connections[port] {
            if let connection = try? await existing.value, !connection.isClosed { return connection }
            connections[port] = nil
        }
        let host = host
        let timeout = timeout
        let task = Task { try await LookinConnection.open(host: host, port: port, timeout: timeout) }
        connections[port] = task
        do {
            return try await task.value
        } catch {
            connections[port] = nil
            throw error
        }
    }

    func drop(_ port: UInt16, _ connection: LookinConnection) async {
        if let existing = connections[port], let current = try? await existing.value, current === connection {
            connections[port] = nil
        }
        connection.close()
    }

    func closeAll() async {
        for task in connections.values { (try? await task.value)?.close() }
        connections.removeAll()
    }
}

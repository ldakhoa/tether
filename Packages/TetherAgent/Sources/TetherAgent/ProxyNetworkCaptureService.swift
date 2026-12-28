import Foundation
import Synchronization
import TetherCore
internal import TetherCoreFFI

/// Network capture with Tether's Rust proxy engine (`tether-net`): one listener per device on
/// this Mac, recording what goes through it.
///
/// A device whose session is a `NetworkRoutingSession` (a simulator or an Android emulator) is
/// routed automatically: its proxy listens on loopback and the session is pointed at it. Any
/// other device is routed by hand: its proxy listens on every interface and asks for a password
/// made for this capture, so that no other device on the network can use it. A person points the
/// device at this Mac's address on the local network with that password, and installs the
/// certificate from `certificateDownloadURL`.
///
/// Call `stopAllCaptures()` before the app quits so no simulator or emulator is left pointing at
/// a proxy that is gone.
public final class ProxyNetworkCaptureService: NetworkCaptureService, NetworkRequestSelecting {
    /// `~/Library/Application Support/dev.tether.Tether/Network` (the release's).
    public static var defaultDataDirectory: URL { dataDirectory(for: Tether.identity) }

    public static func dataDirectory(for identity: TetherIdentity, support: URL = .applicationSupportDirectory) -> URL {
        identity.bundleSupportDirectory(base: support).appending(path: "Network", directoryHint: .isDirectory)
    }

    /// The Swift side of a device's capture: what the engine does not know.
    private struct Capture {
        /// Which capture this is (`NetworkCaptureStatus.captureID`): random, so an id never
        /// names a capture started after it, in this run of Tether or the next.
        let id = UInt64.random(in: 1...UInt64.max)
        var routing: NetworkCaptureStatus.Routing
        /// This Mac as the device reaches it.
        var proxyHost: String
        /// What the proxy asks for; nil when only this Mac reaches it.
        var credentials: NetworkProxyCredentials?
        /// The session the device was routed through; nil when routed by hand or once taken off
        /// the proxy.
        var routedSession: (any NetworkRoutingSession)?
        /// What the routed session says a person must still do for HTTPS.
        var certificateStep: String?
    }

    private struct State {
        var captures: [DeviceID: Capture] = [:]
        var statusStreams: [DeviceID: [UUID: StatusStream]] = [:]
    }

    private let engine: FfiNetworkEngine
    private let state = Mutex(State())
    private let operations = DeviceOperations()
    /// Where the root certificate and the remembered ports live.
    public let dataDirectory: URL

    /// - Parameters:
    ///   - dataDirectory: Where Tether's root certificate and each device's last port are kept.
    ///   - maxRequestsPerDevice, maxBodyBytes, maxTotalBodyBytesPerDevice: Nil keeps the
    ///     engine's defaults (2000 requests, 8 MiB per body, 256 MiB of bodies per device).
    public init(
        dataDirectory: URL = ProxyNetworkCaptureService.defaultDataDirectory,
        maxRequestsPerDevice: Int? = nil,
        maxBodyBytes: Int? = nil,
        maxTotalBodyBytesPerDevice: Int? = nil
    ) throws {
        self.dataDirectory = dataDirectory
        do {
            engine = try FfiNetworkEngine(
                config: FfiNetworkEngineConfig(
                    dataDir: dataDirectory.filePath,
                    maxRequestsPerDevice: maxRequestsPerDevice.map { UInt64(clamping: $0) },
                    maxBodyBytes: maxBodyBytes.map { UInt64(clamping: $0) },
                    maxTotalBodyBytesPerDevice: maxTotalBodyBytesPerDevice.map { UInt64(clamping: $0) }
                )
            )
        } catch let error as FfiNetworkEngineError {
            throw Self.deviceError(error)
        }
    }

    // MARK: Status

    public func status(for deviceID: DeviceID) async -> NetworkCaptureStatus {
        compose(engine.status(deviceId: deviceID.rawValue), capture: capture(deviceID))
    }

    public func statusUpdates(for deviceID: DeviceID) -> AsyncStream<NetworkCaptureStatus> {
        let (stream, continuation) = AsyncStream<NetworkCaptureStatus>.makeStream(bufferingPolicy: .bufferingNewest(64))
        let key = UUID()
        let statusStream = StatusStream(continuation: continuation) { [weak self] engineStatus in
            guard let self else { return nil }
            return self.compose(engineStatus, capture: self.capture(deviceID))
        }
        state.withLock { $0.statusStreams[deviceID, default: [:]][key] = statusStream }
        // The status now, before the engine's first call (which then matches and is skipped).
        statusStream.engineChanged(engine.status(deviceId: deviceID.rawValue))
        let subscription = engine.subscribeStatus(deviceId: deviceID.rawValue, observer: statusStream)
        continuation.onTermination = { [weak self] _ in
            subscription.cancel()
            self?.state.withLock { _ = $0.statusStreams[deviceID]?.removeValue(forKey: key) }
        }
        return stream
    }

    // MARK: Capture

    @discardableResult
    public func startCaptureReporting(on session: any DeviceSession) async throws -> (status: NetworkCaptureStatus, started: Bool) {
        let deviceID = session.device.id
        return try await operations.run(deviceID) {
            let current = self.engine.status(deviceId: deviceID.rawValue)
            if current.isCapturing { return (self.compose(current, capture: self.capture(deviceID)), false) }
            // A failed reset still belongs to the original session, even if this start has a new one.
            try await self.resetRoute(deviceID)
            if let routing = session as? any NetworkRoutingSession {
                try await self.startAutomatic(deviceID, routing: routing)
            } else {
                try await self.startManual(deviceID)
            }
            return (await self.status(for: deviceID), true)
        }
    }

    private func startAutomatic(_ deviceID: DeviceID, routing session: any NetworkRoutingSession) async throws {
        // The proxy listens on loopback; the session says how its device reaches that.
        let host = session.networkProxyHost
        setCapture(Capture(routing: .automatic, proxyHost: host, routedSession: nil), for: deviceID)
        let port: UInt16
        let certificate: String
        do {
            let only = session.networkProxyPort
            port = try await engine.start(
                deviceId: deviceID.rawValue, bind: only == nil ? .loopback : .guest, port: only)
            certificate = try await engine.rootCertificatePath()
        } catch let error as FfiNetworkEngineError {
            await engine.stop(deviceId: deviceID.rawValue)
            publish(deviceID)
            throw Self.deviceError(error)
        }
        // The device can apply the route and then fail to acknowledge it.
        updateCapture(deviceID) { $0.routedSession = session }
        do {
            try await session.setNetworkRoute(
                NetworkRoute(proxyHost: host, proxyPort: Int(port), certificateURL: URL(filePath: certificate))
            )
        } catch {
            try? await resetRoute(deviceID)
            await engine.stop(deviceId: deviceID.rawValue)
            publish(deviceID)
            throw error
        }
        let step = session.networkCertificateStep
        updateCapture(deviceID) { $0.certificateStep = step }
        publish(deviceID)
    }

    private func startManual(_ deviceID: DeviceID) async throws {
        guard let host = LocalNetworkAddress.current() else {
            throw DeviceError.operationFailed(
                "This Mac has no address on a local network, so the device cannot reach Tether's proxy. "
                    + "Connect this Mac to the same Wi-Fi network as the device, then start capture again."
            )
        }
        let credentials = NetworkProxyCredentials.random()
        setCapture(Capture(routing: .manual, proxyHost: host, credentials: credentials, routedSession: nil), for: deviceID)
        do {
            _ = try await engine.startProtected(
                deviceId: deviceID.rawValue, bind: .lan, port: nil,
                credentials: FfiNetworkProxyCredentials(user: credentials.user, password: credentials.password))
        } catch let error as FfiNetworkEngineError {
            publish(deviceID)
            throw Self.deviceError(error)
        }
        publish(deviceID)
    }

    public func stopCapture(deviceID: DeviceID) async throws {
        try await operations.run(deviceID) { try await self.stopNow(deviceID) }
    }

    /// Within the device's operation.
    private func stopNow(_ deviceID: DeviceID) async throws {
        var routeError: (any Error)?
        do {
            try await resetRoute(deviceID)
        } catch {
            routeError = error
        }
        await engine.stop(deviceId: deviceID.rawValue)
        publish(deviceID)
        if let routeError { throw routeError }
    }

    public func retryPendingRouteReset(deviceID: DeviceID) async throws {
        try await operations.run(deviceID) {
            guard !self.engine.status(deviceId: deviceID.rawValue).isCapturing else { return }
            try await self.resetRoute(deviceID)
            self.publish(deviceID)
        }
    }

    public func stopCapture(deviceID: DeviceID, captureID: UInt64) async throws {
        try await operations.run(deviceID) {
            if self.engine.status(deviceId: deviceID.rawValue).isCapturing {
                // Another capture started since this one stopped, with its route reset first.
                guard self.capture(deviceID)?.id == captureID else { return }
                try await self.stopNow(deviceID)
            } else {
                try await self.resetRoute(deviceID)
                self.publish(deviceID)
            }
        }
    }

    /// Forget the session only after the automatic route is known to be off.
    private func resetRoute(_ deviceID: DeviceID) async throws {
        guard let session = capture(deviceID)?.routedSession else { return }
        try await session.setNetworkRoute(nil)
        updateCapture(deviceID) {
            $0.routedSession = nil
            $0.certificateStep = nil
        }
    }

    /// Stops every capture and takes every routed device off its proxy, for when the app quits.
    /// Never throws: a device that could not be taken off the proxy is still stopped, and its
    /// error is returned so it can be logged.
    @discardableResult
    public func stopAllCaptures() async -> [DeviceID: any Error] {
        let ids = state.withLock { Array($0.captures.keys) }
        var failures: [DeviceID: any Error] = [:]
        for id in ids {
            do {
                try await stopCapture(deviceID: id)
            } catch {
                failures[id] = error
            }
        }
        await engine.stopAll()
        return failures
    }

    // MARK: Conditions

    @discardableResult
    public func setConditions(_ conditions: NetworkConditions?, for deviceID: DeviceID) async throws
        -> NetworkCaptureStatus
    {
        try await operations.run(deviceID) {
            do {
                try await self.engine.setConditions(
                    deviceId: deviceID.rawValue, conditions: conditions.map(FfiNetworkConditions.init))
            } catch let error as FfiNetworkEngineError {
                throw Self.deviceError(error)
            }
            self.publish(deviceID)
            return await self.status(for: deviceID)
        }
    }

    @discardableResult
    public func setConditions(_ conditions: NetworkConditions?, for deviceID: DeviceID, captureID: UInt64) async throws
        -> NetworkCaptureStatus
    {
        try await operations.run(deviceID) {
            guard self.engine.status(deviceId: deviceID.rawValue).isCapturing, self.capture(deviceID)?.id == captureID else {
                throw DeviceError.operationFailed(networkCaptureChanged)
            }
            do {
                try await self.engine.setConditions(
                    deviceId: deviceID.rawValue, conditions: conditions.map(FfiNetworkConditions.init))
            } catch let error as FfiNetworkEngineError {
                throw Self.deviceError(error)
            }
            self.publish(deviceID)
            return await self.status(for: deviceID)
        }
    }

    // MARK: Requests

    public func requests(for deviceID: DeviceID) async -> [NetworkRequest] {
        engine.requests(deviceId: deviceID.rawValue).map(NetworkRequest.init)
    }

    func selectRequests(for deviceID: DeviceID, query: FfiNetworkQuery) async -> FfiNetworkSelection {
        engine.selectRequests(deviceId: deviceID.rawValue, query: query)
    }

    public func events(for deviceID: DeviceID) -> AsyncStream<NetworkEvent> {
        let (stream, continuation) = AsyncStream<NetworkEvent>.makeStream()
        let subscription = engine.subscribeEvents(deviceId: deviceID.rawValue, observer: EventForwarder(continuation))
        continuation.onTermination = { _ in subscription.cancel() }
        return stream
    }

    public func body(_ part: NetworkBodyPart, of requestID: NetworkRequest.ID) async throws -> NetworkBody? {
        let ffiPart: FfiNetworkBodyPart =
            switch part {
            case .request: .request
            case .response: .response
            }
        return await engine.body(id: requestID, part: ffiPart).map {
            NetworkBody(data: $0.data, isTruncated: $0.isTruncated, contentType: $0.contentType)
        }
    }

    public func clear(deviceID: DeviceID) async {
        engine.clear(deviceId: deviceID.rawValue)
    }

    @discardableResult
    public func exportHAR(deviceID: DeviceID, requestIDs: [NetworkRequest.ID]?, to file: URL) async throws -> Int {
        do {
            let path = file.path(percentEncoded: false)
            return Int(clamping: try await engine.exportHar(deviceId: deviceID.rawValue, ids: requestIDs, file: path))
        } catch FfiNetworkExportError.NotWritten(let code) {
            throw POSIXError(POSIXErrorCode(rawValue: code) ?? .EIO)
        }
    }

    public func curlCommand(for requestID: NetworkRequest.ID) async throws -> String {
        do {
            return try engine.curlCommand(id: requestID)
        } catch let error as FfiNetworkEngineError {
            throw Self.deviceError(error)
        }
    }

    public func rootCertificateURL() async throws -> URL {
        do {
            return URL(filePath: try await engine.rootCertificatePath())
        } catch let error as FfiNetworkEngineError {
            throw Self.deviceError(error)
        }
    }

    // MARK: Helpers

    private func capture(_ deviceID: DeviceID) -> Capture? {
        state.withLock { $0.captures[deviceID] }
    }

    private func setCapture(_ capture: Capture, for deviceID: DeviceID) {
        state.withLock { $0.captures[deviceID] = capture }
    }

    private func updateCapture(_ deviceID: DeviceID, _ change: (inout Capture) -> Void) {
        state.withLock { state in
            if var capture = state.captures[deviceID] {
                change(&capture)
                state.captures[deviceID] = capture
            }
        }
    }

    /// Sends the device's status to its subscribers after a change the engine does not know of.
    private func publish(_ deviceID: DeviceID) {
        let streams = state.withLock { Array($0.statusStreams[deviceID, default: [:]].values) }
        let engineStatus = engine.status(deviceId: deviceID.rawValue)
        for stream in streams { stream.engineChanged(engineStatus) }
    }

    private func compose(_ engine: FfiNetworkEngineStatus, capture: Capture?) -> NetworkCaptureStatus {
        let routing = capture?.routing ?? .manual
        let capturing = engine.isCapturing
        let host = capturing ? capture?.proxyHost : nil
        let port = capturing ? engine.port.map(Int.init) : nil
        var downloadURL: URL?
        if routing == .manual, let host, let port {
            downloadURL = URL(string: "http://\(Self.urlHost(host)):\(port)/")
        }
        let trust: NetworkCaptureStatus.CertificateTrust =
            switch engine.certificateTrust {
            case .unknown: .unknown
            case .trusted: .trusted
            case .rejected: .rejected
            }
        return NetworkCaptureStatus(
            deviceID: DeviceID(engine.deviceId),
            isCapturing: capturing,
            routeResetPending: !capturing && capture?.routedSession != nil,
            captureID: capturing ? capture?.id : nil,
            routing: routing,
            proxyHost: host,
            proxyPort: port,
            proxyCredentials: capturing ? capture?.credentials : nil,
            certificateDownloadURL: downloadURL,
            hasSeenTraffic: engine.hasSeenTraffic,
            hasDownloadedCertificate: engine.hasDownloadedCertificate,
            certificateTrust: trust,
            conditions: capturing ? engine.conditions.map(NetworkConditions.init) : nil,
            certificateStep: capturing ? capture?.certificateStep : nil
        )
    }

    private static func urlHost(_ host: String) -> String {
        host.contains(":") ? "[\(host)]" : host
    }

    private static func deviceError(_ error: FfiNetworkEngineError) -> DeviceError {
        switch error {
        case .DataDir(let path, let message):
            .operationFailed("\(message) Check that \(path) can be written, then try again.")
        case .Certificate(let message):
            .operationFailed("\(message) Delete Tether's certificate files to make new ones, then start capture again.")
        case .Port(let port, let message):
            .operationFailed(
                "\(message) Another app may be using port \(port); quit it or stop its proxy, then start capture again."
            )
        case .Tls(let message):
            .backendUnavailable("Network capture cannot run: \(message)")
        case .UnknownRequest(let id, _):
            .operationFailed(
                "Request \(id) is not recorded: it was cleared or dropped to stay within the capture limit. "
                    + "List the requests again for current ids."
            )
        case .NotCapturing(let message):
            .operationFailed(message)
        case .InvalidConditions(let message):
            .operationFailed(message)
        case .InvalidCredentials(let message):
            .operationFailed(message)
        }
    }
}

// MARK: Serialising start and stop

/// Runs one start or stop at a time per device, in the order they were asked for.
private actor DeviceOperations {
    private var busy: Set<DeviceID> = []
    private var waiting: [DeviceID: [CheckedContinuation<Void, Never>]] = [:]

    func run<T: Sendable>(_ deviceID: DeviceID, _ body: @Sendable () async throws -> T) async throws -> T {
        await acquire(deviceID)
        do {
            let result = try await body()
            release(deviceID)
            return result
        } catch {
            release(deviceID)
            throw error
        }
    }

    private func acquire(_ deviceID: DeviceID) async {
        guard busy.contains(deviceID) else {
            busy.insert(deviceID)
            return
        }
        await withCheckedContinuation { waiting[deviceID, default: []].append($0) }
    }

    /// Hands the device to the next waiter, which then holds it, or frees it.
    private func release(_ deviceID: DeviceID) {
        if var queue = waiting[deviceID], !queue.isEmpty {
            let next = queue.removeFirst()
            waiting[deviceID] = queue.isEmpty ? nil : queue
            next.resume()
        } else {
            busy.remove(deviceID)
        }
    }
}

// MARK: Observers

/// One `statusUpdates` stream. The engine's changes and the service's own (routing, host) both
/// come through `engineChanged`, under one lock, so the stream sees them in order and never the
/// same status twice in a row.
private final class StatusStream: FfiNetworkEngineStatusObserver, Sendable {
    private let continuation: AsyncStream<NetworkCaptureStatus>.Continuation
    private let compose: @Sendable (FfiNetworkEngineStatus) -> NetworkCaptureStatus?
    private let last = Mutex<NetworkCaptureStatus?>(nil)

    init(
        continuation: AsyncStream<NetworkCaptureStatus>.Continuation,
        compose: @escaping @Sendable (FfiNetworkEngineStatus) -> NetworkCaptureStatus?
    ) {
        self.continuation = continuation
        self.compose = compose
    }

    func status(status: FfiNetworkEngineStatus) {
        engineChanged(status)
    }

    func engineChanged(_ engineStatus: FfiNetworkEngineStatus) {
        last.withLock { last in
            guard let status = compose(engineStatus), status != last else { return }
            last = status
            continuation.yield(status)
        }
    }
}

private final class EventForwarder: FfiNetworkEngineEventObserver, Sendable {
    private let continuation: AsyncStream<NetworkEvent>.Continuation

    init(_ continuation: AsyncStream<NetworkEvent>.Continuation) {
        self.continuation = continuation
    }

    func event(event: FfiNetworkEvent) {
        switch event {
        case .snapshot(let requests):
            continuation.yield(.snapshot(requests.map(NetworkRequest.init)))
        case .request(let request):
            continuation.yield(.request(NetworkRequest(request)))
        case .removed(let ids):
            continuation.yield(.removed(ids))
        }
    }
}

// MARK: Conversions

extension NetworkRequest {
    fileprivate init(_ r: FfiNetworkRequest) {
        let kind: Kind =
            switch r.kind {
            case .http: .http
            case .webSocket: .webSocket
            case .tunnel: .tunnel
            }
        let state: State =
            switch r.state {
            case .pending: .pending
            case .receiving: .receiving
            case .completed: .completed
            case .failed(let reason): .failed(reason)
            }
        self.init(
            id: r.id,
            deviceID: DeviceID(r.deviceId),
            kind: kind,
            state: state,
            method: r.method,
            url: r.url,
            host: r.host,
            httpVersion: r.httpVersion,
            requestHeaders: r.requestHeaders.map { NetworkHeader(name: $0.name, value: $0.value) },
            requestBodySize: Int64(clamping: r.requestBodySize),
            status: r.status.map(Int.init),
            responseHeaders: r.responseHeaders.map { NetworkHeader(name: $0.name, value: $0.value) },
            responseBodySize: Int64(clamping: r.responseBodySize),
            startedAt: r.startedAt,
            respondedAt: r.respondedAt,
            finishedAt: r.finishedAt,
            conditions: r.conditions
        )
    }
}

extension NetworkConditions {
    init(_ c: FfiNetworkConditions) {
        self.init(
            label: c.label, latencyMs: c.latencyMs, downloadKbps: c.downloadKbps, uploadKbps: c.uploadKbps,
            failurePercent: c.failurePercent, offline: c.offline, hosts: c.hosts)
    }
}

extension FfiNetworkConditions {
    init(_ c: NetworkConditions) {
        self.init(
            label: c.label, latencyMs: c.latencyMs, downloadKbps: c.downloadKbps, uploadKbps: c.uploadKbps,
            failurePercent: c.failurePercent, offline: c.offline, hosts: c.hosts)
    }
}

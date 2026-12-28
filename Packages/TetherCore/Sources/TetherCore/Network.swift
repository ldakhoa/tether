import Foundation

// Network capture: a device's HTTP and HTTPS traffic, recorded by a proxy Tether runs on this
// Mac. The window's Network tab and the agent tools share one `NetworkCaptureService`, so what
// an agent captures shows in the window and the other way round.
//
// HTTPS is read by answering with certificates signed by a root certificate Tether creates on
// this Mac. A device has to trust that root, and has to send its traffic to the proxy:
// - Simulators: Tether does both (`NetworkRoutingSession`).
// - Android emulators: Tether sets the proxy, and trusts the certificate itself when the
//   emulator's system image lets it; otherwise a person installs the certificate.
// - Phones and tablets: a person sets the Wi-Fi proxy and trusts the certificate on the device.

// MARK: Requests

/// One header line. Names are lowercase, as HTTP/2 sends them. Repeats of a name are kept, in
/// the order sent.
public struct NetworkHeader: Hashable, Sendable, Codable {
    public var name: String
    public var value: String

    public init(name: String, value: String) {
        self.name = name
        self.value = value
    }
}

/// One request a device made and the response to it, as far as it has got. Bodies are fetched
/// separately (`NetworkCaptureService.body`).
public struct NetworkRequest: Identifiable, Hashable, Sendable {
    public enum Kind: String, Sendable, Codable {
        /// A request Tether read.
        case http
        /// A connection upgraded to WebSocket. The handshake is recorded, the messages are not.
        case webSocket
        /// An encrypted connection Tether did not read. Only the host is known: `method` is
        /// "CONNECT" and `url` is "https://host:port". Either the device refused Tether's
        /// certificate (not trusted yet, or the app pins its own), which is recorded as
        /// `failed`, or the connection was passed through untouched (an excluded host, or one
        /// known to pin), which ends as `completed`.
        case tunnel
    }

    public enum State: Hashable, Sendable {
        /// Sent; no response yet.
        case pending
        /// The response headers arrived; the body is still coming.
        case receiving
        case completed
        /// One sentence saying what went wrong, e.g. "The server closed the connection."
        case failed(String)
    }

    /// Unique within the service, increasing in the order requests started.
    public let id: UInt64
    public var deviceID: DeviceID
    public var kind: Kind
    public var state: State
    public var method: String
    /// The absolute URL, e.g. "https://api.example.com/v1/items?page=2".
    public var url: String
    /// The server's name without the port, e.g. "api.example.com".
    public var host: String
    /// "HTTP/1.1" or "HTTP/2", when known.
    public var httpVersion: String?
    public var requestHeaders: [NetworkHeader]
    /// Bytes of request body as sent, 0 without one.
    public var requestBodySize: Int64
    /// Nil until the response headers arrive.
    public var status: Int?
    public var responseHeaders: [NetworkHeader]
    /// Bytes of response body received so far, as sent (before any decompression).
    public var responseBodySize: Int64
    public var startedAt: Date
    /// When the response headers arrived.
    public var respondedAt: Date?
    /// When the exchange ended, well or badly.
    public var finishedAt: Date?
    /// Set when network conditions applied: what they were and the latency they added, e.g.
    /// "3G, +100 ms, 780 down / 330 up kbit/s". The timings include that delay.
    public var conditions: String?

    public init(
        id: UInt64,
        deviceID: DeviceID,
        kind: Kind = .http,
        state: State = .pending,
        method: String,
        url: String,
        host: String,
        httpVersion: String? = nil,
        requestHeaders: [NetworkHeader] = [],
        requestBodySize: Int64 = 0,
        status: Int? = nil,
        responseHeaders: [NetworkHeader] = [],
        responseBodySize: Int64 = 0,
        startedAt: Date = .now,
        respondedAt: Date? = nil,
        finishedAt: Date? = nil,
        conditions: String? = nil
    ) {
        self.id = id
        self.deviceID = deviceID
        self.kind = kind
        self.state = state
        self.method = method
        self.url = url
        self.host = host
        self.httpVersion = httpVersion
        self.requestHeaders = requestHeaders
        self.requestBodySize = requestBodySize
        self.status = status
        self.responseHeaders = responseHeaders
        self.responseBodySize = responseBodySize
        self.startedAt = startedAt
        self.respondedAt = respondedAt
        self.finishedAt = finishedAt
        self.conditions = conditions
    }
}

extension NetworkRequest {
    /// Path and query, e.g. "/v1/items?page=2". "/" when the URL has neither.
    public var pathAndQuery: String {
        guard let schemeEnd = url.range(of: "://") else { return url }
        let afterScheme = url[schemeEnd.upperBound...]
        guard let slash = afterScheme.firstIndex(where: { $0 == "/" || $0 == "?" }) else { return "/" }
        let rest = String(afterScheme[slash...])
        return rest.hasPrefix("?") ? "/" + rest : rest
    }

    /// From start to finish, once finished.
    public var duration: TimeInterval? {
        finishedAt.map { $0.timeIntervalSince(startedAt) }
    }

    /// The first value of a response header, matched without regard to case.
    public func responseHeader(_ name: String) -> String? {
        responseHeaders.first { $0.name.caseInsensitiveCompare(name) == .orderedSame }?.value
    }

    /// The first value of a request header, matched without regard to case.
    public func requestHeader(_ name: String) -> String? {
        requestHeaders.first { $0.name.caseInsensitiveCompare(name) == .orderedSame }?.value
    }

    /// True for a failed exchange and for a 4xx or 5xx response.
    public var isError: Bool {
        if case .failed = state { return true }
        return (status ?? 0) >= 400
    }
}

public enum NetworkBodyPart: String, Sendable, Codable, CaseIterable {
    case request
    case response
}

public struct NetworkBody: Hashable, Sendable {
    /// The body with any content encoding (gzip, deflate, br, zstd) removed.
    public var data: Data
    /// True when the body was larger than the capture limit and `data` is only its beginning.
    public var isTruncated: Bool
    /// The Content-Type header as sent, e.g. "application/json; charset=utf-8".
    public var contentType: String?

    public init(data: Data, isTruncated: Bool = false, contentType: String? = nil) {
        self.data = data
        self.isTruncated = isTruncated
        self.contentType = contentType
    }
}

/// What changed in one device's capture.
public enum NetworkEvent: Hashable, Sendable {
    /// Everything recorded so far, oldest first. Sent first to every subscriber, and again
    /// after `clear`.
    case snapshot([NetworkRequest])
    /// A request started, or one already sent changed (same `id`).
    case request(NetworkRequest)
    /// The service dropped these requests to stay within its limit. They are always the
    /// oldest ones it held.
    case removed([NetworkRequest.ID])
}

// MARK: Network conditions

/// How Tether degrades a device's traffic through its capture proxy, to see how an app copes
/// with a slow or failing network. Only traffic through the proxy is affected, only while
/// capture is on; the Mac's own network and traffic that bypasses the proxy are not.
public struct NetworkConditions: Hashable, Sendable, Codable {
    /// The ready-made conditions. Their values match the core's `NetworkConditionsPreset`; keep
    /// the two in step.
    public enum Preset: String, CaseIterable, Identifiable, Sendable, Codable {
        case wifi
        case lte
        case threeG = "3g"
        case edge
        case veryBad = "very-bad"
        case offline

        public var id: String { rawValue }

        public var title: String {
            switch self {
            case .wifi: "Wi-Fi"
            case .lte: "Good 4G (LTE)"
            case .threeG: "3G"
            case .edge: "Edge"
            case .veryBad: "Very Bad Network"
            case .offline: "Offline"
            }
        }

        public var conditions: NetworkConditions {
            switch self {
            case .wifi: NetworkConditions(label: title)
            case .lte: NetworkConditions(label: title, latencyMs: 50, downloadKbps: 20_000, uploadKbps: 5_000)
            case .threeG: NetworkConditions(label: title, latencyMs: 100, downloadKbps: 780, uploadKbps: 330)
            case .edge: NetworkConditions(label: title, latencyMs: 400, downloadKbps: 240, uploadKbps: 200)
            case .veryBad:
                NetworkConditions(
                    label: title, latencyMs: 500, downloadKbps: 1_000, uploadKbps: 1_000, failurePercent: 10)
            case .offline: NetworkConditions(label: title, offline: true)
            }
        }
    }

    /// What the network log calls them, e.g. "3G" or "Custom".
    public var label: String
    /// Added once to each request, and once to each new HTTPS connection.
    public var latencyMs: UInt32
    /// Limits for the whole device, shared by its connections, in kbit/s. Nil for no limit.
    public var downloadKbps: UInt32?
    public var uploadKbps: UInt32?
    /// Percent (0 to 100) of new requests and HTTPS connections that fail with a connection error.
    public var failurePercent: UInt8
    /// Every new connection fails at once, and open ones are closed.
    public var offline: Bool
    /// Host patterns ("example.com", "*.example.com") the conditions are limited to; empty for
    /// every host.
    public var hosts: [String]

    public init(
        label: String,
        latencyMs: UInt32 = 0,
        downloadKbps: UInt32? = nil,
        uploadKbps: UInt32? = nil,
        failurePercent: UInt8 = 0,
        offline: Bool = false,
        hosts: [String] = []
    ) {
        self.label = label
        self.latencyMs = latencyMs
        self.downloadKbps = downloadKbps
        self.uploadKbps = uploadKbps
        self.failurePercent = failurePercent
        self.offline = offline
        self.hosts = hosts
    }

    /// True when they change nothing; applying them is the same as lifting conditions.
    public var isNeutral: Bool {
        !offline && latencyMs == 0 && downloadKbps == nil && uploadKbps == nil && failurePercent == 0
    }

    /// One line for people, e.g. "+100 ms · 780 kbit/s down · 330 kbit/s up".
    public var summary: String {
        if offline { return "Every new connection fails" }
        var parts: [String] = []
        if latencyMs > 0 { parts.append("+\(latencyMs) ms") }
        if let downloadKbps { parts.append("\(Self.rate(downloadKbps)) down") }
        if let uploadKbps { parts.append("\(Self.rate(uploadKbps)) up") }
        if failurePercent > 0 { parts.append("\(failurePercent)% fail") }
        return parts.isEmpty ? "No changes" : parts.joined(separator: " · ")
    }

    /// "780 kbit/s", or "20 Mbit/s" for whole megabits.
    public static func rate(_ kbps: UInt32) -> String {
        kbps >= 1000 && kbps % 1000 == 0 ? "\(kbps / 1000) Mbit/s" : "\(kbps) kbit/s"
    }
}

// MARK: Capture status

/// The user name and password a device's proxy asks for, typed into its Wi-Fi proxy settings under
/// Authentication.
public struct NetworkProxyCredentials: Hashable, Sendable, CustomStringConvertible, CustomDebugStringConvertible,
    CustomReflectable
{
    public var user: String
    public var password: String

    public init(user: String, password: String) {
        self.user = user
        self.password = password
    }

    /// Letters a person can read off a screen and type without changing the phone's keyboard:
    /// lowercase, without i, l and o, which look like other characters.
    static let passwordLetters = Array("abcdefghjkmnpqrstuvwxyz")

    /// Credentials nobody can guess: 12 letters from the system's secure random source.
    public static func random() -> NetworkProxyCredentials {
        var source = SystemRandomNumberGenerator()
        let password = (0..<12).map { _ in passwordLetters[Int.random(in: passwordLetters.indices, using: &source)] }
        return NetworkProxyCredentials(user: "tether", password: String(password))
    }

    /// Leaves the password out, so that it stays out of logs.
    public var description: String { "NetworkProxyCredentials(user: \(user))" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { Mirror(self, children: ["user": user]) }
}

public struct NetworkCaptureStatus: Hashable, Sendable {
    public enum Routing: String, Sendable, Codable {
        /// Tether puts the device on the proxy (simulators and Android emulators), and trusts the
        /// certificate itself unless `certificateStep` says what a person must do.
        case automatic
        /// A person sets the proxy and trusts the certificate on the device.
        case manual
    }

    public enum CertificateTrust: String, Sendable, Codable {
        /// No HTTPS connection seen since capture started.
        case unknown
        /// At least one HTTPS connection was read.
        case trusted
        /// The device refused Tether's certificate every time so far.
        case rejected
    }

    public var deviceID: DeviceID
    public var isCapturing: Bool
    /// The proxy is off but the automatic route may still point to it. Retry `stopCapture`
    /// before handing the device to another user.
    public var routeResetPending: Bool
    /// Which capture runs, while capturing: a new value each time capture starts, so a capture
    /// stopped and started again (at the Mac, say) is told apart from the one before. Nil while
    /// capture is off, or from a service that cannot tell captures apart.
    public var captureID: UInt64?
    public var routing: Routing
    /// This Mac as the device reaches it, while capturing: "127.0.0.1" for a simulator, the
    /// Mac's address on the local network for a phone.
    public var proxyHost: String?
    public var proxyPort: Int?
    /// What the proxy asks for, while capturing a device on the local network: without them, anyone
    /// else there could use it. Nil for a proxy only this Mac reaches.
    public var proxyCredentials: NetworkProxyCredentials?
    /// Where the device downloads Tether's root certificate while capturing, e.g.
    /// "http://192.168.1.20:9090/". Nil with automatic routing.
    public var certificateDownloadURL: URL?
    /// True once the device has sent anything through the proxy since capture started.
    public var hasSeenTraffic: Bool
    /// True once the device has fetched the root certificate from `certificateDownloadURL`
    /// since capture started. It says nothing about whether the certificate was then installed.
    public var hasDownloadedCertificate: Bool
    public var certificateTrust: CertificateTrust
    /// The network conditions applied to the device's traffic, while capturing. Nil when none.
    public var conditions: NetworkConditions?
    /// With automatic routing, while capturing: the one step a person must still do on the device
    /// before HTTPS can be read, in one sentence, when Tether could not trust its certificate
    /// there itself. Nil when there is none.
    public var certificateStep: String?

    public init(
        deviceID: DeviceID,
        isCapturing: Bool = false,
        routeResetPending: Bool = false,
        captureID: UInt64? = nil,
        routing: Routing = .manual,
        proxyHost: String? = nil,
        proxyPort: Int? = nil,
        proxyCredentials: NetworkProxyCredentials? = nil,
        certificateDownloadURL: URL? = nil,
        hasSeenTraffic: Bool = false,
        hasDownloadedCertificate: Bool = false,
        certificateTrust: CertificateTrust = .unknown,
        conditions: NetworkConditions? = nil,
        certificateStep: String? = nil
    ) {
        self.deviceID = deviceID
        self.isCapturing = isCapturing
        self.routeResetPending = routeResetPending
        self.captureID = captureID
        self.routing = routing
        self.proxyHost = proxyHost
        self.proxyPort = proxyPort
        self.proxyCredentials = proxyCredentials
        self.certificateDownloadURL = certificateDownloadURL
        self.hasSeenTraffic = hasSeenTraffic
        self.hasDownloadedCertificate = hasDownloadedCertificate
        self.certificateTrust = certificateTrust
        self.conditions = conditions
        self.certificateStep = certificateStep
    }
}

// MARK: Service

/// Records devices' HTTP and HTTPS traffic. Each device gets its own proxy port, so a request
/// belongs to the device whose port it arrived on. Errors are `DeviceError`s whose message a
/// person or an agent can act on.
public protocol NetworkCaptureService: AnyObject, Sendable {
    func status(for deviceID: DeviceID) async -> NetworkCaptureStatus
    /// The status now, then after every change, including the ones `startCapture` and
    /// `stopCapture` cause.
    func statusUpdates(for deviceID: DeviceID) -> AsyncStream<NetworkCaptureStatus>

    /// Starts the device's proxy and, when the session is a `NetworkRoutingSession`, puts the
    /// device on it. Does nothing when the device is already being captured.
    @discardableResult
    func startCapture(on session: any DeviceSession) async throws -> NetworkCaptureStatus
    /// Start and check whether this call created the capture in one operation.
    /// Only a newly created capture belongs to the browser asking for it.
    func startCaptureReporting(on session: any DeviceSession) async throws -> (status: NetworkCaptureStatus, started: Bool)
    /// Stops the device's proxy and, with automatic routing, takes the device off it. If the
    /// reset fails, another stop retries it even with the proxy off. What was recorded stays
    /// until `clear`.
    func stopCapture(deviceID: DeviceID) async throws
    /// Restore an idle proxy's routing without stopping a new capture. Serialize this
    /// with starts and stops so a capture that replaces the old one keeps its route.
    func retryPendingRouteReset(deviceID: DeviceID) async throws
    /// Stops the capture with `captureID` (`NetworkCaptureStatus.captureID`) as `stopCapture`
    /// does, if it is the one that runs. Once it has stopped, only retries a pending proxy reset,
    /// and leaves alone a capture started since: that capture's start already put the route
    /// back. Serialize this with starts and stops.
    func stopCapture(deviceID: DeviceID, captureID: UInt64) async throws

    /// Everything recorded for the device, oldest first.
    func requests(for deviceID: DeviceID) async -> [NetworkRequest]
    /// A snapshot, then every change, in order.
    func events(for deviceID: DeviceID) -> AsyncStream<NetworkEvent>
    /// Nil when the request has no such body (or is no longer recorded).
    func body(_ part: NetworkBodyPart, of requestID: NetworkRequest.ID) async throws -> NetworkBody?
    func clear(deviceID: DeviceID) async

    /// Writes the device's requests to `file` as a HAR 1.2 document, replacing what the file holds,
    /// and returns how many it wrote. With `requestIDs`, only those. The file is incomplete until
    /// this returns, so give it a temporary one and move that into place; removing the file stops
    /// the export. Throws a `POSIXError` when the file cannot be written.
    @discardableResult
    func exportHAR(deviceID: DeviceID, requestIDs: [NetworkRequest.ID]?, to file: URL) async throws -> Int
    /// A `curl` command that repeats the request.
    func curlCommand(for requestID: NetworkRequest.ID) async throws -> String
    /// Tether's root certificate on this Mac, as a PEM file. Created on first use.
    func rootCertificateURL() async throws -> URL

    /// Slows or fails the device's traffic through its proxy, replacing any conditions before;
    /// nil (or neutral conditions) lifts them. Only while capturing: it throws otherwise, and
    /// stopping capture lifts them. Returns the status afterwards.
    @discardableResult
    func setConditions(_ conditions: NetworkConditions?, for deviceID: DeviceID) async throws -> NetworkCaptureStatus
    /// `setConditions`, only while the capture with `captureID` runs: throws, changing nothing,
    /// once it has stopped or another has started. Serialize the check with starts and stops.
    @discardableResult
    func setConditions(_ conditions: NetworkConditions?, for deviceID: DeviceID, captureID: UInt64) async throws
        -> NetworkCaptureStatus
}

/// Why `setConditions(_:for:captureID:)` changed nothing.
public let networkCaptureChanged = "The network capture changed meanwhile, so no conditions were set. Check network_status."

extension NetworkCaptureService {
    @discardableResult
    public func startCapture(on session: any DeviceSession) async throws -> NetworkCaptureStatus {
        try await startCaptureReporting(on: session).status
    }

    public func retryPendingRouteReset(deviceID: DeviceID) async throws {
        if await status(for: deviceID).routeResetPending {
            throw DeviceError.unsupported("retrying a pending proxy reset")
        }
    }

    /// Checks, then stops, without serializing the two: a service that can start captures
    /// itself implements this in one step.
    public func stopCapture(deviceID: DeviceID, captureID: UInt64) async throws {
        let current = await status(for: deviceID)
        if current.isCapturing {
            guard current.captureID == captureID else { return }
            try await stopCapture(deviceID: deviceID)
        } else if current.routeResetPending {
            try await retryPendingRouteReset(deviceID: deviceID)
        }
    }

    @discardableResult
    public func setConditions(_ conditions: NetworkConditions?, for deviceID: DeviceID, captureID: UInt64) async throws
        -> NetworkCaptureStatus
    {
        let current = await status(for: deviceID)
        guard current.isCapturing, current.captureID == captureID else {
            throw DeviceError.operationFailed(networkCaptureChanged)
        }
        return try await setConditions(conditions, for: deviceID)
    }

    @discardableResult
    public func setConditions(_ conditions: NetworkConditions?, for deviceID: DeviceID) async throws
        -> NetworkCaptureStatus
    {
        throw DeviceError.unsupported("network conditions")
    }
}

// MARK: Routing

/// Where a device should send its traffic.
public struct NetworkRoute: Hashable, Sendable {
    /// The proxy as the device reaches it, e.g. "127.0.0.1" (`NetworkRoutingSession.networkProxyHost`).
    public var proxyHost: String
    public var proxyPort: Int
    /// Tether's root certificate on this Mac, as a PEM file.
    public var certificateURL: URL

    public init(proxyHost: String, proxyPort: Int, certificateURL: URL) {
        self.proxyHost = proxyHost
        self.proxyPort = proxyPort
        self.certificateURL = certificateURL
    }
}

/// A session whose device Tether can put on a proxy without anyone touching the device. The
/// proxy listens on this Mac's loopback interface only.
public protocol NetworkRoutingSession: DeviceSession {
    /// This Mac's loopback interface as the device reaches it: "127.0.0.1" for a simulator, which
    /// shares the Mac's network, and "10.0.2.2" for an Android emulator.
    var networkProxyHost: String { get }

    /// The designated capture proxy port on this Mac's loopback for a restricted emulator
    /// or sandboxed simulator. The proxy must refuse loopback destinations.
    /// Nil for a device that reaches any port.
    var networkProxyPort: UInt16? { get }

    /// After `setNetworkRoute` put the device on a route: the one step a person must still do on
    /// the device before HTTPS can be read, in one sentence, when the session could not trust the
    /// certificate itself. Nil when there is none.
    var networkCertificateStep: String? { get }

    /// Trusts the route's certificate on the device and sends its apps' traffic through the
    /// route's proxy. Nil takes the device off the proxy; the certificate stays trusted.
    ///
    /// Which apps follow the route, and what happens when the proxy stops, depends on the platform:
    /// - Simulators: the simulator's system proxy covers new connections from apps that follow it,
    ///   including Safari and web views. Clearing the route restores the previous proxy settings.
    ///   If the runtime disallows the change, only URLSession in newly launched apps is routed;
    ///   those apps connect directly when the proxy stops listening.
    /// - Android emulators: the route is Android's global HTTP proxy setting, which every app that
    ///   follows the system proxy uses from its next connection, also apps already running. Android
    ///   does not fall back to a direct connection, so the session takes the setting off whenever
    ///   the proxy goes (here, and when it opens and finds a route left behind whose proxy no
    ///   longer listens).
    func setNetworkRoute(_ route: NetworkRoute?) async throws
}

extension NetworkRoutingSession {
    public var networkProxyHost: String { "127.0.0.1" }
    public var networkProxyPort: UInt16? { nil }
    public var networkCertificateStep: String? { nil }
}

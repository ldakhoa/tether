import Foundation

// Network capture: a device's HTTP and HTTPS traffic, recorded by a proxy Tether runs on this
// Mac. The window's Network tab and the agent tools share one `NetworkCaptureService`, so what
// an agent captures shows in the window and the other way round.
//
// HTTPS is read by answering with certificates signed by a root certificate Tether creates on
// this Mac. A device has to trust that root, and has to send its traffic to the proxy:
// - Simulators: Tether does both (`NetworkRoutingSession`).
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
        finishedAt: Date? = nil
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

    /// The response's media type without parameters, lowercased, e.g. "application/json".
    public var responseMediaType: String? {
        responseHeader("Content-Type")?
            .split(separator: ";", maxSplits: 1).first
            .map { $0.trimmingCharacters(in: .whitespaces).lowercased() }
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

// MARK: Capture status

public struct NetworkCaptureStatus: Hashable, Sendable {
    public enum Routing: String, Sendable, Codable {
        /// Tether puts the device on the proxy and trusts the certificate itself (simulators).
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
    public var routing: Routing
    /// This Mac as the device reaches it, while capturing: "127.0.0.1" for a simulator, the
    /// Mac's address on the local network for a phone.
    public var proxyHost: String?
    public var proxyPort: Int?
    /// Where the device downloads Tether's root certificate while capturing, e.g.
    /// "http://192.168.1.20:9090/". Nil with automatic routing.
    public var certificateDownloadURL: URL?
    /// True once the device has sent anything through the proxy since capture started.
    public var hasSeenTraffic: Bool
    /// True once the device has fetched the root certificate from `certificateDownloadURL`
    /// since capture started. It says nothing about whether the certificate was then installed.
    public var hasDownloadedCertificate: Bool
    public var certificateTrust: CertificateTrust

    public init(
        deviceID: DeviceID,
        isCapturing: Bool = false,
        routing: Routing = .manual,
        proxyHost: String? = nil,
        proxyPort: Int? = nil,
        certificateDownloadURL: URL? = nil,
        hasSeenTraffic: Bool = false,
        hasDownloadedCertificate: Bool = false,
        certificateTrust: CertificateTrust = .unknown
    ) {
        self.deviceID = deviceID
        self.isCapturing = isCapturing
        self.routing = routing
        self.proxyHost = proxyHost
        self.proxyPort = proxyPort
        self.certificateDownloadURL = certificateDownloadURL
        self.hasSeenTraffic = hasSeenTraffic
        self.hasDownloadedCertificate = hasDownloadedCertificate
        self.certificateTrust = certificateTrust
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
    /// Stops the device's proxy and, with automatic routing, takes the device off it. What was
    /// recorded stays until `clear`.
    func stopCapture(deviceID: DeviceID) async throws

    /// Everything recorded for the device, oldest first.
    func requests(for deviceID: DeviceID) async -> [NetworkRequest]
    /// A snapshot, then every change, in order.
    func events(for deviceID: DeviceID) -> AsyncStream<NetworkEvent>
    /// Nil when the request has no such body (or is no longer recorded).
    func body(_ part: NetworkBodyPart, of requestID: NetworkRequest.ID) async throws -> NetworkBody?
    func clear(deviceID: DeviceID) async

    /// The device's requests as a HAR 1.2 file. With `requestIDs`, only those.
    func exportHAR(deviceID: DeviceID, requestIDs: [NetworkRequest.ID]?) async throws -> Data
    /// A `curl` command that repeats the request.
    func curlCommand(for requestID: NetworkRequest.ID) async throws -> String
    /// Tether's root certificate on this Mac, as a PEM file. Created on first use.
    func rootCertificateURL() async throws -> URL
}

// MARK: Routing

/// Where a device should send its traffic.
public struct NetworkRoute: Hashable, Sendable {
    /// The proxy as the device reaches it, e.g. "127.0.0.1".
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

/// A session whose device Tether can put on a proxy without anyone touching the device.
public protocol NetworkRoutingSession: DeviceSession {
    /// Trusts the route's certificate on the device and sends the traffic of apps started from
    /// now on through its proxy. Nil takes the device off the proxy; the certificate stays
    /// trusted.
    ///
    /// Apps launched while the route is on are routed. They use the proxy while it accepts
    /// connections and connect directly while it does not, so stopping the proxy does not cut
    /// them off; new connections use the proxy again once it listens on the same address. An
    /// open HTTPS connection that was made directly stays direct until it closes. Apps that were
    /// already running when the route was set are not routed until they are relaunched.
    func setNetworkRoute(_ route: NetworkRoute?) async throws
}

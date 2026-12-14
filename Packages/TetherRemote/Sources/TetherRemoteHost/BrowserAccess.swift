#if os(macOS)
import Foundation
import Network
import TetherRemoteKit

/// Whether a web browser can reach remote control: on this Mac, or from another machine through
/// an SSH forward or a reverse proxy that the person runs and that forwards to the page's port.
///
/// Browser access is optional and separate from the listener iPhones and iPads use: it failing
/// (most often because another program has the page's port) leaves `RemoteServerStatus` running.
public enum BrowserAccessStatus: Sendable, Equatable {
    /// Not asked for (the server was made without a `browserPort`), or the server is stopped.
    case off
    case starting
    /// Serving the web client at `pageURL`. The page opens a WebSocket to its own address at
    /// `/ws` and speaks the remote protocol inside it.
    case running(pageURL: URL)
    /// The page or WebSocket listener could not start or stopped working; the message says why.
    /// Calling `start()` again tries again.
    case failed(String)

    public var isRunning: Bool {
        if case .running = self { true } else { false }
    }
}

/// Whether other machines can open the page over HTTPS: on the local network
/// (`RemoteControlServer.setAllowsBrowserNetwork(_:)`), on a Tailscale tailnet
/// (`setAllowsTailscale(_:)`), or both, which the person turns on separately. It needs browser
/// access running, and failing leaves browser access on this Mac as it is.
public enum BrowserNetworkStatus: Sendable, Equatable {
    /// Neither is allowed, or browser access is not running.
    case off
    case starting
    case running(BrowserNetworkAccess)
    /// The certificate could not be made or the port could not be used; the message says why.
    /// Allowing it again, or starting the server again, tries again.
    case failed(String)

    public var isRunning: Bool {
        if case .running = self { true } else { false }
    }
}

/// How other machines reach the page while that runs.
public struct BrowserNetworkAccess: Sendable, Equatable {
    /// The HTTPS port.
    public var port: UInt16
    /// While the local network is allowed: `https://<name>.local:<port>/` first, then the same with
    /// each of the Mac's IPv4 addresses on the local network, for devices that do not resolve
    /// `.local` names. Refreshed as they change.
    public var pageURLs: [URL]
    /// While Tailscale is allowed: `https://<MagicDNS name>:<port>/` when the name is known, then
    /// the same with each of the Mac's tailnet IPv4 addresses. Empty while the Mac is on no
    /// tailnet. Refreshed as they change.
    public var tailnetPageURLs: [URL]
    /// The SHA-256 fingerprint of the certificate the page is served with, as browsers show it
    /// (upper-case hex pairs separated by spaces). The browser warns about the certificate the
    /// first time; the person compares this with the fingerprint on its warning page.
    public var certificateFingerprint: String
    /// The fingerprint of the certificate this one replaced since the server started, when it had
    /// to be made again (the Mac was renamed, or Tailscale gave it a name the old one did not
    /// cover). Browsers that accepted the old one warn again.
    public var replacedFingerprint: String?

    public init(
        port: UInt16, pageURLs: [URL], tailnetPageURLs: [URL] = [], certificateFingerprint: String, replacedFingerprint: String? = nil
    ) {
        self.port = port
        self.pageURLs = pageURLs
        self.tailnetPageURLs = tailnetPageURLs
        self.certificateFingerprint = certificateFingerprint
        self.replacedFingerprint = replacedFingerprint
    }

    /// The address to show first: on the local network, else on the tailnet.
    public var pageURL: URL? { pageURLs.first ?? tailnetPageURLs.first }

    /// The address to show first for machines on the tailnet.
    public var tailnetPageURL: URL? { tailnetPageURLs.first }
}

/// The rules that keep browser access to this Mac: both listeners take connections only on the
/// loopback interface and only from loopback addresses (an SSH forward or a reverse proxy on this
/// Mac connects from there too); the page server answers only under the host names
/// `BrowserHosts` allows and relays a WebSocket upgrade only from the page's own origin; and the
/// internal WebSocket listener takes only upgrades the page server relayed. When the person allows
/// the local network or Tailscale, a second page server listens on every interface, over TLS 1.3
/// with Tether's own certificate, takes connections only from the peers `NetworkReach` admits and
/// answers only under this Mac's own names. None of this is authentication: a browser still pairs with a code and
/// proves its key like any other client.
enum BrowserAccess {
    /// The largest WebSocket message the host accepts from a browser. Protocol frames are at most
    /// 64 KiB, so this leaves room for a browser that batches several into one message.
    static let maxIncomingMessage = 1024 * 1024

    /// `http://localhost:<port>/`.
    static func pageURL(port: UInt16) -> URL {
        URL(string: "http://localhost:\(port)/")!
    }

    /// `http://localhost:<port>/#pair=<code>`. The fragment never leaves the browser, so the code
    /// is not sent over the network; the page reads it and pairs.
    static func pairingURL(page: URL, code: String) -> URL {
        var components = URLComponents(url: page, resolvingAgainstBaseURL: false)!
        components.fragment = "pair=\(code)"
        return components.url!
    }

    /// A new secret for the page server to prove a relayed upgrade came through it.
    static func makeRelayToken() -> String {
        var generator = SystemRandomNumberGenerator()
        return (0..<4).map { _ in String(format: "%016llx", generator.next() as UInt64) }.joined()
    }

    /// True for 127.0.0.0/8, `::1` and IPv4-mapped loopback addresses. Stricter than
    /// `remoteIsLocalNetworkAddress`, which also admits the local network.
    static func isLoopbackAddress(_ address: String) -> Bool {
        let trimmed = address.trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        let host = trimmed.split(separator: "%", maxSplits: 1).first.map(String.init) ?? trimmed
        // The whole of 127.0.0.0/8 is loopback, not only 127.0.0.1.
        func isLoopback(_ v4: IPv4Address) -> Bool { v4.rawValue.first == 127 }
        if let v4 = IPv4Address(host) { return isLoopback(v4) }
        if let v6 = IPv6Address(host) {
            if v6.isLoopback { return true }
            if v6.isIPv4Mapped, let mapped = v6.asIPv4 { return isLoopback(mapped) }
        }
        return false
    }

    /// The peer's IP address of an accepted connection, without the port.
    static func remoteAddress(of connection: NWConnection) -> String? {
        let endpoint = connection.currentPath?.remoteEndpoint ?? connection.endpoint
        guard case .hostPort(let host, _) = endpoint else { return nil }
        return switch host {
        case .ipv4(let address): "\(address)"
        case .ipv6(let address): "\(address)"
        case .name(let name, _): name
        @unknown default: nil
        }
    }

    /// The address an accepted connection arrived on, without the port, when the system says.
    static func localAddress(of connection: NWConnection) -> String? {
        guard case .hostPort(let host, _) = connection.currentPath?.localEndpoint else { return nil }
        return switch host {
        case .ipv4(let address): "\(address)"
        case .ipv6(let address): "\(address)"
        case .name: nil
        @unknown default: nil
        }
    }

    /// Plain TCP on the loopback interface only.
    static func loopbackParameters() -> NWParameters {
        let tcp = NWProtocolTCP.Options()
        tcp.noDelay = true
        let parameters = NWParameters(tls: nil, tcp: tcp)
        parameters.requiredInterfaceType = .loopback
        parameters.acceptLocalOnly = true
        return parameters
    }

    /// TLS 1.3 (only) with `identity`, offering HTTP/1.1, for the local network page server.
    static func tlsOptions(identity: SecIdentity) throws -> NWProtocolTLS.Options {
        guard let secIdentity = sec_identity_create(identity) else {
            throw BrowserCertificate.Failure(message: "The certificate could not be used for TLS.")
        }
        let tls = NWProtocolTLS.Options()
        let options = tls.securityProtocolOptions
        sec_protocol_options_set_local_identity(options, secIdentity)
        sec_protocol_options_set_min_tls_protocol_version(options, .TLSv13)
        sec_protocol_options_add_tls_application_protocol(options, "http/1.1")
        return tls
    }

    /// TCP with `tls` on every interface, for the network page server. With `acceptLocalOnly` the
    /// system refuses routed peers; without it (Tailscale is allowed, and tailnet peers are
    /// routed) `NetworkReach.admits` does that for local peers.
    static func networkParameters(tls: NWProtocolTLS.Options, acceptLocalOnly: Bool) -> NWParameters {
        let tcp = NWProtocolTCP.Options()
        tcp.noDelay = true
        let parameters = NWParameters(tls: tls, tcp: tcp)
        parameters.acceptLocalOnly = acceptLocalOnly
        return parameters
    }

    /// TCP with `NWProtocolWebSocket` on top, on the loopback interface only. The upgrade is
    /// refused unless it carries `token` in `WebSocketUpstream.tokenHeader`, which only the page
    /// server adds, after checking `Host` and `Origin`: a browser pointed straight at this
    /// listener's port gets nowhere. No subprotocol is negotiated; the page must open the socket
    /// without one.
    static func webSocketParameters(token: String, queue: DispatchQueue) -> NWParameters {
        let webSocket = NWProtocolWebSocket.Options(.version13)
        webSocket.autoReplyPing = true
        webSocket.maximumMessageSize = maxIncomingMessage
        webSocket.setClientRequestHandler(queue) { _, headers in
            let tokens = headers.filter { $0.name.caseInsensitiveCompare(WebSocketUpstream.tokenHeader) == .orderedSame }.map(\.value)
            guard tokens.count == 1, let presented = tokens.first, Self.constantTimeEqual(presented, token) else {
                return NWProtocolWebSocket.Response(status: .reject, subprotocol: nil)
            }
            return NWProtocolWebSocket.Response(status: .accept, subprotocol: nil)
        }
        let parameters = loopbackParameters()
        parameters.serviceClass = .interactiveVideo
        parameters.defaultProtocolStack.applicationProtocols.insert(webSocket, at: 0)
        return parameters
    }

    /// Compares without returning early, so timing says nothing about the secret.
    static func constantTimeEqual(_ lhs: String, _ rhs: String) -> Bool {
        let a = Array(lhs.utf8)
        let b = Array(rhs.utf8)
        guard a.count == b.count else { return false }
        return zip(a, b).reduce(UInt8(0)) { $0 | ($1.0 ^ $1.1) } == 0
    }

    /// Starts `listener` on `queue` and returns once it is ready. Throws if it fails, is cancelled
    /// or has to wait first (on the loopback interface that means the port is unusable). If it
    /// fails after it was ready, `onFailure` runs with the reason.
    static func start(
        _ listener: NWListener, queue: DispatchQueue, onFailure: @escaping @Sendable (String) -> Void
    ) async throws {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            let once = OnceFlag()
            listener.stateUpdateHandler = { newState in
                switch newState {
                case .ready:
                    if once.claim() { continuation.resume() }
                case .failed(let error), .waiting(let error):
                    if once.claim() {
                        listener.cancel()
                        continuation.resume(throwing: RemoteServerError.listenerFailed(error.localizedDescription))
                    } else {
                        listener.cancel()
                        onFailure(error.localizedDescription)
                    }
                case .cancelled:
                    if once.claim() { continuation.resume(throwing: RemoteServerError.notRunning) }
                default:
                    break
                }
            }
            listener.start(queue: queue)
        }
    }
}

/// What the page reads from `/config.json` to connect.
struct BrowserConfig: Codable, Equatable {
    struct Versions: Codable, Equatable {
        var min: Int
        var max: Int
    }

    var hostId: String
    var hostName: String
    /// The remote protocol versions the host speaks.
    var versions: Versions
    var streamSizes: BrowserVideoSettings.Sizes?
}
#endif

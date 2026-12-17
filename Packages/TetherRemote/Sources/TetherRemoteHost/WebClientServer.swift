#if os(macOS)
import Foundation
import Network
import Synchronization
import TetherRemoteKit

/// Where the page server hands WebSocket upgrades: the internal WebSocket listener's loopback
/// port, and the secret the relayed request carries so that listener knows it came through here.
struct WebSocketUpstream: Sendable {
    /// The request header carrying `token`. A client's own header of this name is removed.
    static let tokenHeader = "Tether-Relay-Token"

    var port: NWEndpoint.Port
    var token: String
}

/// A small HTTP/1.1 server for the web client: its static files, and the WebSocket at `/ws`, all
/// on one port so that a single forwarded port (an SSH forward, a reverse proxy) carries
/// everything.
///
/// It runs in one of two scopes (`Scope`): plain HTTP on the loopback interface, or HTTPS with
/// Tether's own certificate on every interface, for other machines on the local network. Both
/// answer the same requests; they differ in who may connect and in the `Host` and `Origin` rules.
///
/// It answers GET and HEAD for files inside `root` and nothing else: no directory listings, no
/// paths that leave the folder, no hidden files. `/` is `index.html`, and `/config.json` is made
/// on each request by the `config` closure. Each such connection carries one request and closes.
///
/// `root` is the page as `Packages/TetherRemote/Web` builds it: `index.html`, and everything else
/// under `assets/` with a hash of its contents in its name. Those files never change under their
/// name, so browsers may keep them for a year without asking again (`immutable`); `index.html` and
/// `/config.json` are checked on every load (`no-cache`), and errors are not kept at all. A file
/// with a `.br` or `.gz` copy beside it (written by the build) is sent compressed when the
/// request's `Accept-Encoding` allows, which matters when the page comes through an SSH forward.
///
/// `GET /downloads/<reference>` sends a file the host made for one browser connection, a finished
/// recording, which `downloads` gave that connection the reference for (see `BrowserDownloads`).
/// The reference is good once; the file is streamed from disk in pieces, never read whole.
///
/// `GET /ws` with `Upgrade: websocket` is not answered here: the server checks it, then opens a
/// loopback connection to the WebSocket listener (`upstream`), replays the request there with the
/// relay token added, and pipes bytes both ways until either side closes (`ByteRelay`). The
/// WebSocket protocol itself, message limits and the binary-only rule stay with that listener.
///
/// Every request's `Host`, and an upgrade's `Origin`, must pass the rules in `BrowserHosts` for
/// the scope, with the extra names in `policy`; anything else gets 403. That keeps out web pages
/// that point their own host name at this Mac (DNS rebinding) and pages of other origins.
final class WebClientServer: Sendable {
    /// Who can reach the server, and under which names.
    enum Scope: Sendable {
        /// Plain HTTP on the loopback interface, from loopback addresses only. `Host` and `Origin`
        /// follow `BrowserHosts.allowedHost` and `isAllowedOrigin`.
        case loopback
        /// HTTPS on every interface, for other machines on the local network, on a Tailscale
        /// tailnet or both: `reach` says which and under which names, and is read for every
        /// connection and request (see `NetworkReach`). `Host` and `Origin` follow
        /// `BrowserHosts.allowedNetworkHost` and `isAllowedNetworkOrigin`. The system refuses
        /// routed peers itself when `acceptsLocalOnly` was true at the start; a change of
        /// permissions needs a new server.
        case network(tls: NWProtocolTLS.Options, reach: @Sendable () -> NetworkReach)
    }

    /// The most connections still sending their request (or, over HTTPS, still in the TLS
    /// handshake) at once; more are closed at once. Relayed WebSockets do not count.
    static let maxPendingConnections = 32
    /// The most of those one address other than this Mac's may hold, so that a single machine on
    /// the network cannot keep everyone else out by connecting and sending nothing. Browsers open
    /// at most six connections to a host at a time.
    static let maxPendingConnectionsPerAddress = 8
    /// The most a request line and its headers may take.
    static let maxRequestHeaderBytes = 16 * 1024
    /// How long a client has to send its request.
    static let readTimeout: Duration = .seconds(10)
    /// The path of the WebSocket.
    static let webSocketPath = "/ws"
    /// The folder of the files with a hash of their contents in their names.
    static let hashedAssetsFolder = "assets"
    /// The caching of files under `hashedAssetsFolder`.
    static let immutableCacheControl = "public, max-age=31536000, immutable"
    /// The caching of every other file and of `/config.json`: kept, but checked before each use.
    static let revalidatedCacheControl = "no-cache"
    /// The compressed copies the build writes beside a file, by the `Content-Encoding` each
    /// stands for, in order of preference.
    static let precompressedEncodings: [(encoding: String, suffix: String)] = [("br", "br"), ("gzip", "gz")]
    /// How much of a download is read from disk and sent at a time.
    static let downloadChunkBytes = 256 * 1024

    static let contentTypes: [String: String] = [
        "html": "text/html; charset=utf-8",
        "js": "text/javascript; charset=utf-8",
        "mjs": "text/javascript; charset=utf-8",
        "css": "text/css; charset=utf-8",
        "json": "application/json",
        "wasm": "application/wasm",
        "svg": "image/svg+xml",
        "png": "image/png",
        "ico": "image/x-icon",
        "txt": "text/plain; charset=utf-8",
        "map": "application/json",
    ]

    /// The folder served, with symbolic links resolved.
    let root: URL?
    private let requestedPort: NWEndpoint.Port
    let scope: Scope
    private let policy: BrowserHostPolicy
    private let config: @Sendable () -> Data
    private let upstream: @Sendable () -> WebSocketUpstream?
    private let downloads: BrowserDownloads?
    private let queue = DispatchQueue(label: "dev.tether.remote.web", qos: .userInitiated)
    private let listener = Mutex<NWListener?>(nil)
    private let relays = Mutex<[ObjectIdentifier: ByteRelay]>([:])
    private let pending = Mutex(PendingConnections(limit: maxPendingConnections, limitPerAddress: maxPendingConnectionsPerAddress))

    /// - Parameters:
    ///   - root: the folder of the web client.
    ///   - port: the port, or `.any` for one the system chooses.
    ///   - scope: plain HTTP on loopback (the default), or HTTPS on the local network.
    ///   - policy: the extra host names allowed besides the loopback ones.
    ///   - config: the body of `/config.json`.
    ///   - upstream: where to hand WebSocket upgrades, or nil while there is nowhere (503).
    ///   - downloads: the files offered to browser connections; nil serves none.
    init(
        root: URL?, port: NWEndpoint.Port, scope: Scope = .loopback, policy: BrowserHostPolicy, config: @escaping @Sendable () -> Data,
        upstream: @escaping @Sendable () -> WebSocketUpstream?, downloads: BrowserDownloads? = nil
    ) {
        self.root = root?.resolvingSymlinksInPath().standardizedFileURL
        self.requestedPort = port
        self.scope = scope
        self.policy = policy
        self.config = config
        self.upstream = upstream
        self.downloads = downloads
    }

    /// The port it listens on, once started.
    var port: UInt16? { listener.withLock { $0?.port?.rawValue } }

    /// Starts listening and returns once ready. Throws when the port is taken. `onFailure` runs if
    /// the listener fails later.
    func start(onFailure: @escaping @Sendable (String) -> Void) async throws {
        let listener: NWListener
        do {
            let parameters = switch scope {
            case .loopback: BrowserAccess.loopbackParameters()
            case .network(let tls, let reach): BrowserAccess.networkParameters(tls: tls, acceptLocalOnly: reach().acceptsLocalOnly)
            }
            listener = try NWListener(using: parameters, on: requestedPort)
        } catch {
            throw RemoteServerError.listenerFailed(error.localizedDescription)
        }
        listener.newConnectionHandler = { [weak self] connection in
            self?.serve(connection)
        }
        self.listener.withLock { $0 = listener }
        try await BrowserAccess.start(listener, queue: queue, onFailure: onFailure)
    }

    /// Stops listening and ends every relayed WebSocket.
    func stop() {
        let listener = self.listener.withLock { listener in
            defer { listener = nil }
            return listener
        }
        listener?.stateUpdateHandler = nil
        listener?.cancel()
        let relays = self.relays.withLock { relays in
            defer { relays = [:] }
            return Array(relays.values)
        }
        for relay in relays { relay.cancel() }
    }

    // MARK: Connections

    /// Whether the peer at `address` of `connection` may connect in this scope.
    private func admits(_ address: String, on connection: NWConnection) -> Bool {
        switch scope {
        case .loopback: BrowserAccess.isLoopbackAddress(address)
        case .network(_, let reach): reach().admits(peer: address, localEndpoint: BrowserAccess.localAddress(of: connection))
        }
    }

    private func serve(_ connection: NWConnection) {
        guard let address = BrowserAccess.remoteAddress(of: connection), admits(address, on: connection) else {
            connection.cancel()
            return
        }
        // This Mac's own connections (a browser here, a reverse proxy) share one address and are
        // not limited per address.
        let limited = !BrowserAccess.isLoopbackAddress(address)
        guard pending.withLock({ $0.admit(address, limitedPerAddress: limited) }) else {
            connection.cancel()
            return
        }
        // A failed TLS handshake (plain HTTP to the HTTPS port, an old TLS version) ends the
        // connection at once instead of when the read times out. A relay installs its own handler.
        connection.stateUpdateHandler = { state in
            if case .failed = state { connection.cancel() }
        }
        connection.start(queue: queue)
        // Whichever comes first, the whole request head or the timeout, claims the connection.
        // Either way it stops counting as pending.
        let claim = OnceFlag()
        let released = OnceFlag()
        let release: @Sendable () -> Void = { [weak self] in
            if released.claim() { self?.pending.withLock { $0.release(address) } }
        }
        let seconds = Double(Self.readTimeout.components.seconds)
        queue.asyncAfter(deadline: .now() + seconds) {
            if claim.claim() { connection.cancel() }
            release()
        }
        receive(on: connection, buffer: Data(), claim: claim, release: release)
    }

    private func receive(on connection: NWConnection, buffer: Data, claim: OnceFlag, release: @escaping @Sendable () -> Void) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: Self.maxRequestHeaderBytes) { [weak self] data, _, isComplete, error in
            guard let self else {
                connection.cancel()
                return
            }
            // Runs before every way out of this read except reading on.
            var readsOn = false
            defer { if !readsOn { release() } }
            var buffer = buffer
            if let data { buffer.append(data) }
            let end = buffer.range(of: Data("\r\n\r\n".utf8))
            if let end, end.upperBound - buffer.startIndex <= Self.maxRequestHeaderBytes {
                guard claim.claim() else { return }
                let head = Data(buffer[buffer.startIndex..<end.lowerBound])
                switch self.action(forHead: head) {
                case .respond(let response):
                    self.send(response, on: connection)
                case .download(let download, let contentSecurityPolicy):
                    self.sendDownload(download, contentSecurityPolicy: contentSecurityPolicy, on: connection)
                case .relay(let replayedHead, let upstream):
                    // Bytes the client sent after the head go along; a browser sends none before
                    // the upgrade is answered.
                    self.relay(connection, to: upstream, sending: replayedHead + buffer[end.upperBound...])
                }
            } else if end != nil || buffer.count > Self.maxRequestHeaderBytes {
                guard claim.claim() else { return }
                self.send(.error(431, "Request Header Fields Too Large"), on: connection)
            } else if error != nil || isComplete {
                connection.cancel()
            } else {
                readsOn = true
                self.receive(on: connection, buffer: buffer, claim: claim, release: release)
            }
        }
    }

    private func send(_ response: HTTPResponse, on connection: NWConnection) {
        connection.send(content: response.serialized(), contentContext: .finalMessage, isComplete: true, completion: .contentProcessed { _ in
            connection.cancel()
        })
    }

    /// Sends the head, then the file in pieces of `downloadChunkBytes`, each read once the last
    /// one has gone, so a large movie is never held in memory. A client that goes away ends it.
    private func sendDownload(_ download: BrowserDownloads.Download, contentSecurityPolicy: String, on connection: NWConnection) {
        guard let file = try? FileHandle(forReadingFrom: download.file),
              let size = try? file.seekToEnd(), (try? file.seek(toOffset: 0)) != nil
        else {
            send(.error(404, "Not Found"), on: connection)
            return
        }
        var head = HTTPResponse(status: 200, reason: "OK", contentType: download.contentType, body: Data())
        head.contentLength = Int(size)
        head.contentSecurityPolicy = contentSecurityPolicy
        head.headers.append(("Content-Disposition", BrowserDownloads.contentDisposition(download.name)))
        let reader = DownloadReader(file: file, remaining: size)
        connection.send(content: head.serialized(), completion: .contentProcessed { [weak self] error in
            guard let self, error == nil else {
                reader.close()
                connection.cancel()
                return
            }
            self.sendNextPiece(of: reader, on: connection)
        })
    }

    private func sendNextPiece(of reader: DownloadReader, on connection: NWConnection) {
        guard let piece = reader.next(Self.downloadChunkBytes) else {
            reader.close()
            connection.send(content: nil, contentContext: .finalMessage, isComplete: true, completion: .contentProcessed { _ in
                connection.cancel()
            })
            return
        }
        connection.send(content: piece, completion: .contentProcessed { [weak self] error in
            guard let self, error == nil else {
                reader.close()
                connection.cancel()
                return
            }
            self.sendNextPiece(of: reader, on: connection)
        })
    }

    private func relay(_ connection: NWConnection, to upstream: WebSocketUpstream, sending initial: Data) {
        let target = RemoteChannel.outgoing(
            to: .hostPort(host: "127.0.0.1", port: upstream.port), using: BrowserAccess.loopbackParameters()
        )
        let relay = ByteRelay(client: connection, upstream: target, queue: queue) { [weak self] relay in
            _ = self?.relays.withLock { $0.removeValue(forKey: ObjectIdentifier(relay)) }
        }
        let running = listener.withLock { $0 != nil }
        guard running else {
            connection.cancel()
            return
        }
        relays.withLock { $0[ObjectIdentifier(relay)] = relay }
        relay.start(sending: initial)
    }

    // MARK: Requests

    /// What to do with a request: answer it, or relay it to the WebSocket listener.
    enum Action {
        case respond(HTTPResponse)
        /// Stream a file offered to a browser connection, under the page's policy for the host.
        case download(BrowserDownloads.Download, contentSecurityPolicy: String)
        /// `head` is the request to replay upstream, blank line included.
        case relay(head: Data, upstream: WebSocketUpstream)
    }

    /// The action for a request whose line and headers are `head` (without the blank line).
    func action(forHead head: Data) -> Action {
        guard let text = String(data: head, encoding: .utf8) else { return .respond(.error(400, "Bad Request")) }
        let lines = text.components(separatedBy: "\r\n")
        let requestLine = lines[0].split(separator: " ", omittingEmptySubsequences: false)
        guard requestLine.count == 3, requestLine[2].hasPrefix("HTTP/1.") else { return .respond(.error(400, "Bad Request")) }
        let method = String(requestLine[0])
        let target = String(requestLine[1])

        var headers: [(name: String, value: String)] = []
        for line in lines.dropFirst() {
            // Folded header lines are obsolete and a way to smuggle headers past a check.
            guard let colon = line.firstIndex(of: ":"), line.first != " ", line.first != "\t" else {
                return .respond(.error(400, "Bad Request"))
            }
            let name = line[..<colon].trimmingCharacters(in: .whitespaces)
            let value = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
            headers.append((name, value))
        }
        func values(_ name: String) -> [String] {
            headers.filter { $0.name.caseInsensitiveCompare(name) == .orderedSame }.map(\.value)
        }

        let hosts = values("Host")
        guard hosts.count == 1 else { return .respond(.error(400, "Bad Request")) }
        let extra = policy.extra
        let listeningPort = port ?? requestedPort.rawValue
        let allowedHost: BrowserHosts.Authority? = switch scope {
        case .loopback: BrowserHosts.allowedHost(hosts[0], extra: extra)
        case .network(_, let reach): BrowserHosts.allowedNetworkHost(hosts[0], port: listeningPort, reach: reach(), extra: extra)
        }
        guard let host = allowedHost else { return .respond(.error(403, "Forbidden")) }

        let path = String(target.prefix { $0 != "?" && $0 != "#" })
        if path == Self.webSocketPath {
            guard method == "GET" else { return .respond(.methodNotAllowed("GET")) }
            let upgrade = values("Upgrade").joined(separator: ",").lowercased()
            guard upgrade.split(separator: ",").contains(where: { $0.trimmingCharacters(in: .whitespaces) == "websocket" }) else {
                var response = HTTPResponse.error(426, "Upgrade Required")
                response.headers.append(("Upgrade", "websocket"))
                return .respond(response)
            }
            let originAllowed = switch scope {
            case .loopback: BrowserHosts.isAllowedOrigin(values("Origin"), host: host, extra: extra)
            case .network: BrowserHosts.isAllowedNetworkOrigin(values("Origin"), host: host, port: listeningPort)
            }
            guard originAllowed else { return .respond(.error(403, "Forbidden")) }
            guard let upstream = upstream() else { return .respond(.error(503, "Service Unavailable")) }
            var replayed = [lines[0]]
            for header in headers where header.name.caseInsensitiveCompare(WebSocketUpstream.tokenHeader) != .orderedSame {
                replayed.append("\(header.name): \(header.value)")
            }
            replayed.append("\(WebSocketUpstream.tokenHeader): \(upstream.token)")
            return .relay(head: Data((replayed.joined(separator: "\r\n") + "\r\n\r\n").utf8), upstream: upstream)
        }

        let pagePolicy: String = if case .network = scope {
            BrowserHosts.contentSecurityPolicy(host: host, extra: [], secureOnly: true)
        } else {
            BrowserHosts.contentSecurityPolicy(host: host, extra: extra)
        }
        if path.hasPrefix("/" + BrowserDownloads.pathPrefix) {
            // GET only: a HEAD would use up the reference.
            guard method == "GET" else { return .respond(.methodNotAllowed("GET")) }
            let reference = path.dropFirst(BrowserDownloads.pathPrefix.count + 1)
            guard let download = downloads?.claim(reference) else { return .respond(.error(404, "Not Found")) }
            return .download(download, contentSecurityPolicy: pagePolicy)
        }

        guard method == "GET" || method == "HEAD" else { return .respond(.methodNotAllowed("GET, HEAD")) }
        var response = file(for: target, acceptedEncodings: Self.acceptedEncodings(values("Accept-Encoding")))
        response.includesBody = method == "GET"
        response.contentSecurityPolicy = pagePolicy
        return .respond(response)
    }

    /// The content codings a request's `Accept-Encoding` values allow, lowercased: each listed one
    /// whose `q` is not zero, and `*` for any other. No header allows none (only the file itself).
    static func acceptedEncodings(_ values: [String]) -> Set<String> {
        var accepted: Set<String> = []
        for item in values.joined(separator: ",").split(separator: ",") {
            let parts = item.split(separator: ";").map { $0.trimmingCharacters(in: .whitespaces).lowercased() }
            guard let name = parts.first, !name.isEmpty else { continue }
            let refused = parts.dropFirst().contains { parameter in
                guard parameter.hasPrefix("q=") else { return false }
                return (Double(parameter.dropFirst(2)) ?? 1) <= 0
            }
            if !refused { accepted.insert(name) }
        }
        return accepted
    }

    /// The file a request target names, or an error response. `acceptedEncodings` is what
    /// `acceptedEncodings(_:)` read from the request.
    private func file(for target: String, acceptedEncodings: Set<String> = []) -> HTTPResponse {
        guard target.hasPrefix("/") else { return .error(400, "Bad Request") }
        let rawPath = String(target.prefix { $0 != "?" && $0 != "#" })
        guard let path = rawPath.removingPercentEncoding, !path.contains("\0"), !path.contains("\\") else {
            return .error(400, "Bad Request")
        }
        if path == "/config.json" {
            var response = HTTPResponse(status: 200, reason: "OK", contentType: "application/json", body: config())
            response.cacheControl = Self.revalidatedCacheControl
            return response
        }
        guard let root else { return .error(404, "Not Found") }
        let components = path == "/" ? ["index.html"] : path.dropFirst().split(separator: "/", omittingEmptySubsequences: false).map(String.init)
        // Empty, `.` and `..` components and hidden files are never served; neither are folders.
        guard components.allSatisfy({ !$0.isEmpty && !$0.hasPrefix(".") }) else { return .error(404, "Not Found") }

        let unresolved = components.reduce(root) { $0.appending(path: $1, directoryHint: .notDirectory) }
        guard let url = servableFile(unresolved, inside: root), let body = try? Data(contentsOf: url) else { return .error(404, "Not Found") }
        let type = Self.contentTypes[url.pathExtension.lowercased()] ?? "application/octet-stream"
        var response = HTTPResponse(status: 200, reason: "OK", contentType: type, body: body)
        response.cacheControl = components.count > 1 && components[0] == Self.hashedAssetsFolder
            ? Self.immutableCacheControl : Self.revalidatedCacheControl
        // Caches must keep the plain and the compressed answers apart.
        response.headers.append(("Vary", "Accept-Encoding"))
        for (encoding, suffix) in Self.precompressedEncodings
        where acceptedEncodings.contains(encoding) || acceptedEncodings.contains("*") {
            let sibling = unresolved.deletingLastPathComponent()
                .appending(path: unresolved.lastPathComponent + "." + suffix, directoryHint: .notDirectory)
            if let compressed = servableFile(sibling, inside: root), let data = try? Data(contentsOf: compressed) {
                response.body = data
                response.headers.append(("Content-Encoding", encoding))
                break
            }
        }
        return response
    }

    /// `url` with symbolic links resolved, if it is a regular file inside `root`; else nil.
    private func servableFile(_ url: URL, inside root: URL) -> URL? {
        let url = url.resolvingSymlinksInPath().standardizedFileURL
        let rootPath = root.path(percentEncoded: false)
        let prefix = rootPath.hasSuffix("/") ? rootPath : rootPath + "/"
        guard url.path(percentEncoded: false).hasPrefix(prefix),
              (try? url.resourceValues(forKeys: [.isRegularFileKey]))?.isRegularFile == true
        else { return nil }
        return url
    }
}

/// One HTTP response, with the headers every response from the page server carries.
struct HTTPResponse {
    var status: Int
    var reason: String
    var contentType: String
    var body: Data
    var includesBody = true
    /// The length to announce when the body is sent apart from the head; `body.count` otherwise.
    var contentLength: Int?
    /// Errors are never kept; `WebClientServer.file(for:)` sets the files' own rule.
    var cacheControl = "no-store"
    var headers: [(String, String)] = []
    /// The page's policy for the request's host; error responses keep the default, which allows
    /// no WebSocket beyond `'self'`.
    var contentSecurityPolicy = BrowserHosts.contentSecurityPolicy(host: nil, extra: [])

    init(status: Int, reason: String, contentType: String, body: Data) {
        self.status = status
        self.reason = reason
        self.contentType = contentType
        self.body = body
    }

    static func error(_ status: Int, _ reason: String) -> HTTPResponse {
        HTTPResponse(status: status, reason: reason, contentType: "text/plain; charset=utf-8", body: Data((reason + "\n").utf8))
    }

    static func methodNotAllowed(_ allow: String) -> HTTPResponse {
        var response = HTTPResponse.error(405, "Method Not Allowed")
        response.headers.append(("Allow", allow))
        return response
    }

    func serialized() -> Data {
        var lines = ["HTTP/1.1 \(status) \(reason)"]
        let all: [(String, String)] = [
            ("Content-Type", contentType),
            ("Content-Length", "\(contentLength ?? body.count)"),
            ("Cache-Control", cacheControl),
            ("X-Content-Type-Options", "nosniff"),
            ("Content-Security-Policy", contentSecurityPolicy),
            ("Referrer-Policy", "no-referrer"),
            ("Cross-Origin-Resource-Policy", "same-origin"),
            ("Connection", "close"),
        ] + headers
        lines += all.map { "\($0.0): \($0.1)" }
        var data = Data((lines.joined(separator: "\r\n") + "\r\n\r\n").utf8)
        if includesBody { data.append(body) }
        return data
    }
}

/// Reads a download from disk a piece at a time, at most `remaining` bytes in all: a file that grew
/// since the head was sent is cut at the length the head announced.
final class DownloadReader: Sendable {
    private let state: Mutex<(file: FileHandle?, remaining: UInt64)>

    init(file: FileHandle, remaining: UInt64) {
        state = Mutex((file, remaining))
    }

    /// The next piece of at most `count` bytes, or nil at the end or on a read error.
    func next(_ count: Int) -> Data? {
        state.withLock { state in
            guard let file = state.file, state.remaining > 0,
                  let data = try? file.read(upToCount: Int(min(UInt64(count), state.remaining))), !data.isEmpty
            else { return nil }
            state.remaining -= UInt64(data.count)
            return data
        }
    }

    func close() {
        state.withLock { state in
            try? state.file?.close()
            state.file = nil
        }
    }
}

/// Counts the connections that have not sent their request yet, in all and per peer address.
struct PendingConnections: Sendable {
    let limit: Int
    let limitPerAddress: Int
    private(set) var total = 0
    private var byAddress: [String: Int] = [:]

    init(limit: Int, limitPerAddress: Int) {
        self.limit = limit
        self.limitPerAddress = limitPerAddress
    }

    /// Counts one more connection from `address` and returns true, or returns false when that
    /// would pass the limit for all connections or, if `limitedPerAddress`, the one for the address.
    mutating func admit(_ address: String, limitedPerAddress: Bool) -> Bool {
        guard total < limit else { return false }
        let held = byAddress[address, default: 0]
        if limitedPerAddress, held >= limitPerAddress { return false }
        total += 1
        byAddress[address] = held + 1
        return true
    }

    /// Stops counting a connection `admit` counted.
    mutating func release(_ address: String) {
        guard let held = byAddress[address] else { return }
        total -= 1
        byAddress[address] = held > 1 ? held - 1 : nil
    }
}
#endif

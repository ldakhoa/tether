import Foundation
import Network
import Synchronization
import TetherCore
import TetherCoreTesting
import Testing
import TetherRemoteKit
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// A host with browser access on an ephemeral port, serving a web folder made for the test, with
/// fake devices behind it.
struct BrowserLoopback {
    let registry: DeviceRegistry
    let server: RemoteControlServer
    let folder: URL
    let webRoot: URL
    let httpPort: UInt16
    let credentials: ClientCredentials

    init(
        browserPort: NWEndpoint.Port = .any, allowedHosts: [String] = [], allowsBrowserNetwork: Bool = false,
        browserNetworkPort: NWEndpoint.Port = .any, localHostName: (@Sendable () -> String?)? = nil,
        store: any RemoteSecureStore = MemorySecureStore(), toolRunner: (any RemoteToolRunner)? = nil,
        agents: AgentActivityFeed? = nil, allowsTailscale: Bool = false, tailnet: TailnetNameResolver? = nil,
        devices: [DeviceDescriptor]? = nil, deviceSessions: DeviceSessions? = nil, allowsSimulatorNetwork: Bool = false,
        backend: (any DeviceBackend)? = nil, disk: DiskFloor? = nil,
        environment: [String: String] = ProcessInfo.processInfo.environment,
        log: @escaping @Sendable (String) -> Void = { _ in }, logsStreamStatistics: Bool = false
    ) async throws {
        registry = DeviceRegistry(backends: [backend ?? FakeBackend(devices: devices)], disk: disk)
        await registry.start()
        await registry.refresh()

        folder = FileManager.default.temporaryDirectory.appending(path: "BrowserAccessTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        webRoot = folder.appending(path: "web", directoryHint: .isDirectory)
        let files: [String: String] = [
            "index.html": "<!DOCTYPE html><title>Test</title>",
            "app.js": "console.log('test')",
            "style.css": "body {}",
            "pkg/client_bg.wasm": "\0asm",
            "pkg/client.js": "export {}",
            ".hidden": "hidden",
            // As the build writes them: hashed names under assets/, compressed copies beside some.
            "assets/index-AbC123.js": "plain script",
            "assets/index-AbC123.js.br": "brotli script",
            "assets/index-AbC123.js.gz": "gzip script",
            "assets/index-AbC123.css": "plain style",
            "assets/index-AbC123.css.gz": "gzip style",
        ]
        for (path, contents) in files {
            let url = webRoot.appending(path: path)
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data(contents.utf8).write(to: url)
        }
        // Next to the web folder, never to be served.
        try Data("secret".utf8).write(to: folder.appending(path: "secret.txt"))

        server = try RemoteControlServer(
            registry: registry, store: store, hostName: "Test Mac", advertises: false, browserPort: browserPort, webRoot: webRoot,
            browserAllowedHosts: allowedHosts, allowsBrowserNetwork: allowsBrowserNetwork, browserNetworkPort: browserNetworkPort,
            allowsTailscale: allowsTailscale, localHostName: localHostName ?? { "test-mac.local" }, toolRunner: toolRunner,
            agents: agents, deviceSessions: deviceSessions, allowsSimulatorNetwork: allowsSimulatorNetwork,
            log: log, logsStreamStatistics: logsStreamStatistics, environment: environment
        )
        server.useTailnetResolver(tailnet ?? .fake(addresses: []))
        try await server.start()
        guard case .running(let pageURL) = server.browserStatus, let port = pageURL.port else {
            throw TestFailure("browser access did not start: \(server.browserStatus)")
        }
        httpPort = UInt16(port)
        credentials = try ClientCredentials(store: MemorySecureStore(), deviceName: "Test Browser")
    }

    var origin: String { "http://localhost:\(httpPort)" }

    func cleanUp() {
        server.stop()
        try? FileManager.default.removeItem(at: folder)
    }

    /// A client channel to the page's WebSocket at `ws://localhost:<port>/ws` (the page's own
    /// port unless another is given), sending `origin` as a browser would.
    func webSocketChannel(origin: String?, port: UInt16? = nil) -> RemoteChannel {
        BrowserLoopback.webSocketChannel(url: URL(string: "ws://localhost:\(port ?? httpPort)/ws")!, origin: origin)
    }

    static func webSocketChannel(url: URL, origin: String?) -> RemoteChannel {
        let options = NWProtocolWebSocket.Options(.version13)
        options.autoReplyPing = true
        if let origin { options.setAdditionalHeaders([("Origin", origin)]) }
        let parameters = NWParameters(tls: nil, tcp: NWProtocolTCP.Options())
        parameters.defaultProtocolStack.applicationProtocols.insert(options, at: 0)
        let connection = NWConnection(to: .url(url), using: parameters)
        return RemoteChannel(connection: connection, framing: .webSocket)
    }

    /// Pairs a new client through the WebSocket at `port` and returns its session.
    func pairedSession(port: UInt16? = nil, origin: String? = nil, member: FleetMember? = nil) async throws -> RemoteSession {
        guard case .open(let code, _, _, _) = try server.beginPairing(member: member) else { throw TestFailure("pairing did not open") }
        let port = port ?? httpPort
        let connection = try RemoteClientConnection.pair(config: credentials.config, code: code)
        do {
            return try await RemoteSession.open(
                endpoint: .hostPort(host: "127.0.0.1", port: NWEndpoint.Port(rawValue: port)!),
                connection: connection, credentials: credentials, timeout: .seconds(10),
                channel: webSocketChannel(origin: origin ?? "http://localhost:\(port)", port: port)
            )
        } catch RemoteSessionError.timedOut {
            throw TestFailure("Timed out waiting for the pairing handshake after opening the WebSocket.")
        } catch ChannelError.timedOut {
            throw TestFailure("Timed out opening the loopback WebSocket before pairing.")
        }
    }

    /// The status a raw WebSocket upgrade request to the page server gets, read from its first
    /// line: 101 when the upgrade went through to the WebSocket listener.
    func upgradeStatus(host: String, origin: String?, port: UInt16? = nil, path: String = "/ws") async throws -> Int {
        var request = "GET \(path) HTTP/1.1\r\nHost: \(host)\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
        request += "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n"
        if let origin { request += "Origin: \(origin)\r\n" }
        return try await HTTPReply.status(of: request + "\r\n", port: port ?? httpPort)
    }

    /// One raw HTTP request to the page server.
    func http(_ request: String) async throws -> HTTPReply {
        try await HTTPReply.fetch(request, port: httpPort)
    }

    func get(_ target: String, host: String? = nil, acceptEncoding: String? = nil, method: String = "GET") async throws -> HTTPReply {
        let encoding = acceptEncoding.map { "Accept-Encoding: \($0)\r\n" } ?? ""
        return try await http("\(method) \(target) HTTP/1.1\r\nHost: \(host ?? "localhost:\(httpPort)")\r\n\(encoding)\r\n")
    }
}

struct HTTPReply {
    var status: Int
    var headers: [String: String]
    var body: Data

    var text: String { String(decoding: body, as: UTF8.self) }

    /// Sends `request` and reads only the status line, without waiting for the connection to end.
    static func status(of request: String, port: UInt16, using parameters: NWParameters = .tcp) async throws -> Int {
        let channel = RemoteChannel(connection: NWConnection(host: "127.0.0.1", port: NWEndpoint.Port(rawValue: port)!, using: parameters))
        try await channel.start(timeout: .seconds(5))
        defer { channel.close() }
        channel.send(Data(request.utf8))
        var data = Data()
        for try await chunk in channel.incoming() {
            data.append(chunk)
            if data.range(of: Data("\r\n".utf8)) != nil { break }
        }
        let line = String(decoding: data, as: UTF8.self).components(separatedBy: "\r\n")[0].split(separator: " ")
        guard line.count >= 2, let status = Int(line[1]) else { throw TestFailure("no status line in \(data.count) bytes") }
        return status
    }

    static func fetch(_ request: String, port: UInt16, using parameters: NWParameters = .tcp) async throws -> HTTPReply {
        let channel = RemoteChannel(connection: NWConnection(host: "127.0.0.1", port: NWEndpoint.Port(rawValue: port)!, using: parameters))
        try await channel.start(timeout: .seconds(5))
        defer { channel.close() }
        channel.send(Data(request.utf8))
        var data = Data()
        for try await chunk in channel.incoming() { data.append(chunk) }
        guard let end = data.range(of: Data("\r\n\r\n".utf8)) else { throw TestFailure("no response head in \(data.count) bytes") }
        let lines = String(decoding: data[data.startIndex..<end.lowerBound], as: UTF8.self).components(separatedBy: "\r\n")
        let statusLine = lines[0].split(separator: " ")
        guard statusLine.count >= 2, let status = Int(statusLine[1]) else { throw TestFailure("bad status line \(lines[0])") }
        var headers: [String: String] = [:]
        for line in lines.dropFirst() {
            guard let colon = line.firstIndex(of: ":") else { continue }
            headers[line[..<colon].lowercased()] = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
        }
        return HTTPReply(status: status, headers: headers, body: Data(data[end.upperBound...]))
    }
}

@Suite(.serialized, .timeLimit(.minutes(1)))
struct BrowserAccessTests {
    // MARK: WebSocket

    /// The page and its WebSocket share one port: pairing, the device list and video all go
    /// through `/ws` on the page's port.
    @Test func pairsAndListsDevicesOverWebSocketOnThePagesPort() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }
        #expect(session.mac.id == loop.server.hostID)
        try await eventually("the Mac to list the browser") { loop.server.pairedClients.map(\.name) == ["Test Browser"] }

        var updates = session.deviceUpdates().makeAsyncIterator()
        var devices = await updates.next() ?? []
        while devices.isEmpty { devices = await updates.next() ?? [] }
        #expect(Set(devices.map(\.id)) == ["FAKE-IPHONE", "FAKE-IPAD", "FAKE-PHONE"])

        // Requests and replies cross in both directions, video included.
        let stream = try await session.startStream(deviceID: "FAKE-IPHONE", maxFPS: 30)
        var events = stream.events.makeAsyncIterator()
        var gotFrame = false
        while !gotFrame, let event = await events.next() {
            if case .frame = event { gotFrame = true }
        }
        #expect(gotFrame)
        try await eventually("the Mac to show the browser connected") {
            if case .running(_, let connected) = loop.server.status { return connected == ["Test Browser"] }
            return false
        }
    }

    /// The page draws each device in its own model and finish, so it learns them before the list.
    @Test func saysWhatDevicesLookLikeBeforeListingThem() async throws {
        var phone = FakeBackend.sampleDevices()[0]
        phone.enclosureColor = "8"
        var plain = FakeBackend.sampleDevices()[1]
        plain.modelIdentifier = nil
        let backend = FakeBackend(devices: [phone, plain])
        let loop = try await BrowserLoopback(backend: backend)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }

        func looks(_ color: String) -> [RemoteDeviceAppearance] {
            [RemoteDeviceAppearance(deviceId: phone.id.rawValue, modelIdentifier: phone.modelIdentifier, enclosureColor: color)]
        }
        _ = session.deviceUpdates()
        try await eventually("the device list") { session.core.devices.latest?.count == 2 }
        #expect(session.core.deviceAppearances.latest == looks("8"))

        // Neither a new name nor a new order is a new look.
        var updates = session.core.deviceAppearances.stream().makeAsyncIterator()
        #expect(await updates.next() == looks("8"))
        phone.name = "Renamed"
        backend.setDevices([plain, phone])
        await loop.registry.refresh()
        try await eventually("the new name") {
            session.core.devices.latest?.contains { $0.name == "Renamed" } == true
        }
        phone.enclosureColor = "9"
        backend.setDevices([plain, phone])
        await loop.registry.refresh()
        #expect(await updates.next() == looks("9"))
    }

    /// Exercise the same reversal as a page request followed by the private
    /// WebSocket relay. The second listener occupies the first client's port
    /// while the original page listener is still live.
    @Test func relayCanDialAFormerClientPort() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }
        let page = try #require(NWEndpoint.Port(rawValue: loop.httpPort))
        let first = RemoteChannel(connection: NWConnection(host: "127.0.0.1", port: page, using: .tcp))
        try await first.start(timeout: .seconds(5))
        defer { first.close() }
        guard case .hostPort(_, let source) = first.connection.currentPath?.localEndpoint else {
            throw TestFailure("missing loopback source port")
        }
        first.send(Data("GET / HTTP/1.1\r\nHost: localhost:\(page)\r\n\r\n".utf8))
        var response = Data()
        for try await bytes in first.incoming() { response.append(bytes) }
        #expect(response.starts(with: "HTTP/1.1 200".utf8))
        first.close()
        try await eventually("the page client to close") { first.connection.state == .cancelled }

        let queue = DispatchQueue(label: "dev.tether.tests.relay")
        let next = try NWListener(using: BrowserAccess.loopbackParameters(), on: source)
        defer { next.cancel() }
        next.newConnectionHandler = { connection in
            connection.start(queue: queue)
            connection.send(content: Data([42]), contentContext: .finalMessage, isComplete: true,
                            completion: .contentProcessed { _ in connection.cancel() })
        }
        try await BrowserAccess.start(next, queue: queue) { message in Issue.record("\(message)") }
        let endpoint = NWEndpoint.hostPort(host: "127.0.0.1", port: source)
        let relay = RemoteChannel(connection: RemoteChannel.outgoing(to: endpoint, using: BrowserAccess.loopbackParameters()))
        try await relay.start(timeout: .seconds(5))
        defer { relay.close() }
        var received = Data()
        for try await bytes in relay.incoming() { received.append(bytes) }
        #expect(received == Data([42]))
    }

    /// What an SSH forward looks like to the Mac: a loopback connection from another port, with
    /// `Host` and `Origin` naming `localhost` at that other port.
    @Test func worksThroughATCPRelayOnAnotherPort() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }
        let relay = try await TCPForward(to: loop.httpPort)
        defer { relay.stop() }
        #expect(relay.port != loop.httpPort)

        let page = try await HTTPReply.fetch("GET / HTTP/1.1\r\nHost: localhost:\(relay.port)\r\n\r\n", port: relay.port)
        #expect(page.status == 200)
        #expect(page.headers["content-security-policy"]?.contains("ws://localhost:\(relay.port) wss://localhost:\(relay.port)") == true)

        let session = try await loop.pairedSession(port: relay.port)
        defer { session.close() }
        var updates = session.deviceUpdates().makeAsyncIterator()
        var devices = await updates.next() ?? []
        while devices.isEmpty { devices = await updates.next() ?? [] }
        #expect(devices.contains { $0.id == "FAKE-IPHONE" })
        try await eventually("the Mac to show the browser connected") {
            if case .running(_, let connected) = loop.server.status { return connected == ["Test Browser"] }
            return false
        }

        // The page's own port's origin is not the relayed page's origin.
        #expect(try await loop.upgradeStatus(host: "localhost:\(relay.port)", origin: "http://localhost:\(loop.httpPort)", port: relay.port) == 403)
    }

    @Test func aListedNameIsAcceptedOverHTTPSOnly() async throws {
        let loop = try await BrowserLoopback(allowedHosts: ["https://mac.example.ts.net/", "proxy.example.com:8443"])
        defer { loop.cleanUp() }
        #expect(loop.server.browserAllowedHosts.map(\.description) == ["mac.example.ts.net", "proxy.example.com:8443"])

        // A proxy that keeps the name in Host, and one that replaces Host with its upstream.
        #expect(try await loop.upgradeStatus(host: "mac.example.ts.net", origin: "https://mac.example.ts.net") == 101)
        #expect(try await loop.upgradeStatus(host: "localhost:\(loop.httpPort)", origin: "https://mac.example.ts.net") == 101)
        #expect(try await loop.upgradeStatus(host: "proxy.example.com:8443", origin: "https://proxy.example.com:8443") == 101)
        #expect(try await loop.get("/", host: "mac.example.ts.net").status == 200)
        let policy = try #require(try await loop.get("/", host: "mac.example.ts.net").headers["content-security-policy"])
        #expect(policy.contains("connect-src 'self' ws://mac.example.ts.net wss://mac.example.ts.net wss://mac.example.ts.net:* wss://proxy.example.com:8443;"))

        let refused: [(host: String, origin: String?)] = [
            // Not listed.
            ("evil.example", "https://evil.example"),
            ("mac.example.ts.net", "https://evil.example"),
            ("localhost:\(loop.httpPort)", "https://evil.example"),
            // A listed name over plain HTTP.
            ("mac.example.ts.net", "http://mac.example.ts.net"),
            ("localhost:\(loop.httpPort)", "http://mac.example.ts.net"),
            // A listed name with the wrong port, in Origin or in Host.
            ("proxy.example.com:8443", "https://proxy.example.com"),
            ("proxy.example.com:8443", "https://proxy.example.com:9443"),
            ("proxy.example.com:9443", "https://proxy.example.com:9443"),
            // Two listed names that are not the same origin.
            ("mac.example.ts.net", "https://proxy.example.com:8443"),
            // No Origin, or two.
            ("mac.example.ts.net", nil),
        ]
        for (host, origin) in refused {
            #expect(try await loop.upgradeStatus(host: host, origin: origin) == 403, "\(host) from \(origin ?? "no origin")")
        }
        let twoOrigins = "GET /ws HTTP/1.1\r\nHost: mac.example.ts.net\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
            + "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n"
            + "Origin: https://mac.example.ts.net\r\nOrigin: https://mac.example.ts.net\r\n\r\n"
        #expect(try await HTTPReply.status(of: twoOrigins, port: loop.httpPort) == 403)
        #expect(try await loop.get("/", host: "evil.example").status == 403)
        #expect(try await loop.get("/", host: "proxy.example.com:9443").status == 403)
    }

    @Test func theListCanChangeWhileRunning() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }
        #expect(try await loop.get("/", host: "mac.example.ts.net").status == 403)
        #expect(try await loop.upgradeStatus(host: "mac.example.ts.net", origin: "https://mac.example.ts.net") == 403)

        let list = loop.server.setBrowserAllowedHosts(["MAC.example.ts.net", "not a name!", ""])
        #expect(list.names.map(\.description) == ["mac.example.ts.net"])
        #expect(list.invalid == ["not a name!"])
        #expect(try await loop.get("/", host: "mac.example.ts.net").status == 200)
        #expect(try await loop.upgradeStatus(host: "mac.example.ts.net", origin: "https://mac.example.ts.net") == 101)

        loop.server.setBrowserAllowedHosts([])
        #expect(loop.server.browserAllowedHosts.isEmpty)
        #expect(try await loop.get("/", host: "mac.example.ts.net").status == 403)
        #expect(try await loop.upgradeStatus(host: "mac.example.ts.net", origin: "https://mac.example.ts.net") == 403)
    }

    @Test func theWebSocketListenerTakesOnlyRelayedUpgrades() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }
        let internalPort = try #require(loop.server.webSocketListenerPort)
        #expect(internalPort != loop.httpPort)
        // Straight to the internal port, with the page's own origin, and with a made-up token.
        let direct = BrowserLoopback.webSocketChannel(url: URL(string: "ws://127.0.0.1:\(internalPort)/ws")!, origin: loop.origin)
        await #expect(throws: (any Error).self) {
            try await direct.start(timeout: .seconds(5))
            for try await _ in direct.incoming() {}
        }
        direct.close()
        var forged = "GET /ws HTTP/1.1\r\nHost: localhost:\(loop.httpPort)\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
        forged += "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nOrigin: \(loop.origin)\r\n"
        forged += "\(WebSocketUpstream.tokenHeader): 0000\r\n\r\n"
        #expect((try? await HTTPReply.status(of: forged, port: internalPort)) != 101)
        // A client's own token header does not survive the relay either.
        #expect(try await HTTPReply.status(of: forged, port: loop.httpPort) == 101)
    }

    @Test func webSocketPathNeedsAnUpgradeGet() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }
        #expect(try await loop.get("/ws").status == 426)
        let post = try await loop.http("POST /ws HTTP/1.1\r\nHost: localhost:\(loop.httpPort)\r\nContent-Length: 0\r\n\r\n")
        #expect(post.status == 405)
        #expect(post.headers["allow"] == "GET")
        #expect(try await loop.upgradeStatus(host: "evil.example:\(loop.httpPort)", origin: "http://evil.example:\(loop.httpPort)") == 403)
        #expect(try await loop.upgradeStatus(host: "localhost:\(loop.httpPort)", origin: loop.origin) == 101)
        #expect(try await loop.upgradeStatus(host: "localhost:\(loop.httpPort)", origin: loop.origin, path: "/ws?x=1") == 101)
    }

    @Test func theUpgradeIsRefusedFromAnotherOrigin() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }
        // As a browser sends them: Host with the page's port. (Network.framework's own WebSocket
        // client leaves the port out of Host, so it cannot show this.)
        let refused = [
            "http://example.com", "http://localhost:\(loop.httpPort &+ 1)", "http://localhost", "http://127.0.0.1:\(loop.httpPort)",
            "null", "http://localhost:\(loop.httpPort)/", "file://", "http://localhost.:\(loop.httpPort)",
        ]
        for origin in refused {
            #expect(try await loop.upgradeStatus(host: "localhost:\(loop.httpPort)", origin: origin) == 403, "\(origin)")
        }
        // And a real WebSocket client is turned away as well.
        let channel = loop.webSocketChannel(origin: "http://example.com")
        do {
            try await channel.start(timeout: .seconds(5))
            // Some failures only show on the first read.
            for try await _ in channel.incoming() {}
            Issue.record("a WebSocket from another origin was accepted")
        } catch {}
        channel.close()
        // The page's own origin is let in, under whichever loopback name the page was opened.
        for (url, origin) in [
            ("ws://localhost:\(loop.httpPort)/ws", loop.origin), ("ws://127.0.0.1:\(loop.httpPort)/ws", "http://127.0.0.1:\(loop.httpPort)"),
        ] {
            let channel = BrowserLoopback.webSocketChannel(url: URL(string: url)!, origin: origin)
            try await channel.start(timeout: .seconds(5))
            channel.close()
        }
        if case .running(_, let connected) = loop.server.status { #expect(connected.isEmpty) }
    }

    @Test func aTextMessageClosesTheConnection() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }
        let channel = loop.webSocketChannel(origin: loop.origin)
        try await channel.start(timeout: .seconds(5))
        let metadata = NWProtocolWebSocket.Metadata(opcode: .text)
        let context = NWConnection.ContentContext(identifier: "text", metadata: [metadata])
        let sent = ContinuousClock.now
        channel.connection.send(content: Data("hello".utf8), contentContext: context, isComplete: true, completion: .idempotent)
        do {
            for try await _ in channel.incoming() {}
        } catch {}
        // The Mac closed the connection at once, not when the handshake timed out.
        #expect(ContinuousClock.now - sent < RemoteControlServer.handshakeTimeout / 2)
        channel.close()
    }

    @Test func aTakenPortFailsBrowserAccessButNotRemoteControl() async throws {
        let first = try await BrowserLoopback()
        defer { first.cleanUp() }
        let port = try #require(NWEndpoint.Port(rawValue: first.httpPort))
        let server = try RemoteControlServer(
            registry: first.registry, store: MemorySecureStore(), hostName: "Second Mac", advertises: false, browserPort: port,
            webRoot: first.webRoot
        )
        try await server.start()
        defer { server.stop() }
        #expect(server.status.isRunning)
        guard case .failed(let message) = server.browserStatus else {
            Issue.record("expected browser access to fail, got \(server.browserStatus)")
            return
        }
        #expect(!message.isEmpty)
        #expect(server.browserPageURL == nil)
        #expect(throws: RemoteServerError.browserAccessOff) { try server.beginBrowserPairing() }
        server.stop()
        #expect(server.browserStatus == .off)
    }

    @Test func stoppingTurnsBrowserAccessOffAndThePortCanBeTakenAgain() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }
        // A served request leaves the connection in TIME_WAIT on the Mac's side.
        #expect(try await loop.get("/").status == 200)
        loop.server.stop()
        #expect(loop.server.browserStatus == .off)

        let port = try #require(NWEndpoint.Port(rawValue: loop.httpPort))
        let again = try RemoteControlServer(
            registry: loop.registry, store: MemorySecureStore(), hostName: "Test Mac", advertises: false, browserPort: port,
            webRoot: loop.webRoot
        )
        try await again.start()
        defer { again.stop() }
        #expect(again.browserStatus.isRunning, "\(again.browserStatus)")
        #expect(again.browserPageURL == URL(string: "http://localhost:\(loop.httpPort)/"))
    }

    @Test func browserAccessIsOffUnlessAskedFor() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        #expect(loop.server.browserStatus == .off)
        #expect(loop.server.browserPageURL == nil)
    }

    @Test func thePairingURLCarriesTheCodeInItsFragment() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }
        let url = try loop.server.beginBrowserPairing().url
        guard case .open(let code, _, _, _) = loop.server.pairingState else { throw TestFailure("pairing did not open") }
        #expect(url.absoluteString == "http://localhost:\(loop.httpPort)/#pair=\(code)")
    }

    // MARK: Page server

    @Test func servesFilesWithTheirTypesAndHeaders() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }

        let index = try await loop.get("/")
        #expect(index.status == 200)
        #expect(index.text == "<!DOCTYPE html><title>Test</title>")
        #expect(index.headers["content-type"] == "text/html; charset=utf-8")
        #expect(index.headers["cache-control"] == "no-cache")
        #expect(index.headers["x-content-type-options"] == "nosniff")
        let policy = try #require(index.headers["content-security-policy"])
        #expect(policy.contains("script-src 'self' 'wasm-unsafe-eval'"))
        #expect(policy.contains("connect-src 'self' ws://localhost:\(loop.httpPort) wss://localhost:\(loop.httpPort);"))
        #expect(policy.contains("frame-ancestors 'none'"))

        let types = [
            "/index.html": "text/html; charset=utf-8",
            "/app.js": "text/javascript; charset=utf-8",
            "/style.css": "text/css; charset=utf-8",
            "/pkg/client_bg.wasm": "application/wasm",
            "/pkg/client.js?v=1": "text/javascript; charset=utf-8",
        ]
        for (path, type) in types {
            let reply = try await loop.get(path)
            #expect(reply.status == 200, "\(path)")
            #expect(reply.headers["content-type"] == type, "\(path)")
        }
        #expect(try await loop.get("/pkg/client_bg.wasm").body == Data("\0asm".utf8))

        let head = try await loop.http("HEAD /app.js HTTP/1.1\r\nHost: 127.0.0.1:\(loop.httpPort)\r\n\r\n")
        #expect(head.status == 200)
        #expect(head.headers["content-length"] == "\("console.log('test')".utf8.count)")
        #expect(head.body.isEmpty)
    }

    @Test func letsBrowsersKeepHashedAssetsAndCheckEverythingElse() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }
        let rules = [
            "/": "no-cache",
            "/index.html": "no-cache",
            "/config.json": "no-cache",
            "/app.js": "no-cache",
            "/pkg/client.js": "no-cache",
            "/assets/index-AbC123.js": "public, max-age=31536000, immutable",
            "/assets/index-AbC123.css?v=2": "public, max-age=31536000, immutable",
            "/missing.js": "no-store",
            "/assets/missing.js": "no-store",
            "/assets/../../secret.txt": "no-store",
        ]
        for (path, rule) in rules {
            #expect(try await loop.get(path).headers["cache-control"] == rule, "\(path)")
        }
        #expect(try await loop.get("/", host: "evil.example").headers["cache-control"] == "no-store")
    }

    @Test func sendsCompressedCopiesTheRequestAccepts() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }
        let script = "/assets/index-AbC123.js"
        let cases: [(accept: String?, body: String, encoding: String?)] = [
            (nil, "plain script", nil),
            ("gzip, deflate, br, zstd", "brotli script", "br"),
            ("GZIP", "gzip script", "gzip"),
            ("br;q=0, gzip;q=0.5", "gzip script", "gzip"),
            ("br; q=0.0, gzip;q=0", "plain script", nil),
            ("*", "brotli script", "br"),
            ("identity", "plain script", nil),
        ]
        for (accept, body, encoding) in cases {
            let reply = try await loop.get(script, acceptEncoding: accept)
            #expect(reply.status == 200, "\(accept ?? "none")")
            #expect(reply.text == body, "\(accept ?? "none")")
            #expect(reply.headers["content-encoding"] == encoding, "\(accept ?? "none")")
            #expect(reply.headers["content-type"] == "text/javascript; charset=utf-8", "\(accept ?? "none")")
            #expect(reply.headers["vary"] == "Accept-Encoding", "\(accept ?? "none")")
        }
        // Only the copies that exist: this one has gzip and no Brotli.
        let style = try await loop.get("/assets/index-AbC123.css", acceptEncoding: "br, gzip")
        #expect(style.text == "gzip style")
        #expect(style.headers["content-encoding"] == "gzip")
        #expect(try await loop.get("/app.js", acceptEncoding: "br, gzip").headers["content-encoding"] == nil)
        // HEAD gives the length of what GET would send.
        let head = try await loop.get(script, acceptEncoding: "br", method: "HEAD")
        #expect(head.headers["content-length"] == "\("brotli script".utf8.count)")
        #expect(head.headers["content-encoding"] == "br")
        #expect(head.body.isEmpty)
        // A compressed copy is never a way to a file that is not there.
        #expect(try await loop.get("/assets/missing.js", acceptEncoding: "br, gzip").status == 404)
    }

    @Test func readsAcceptEncoding() {
        #expect(WebClientServer.acceptedEncodings([]) == [])
        #expect(WebClientServer.acceptedEncodings(["gzip, deflate, br"]) == ["gzip", "deflate", "br"])
        #expect(WebClientServer.acceptedEncodings(["gzip;q=0", "Br ; q=0.8"]) == ["br"])
        #expect(WebClientServer.acceptedEncodings([" , ;q=1, *;q=0.1"]) == ["*"])
        #expect(WebClientServer.acceptedEncodings(["br;q=0.000"]) == [])
    }

    @Test func refusesPathsOutsideTheFolder() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }
        let attempts = [
            "/../secret.txt", "/%2e%2e/secret.txt", "/%2E%2E%2Fsecret.txt", "/pkg/../../secret.txt", "/pkg/..%2f..%2fsecret.txt",
            "/pkg%2f..%2f..%2fsecret.txt", "/..%5csecret.txt", "/%252e%252e/secret.txt", "//secret.txt", "/.hidden", "/pkg/", "/pkg",
            "/missing.js", "/./index.html", "/%00", "/%zz",
        ]
        for target in attempts {
            let reply = try await loop.get(target)
            #expect(reply.status == 404 || reply.status == 400, "\(target): \(reply.status)")
            #expect(!reply.text.contains("secret"), "\(target)")
        }
        #expect(try await loop.http("GET secret.txt HTTP/1.1\r\nHost: localhost:\(loop.httpPort)\r\n\r\n").status == 400)
    }

    @Test func refusesOtherHostsMethodsAndOversizedRequests() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }
        for host in ["evil.example:\(loop.httpPort)", "192.0.2.4:\(loop.httpPort)", "localhost.:\(loop.httpPort)", "", "user@localhost", "localhost:0"] {
            #expect(try await loop.get("/", host: host).status == 403, "\(host)")
        }
        // The loopback names under any port: an SSH forward may use another one.
        for host in ["localhost", "localhost:\(loop.httpPort &+ 1)", "[::1]:\(loop.httpPort)", "127.0.0.1:8080"] {
            #expect(try await loop.get("/", host: host).status == 200, "\(host)")
        }
        #expect(try await loop.get("/", host: "LOCALHOST:\(loop.httpPort)").status == 200)
        #expect(try await loop.http("GET / HTTP/1.1\r\n\r\n").status == 400)
        let twoHosts = "GET / HTTP/1.1\r\nHost: localhost:\(loop.httpPort)\r\nHost: evil.example\r\n\r\n"
        #expect(try await loop.http(twoHosts).status == 400)

        let post = try await loop.http("POST / HTTP/1.1\r\nHost: localhost:\(loop.httpPort)\r\nContent-Length: 0\r\n\r\n")
        #expect(post.status == 405)
        #expect(post.headers["allow"] == "GET, HEAD")

        let huge = "GET / HTTP/1.1\r\nHost: localhost:\(loop.httpPort)\r\nX-Filler: " + String(repeating: "a", count: 20_000) + "\r\n\r\n"
        #expect(try await loop.http(huge).status == 431)
    }

    @Test func configHasWhatThePageNeedsToConnect() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }
        let reply = try await loop.get("/config.json")
        #expect(reply.status == 200)
        #expect(reply.headers["content-type"] == "application/json")
        let config = try JSONDecoder().decode(BrowserConfig.self, from: reply.body)
        #expect(!reply.text.contains("webSocketPort"))
        #expect(config.hostId == loop.server.hostID)
        #expect(config.hostName == "Test Mac")
        let versions = remoteProtocolVersions()
        #expect(config.versions == .init(min: Int(versions.min), max: Int(versions.max)))
    }

    // MARK: Rules

    @Test func onlyLoopbackAddressesCount() {
        for address in ["127.0.0.1", "127.1.2.3", "::1", "[::1]", "::ffff:127.0.0.1"] {
            #expect(BrowserAccess.isLoopbackAddress(address), "\(address)")
        }
        for address in ["192.0.2.4", "10.0.0.1", "fe80::1%en0", "::ffff:192.0.2.4", "localhost", ""] {
            #expect(!BrowserAccess.isLoopbackAddress(address), "\(address)")
        }
    }
}

/// A plain TCP port forward on the loopback interface, as `ssh -L` makes on the other machine:
/// every connection to `port` is piped to the target port.
final class TCPForward: Sendable {
    private let listener: NWListener
    private let queue = DispatchQueue(label: "TCPForward")
    let port: UInt16

    init(to target: UInt16) async throws {
        let parameters = NWParameters.tcp
        parameters.requiredInterfaceType = .loopback
        let listener = try NWListener(using: parameters, on: .any)
        let queue = self.queue
        listener.newConnectionHandler = { client in
            client.start(queue: queue)
            let upstream = NWConnection(host: "127.0.0.1", port: NWEndpoint.Port(rawValue: target)!, using: .tcp)
            let relay = ByteRelay(client: client, upstream: upstream, queue: queue) { _ in }
            // The relay keeps itself alive through its connections' handlers until it ends.
            TCPForward.keep(relay)
        }
        try await BrowserAccess.start(listener, queue: queue) { _ in }
        self.listener = listener
        guard let port = listener.port?.rawValue else { throw TestFailure("the forward has no port") }
        self.port = port
    }

    private static let relays = Mutex<[ByteRelay]>([])

    private static func keep(_ relay: ByteRelay) {
        relays.withLock { $0.append(relay) }
        relay.start(sending: Data())
    }

    func stop() {
        listener.cancel()
        let relays = Self.relays.withLock { relays in
            defer { relays = [] }
            return relays
        }
        for relay in relays { relay.cancel() }
    }
}

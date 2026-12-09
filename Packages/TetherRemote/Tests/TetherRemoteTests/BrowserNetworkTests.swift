import CryptoKit
import Foundation
import Network
import Synchronization
import TetherCore
import TetherCoreTesting
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// A browser host with the page also served on the local network, on ephemeral ports, and a
/// client that trusts exactly the certificate the status reports.
struct BrowserNetwork {
    let loop: BrowserLoopback
    let access: BrowserNetworkAccess

    init(localHostName: (@Sendable () -> String?)? = nil, store: any RemoteSecureStore = MemorySecureStore()) async throws {
        loop = try await BrowserLoopback(allowsBrowserNetwork: true, localHostName: localHostName, store: store)
        let server = loop.server
        try await eventually("the page to be served on the network") { server.browserNetworkStatus.isRunning }
        guard case .running(let access) = server.browserNetworkStatus else { throw TestFailure("\(server.browserNetworkStatus)") }
        self.access = access
    }

    var port: UInt16 { access.port }
    var server: RemoteControlServer { loop.server }

    func cleanUp() { loop.cleanUp() }

    /// TLS that accepts the server only if its certificate has `fingerprint`, as a person who
    /// compared it on the browser's warning page would.
    static func tls(pinning fingerprint: String, maxVersion: tls_protocol_version_t? = nil) -> NWProtocolTLS.Options {
        let tls = NWProtocolTLS.Options()
        let options = tls.securityProtocolOptions
        if let maxVersion { sec_protocol_options_set_max_tls_protocol_version(options, maxVersion) }
        sec_protocol_options_set_verify_block(options, { _, trust, complete in
            let chain = SecTrustCopyCertificateChain(sec_trust_copy_ref(trust).takeRetainedValue()) as? [SecCertificate]
            let leaf = chain?.first.map { SecCertificateCopyData($0) as Data }
            complete(leaf.map { BrowserCertificate.formatFingerprint(Data(SHA256.hash(data: $0))) } == fingerprint)
        }, DispatchQueue(label: "BrowserNetworkTests.verify"))
        return tls
    }

    func parameters(fingerprint: String? = nil, maxVersion: tls_protocol_version_t? = nil) -> NWParameters {
        NWParameters(tls: Self.tls(pinning: fingerprint ?? access.certificateFingerprint, maxVersion: maxVersion), tcp: NWProtocolTCP.Options())
    }

    func get(_ target: String, host: String? = nil, parameters: NWParameters? = nil) async throws -> HTTPReply {
        try await HTTPReply.fetch(
            "GET \(target) HTTP/1.1\r\nHost: \(host ?? "localhost:\(port)")\r\n\r\n", port: port, using: parameters ?? self.parameters()
        )
    }

    func upgradeStatus(host: String, origin: String?) async throws -> Int {
        var request = "GET /ws HTTP/1.1\r\nHost: \(host)\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
        request += "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n"
        if let origin { request += "Origin: \(origin)\r\n" }
        return try await HTTPReply.status(of: request + "\r\n", port: port, using: parameters())
    }

    /// A WebSocket client channel to `wss://localhost:<port>/ws` sending `origin`.
    func webSocketChannel(origin: String) -> RemoteChannel {
        let webSocket = NWProtocolWebSocket.Options(.version13)
        webSocket.autoReplyPing = true
        webSocket.setAdditionalHeaders([("Origin", origin)])
        let parameters = parameters()
        parameters.defaultProtocolStack.applicationProtocols.insert(webSocket, at: 0)
        let connection = NWConnection(to: .url(URL(string: "wss://localhost:\(port)/ws")!), using: parameters)
        return RemoteChannel(connection: connection, framing: .webSocket)
    }
}

@Suite(.serialized, .timeLimit(.minutes(1)))
struct BrowserNetworkTests {
    @Test func servesThePageOverTLSWithTheCertificateItReports() async throws {
        let network = try await BrowserNetwork()
        defer { network.cleanUp() }
        #expect(network.port != network.loop.httpPort)
        #expect(network.access.pageURL == URL(string: "https://test-mac.local:\(network.port)/"))
        let certificate = try #require(network.server.browserNetworkCertificate)
        #expect(certificate.fingerprint == network.access.certificateFingerprint)
        #expect(certificate.dnsNames == ["test-mac.local", "localhost"])

        let page = try await network.get("/")
        #expect(page.status == 200)
        #expect(page.text == "<!DOCTYPE html><title>Test</title>")
        let policy = try #require(page.headers["content-security-policy"])
        #expect(policy.contains("connect-src 'self' wss://localhost:\(network.port);"))
        #expect(try await network.get("/config.json").status == 200)
        #expect(try await network.get("/app.js", host: "test-mac.local:\(network.port)").status == 200)
        #expect(try await network.get("/../secret.txt").status == 404)

        // A client that expects another certificate gets no connection at all.
        await #expect(throws: (any Error).self) {
            _ = try await network.get("/", parameters: network.parameters(fingerprint: String(repeating: "00 ", count: 31) + "00"))
        }
        // Nor does a client that offers only TLS 1.2. (Plain HTTP gets nothing either, but only
        // when the read times out: TLS waits for the whole "record" the request's first bytes
        // announce.)
        await #expect(throws: (any Error).self) {
            _ = try await network.get("/", parameters: network.parameters(maxVersion: .TLSv12))
        }
        // The loopback page is still there, as before.
        #expect(try await network.loop.get("/").status == 200)
    }

    @Test func refusesNamesThatAreNotTheMacs() async throws {
        let network = try await BrowserNetwork()
        defer { network.cleanUp() }
        let port = network.port
        for host in ["evil.example:\(port)", "other-mac.local:\(port)", "test-mac.local:\(port &+ 1)", "test-mac.local", "192.0.2.4:\(port)"] {
            #expect(try await network.get("/", host: host).status == 403, "\(host)")
        }
        // One of the Mac's own addresses now, when it has one.
        if let address = LocalNetworkNames.interfaceAddresses().first {
            #expect(try await network.get("/", host: "\(address):\(port)").status == 200, "\(address)")
        }
        // A listed name is accepted on this port too.
        network.server.setBrowserAllowedHosts(["mac.example.ts.net"])
        #expect(try await network.get("/", host: "mac.example.ts.net:\(port)").status == 200)
    }

    @Test func relaysTheWebSocketOnlyFromThePagesHTTPSOrigin() async throws {
        let network = try await BrowserNetwork()
        defer { network.cleanUp() }
        let port = network.port
        #expect(try await network.upgradeStatus(host: "localhost:\(port)", origin: "https://localhost:\(port)") == 101)
        #expect(try await network.upgradeStatus(host: "test-mac.local:\(port)", origin: "https://test-mac.local:\(port)") == 101)
        let refused: [(host: String, origin: String?)] = [
            ("test-mac.local:\(port)", "http://test-mac.local:\(port)"),
            ("test-mac.local:\(port)", "https://localhost:\(port)"),
            ("test-mac.local:\(port)", "https://evil.example"),
            ("test-mac.local:\(port)", "https://test-mac.local:\(network.loop.httpPort)"),
            ("test-mac.local:\(port)", nil),
            ("evil.example:\(port)", "https://evil.example:\(port)"),
        ]
        for (host, origin) in refused {
            #expect(try await network.upgradeStatus(host: host, origin: origin) == 403, "\(host) from \(origin ?? "no origin")")
        }
    }

    @Test func aBrowserPairsAndListsDevicesOverWSS() async throws {
        let network = try await BrowserNetwork()
        defer { network.cleanUp() }
        guard case .open(let code, _, _, _) = try network.server.beginPairing() else { throw TestFailure("pairing did not open") }
        let credentials = network.loop.credentials
        let connection = try RemoteClientConnection.pair(config: credentials.config, code: code)
        let session = try await RemoteSession.open(
            endpoint: .hostPort(host: "127.0.0.1", port: NWEndpoint.Port(rawValue: network.port)!),
            connection: connection, credentials: credentials, timeout: .seconds(10),
            channel: network.webSocketChannel(origin: "https://localhost:\(network.port)")
        )
        defer { session.close() }
        #expect(session.mac.id == network.server.hostID)
        var updates = session.deviceUpdates().makeAsyncIterator()
        var devices = await updates.next() ?? []
        while devices.isEmpty { devices = await updates.next() ?? [] }
        #expect(devices.contains { $0.id == "FAKE-IPHONE" })
        try await eventually("the Mac to show the browser connected") {
            if case .running(_, let connected) = network.server.status { return connected == ["Test Browser"] }
            return false
        }
    }

    @Test func turnsOffAndOnWhileRunningWithTheSameCertificate() async throws {
        let network = try await BrowserNetwork()
        defer { network.cleanUp() }
        let server = network.server
        server.setAllowsBrowserNetwork(false)
        #expect(server.browserNetworkStatus == .off)
        #expect(!server.allowsBrowserNetwork)
        #expect(server.networkListenerPort == nil)
        #expect(server.browserStatus.isRunning)
        await #expect(throws: (any Error).self) { _ = try await network.get("/") }
        #expect(try await network.loop.get("/").status == 200)

        server.setAllowsBrowserNetwork(true)
        try await eventually("the page to be served on the network again") { server.browserNetworkStatus.isRunning }
        guard case .running(let again) = server.browserNetworkStatus else { throw TestFailure("\(server.browserNetworkStatus)") }
        #expect(again.certificateFingerprint == network.access.certificateFingerprint)

        // Stopping the server turns it off; starting it again brings it back.
        server.stop()
        #expect(server.browserNetworkStatus == .off)
        try await server.start()
        try await eventually("the page to be served on the network after a restart") { server.browserNetworkStatus.isRunning }
    }

    @Test func aRenamedMacGetsANewCertificate() async throws {
        let name = Mutex("test-mac.local")
        let network = try await BrowserNetwork(localHostName: { name.withLock { $0 } })
        defer { network.cleanUp() }
        name.withLock { $0 = "renamed-mac.local" }
        await network.server.refreshBrowserNetworkNow()
        try await eventually("the page to be served with a new certificate") {
            if case .running(let access) = network.server.browserNetworkStatus {
                return access.certificateFingerprint != network.access.certificateFingerprint
            }
            return false
        }
        guard case .running(let access) = network.server.browserNetworkStatus else { throw TestFailure("not running") }
        #expect(access.pageURL?.host() == "renamed-mac.local")
        #expect(network.server.browserNetworkCertificate?.dnsNames == ["renamed-mac.local", "localhost"])
        let page = try await HTTPReply.fetch(
            "GET / HTTP/1.1\r\nHost: renamed-mac.local:\(access.port)\r\n\r\n", port: access.port,
            using: NWParameters(tls: BrowserNetwork.tls(pinning: access.certificateFingerprint), tcp: NWProtocolTCP.Options())
        )
        #expect(page.status == 200)
        // A client still expecting the old certificate is refused.
        await #expect(throws: (any Error).self) {
            _ = try await HTTPReply.fetch(
                "GET / HTTP/1.1\r\nHost: renamed-mac.local:\(access.port)\r\n\r\n", port: access.port, using: network.parameters()
            )
        }
    }

    @Test func aTakenPortFailsNetworkAccessButNotTheLoopbackPage() async throws {
        let first = try await BrowserNetwork()
        defer { first.cleanUp() }
        let port = try #require(NWEndpoint.Port(rawValue: first.port))
        let second = try RemoteControlServer(
            registry: first.loop.registry, store: MemorySecureStore(), hostName: "Second Mac", advertises: false, browserPort: .any,
            webRoot: first.loop.webRoot, allowsBrowserNetwork: true, browserNetworkPort: port, localHostName: { "test-mac.local" }
        )
        try await second.start()
        defer { second.stop() }
        try await eventually("network access to fail") {
            if case .failed = second.browserNetworkStatus { return true }
            return false
        }
        #expect(second.browserStatus.isRunning)
        #expect(second.status.isRunning)
    }

    @Test func isOffUnlessAllowed() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }
        #expect(loop.server.browserNetworkStatus == .off)
        #expect(!loop.server.allowsBrowserNetwork)
        #expect(loop.server.networkListenerPort == nil)
    }
}

import Foundation
import Network
import Testing
import TetherCore
import TetherCoreTesting
import TetherRemoteHost
import TetherRemoteKit
@testable import Tether
@testable import TetherRemoteClient

/// Browser pairing for this run (`tether remote browser`, `start_browser_pairing`, `tether headless
/// --remote-browser`) through `RemoteModel` and the live `RemoteControlService` over a real
/// `RemoteControlServer`: ephemeral ports, a store in memory, fake devices and no Bonjour.
@MainActor
@Suite(.serialized, .timeLimit(.minutes(1)))
struct RemoteBrowserLiveServerTests {
    /// A live service whose server listens on `browserPort` (any free port by default).
    static func liveService(
        registry: DeviceRegistry, browserPort: NWEndpoint.Port = .any, toolRunner: (any RemoteToolRunner)? = nil
    ) -> LiveRemoteControl {
        let store = MemorySecureStore()
        return LiveRemoteControl { allowedHosts, allowsNetwork in
            try RemoteControlServer(
                registry: registry, store: store, hostName: "Test Mac", port: .any, advertises: false, browserPort: browserPort,
                browserAllowedHosts: allowedHosts, allowsBrowserNetwork: allowsNetwork, browserNetworkPort: .any,
                localHostName: { "test-mac.local" }, toolRunner: toolRunner
            )
        }
    }

    static func fakeDevices() async -> DeviceRegistry {
        let registry = DeviceRegistry(backends: [FakeBackend()])
        await registry.start()
        await registry.refresh()
        return registry
    }

    /// The order set before the server exists reaches the one made later.
    @Test func sendsThePairedBrowserTheDevicesInTheOrderSet() async throws {
        let registry = await Self.fakeDevices()
        let listed = await registry.devices().map(\.id.rawValue)
        let service = Self.liveService(registry: registry)
        service.setDeviceOrder { $0.reversed() }
        let model = RemoteModel(service: service, store: nil)
        defer { model.stop() }

        let pairing = try await model.startBrowserPairing()
        let port = try #require(pairing.link.port.flatMap { UInt16(exactly: $0) })
        let credentials = try ClientCredentials(store: MemorySecureStore(), deviceName: "Test Browser")
        let session = try await RemoteSession.open(
            endpoint: .hostPort(host: "127.0.0.1", port: try #require(NWEndpoint.Port(rawValue: port))),
            connection: try RemoteClientConnection.pair(config: credentials.config, code: pairing.code),
            credentials: credentials, timeout: .seconds(10), channel: Self.webSocketChannel(port: port)
        )
        defer { session.close() }
        var updates = session.deviceUpdates().makeAsyncIterator()
        var devices = await updates.next() ?? []
        while devices.isEmpty { devices = await updates.next() ?? [] }
        #expect(listed.count > 1)
        #expect(devices.map(\.id) == listed.reversed())
    }

    @Test func theLinksPageAnswersAndItsCodePairsABrowser() async throws {
        let registry = await Self.fakeDevices()
        let service = Self.liveService(registry: registry)
        let model = RemoteModel(service: service, store: nil)
        defer { model.stop() }

        let pairing = try await model.startBrowserPairing()

        // Remote control runs, turned on for this run only.
        #expect(service.status.isRunning)
        #expect(model.isOnForThisRun)
        #expect(model.isEnabled)

        // The link is the page on this Mac with the code in its fragment.
        let port = try #require(pairing.link.port.flatMap { UInt16(exactly: $0) })
        #expect(pairing.link.scheme == "http")
        #expect(pairing.link.host() == "localhost")
        #expect(pairing.link.fragment == "pair=\(pairing.code)")
        #expect(pairing.access.port == port)
        #expect(pairing.access.page.absoluteString == "http://localhost:\(port)/")
        #expect(pairing.code.count == 6)
        #expect(pairing.expiresAt > Date())

        // The page answers.
        #expect(try await Self.status(ofGet: "/", port: port) == 200)

        // A second call returns the same code instead of replacing it.
        let again = try await model.startBrowserPairing()
        #expect(again.code == pairing.code)
        #expect(again.link == pairing.link)

        // The code pairs a browser over the page's WebSocket, as the page does.
        let credentials = try ClientCredentials(store: MemorySecureStore(), deviceName: "Test Browser")
        let connection = try RemoteClientConnection.pair(config: credentials.config, code: pairing.code)
        let session = try await RemoteSession.open(
            endpoint: .hostPort(host: "127.0.0.1", port: try #require(NWEndpoint.Port(rawValue: port))),
            connection: connection, credentials: credentials, timeout: .seconds(10),
            channel: Self.webSocketChannel(port: port)
        )
        defer { session.close() }
        #expect(session.mac.name == "Test Mac")
        #expect(await eventually { service.pairedClients.map(\.name) == ["Test Browser"] })
        #expect(await eventually { if case .paired = service.pairingState { true } else { false } })
    }

    @Test func aTakenPortIsTheSentenceAndRemoteGoesBackOff() async throws {
        let registry = await Self.fakeDevices()
        // A first server holds a port; the second is told to serve its page there.
        let first = Self.liveService(registry: registry)
        let holder = RemoteModel(service: first, store: nil)
        defer { holder.stop() }
        let held = try await holder.startBrowserAccessForThisRun()
        let port = try #require(NWEndpoint.Port(rawValue: held.port))

        let service = Self.liveService(registry: registry, browserPort: port)
        let model = RemoteModel(service: service, store: nil)
        defer { model.stop() }
        do {
            _ = try await model.startBrowserPairing()
            Issue.record("expected a refusal")
        } catch let refusal as RemoteRefusal {
            #expect(refusal.message.hasPrefix("The browser page could not start on port \(Tether.identity.remoteBrowserPort): "))
            #expect(refusal.message.count > "The browser page could not start on port \(Tether.identity.remoteBrowserPort): ".count)
        }

        // Rolled back: off as it was, the server stopped, nothing open.
        #expect(!model.isEnabled)
        #expect(!model.isOnForThisRun)
        #expect(await eventually { service.status == .stopped })
        #expect(service.browserStatus == .off)
        #expect(service.pairingState == .closed)
        // The first server's page still answers.
        #expect(try await Self.status(ofGet: "/", port: held.port) == 200)
    }

    // MARK: Helpers

    /// Waits for a condition, up to five seconds.
    private func eventually(_ condition: () -> Bool) async -> Bool {
        for _ in 0..<500 {
            if condition() { return true }
            try? await Task.sleep(for: .milliseconds(10))
        }
        return condition()
    }

    /// The status of a GET for `target` on the page server, read from the reply's first line.
    private static func status(ofGet target: String, port: UInt16) async throws -> Int {
        let endpoint = try #require(NWEndpoint.Port(rawValue: port))
        let channel = RemoteChannel(connection: NWConnection(host: "127.0.0.1", port: endpoint, using: .tcp))
        try await channel.start(timeout: .seconds(5))
        defer { channel.close() }
        channel.send(Data("GET \(target) HTTP/1.1\r\nHost: localhost:\(port)\r\n\r\n".utf8))
        var data = Data()
        for try await chunk in channel.incoming() {
            data.append(chunk)
            if data.range(of: Data("\r\n".utf8)) != nil { break }
        }
        let line = String(decoding: data, as: UTF8.self).components(separatedBy: "\r\n")[0].split(separator: " ")
        return try #require(line.count >= 2 ? Int(line[1]) : nil)
    }

    /// A WebSocket to the page's `/ws`, sending the page's own origin as a browser would.
    static func webSocketChannel(port: UInt16) -> RemoteChannel {
        let options = NWProtocolWebSocket.Options(.version13)
        options.autoReplyPing = true
        options.setAdditionalHeaders([("Origin", "http://localhost:\(port)")])
        let parameters = NWParameters(tls: nil, tcp: NWProtocolTCP.Options())
        parameters.defaultProtocolStack.applicationProtocols.insert(options, at: 0)
        let connection = NWConnection(to: .url(URL(string: "ws://localhost:\(port)/ws")!), using: parameters)
        return RemoteChannel(connection: connection, framing: .webSocket)
    }
}

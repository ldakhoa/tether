import Foundation
import Network
import Synchronization
import Testing
import TetherCore

@testable import TetherSimulator

/// A small server on this Mac that records the first line of every request it gets. As a proxy it
/// answers plain HTTP itself and refuses CONNECT with 502; as an origin it answers plain HTTP too.
final class LoggingServer: @unchecked Sendable {
    private let queue = DispatchQueue(label: "tether.tests.logging-server")
    private let recorded = Mutex<[String]>([])
    private var listener: NWListener?

    /// Every request line so far, e.g. "GET http://example.com/a HTTP/1.1".
    var lines: [String] { recorded.withLock { $0 } }

    /// Starts listening on loopback, on a free port or on `port` (to come back where a stopped
    /// server was), and returns the port. Requests recorded before stay recorded.
    func start(port: Int? = nil) async throws -> Int {
        let parameters = NWParameters.tcp
        parameters.allowLocalEndpointReuse = true
        let endpointPort = port.flatMap { NWEndpoint.Port(rawValue: UInt16($0)) } ?? .any
        parameters.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: endpointPort)
        let listener = try NWListener(using: parameters)
        listener.newConnectionHandler = { [weak self] connection in
            connection.start(queue: self?.queue ?? .global())
            self?.receive(on: connection, buffered: Data())
        }
        self.listener = listener
        return try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Int, any Error>) in
            let shot = OneShot(continuation)
            listener.stateUpdateHandler = { state in
                switch state {
                case .ready:
                    shot.resume(with: .success(Int(listener.port?.rawValue ?? 0)))
                case .failed(let error):
                    shot.resume(with: .failure(error))
                default:
                    break
                }
            }
            listener.start(queue: queue)
        }
    }

    /// Stops listening; the port refuses connections from then on.
    func stop() {
        listener?.cancel()
        listener = nil
    }

    /// Stops listening and returns once the port is released, so `start(port:)` can take it again.
    func stopAndWait() async {
        guard let listener else { return }
        self.listener = nil
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            let resumed = Mutex(false)
            listener.stateUpdateHandler = { state in
                guard case .cancelled = state else { return }
                if !resumed.withLock({ let was = $0; $0 = true; return was }) { continuation.resume() }
            }
            listener.cancel()
        }
    }

    private func receive(on connection: NWConnection, buffered: Data) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 65536) { [weak self] data, _, isComplete, error in
            var buffer = buffered
            if let data { buffer.append(data) }
            guard let end = buffer.range(of: Data("\r\n\r\n".utf8)) else {
                if isComplete || error != nil { connection.cancel() } else { self?.receive(on: connection, buffered: buffer) }
                return
            }
            let head = String(decoding: buffer[..<end.lowerBound], as: UTF8.self)
            let line = head.components(separatedBy: "\r\n").first ?? ""
            self?.recorded.withLock { $0.append(line) }
            let response =
                line.hasPrefix("CONNECT ")
                ? "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                : "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
            connection.send(content: Data(response.utf8), completion: .contentProcessed { _ in connection.cancel() })
        }
    }
}

/// Runs `simctl` for the live network tests.
private func simctl(_ arguments: [String], timeout: Duration = .seconds(120)) async throws -> ProcessOutput {
    try await Subprocess.run(URL(filePath: "/usr/bin/xcrun"), arguments: ["simctl"] + arguments, timeout: timeout)
}

/// Runs against the booted simulator in `TETHER_SIM_UDID` and leaves it as it found it: route
/// off, the variables unset, the fixture app uninstalled. (The test certificate stays trusted;
/// `simctl` cannot remove a single one.)
@Suite(
    .serialized,
    .enabled(if: LiveSimulator.enabled && LiveSimulator.udid != nil, "set TETHER_SIM_TESTS=1 and TETHER_SIM_UDID to a booted simulator"))
struct NetworkRoutingLiveTests {
    /// The whole story on one device (booting is the slow part): routed, the proxy stopping and
    /// coming back while the app keeps running, an app launched with the proxy down, route off.
    @Test func routesAppsThroughTheProxyAndBackOff() async throws {
        let udid = try #require(LiveSimulator.udid)
        let directory = temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }

        let session = try await SimulatorBackend(networkRouteDirectory: directory).openSimulatorSession(for: DeviceID(udid))
        await restore(session)
        do {
            try await exercise(session, udid: udid, directory: directory)
        } catch {
            await restore(session)
            await session.invalidate()
            throw error
        }
        await restore(session)
        await session.invalidate()
    }

    /// Route off, fixture app stopped and uninstalled. Safe when none of it is there.
    private func restore(_ session: SimulatorSession) async {
        try? await session.setNetworkRoute(nil)
        try? await session.terminateApp(bundleID: NetworkFixtureApp.bundleID)
        try? await session.uninstallApp(bundleID: NetworkFixtureApp.bundleID)
    }

    private func exercise(_ session: SimulatorSession, udid: String, directory: URL) async throws {
        let app = try await NetworkFixtureApp.build(in: directory)
        try await session.installApp(at: app)
        let certificate = try await makeCertificate(in: directory)

        func launchdValue(_ name: String) async throws -> String {
            try await simctl(["spawn", udid, "launchctl", "getenv", name]).standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        let insertedBefore = try await launchdValue("DYLD_INSERT_LIBRARIES")

        let origin = LoggingServer()
        let originPort = try await origin.start()
        defer { origin.stop() }

        let container = try await simctl(["get_app_container", udid, NetworkFixtureApp.bundleID, "data"])
        let documents = URL(filePath: container.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)).appending(path: "Documents")

        /// Launches the app fresh and returns its token. The app asks again every second until
        /// it is terminated, so it can be watched while the proxy changes.
        func launch(_ label: String) async throws -> String {
            let token = "\(label)-\(UUID().uuidString.prefix(8).lowercased())"
            try await session.launchApp(
                bundleID: NetworkFixtureApp.bundleID,
                options: AppLaunchOptions(arguments: ["--token", token, "--local-port", String(originPort), "--repeat", "1"], terminateRunning: true))
            return token
        }

        /// What the app wrote last, nil before its first round is done.
        func latest(_ token: String) -> NetworkFixtureApp.Results? {
            let file = documents.appending(path: NetworkFixtureApp.resultsFileName(token: token))
            return (try? Data(contentsOf: file)).flatMap { try? JSONDecoder().decode(NetworkFixtureApp.Results.self, from: $0) }
        }

        /// The results of round `round` or a later one.
        func results(_ token: String, round: Int, _ what: String) async throws -> NetworkFixtureApp.Results {
            let deadline = ContinuousClock.now + .seconds(90)
            while ContinuousClock.now < deadline {
                if let results = latest(token), results.round >= round { return results }
                try await Task.sleep(for: .milliseconds(300))
            }
            throw DeviceError.timedOut("the fixture app to report round \(round) (\(what)); it crashed or hung")
        }

        /// A round whose requests all started after now: the round in flight may have started
        /// before, so this waits for the one after it. Its number is `results.round`.
        func nextRound(_ token: String, _ what: String) async throws -> NetworkFixtureApp.Results {
            let seen = latest(token)?.round ?? 0
            return try await results(token, round: seen + 2, what)
        }

        /// A response or a plain network error (this Mac may be offline), never a hang.
        func expectAnswered(_ results: NetworkFixtureApp.Results, _ what: String) {
            #expect(results.results.count == 9, "\(what): \(results.results)")
            for (label, outcome) in results.results {
                #expect(outcome.first?.isNumber == true || outcome.hasPrefix("error"), "\(what) \(label): \(outcome)")
            }
        }

        // 1. Routed through a live proxy.
        let proxy = LoggingServer()
        let proxyPort = try await proxy.start()
        defer { proxy.stop() }
        try await session.setNetworkRoute(NetworkRoute(proxyHost: "127.0.0.1", proxyPort: proxyPort, certificateURL: certificate))
        let inserted = try await launchdValue("DYLD_INSERT_LIBRARIES")
        let injected = inserted != insertedBefore
        #expect(try await launchdValue("TETHER_PROXY_HOST") == (injected ? "127.0.0.1" : ""))
        #expect(try await launchdValue("TETHER_PROXY_PORT") == (injected ? String(proxyPort) : ""))
        #expect(NetworkRouteEnvironment.entries(of: inserted).filter(NetworkRouteEnvironment.isOurs).count == (injected ? 1 : 0))

        let routedToken = try await launch("routed")
        let routed = try await results(routedToken, round: 1, "routed")
        let routedTag = "\(routedToken)-1"
        #expect(routed.proxied == injected)
        if !injected {
            let deadline = ContinuousClock.now + .seconds(15)
            let webRequest = "GET http://example.com/webview?t=\(routedToken)"
            while !proxy.lines.contains(where: { $0.hasPrefix(webRequest) }) && ContinuousClock.now < deadline {
                try await Task.sleep(for: .milliseconds(100))
            }
            #expect(proxy.lines.contains { $0.hasPrefix(webRequest) }, "WKWebView did not reach the simulator proxy")
        }
        let routedLines = proxy.lines
        for kind in ["shared", "default", "ephemeral"] {
            #expect(
                routedLines.contains { $0.hasPrefix("GET http://example.com/\(kind)?t=\(routedTag)") },
                "the \(kind) session's HTTP request did not reach the proxy: \(routedLines)")
            #expect(routed.results["\(kind)-http"] == "200 ok", "\(routed.results)")
        }
        #expect(routedLines.contains { $0.hasPrefix("GET http://example.com/callback?t=\(routedTag)") }, "\(routedLines)")
        #expect(routed.results["shared-http-callback"] == "200 ok", "\(routed.results)")
        // Each session's first HTTPS request asks the proxy for a tunnel.
        #expect(routedLines.filter { $0.hasPrefix("CONNECT example.org:443") }.count >= 3, "\(routedLines)")
        expectAnswered(routed, "routed")

        let localViaProxy = routedLines.contains { $0.hasPrefix("GET http://localhost:\(originPort)/local?t=\(routedTag)") }
        let localDirect = origin.lines.contains { $0.hasPrefix("GET /local?t=\(routedTag)") }
        #expect(localViaProxy || (!injected && localDirect))

        if injected {
            // 2. The proxy stops while the app keeps running: its next requests, from the same
            // process, go directly and are answered.
            await proxy.stopAndWait()
            let stopped = try await nextRound(routedToken, "proxy stopped")
            let stoppedTag = "\(routedToken)-\(stopped.round)"
            #expect(!proxy.lines.contains { $0.contains("t=\(stoppedTag)") }, "\(proxy.lines)")
            #expect(origin.lines.contains { $0.hasPrefix("GET /local?t=\(stoppedTag)") }, "the app did not reach the Mac's server directly: \(origin.lines)")
            expectAnswered(stopped, "proxy stopped")
            #expect(stopped.results["local"] == "200 ok", "\(stopped.results)")

            // 3. The proxy comes back on the same port: the same process uses it again.
            _ = try await proxy.start(port: proxyPort)
            let back = try await nextRound(routedToken, "proxy back")
            let backTag = "\(routedToken)-\(back.round)"
            let backLines = proxy.lines
            for kind in ["shared", "default", "ephemeral"] {
                #expect(backLines.contains { $0.hasPrefix("GET http://example.com/\(kind)?t=\(backTag)") }, "\(kind) did not return to the proxy: \(backLines)")
            }
            #expect(back.results["shared-http"] == "200 ok", "\(back.results)")

            // 4. An app launched while the variables are set and the proxy is down: it starts, reaches
            // the network directly, and is captured as soon as the proxy is up.
            await proxy.stopAndWait()
            let started = ContinuousClock.now
            let staleToken = try await launch("stale")
            let stale = try await results(staleToken, round: 1, "stale")
            #expect(ContinuousClock.now - started < .seconds(80))
            #expect(stale.proxied)
            #expect(!proxy.lines.contains { $0.contains("t=\(staleToken)") }, "\(proxy.lines)")
            #expect(origin.lines.contains { $0.hasPrefix("GET /local?t=\(staleToken)-1") }, "\(origin.lines)")
            expectAnswered(stale, "stale")
            _ = try await proxy.start(port: proxyPort)
            let revived = try await nextRound(staleToken, "stale app, proxy up")
            #expect(
                proxy.lines.contains { $0.hasPrefix("GET http://example.com/shared?t=\(staleToken)-\(revived.round)") },
                "the app launched with the proxy down was not captured once the proxy was up: \(proxy.lines)")
        }

        // 5. A new proxy on another port, routed again: ours is not inserted twice, and apps are
        // routed to it.
        await proxy.stopAndWait()
        let second = LoggingServer()
        let secondPort = try await second.start()
        defer { second.stop() }
        try await session.setNetworkRoute(NetworkRoute(proxyHost: "127.0.0.1", proxyPort: secondPort, certificateURL: certificate))
        #expect(try await launchdValue("DYLD_INSERT_LIBRARIES") == inserted)
        #expect(try await launchdValue("TETHER_PROXY_PORT") == (injected ? String(secondPort) : ""))
        let againToken = try await launch("again")
        let again = try await results(againToken, round: 1, "again")
        #expect(again.proxied == injected)
        #expect(second.lines.contains { $0.hasPrefix("GET http://example.com/shared?t=\(againToken)-1") }, "\(second.lines)")

        // 6. Off: the variables are gone and a fresh launch no longer reaches a proxy that is up.
        try await session.setNetworkRoute(nil)
        #expect(try await launchdValue("DYLD_INSERT_LIBRARIES") == insertedBefore)
        #expect(try await launchdValue("TETHER_PROXY_HOST").isEmpty)
        #expect(try await launchdValue("TETHER_PROXY_PORT").isEmpty)
        let offToken = try await launch("off")
        let off = try await results(offToken, round: 1, "off")
        #expect(!off.proxied)
        #expect(off.results["local"] == "200 ok")
        #expect(origin.lines.contains { $0.hasPrefix("GET /local?t=\(offToken)-1") })
        #expect(!second.lines.contains { $0.contains("t=\(offToken)") }, "\(second.lines)")
        // Turning it off twice is fine.
        try await session.setNetworkRoute(nil)
    }

    /// A self-signed certificate, only ever trusted by the test simulator.
    private func makeCertificate(in directory: URL) async throws -> URL {
        let certificate = directory.appending(path: "tether-net-test.pem")
        let key = directory.appending(path: "tether-net-test.key")
        let made = try await Subprocess.run(
            URL(filePath: "/usr/bin/openssl"),
            arguments: ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", key.path, "-out", certificate.path, "-days", "1", "-subj", "/CN=Tether network test"])
        guard made.succeeded else { throw DeviceError.operationFailed("openssl failed: \(made.failureMessage)") }
        return certificate
    }
}

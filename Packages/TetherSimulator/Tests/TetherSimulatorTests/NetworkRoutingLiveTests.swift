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

    /// Starts listening on a free loopback port and returns it.
    func start() async throws -> Int {
        let parameters = NWParameters.tcp
        parameters.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: .any)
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

/// A simulator made for one test and always removed again. Nothing else is ever touched.
private struct ThrowawaySimulator {
    let udid: String
    let name: String

    static func create() async throws -> ThrowawaySimulator {
        let name = "tether-net-test-\(UUID().uuidString.prefix(8).lowercased())"
        // Newest iOS runtime that can be created for an "iPhone 17".
        let list = try await simctl(["list", "runtimes", "-j"])
        guard let root = try JSONSerialization.jsonObject(with: Data(list.standardOutput.utf8)) as? [String: Any],
            let runtimes = root["runtimes"] as? [[String: Any]]
        else { throw DeviceError.operationFailed("Could not read the simulator runtimes.") }
        let candidates =
            runtimes
            .filter { ($0["isAvailable"] as? Bool) == true && ($0["name"] as? String)?.hasPrefix("iOS") == true }
            .filter { runtime in
                (runtime["supportedDeviceTypes"] as? [[String: Any]] ?? []).contains { $0["name"] as? String == "iPhone 17" }
            }
            .compactMap { $0["identifier"] as? String }
            .sorted { $0.compare($1, options: .numeric) == .orderedDescending }
        var failures: [String] = []
        for runtime in candidates {
            let created = try await simctl(["create", name, "com.apple.CoreSimulator.SimDeviceType.iPhone-17", runtime])
            let udid = created.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)
            if created.succeeded && !udid.isEmpty { return ThrowawaySimulator(udid: udid, name: name) }
            failures.append("\(runtime): \(created.failureMessage)")
        }
        throw DeviceError.operationFailed("No iOS runtime could create an iPhone 17. \(failures.joined(separator: " | "))")
    }

    /// Boots and waits until the system is up. A fresh device migrates its data on first boot,
    /// which takes minutes on a busy Mac.
    func boot() async throws {
        let booted = try await simctl(["bootstatus", udid, "-b"], timeout: .seconds(1200))
        guard booted.succeeded else { throw DeviceError.operationFailed("Booting \(name) failed: \(booted.failureMessage)") }
    }

    func remove() async {
        _ = try? await simctl(["shutdown", udid], timeout: .seconds(180))
        _ = try? await simctl(["delete", udid], timeout: .seconds(180))
    }
}

@Suite(.serialized, .enabled(if: LiveSimulator.enabled, "set TETHER_SIM_TESTS=1 to run against real simulators"))
struct NetworkRoutingLiveTests {
    /// The whole story on one throwaway simulator (booting is the slow part): route, stale route,
    /// re-route, route off.
    @Test func routesAppsThroughTheProxyAndBackOff() async throws {
        let simulator = try await ThrowawaySimulator.create()
        do {
            try await run(on: simulator)
        } catch {
            await simulator.remove()
            throw error
        }
        await simulator.remove()
    }

    private func run(on simulator: ThrowawaySimulator) async throws {
        let directory = temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }

        try await simulator.boot()
        let session = try await SimulatorBackend().openSimulatorSession(for: DeviceID(simulator.udid))
        do {
            try await exercise(session, simulator: simulator, directory: directory)
        } catch {
            await session.invalidate()
            throw error
        }
        await session.invalidate()
    }

    private func exercise(_ session: SimulatorSession, simulator: ThrowawaySimulator, directory: URL) async throws {
        let app = try await NetworkFixtureApp.build(in: directory)
        try await session.installApp(at: app)
        let certificate = try await makeCertificate(in: directory)

        let origin = LoggingServer()
        let originPort = try await origin.start()
        defer { origin.stop() }

        /// Launches the app fresh and returns what it reports.
        func launch(_ label: String) async throws -> (token: String, results: NetworkFixtureApp.Results) {
            let token = "\(label)-\(UUID().uuidString.prefix(8).lowercased())"
            try await session.launchApp(
                bundleID: NetworkFixtureApp.bundleID,
                options: AppLaunchOptions(arguments: ["--token", token, "--local-port", String(originPort)], terminateRunning: true))
            let container = try await simctl(["get_app_container", simulator.udid, NetworkFixtureApp.bundleID, "data"])
            let documents = URL(filePath: container.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)).appending(path: "Documents")
            let file = documents.appending(path: NetworkFixtureApp.resultsFileName(token: token))
            let deadline = ContinuousClock.now + .seconds(90)
            while ContinuousClock.now < deadline {
                if let data = try? Data(contentsOf: file), let results = try? JSONDecoder().decode(NetworkFixtureApp.Results.self, from: data) {
                    return (token, results)
                }
                try await Task.sleep(for: .milliseconds(300))
            }
            throw DeviceError.timedOut("the fixture app to report its requests (\(label)); it crashed or hung")
        }

        func launchdValue(_ name: String) async throws -> String {
            try await simctl(["spawn", simulator.udid, "launchctl", "getenv", name]).standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)
        }

        // 1. Routed through a live proxy.
        let proxy = LoggingServer()
        let proxyPort = try await proxy.start()
        defer { proxy.stop() }
        try await session.setNetworkRoute(NetworkRoute(proxyHost: "127.0.0.1", proxyPort: proxyPort, certificateURL: certificate))
        #expect(try await launchdValue("TETHER_PROXY_HOST") == "127.0.0.1")
        #expect(try await launchdValue("TETHER_PROXY_PORT") == String(proxyPort))
        let inserted = try await launchdValue("DYLD_INSERT_LIBRARIES")
        #expect(inserted.hasSuffix("/libTetherNetworkRoute.dylib"))
        #expect(!inserted.contains(":"))

        let routed = try await launch("routed")
        #expect(routed.results.proxied)
        let routedLines = proxy.lines
        for kind in ["shared", "default", "ephemeral"] {
            #expect(
                routedLines.contains { $0.hasPrefix("GET http://example.com/\(kind)?t=\(routed.token)") },
                "the \(kind) session's HTTP request did not reach the proxy: \(routedLines)")
            #expect(routed.results.results["\(kind)-http"] == "200 ok", "\(routed.results.results)")
        }
        #expect(routedLines.contains { $0.hasPrefix("GET http://example.com/callback?t=\(routed.token)") }, "\(routedLines)")
        #expect(routed.results.results["shared-http-callback"] == "200 ok", "\(routed.results.results)")
        // Each HTTPS request is a CONNECT, refused here: the app sees an error, not a hang.
        #expect(routedLines.filter { $0.hasPrefix("CONNECT example.org:443") }.count >= 3, "\(routedLines)")
        for label in ["shared-https", "default-https", "ephemeral-https", "shared-https-callback"] {
            #expect(routed.results.results[label]?.hasPrefix("error") == true, "\(label): \(routed.results.results)")
        }

        // Does a request to a server on this Mac (localhost) go through the proxy? Finding (iOS 26.3,
        // Xcode 27.2): yes. An explicit connectionProxyDictionary has no bypass list, so the proxy
        // gets `GET http://localhost:<port>/…` and the Mac's own server never sees the request.
        // A capture proxy that wants such requests must forward them itself.
        let localViaProxy = routedLines.contains { $0.hasPrefix("GET http://localhost:\(originPort)/local?t=\(routed.token)") }
        let localDirect = origin.lines.contains { $0.hasPrefix("GET /local?t=\(routed.token)") }
        print("NETWORK-ROUTING FINDING: http://localhost:<port>/ from the app: via proxy = \(localViaProxy), direct to the Mac's server = \(localDirect), app saw \(routed.results.results["local"] ?? "nothing")")
        #expect(localViaProxy != localDirect, "the localhost request neither reached the proxy nor the server: \(routedLines) \(origin.lines)")

        // 2. The proxy is gone but the setting stays: the app must start and reach the network
        // directly, not hang or crash.
        proxy.stop()
        let proxyLinesBefore = proxy.lines.count
        let started = ContinuousClock.now
        let stale = try await launch("stale")
        #expect(!stale.results.proxied)
        #expect(proxy.lines.count == proxyLinesBefore)
        #expect(stale.results.results.count == 9, "\(stale.results.results)")
        #expect(ContinuousClock.now - started < .seconds(80))
        for (label, outcome) in stale.results.results {
            // Each request got a response or a plain network error; this Mac may be offline.
            #expect(outcome.first?.isNumber == true || outcome.hasPrefix("error"), "\(label): \(outcome)")
        }

        // 3. A new proxy, routed again: ours is not inserted twice, and apps are routed again.
        let second = LoggingServer()
        let secondPort = try await second.start()
        defer { second.stop() }
        try await session.setNetworkRoute(NetworkRoute(proxyHost: "127.0.0.1", proxyPort: secondPort, certificateURL: certificate))
        #expect(try await launchdValue("DYLD_INSERT_LIBRARIES") == inserted)
        #expect(try await launchdValue("TETHER_PROXY_PORT") == String(secondPort))
        let again = try await launch("again")
        #expect(again.results.proxied)
        #expect(second.lines.contains { $0.hasPrefix("GET http://example.com/shared?t=\(again.token)") }, "\(second.lines)")

        // 4. Off: the variables are gone and a fresh launch no longer reaches a proxy that is up.
        try await session.setNetworkRoute(nil)
        #expect(try await launchdValue("DYLD_INSERT_LIBRARIES").isEmpty)
        #expect(try await launchdValue("TETHER_PROXY_HOST").isEmpty)
        #expect(try await launchdValue("TETHER_PROXY_PORT").isEmpty)
        let linesBefore = second.lines.count
        let off = try await launch("off")
        #expect(!off.results.proxied)
        #expect(second.lines.count == linesBefore, "\(Array(second.lines.dropFirst(linesBefore)))")
        // Turning it off twice is fine.
        try await session.setNetworkRoute(nil)
    }

    /// A self-signed certificate, only ever trusted by the throwaway simulator.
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

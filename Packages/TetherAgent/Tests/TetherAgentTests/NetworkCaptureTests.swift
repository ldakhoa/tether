import Darwin
import Foundation
import Synchronization
import Testing
@testable import TetherAgent
import TetherCore
import TetherCoreTesting
import TetherCoreFFI

/// The suites that start real proxies. They run one test at a time, across all of them: each test
/// has its own engine, engines in one process do not coordinate ports, and every engine takes the
/// first free port from 9300. Run in parallel, a loopback listener of one test could shadow the
/// wildcard (LAN) listener of another, and a test that has just stopped its proxy could find
/// another test's proxy answering on the port it had.
@Suite(.serialized)
enum ProxySuites {}

extension ProxySuites {
    /// `ProxyNetworkCaptureService` with the real Rust engine behind it.
    @Suite("Network capture")
    struct NetworkCaptureTests {
        // MARK: Routing

        @Test func automaticRoutingPutsTheSessionOnTheProxyAndTakesItOff() async throws {
            let service = try makeService()
            let session = RoutingSession(id: "net-routed")
            let status = try await service.startCapture(on: session)
            #expect(status.isCapturing)
            #expect(status.routing == .automatic)
            #expect(status.proxyHost == "127.0.0.1")
            #expect(status.proxyCredentials == nil)
            #expect(status.certificateDownloadURL == nil)
            let port = try #require(status.proxyPort)

            let certificate = try await service.rootCertificateURL()
            let pem = try String(contentsOf: certificate, encoding: .utf8)
            #expect(pem.hasPrefix("-----BEGIN CERTIFICATE-----"))
            #expect(session.routes == [NetworkRoute(proxyHost: "127.0.0.1", proxyPort: port, certificateURL: certificate)])
            #expect(portAnswers(port))

            // Already capturing: nothing changes, the session is not routed again.
            let again = try await service.startCapture(on: session)
            #expect(again == status)
            #expect(session.routes.count == 1)

            try await service.stopCapture(deviceID: session.device.id)
            #expect(session.routes.count == 2)
            #expect(session.routes.last == .some(nil))
            let stopped = await service.status(for: session.device.id)
            #expect(!stopped.isCapturing)
            #expect(!stopped.routeResetPending)
            #expect(stopped.proxyHost == nil && stopped.proxyPort == nil)
            #expect(await portGoesQuiet(port))
        }

        /// Each start is a new capture with its own id. Stopping by id stops only that capture:
        /// once it has stopped and another has started (at the Mac, say), the other goes on.
        @Test func stoppingACaptureByIDLeavesALaterCaptureRunning() async throws {
            let service = try makeService()
            let session = RoutingSession(id: "net-identity")
            let device = session.device.id
            let first = try #require(try await service.startCapture(on: session).captureID)
            #expect(await service.status(for: device).captureID == first)
            try await service.stopCapture(deviceID: device)
            #expect(await service.status(for: device).captureID == nil)
            let second = try #require(try await service.startCapture(on: session).captureID)
            #expect(second != first)

            try await service.stopCapture(deviceID: device, captureID: first)
            let after = await service.status(for: device)
            #expect(after.isCapturing)
            #expect(after.captureID == second)
            #expect(session.routes.count == 3, "the later capture keeps its route")

            try await service.stopCapture(deviceID: device, captureID: second)
            #expect(!(await service.status(for: device).isCapturing))
            #expect(session.routes.last == .some(nil))
        }

        /// Stopping a capture that already stopped still retries a proxy reset that failed.
        @Test func stoppingAStoppedCaptureByIDRetriesAPendingReset() async throws {
            let service = try makeService()
            let session = RoutingSession(id: "net-identity-reset")
            let device = session.device.id
            let capture = try #require(try await service.startCapture(on: session).captureID)
            session.failure.withLock { $0 = "The simulator did not answer." }
            await #expect(throws: DeviceError.self) { try await service.stopCapture(deviceID: device) }
            #expect(await service.status(for: device).routeResetPending)
            session.failure.withLock { $0 = nil }
            try await service.stopCapture(deviceID: device, captureID: capture)
            let after = await service.status(for: device)
            #expect(!after.isCapturing && !after.routeResetPending)
        }

        /// Conditions set by capture id land only on that capture.
        @Test func conditionsByIDNeedTheSameCapture() async throws {
            let service = try makeService()
            let session = RoutingSession(id: "net-identity-conditions")
            let device = session.device.id
            let first = try #require(try await service.startCapture(on: session).captureID)
            let slow = NetworkConditions(label: "Custom", latencyMs: 300)
            let status = try await service.setConditions(slow, for: device, captureID: first)
            #expect(status.conditions?.latencyMs == 300)
            try await service.stopCapture(deviceID: device)
            _ = try await service.startCapture(on: session)
            await #expect(throws: DeviceError.operationFailed(networkCaptureChanged)) {
                try await service.setConditions(slow, for: device, captureID: first)
            }
            #expect(await service.status(for: device).conditions == nil)
            try await service.stopCapture(deviceID: device)
            await #expect(throws: DeviceError.operationFailed(networkCaptureChanged)) {
                try await service.setConditions(slow, for: device, captureID: first)
            }
        }

        @Test func aFailedRoutingCallLeavesNothingCapturing() async throws {
            let service = try makeService()
            let session = RoutingSession(id: "net-route-fails")
            session.failure.withLock { $0 = "The simulator refused the proxy." }
            await #expect(throws: DeviceError.operationFailed("The simulator refused the proxy.")) {
                try await service.startCapture(on: session)
            }
            let port = try #require(session.routes.first??.proxyPort)
            let status = await service.status(for: session.device.id)
            #expect(!status.isCapturing)
            #expect(status.routeResetPending)
            #expect(status.proxyPort == nil)
            #expect(await portGoesQuiet(port))
            // Setting a route can fail after changing it. Roll back immediately, and if the
            // device is unreachable, keep the original session for another attempt.
            #expect(session.routes.count == 2)
            #expect(session.routes.last == .some(nil))
            await #expect(throws: DeviceError.self) { try await service.stopCapture(deviceID: session.device.id) }
            #expect(session.routes.count == 3)

            // And it works once the session does.
            session.failure.withLock { $0 = nil }
            try await service.stopCapture(deviceID: session.device.id)
            #expect(session.routes.count == 4)
            #expect(!(await service.status(for: session.device.id)).routeResetPending)
            #expect(try await service.startCapture(on: session).isCapturing)
            try await service.stopCapture(deviceID: session.device.id)
        }

        @Test func aFailedUnroutingStillStopsTheProxy() async throws {
            let service = try makeService()
            let session = RoutingSession(id: "net-unroute-fails")
            let adapter = NetworkAdapter(service, registry: DeviceRegistry(backends: []))
            let statuses = StreamRecorder(service.statusUpdates(for: session.device.id))
            let port = try #require(try await service.startCapture(on: session).proxyPort)
            session.failure.withLock { $0 = "Couldn't reach the simulator." }
            await #expect(throws: DeviceError.operationFailed("Couldn't reach the simulator.")) {
                try await service.stopCapture(deviceID: session.device.id)
            }
            #expect(!(await service.status(for: session.device.id)).isCapturing)
            #expect(try await adapter.status(deviceId: session.device.id.rawValue).routeResetPending)
            try await statuses.wait { $0.last?.routeResetPending == true }
            #expect(await portGoesQuiet(port))

            // A retry still has to take the guest off the old proxy, even with the engine off.
            let failures = await service.stopAllCaptures()
            #expect(failures[session.device.id] != nil)
            #expect(session.routes.count == 3)
            session.failure.withLock { $0 = nil }
            try await service.stopCapture(deviceID: session.device.id)
            #expect(try await !adapter.status(deviceId: session.device.id.rawValue).routeResetPending)
            try await statuses.wait { $0.last?.routeResetPending == false }
            #expect(session.routes.count == 4)
            try await service.stopCapture(deviceID: session.device.id)
            #expect(session.routes.count == 4)
        }

        @Test func aFailedStartThatRolledBackNeedsNoFurtherCleanup() async throws {
            let service = try makeService()
            let session = RoutingSession(id: "net-rolled-back")
            session.failSetup.withLock { $0 = true }
            await #expect(throws: DeviceError.self) { try await service.startCapture(on: session) }
            let status = await service.status(for: session.device.id)
            #expect(!status.isCapturing && !status.routeResetPending)
            try await service.stopCapture(deviceID: session.device.id)
            #expect(session.routes.count == 2)
            #expect(session.routes.last == .some(nil))
        }

        @Test func aNewSessionCannotReplaceAnUnrestoredRoute() async throws {
            let service = try makeService()
            let original = RoutingSession(id: "net-restart")
            let replacement = RoutingSession(device: original.device)
            try await service.startCapture(on: original)
            original.failure.withLock { $0 = "The emulator is unreachable." }
            await #expect(throws: DeviceError.self) { try await service.stopCapture(deviceID: original.device.id) }
            await #expect(throws: DeviceError.self) { try await service.startCapture(on: replacement) }
            #expect(original.routes.count == 3)
            #expect(replacement.routes.isEmpty)
            #expect(await service.status(for: original.device.id).routeResetPending)

            original.failure.withLock { $0 = nil }
            let started = try await service.startCapture(on: replacement)
            #expect(started.isCapturing && !started.routeResetPending)
            #expect(original.routes.count == 4)
            #expect(original.routes.last == .some(nil))
            #expect(replacement.routes.count == 1)
            try await service.stopCapture(deviceID: replacement.device.id)
        }

        @Test func anEmulatorIsRoutedThroughItsHostAliasAndSaysWhatAPersonMustDo() async throws {
            let service = try makeService()
            let session = RoutingSession(
                id: "net-emulator", proxyHost: "10.0.2.2", certificateStep: "Install Tether-CA.crt from Downloads.")
            let status = try await service.startCapture(on: session)
            #expect(status.routing == .automatic)
            // The device reaches the Mac's loopback as 10.0.2.2; the proxy listens on loopback.
            #expect(status.proxyHost == "10.0.2.2")
            #expect(status.certificateDownloadURL == nil)
            #expect(status.certificateStep == "Install Tether-CA.crt from Downloads.")
            let port = try #require(status.proxyPort)
            #expect(session.routes.first??.proxyHost == "10.0.2.2")
            #expect(portAnswers(port))

            try await service.stopCapture(deviceID: session.device.id)
            #expect(session.routes.last == .some(nil))
            let stopped = await service.status(for: session.device.id)
            #expect(stopped.certificateStep == nil && stopped.proxyHost == nil)
            #expect(await portGoesQuiet(port))

            // A session that trusted the certificate itself has no step.
            let trusted = RoutingSession(id: "net-emulator-trusted", proxyHost: "10.0.2.2")
            #expect(try await service.startCapture(on: trusted).certificateStep == nil)
            try await service.stopCapture(deviceID: trusted.device.id)
        }

        @Test func stopAllCapturesTakesEveryEmulatorAndSimulatorOffItsProxy() async throws {
            let service = try makeService()
            let simulator = RoutingSession(id: "net-all-sim")
            let emulators = [
                RoutingSession(id: "net-all-emu-1", proxyHost: "10.0.2.2"),
                RoutingSession(id: "net-all-emu-2", proxyHost: "10.0.2.2", certificateStep: "Install it."),
            ]
            for session in [simulator] + emulators { try await service.startCapture(on: session) }
            // One emulator cannot be reached any more; the others still come off, and it is reported.
            emulators[0].failure.withLock { $0 = "The emulator is gone." }
            let failures = await service.stopAllCaptures()
            #expect(Array(failures.keys) == [emulators[0].device.id])
            for session in [simulator] + emulators {
                #expect(session.routes.count == 2)
                #expect(session.routes.last == .some(nil))
                #expect(!(await service.status(for: session.device.id)).isCapturing)
            }
        }

        @Test func manualRoutingOffersTheLANAddressAndTheCertificate() async throws {
            let service = try makeService()
            let session = PlainSession(id: "net-manual")
            let status: NetworkCaptureStatus
            do {
                status = try await service.startCapture(on: session)
            } catch let DeviceError.operationFailed(message) where message.contains("no address on a local network") {
                // This machine has no LAN address; there is nothing more to check here.
                return
            }
            defer { Task { try? await service.stopCapture(deviceID: session.device.id) } }
            #expect(status.routing == .manual)
            let host = try #require(status.proxyHost)
            let port = try #require(status.proxyPort)
            #expect(host != "127.0.0.1")
            #expect(host.split(separator: ".").count == 4)
            #expect(!host.hasPrefix("169.254."))
            #expect(status.certificateDownloadURL == URL(string: "http://\(host):\(port)/"))
            #expect(!status.hasDownloadedCertificate)

            // The listener is on every interface, loopback included: fetch the certificate there.
            let updates = StreamRecorder(service.statusUpdates(for: session.device.id))
            let (data, _) = try await URLSession(configuration: .ephemeral)
                .data(from: try #require(URL(string: "http://127.0.0.1:\(port)/tether-ca.pem")))
            #expect(data.starts(with: Data("-----BEGIN CERTIFICATE-----".utf8)))
            try await updates.wait { $0.contains { $0.hasDownloadedCertificate } }
            #expect(await service.status(for: session.device.id).hasDownloadedCertificate)

            // Only a client with the password gets anything through. The page asked for is the
            // proxy's own, by its address on the network, so nothing leaves this Mac.
            let credentials = try #require(status.proxyCredentials)
            #expect(credentials.user == "tether")
            let page = "http://\(host):\(port)/"
            #expect(try await Self.curl(page, proxyPort: port) == "407")
            #expect(try await Self.curl(page, proxyPort: port, user: "tether:wrong") == "407")
            #expect(!(await service.status(for: session.device.id)).hasSeenTraffic)
            #expect(try await Self.curl(page, proxyPort: port, user: "tether:\(credentials.password)") == "200")
            #expect(await service.status(for: session.device.id).hasSeenTraffic)

            // Starting again while it runs keeps the password; a new capture has a new one.
            #expect(try await service.startCapture(on: session).proxyCredentials == credentials)
            try await service.stopCapture(deviceID: session.device.id)
            #expect(await service.status(for: session.device.id).proxyCredentials == nil)
            let next = try #require(try await service.startCapture(on: session).proxyCredentials)
            #expect(next.password != credentials.password)
            try await service.stopCapture(deviceID: session.device.id)
        }

        /// The status `url` answers with through the proxy on `proxyPort`.
        private static func curl(_ url: String, proxyPort: Int, user: String? = nil) async throws -> String {
            let process = Process()
            process.executableURL = URL(filePath: "/usr/bin/curl")
            process.arguments = ["-q", "-s", "-m", "10", "-o", "/dev/null", "-w", "%{http_code}", "--noproxy", "",
                                 "-x", "http://127.0.0.1:\(proxyPort)"] + (user.map { ["-U", $0] } ?? []) + [url]
            let output = Pipe()
            process.standardOutput = output
            try process.run()
            let data = try output.fileHandleForReading.readToEnd() ?? Data()
            process.waitUntilExit()
            return String(decoding: data, as: UTF8.self)
        }

        // MARK: Traffic

        @Test func trafficThroughTheProxyIsRecordedAndExported() async throws {
            let server = try TestHTTPServer()
            defer { server.stop() }
            let service = try makeService()
            let session = RoutingSession(id: "net-traffic")
            let deviceID = session.device.id
            let statuses = StreamRecorder(service.statusUpdates(for: deviceID))
            try await statuses.wait { $0.first?.isCapturing == false }

            let status = try await service.startCapture(on: session)
            let port = try #require(status.proxyPort)
            try await statuses.wait { $0.contains { $0.isCapturing && $0.proxyHost == "127.0.0.1" && $0.routing == .automatic } }
            let events = StreamRecorder(service.events(for: deviceID))
            try await events.wait { $0.first == .snapshot([]) }

            let url = try #require(URL(string: "http://127.0.0.1:\(server.port)/v1/items?page=2"))
            var request = URLRequest(url: url)
            request.httpMethod = "POST"
            request.setValue("text/plain", forHTTPHeaderField: "Content-Type")
            request.httpBody = Data("hello".utf8)
            let configuration = URLSessionConfiguration.ephemeral
            configuration.connectionProxyDictionary = [
                "HTTPEnable": 1, "HTTPProxy": "127.0.0.1", "HTTPPort": port,
            ]
            let (data, response) = try await URLSession(configuration: configuration).data(for: request)
            #expect((response as? HTTPURLResponse)?.statusCode == 200)
            #expect(String(decoding: data, as: UTF8.self) == TestHTTPServer.responseBody)

            // Events: the request, then its changes, ending completed.
            try await events.wait { events in
                events.contains { if case .request(let r) = $0 { r.url == url.absoluteString && r.state == .completed } else { false } }
            }
            let recorded = await service.requests(for: deviceID)
            #expect(recorded.count == 1)
            let entry = try #require(recorded.first)
            #expect(entry.deviceID == deviceID)
            #expect(entry.kind == .http)
            #expect(entry.method == "POST")
            #expect(entry.host == "127.0.0.1")
            #expect(entry.pathAndQuery == "/v1/items?page=2")
            #expect(entry.status == 200)
            #expect(entry.requestBodySize == 5)
            #expect(entry.responseBodySize == Int64(TestHTTPServer.responseBody.utf8.count))
            #expect(entry.responseHeader("Content-Type") == "application/json")
            #expect(entry.finishedAt != nil && entry.respondedAt != nil)

            let requestBody = try #require(try await service.body(.request, of: entry.id))
            #expect(requestBody.data == Data("hello".utf8))
            #expect(requestBody.contentType == "text/plain")
            let responseBody = try #require(try await service.body(.response, of: entry.id))
            #expect(responseBody.data == Data(TestHTTPServer.responseBody.utf8))
            #expect(!responseBody.isTruncated)
            #expect(server.receivedBodies == ["hello"])

            let file = FileManager.default.temporaryDirectory.appending(path: "TetherExport-\(UUID().uuidString).har")
            defer { try? FileManager.default.removeItem(at: file) }
            #expect(try await service.exportHAR(deviceID: deviceID, requestIDs: nil, to: file) == 1)
            let har = try JSONSerialization.jsonObject(with: Data(contentsOf: file))
            let log = try #require((har as? [String: Any])?["log"] as? [String: Any])
            #expect(log["version"] as? String == "1.2")
            let entries = try #require(log["entries"] as? [[String: Any]])
            #expect(entries.count == 1)
            #expect((entries.first?["request"] as? [String: Any])?["url"] as? String == url.absoluteString)
            #expect(try await service.exportHAR(deviceID: deviceID, requestIDs: [entry.id + 1000], to: file) == 0)
            let none = try JSONSerialization.jsonObject(with: Data(contentsOf: file))
            #expect(((none as? [String: Any])?["log"] as? [String: Any])?["entries"] as? [Any] != nil)
            let missing = file.appending(path: "no-folder.har")
            await #expect(throws: POSIXError(.ENOTDIR)) {
                try await service.exportHAR(deviceID: deviceID, requestIDs: nil, to: missing)
            }

            let curl = try await service.curlCommand(for: entry.id)
            #expect(curl.hasPrefix("curl"))
            #expect(curl.contains(url.absoluteString))
            #expect(curl.contains("--data-binary 'hello'"))

            try await statuses.wait { $0.contains { $0.hasSeenTraffic && $0.isCapturing } }
            try await service.stopCapture(deviceID: deviceID)
            try await statuses.wait { $0.last.map { !$0.isCapturing && $0.hasSeenTraffic } ?? false }
            // Statuses never repeat back to back.
            let seen = statuses.items
            #expect(zip(seen, seen.dropFirst()).allSatisfy { $0 != $1 })

            // What was recorded stays after stop, until clear.
            #expect(await service.requests(for: deviceID).count == 1)
            await service.clear(deviceID: deviceID)
            #expect(await service.requests(for: deviceID).isEmpty)
            try await events.wait { $0.last == .snapshot([]) }
            #expect(try await service.body(.response, of: entry.id) == nil)
            await #expect(throws: DeviceError.self) { try await service.curlCommand(for: entry.id) }
        }

        // MARK: Helpers

        private func makeService() throws -> ProxyNetworkCaptureService {
            try ProxyNetworkCaptureService(dataDirectory: TestFiles.folder())
        }
    }
}

// MARK: Sessions

private func descriptor(_ id: String) -> DeviceDescriptor {
    DeviceDescriptor(
        id: DeviceID(id), name: id, kind: .simulator, platform: .iOS, osVersion: "26.0", modelName: "iPhone 17",
        state: .booted, backendID: "test"
    )
}

/// A session that records the routes it is given and fails when told to. With `proxyHost` and
/// `certificateStep` it stands in for an Android emulator.
final class RoutingSession: NetworkRoutingSession {
    let device: DeviceDescriptor
    var capabilities: DeviceCapabilities { [] }
    private let recorded = Mutex<[NetworkRoute?]>([])
    let failure = Mutex<String?>(nil)
    let failSetup = Mutex(false)
    private let proxyHost: String?
    /// Reported after a route is set, cleared when it is taken off.
    private let step: String?
    private let currentStep = Mutex<String?>(nil)

    init(id: String, proxyHost: String? = nil, certificateStep: String? = nil) {
        device = descriptor(id)
        self.proxyHost = proxyHost
        step = certificateStep
    }

    init(device: DeviceDescriptor, proxyHost: String? = nil, certificateStep: String? = nil) {
        self.device = device
        self.proxyHost = proxyHost
        step = certificateStep
    }

    var networkProxyHost: String { proxyHost ?? "127.0.0.1" }
    var networkCertificateStep: String? { currentStep.withLock { $0 } }

    var routes: [NetworkRoute?] { recorded.withLock { $0 } }

    func setNetworkRoute(_ route: NetworkRoute?) async throws {
        recorded.withLock { $0.append(route) }
        if route != nil, failSetup.withLock({ $0 }) { throw DeviceError.operationFailed("No reply.") }
        if let message = failure.withLock({ $0 }) { throw DeviceError.operationFailed(message) }
        currentStep.withLock { $0 = route == nil ? nil : step }
    }
}

/// A session Tether cannot route: a phone.
private final class PlainSession: DeviceSession {
    let device: DeviceDescriptor
    var capabilities: DeviceCapabilities { [] }

    init(id: String) {
        var device = descriptor(id)
        device.kind = .physical
        self.device = device
    }
}

// MARK: Streams

/// Reads a stream into an array in the background.
private final class StreamRecorder<Element: Sendable>: Sendable {
    private let storage = LockedList<Element>()
    private let task: Task<Void, Never>

    init(_ stream: AsyncStream<Element>) {
        let storage = storage
        task = Task {
            for await element in stream { storage.append(element) }
        }
    }

    deinit { task.cancel() }

    var items: [Element] { storage.items }

    /// Waits until the elements so far satisfy `condition`, for up to 10 seconds.
    func wait(
        _ condition: ([Element]) -> Bool, sourceLocation: SourceLocation = #_sourceLocation
    ) async throws {
        let deadline = ContinuousClock.now + .seconds(10)
        while ContinuousClock.now < deadline {
            if condition(items) { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        Issue.record("Timed out; got \(items)", sourceLocation: sourceLocation)
    }
}

private final class LockedList<Element: Sendable>: Sendable {
    private let elements = Mutex<[Element]>([])
    func append(_ element: Element) { elements.withLock { $0.append(element) } }
    var items: [Element] { elements.withLock { $0 } }
}

// MARK: Sockets

/// True once nothing accepts TCP connections on 127.0.0.1:`port`, waiting up to two seconds.
///
/// A proxy closes its listening socket before stopping returns, but for a moment that is not always
/// the last copy of it. Other suites in this process start child processes while these tests run,
/// and a child holds a copy of every open socket from the moment it is forked until it starts its
/// program. A connection made in that moment is still accepted. With every suite running, the port
/// was seen to answer for up to 40 ms after its proxy had stopped; with these suites alone, never.
func portGoesQuiet(_ port: Int) async -> Bool {
    let deadline = ContinuousClock.now + .seconds(2)
    while portAnswers(port) {
        guard ContinuousClock.now < deadline else { return false }
        try? await Task.sleep(for: .milliseconds(2))
    }
    return true
}

/// True when something accepts TCP connections on 127.0.0.1:`port`.
func portAnswers(_ port: Int) -> Bool {
    let fd = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP)
    guard fd >= 0 else { return false }
    defer { close(fd) }
    var address = loopback(port: UInt16(port))
    return withUnsafePointer(to: &address) {
        $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) }
    } == 0
}

private func loopback(port: UInt16) -> sockaddr_in {
    var address = sockaddr_in()
    address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
    address.sin_family = sa_family_t(AF_INET)
    address.sin_port = port.bigEndian
    address.sin_addr.s_addr = UInt32(0x7F00_0001).bigEndian
    return address
}

/// An HTTP/1.1 server on 127.0.0.1 that answers every request with the same JSON and keeps the
/// request bodies it got.
final class TestHTTPServer: Sendable {
    static let responseBody = #"{"ok":true}"#
    let port: Int
    private let fd: Int32
    private let bodies = LockedList<String>()

    var receivedBodies: [String] { bodies.items }

    init() throws {
        let fd = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP)
        guard fd >= 0 else { throw POSIXError(.EMFILE) }
        var address = loopback(port: 0)
        let bound = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) }
        }
        guard bound == 0, listen(fd, 16) == 0 else {
            close(fd)
            throw POSIXError(.EADDRINUSE)
        }
        var local = sockaddr_in()
        var length = socklen_t(MemoryLayout<sockaddr_in>.size)
        _ = withUnsafeMutablePointer(to: &local) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(fd, $0, &length) }
        }
        self.fd = fd
        port = Int(UInt16(bigEndian: local.sin_port))
        let bodies = bodies
        Thread.detachNewThread {
            while true {
                let client = accept(fd, nil, nil)
                if client < 0 { return }
                Self.serve(client, bodies: bodies)
            }
        }
    }

    func stop() {
        shutdown(fd, SHUT_RDWR)
        close(fd)
    }

    private static func serve(_ client: Int32, bodies: LockedList<String>) {
        defer { close(client) }
        var received = Data()
        var buffer = [UInt8](repeating: 0, count: 4096)
        let separator = Data("\r\n\r\n".utf8)
        while true {
            if let end = received.range(of: separator) {
                let head = String(decoding: received[..<end.lowerBound], as: UTF8.self)
                let length = head.split(separator: "\r\n")
                    .first { $0.lowercased().hasPrefix("content-length:") }
                    .flatMap { Int($0.split(separator: ":")[1].trimmingCharacters(in: .whitespaces)) } ?? 0
                if received.count - end.upperBound >= length {
                    let body = received[end.upperBound..<(end.upperBound + length)]
                    bodies.append(String(decoding: body, as: UTF8.self))
                    break
                }
            }
            let count = read(client, &buffer, buffer.count)
            if count <= 0 { return }
            received.append(contentsOf: buffer[..<count])
        }
        let response = """
            HTTP/1.1 200 OK\r
            Content-Type: application/json\r
            Content-Length: \(responseBody.utf8.count)\r
            Connection: close\r
            \r
            \(responseBody)
            """
        let bytes = Array(response.utf8)
        _ = bytes.withUnsafeBytes { write(client, $0.baseAddress, $0.count) }
    }
}

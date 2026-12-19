import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting

extension ProxySuites {
    /// The `network_*` tools over MCP, through the FFI host bridge, against the real
    /// `ProxyNetworkCaptureService` with a fake session that records its routes.
    @Suite("Network tools")
    struct NetworkToolTests {
        static let toolNames = [
            "network_start", "network_stop", "network_status", "network_requests", "network_request",
            "network_clear", "network_export_har", "network_set_conditions",
        ]

        /// Hands out a routing session for the booted iPhone, wrapping the fake backend otherwise.
        /// With `emulatorStep`, it also offers a booted Android emulator ("FAKE-EMULATOR") whose
        /// session could not trust the certificate and says so.
        final class RoutingBackend: DeviceBackend {
            let inner: FakeBackend
            let session: RoutingSession
            let emulator: RoutingSession?

            init(_ inner: FakeBackend, emulatorStep: String? = nil) {
                self.inner = inner
                let device = FakeBackend.sampleDevices(backendID: inner.id)[0]
                session = RoutingSession(device: device)
                emulator = emulatorStep.map { step in
                    let android = DeviceDescriptor(
                        id: "FAKE-EMULATOR", name: "Fake Pixel", kind: .emulator, platform: .android, osVersion: "10",
                        modelName: "Pixel 5", state: .booted, backendID: inner.id)
                    return RoutingSession(device: android, proxyHost: "10.0.2.2", certificateStep: step)
                }
            }

            var id: String { inner.id }
            var displayName: String { inner.displayName }
            func devices() async throws -> [DeviceDescriptor] {
                try await inner.devices() + (emulator.map { [$0.device] } ?? [])
            }
            func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { inner.deviceChanges() }
            func openSession(for id: DeviceID) async throws -> any DeviceSession {
                if id == session.device.id { return session }
                if let emulator, id == emulator.device.id { return emulator }
                return try await inner.openSession(for: id)
            }
        }

        struct Setup {
            var fixture: Fixture
            var service: ProxyNetworkCaptureService
            var session: RoutingSession
            var folder: URL
            var emulator: RoutingSession?
        }

        func setup(
            approvals: [ScriptedApprovals.Answer] = [.decide(.allowOnce)], network: Bool = true,
            emulatorStep: String? = nil, deviceHolds: (any AgentDeviceHolds)? = nil
        ) throws -> Setup {
            let folder = URL(filePath: "/tmp/tether-nettool-\(UUID().uuidString.prefix(8).lowercased())", directoryHint: .isDirectory)
            let service = try ProxyNetworkCaptureService(dataDirectory: folder.appending(path: "Data"))
            let holder = Mutex<RoutingBackend?>(nil)
            let fixture = Fixture(
                approvals: approvals,
                options: {
                    if network { $0.network = service }
                    $0.deviceHolds = deviceHolds
                },
                registryBackends: { fake in
                    let backend = RoutingBackend(fake, emulatorStep: emulatorStep)
                    holder.withLock { $0 = backend }
                    return [backend]
                })
            let backend = holder.withLock { $0 }!
            return Setup(
                fixture: fixture, service: service, session: backend.session, folder: folder, emulator: backend.emulator)
        }

        @Test func toolsAreListedOnlyWithAService() async throws {
            let with = try setup()
            defer { try? FileManager.default.removeItem(at: with.folder) }
            let client = try await with.fixture.started()
            defer { client.close() }
            let names = try await client.request("tools/list")["tools"]?.array.compactMap { $0["name"]?.string } ?? []
            for name in Self.toolNames { #expect(names.contains(name), "\(name) missing") }

            let without = Fixture()
            let other = try await without.started()
            defer { other.close() }
            let others = try await other.request("tools/list")["tools"]?.array.compactMap { $0["name"]?.string } ?? []
            #expect(!others.contains { $0.hasPrefix("network_") })
            #expect(!others.isEmpty)
        }

        @Test func captureRecordsTrafficAndTheToolsReadIt() async throws {
            let setup = try setup()
            defer { try? FileManager.default.removeItem(at: setup.folder) }
            let http = try TestHTTPServer()
            defer { http.stop() }
            let client = try await setup.fixture.started()
            defer { client.close() }
            let device: JSON = "FAKE-IPHONE"

            let started = try await client.call("network_start", ["device": device])
            #expect(!started.isError, "\(started.text)")
            let request = try #require(setup.fixture.approvals.requests.first)
            #expect(request.tool == "network_start")
            #expect(request.deviceID == "FAKE-IPHONE")
            let port = try #require(setup.session.routes.first??.proxyPort)
            #expect(setup.session.routes.count == 1)
            #expect(portAnswers(port))
            #expect(await setup.service.status(for: "FAKE-IPHONE").isCapturing)

            let url = try #require(URL(string: "http://127.0.0.1:\(http.port)/v1/items?page=2"))
            var urlRequest = URLRequest(url: url)
            urlRequest.httpMethod = "POST"
            urlRequest.setValue("text/plain", forHTTPHeaderField: "Content-Type")
            urlRequest.setValue("Tether-Test", forHTTPHeaderField: "X-Probe")
            urlRequest.httpBody = Data("hello".utf8)
            let configuration = URLSessionConfiguration.ephemeral
            configuration.connectionProxyDictionary = ["HTTPEnable": 1, "HTTPProxy": "127.0.0.1", "HTTPPort": port]
            let (_, response) = try await URLSession(configuration: configuration).data(for: urlRequest)
            #expect((response as? HTTPURLResponse)?.statusCode == 200)

            let listed = try await eventually(.seconds(10)) {
                let result = try await client.call("network_requests", ["device": device])
                return result.text.contains("/v1/items")
            }
            #expect(listed)
            let list = try await client.call("network_requests", ["device": device])
            #expect(!list.isError, "\(list.text)")
            #expect(list.text.contains("POST"), "\(list.text)")

            let id = try #require(await setup.service.requests(for: "FAKE-IPHONE").first?.id)
            let detail = try await client.call("network_request", ["device": device, "id": .number(Double(id))])
            #expect(!detail.isError, "\(detail.text)")
            #expect(detail.text.lowercased().contains("x-probe"), "\(detail.text)")
            #expect(detail.text.contains("hello"), "\(detail.text)")
            #expect(detail.text.contains(TestHTTPServer.responseBody), "\(detail.text)")

            let har = setup.folder.appending(path: "capture.har")
            let exported = try await client.call("network_export_har", ["device": device, "path": .string(har.path(percentEncoded: false))])
            #expect(!exported.isError, "\(exported.text)")
            let object = try JSONSerialization.jsonObject(with: Data(contentsOf: har)) as? [String: Any]
            let entries = (object?["log"] as? [String: Any])?["entries"] as? [[String: Any]]
            #expect(entries?.count == 1)

            let stopped = try await client.call("network_stop", ["device": device])
            #expect(!stopped.isError, "\(stopped.text)")
            #expect(setup.session.routes.last == .some(nil))
            #expect(!(await setup.service.status(for: "FAKE-IPHONE")).isCapturing)
            #expect(await portGoesQuiet(port))
            // What was recorded stays until clear.
            #expect(await setup.service.requests(for: "FAKE-IPHONE").count == 1)

            let cleared = try await client.call("network_clear", ["device": device])
            #expect(!cleared.isError, "\(cleared.text)")
            #expect(await setup.service.requests(for: "FAKE-IPHONE").isEmpty)
            let empty = try await client.call("network_requests", ["device": device])
            #expect(!empty.text.contains("/v1/items"), "\(empty.text)")
        }

        @Test func conditionsSlowTrafficThroughTheProxyUntilCaptureStops() async throws {
            let setup = try setup()
            defer { try? FileManager.default.removeItem(at: setup.folder) }
            let http = try TestHTTPServer()
            defer { http.stop() }
            let client = try await setup.fixture.started()
            defer { client.close() }
            let device: JSON = "FAKE-IPHONE"

            let early = try await client.call("network_set_conditions", ["device": device, "preset": "3g"])
            #expect(early.isError)
            #expect(early.text.contains("network_start"), "\(early.text)")

            let started = try await client.call("network_start", ["device": device])
            #expect(!started.isError, "\(started.text)")
            let port = try #require(setup.session.routes.first??.proxyPort)

            let set = try await client.call(
                "network_set_conditions", ["device": device, "preset": "3g", "latency_ms": .number(400)])
            #expect(!set.isError, "\(set.text)")
            let status = await setup.service.status(for: "FAKE-IPHONE")
            #expect(status.conditions?.label == "3G (adjusted)")
            #expect(status.conditions?.latencyMs == 400)
            #expect(status.conditions?.downloadKbps == 780)
            let reported = try await client.call("network_status", ["device": device])
            #expect(reported.text.contains("Network conditions: 3G (adjusted)"), "\(reported.text)")

            let url = try #require(URL(string: "http://127.0.0.1:\(http.port)/slow"))
            let configuration = URLSessionConfiguration.ephemeral
            configuration.connectionProxyDictionary = ["HTTPEnable": 1, "HTTPProxy": "127.0.0.1", "HTTPPort": port]
            let begin = ContinuousClock.now
            let (_, response) = try await URLSession(configuration: configuration).data(from: url)
            #expect((response as? HTTPURLResponse)?.statusCode == 200)
            #expect(ContinuousClock.now - begin >= .milliseconds(400))

            let recorded = await eventually(.seconds(10)) {
                await setup.service.requests(for: "FAKE-IPHONE").contains { $0.conditions != nil }
            }
            #expect(recorded)
            let note = await setup.service.requests(for: "FAKE-IPHONE").first?.conditions
            #expect(note?.hasPrefix("3G (adjusted), +400 ms") == true, "\(note ?? "nil")")
            let list = try await client.call("network_requests", ["device": device])
            #expect(list.text.contains("conditions: 3G (adjusted)"), "\(list.text)")

            let stopped = try await client.call("network_stop", ["device": device])
            #expect(!stopped.isError, "\(stopped.text)")
            #expect(await setup.service.status(for: "FAKE-IPHONE").conditions == nil)
        }

        @Test func anEmulatorThatCannotTrustTheCertificateSaysWhatThePersonMustDo() async throws {
            let step = "On the emulator, install Tether-CA.crt from Downloads."
            let setup = try setup(emulatorStep: step)
            defer { try? FileManager.default.removeItem(at: setup.folder) }
            let client = try await setup.fixture.started()
            defer { client.close() }
            let emulator = try #require(setup.emulator)

            let started = try await client.call("network_start", ["device": "FAKE-EMULATOR"])
            #expect(!started.isError, "\(started.text)")
            let port = try #require(emulator.routes.first??.proxyPort)
            #expect(started.text.contains("Network capture on Fake Pixel is on: proxy 10.0.2.2:\(port)."), "\(started.text)")
            #expect(started.text.contains("Android's global HTTP proxy setting"), "\(started.text)")

            let status = try await client.call("network_status", ["device": "FAKE-EMULATOR"])
            #expect(status.text.contains("ask the person with the emulator (request_user)"), "\(status.text)")
            #expect(status.text.hasSuffix("1. [not done] \(step)"), "\(status.text)")

            let stopped = try await client.call("network_stop", ["device": "FAKE-EMULATOR"])
            #expect(stopped.text.contains("Android's proxy setting is off again"), "\(stopped.text)")
            #expect(emulator.routes.last == .some(nil))
        }

        @Test func aDeniedStartStartsNothing() async throws {
            let setup = try setup(approvals: [.decide(.deny)])
            defer { try? FileManager.default.removeItem(at: setup.folder) }
            let client = try await setup.fixture.started()
            defer { client.close() }

            let denied = try await client.call("network_start", ["device": "FAKE-IPHONE"])
            #expect(denied.isError)
            #expect(setup.fixture.approvals.requests.count == 1)
            #expect(setup.session.routes.isEmpty)
            #expect(!(await setup.service.status(for: "FAKE-IPHONE")).isCapturing)
        }

        /// On a Mac that keeps device sessions, a capture an agent starts is left to the agents'
        /// session there: when it ends, the capture stops, the device's proxy setting goes and its
        /// network conditions are lifted. One the agent stops itself is taken off the session.
        @Test func aCaptureAnAgentLeavesRunningStopsWithTheAgentsSession() async throws {
            let holds = RecordedDeviceHolds()
            let setup = try setup(deviceHolds: holds)
            defer { try? FileManager.default.removeItem(at: setup.folder) }
            let client = try await setup.fixture.started()
            defer { client.close() }
            let device: JSON = "FAKE-IPHONE"

            let started = try await client.call("network_start", ["device": device])
            #expect(!started.isError, "\(started.text)")
            let set = try await client.call("network_set_conditions", ["device": device, "preset": "3g"])
            #expect(!set.isError, "\(set.text)")
            let cleanup = try #require(holds.cleanup("network", on: "FAKE-IPHONE"))
            try await cleanup()
            let status = await setup.service.status(for: "FAKE-IPHONE")
            #expect(!status.isCapturing)
            #expect(status.conditions == nil)
            #expect(setup.session.routes.last == .some(nil))
            // Nothing left to stop.
            try await cleanup()

            let again = try await client.call("network_start", ["device": device])
            #expect(!again.isError, "\(again.text)")
            let stopped = try await client.call("network_stop", ["device": device])
            #expect(!stopped.isError, "\(stopped.text)")
            #expect(holds.cleanup("network", on: "FAKE-IPHONE") == nil)
            #expect(holds.removed == ["FAKE-IPHONE network"])
        }
    }
}

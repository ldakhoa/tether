import Foundation
import Synchronization
import Testing
@testable import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreFFI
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
            emulatorStep: String? = nil, deviceHolds: (any AgentDeviceHolds)? = nil,
            wrapped: ((ProxyNetworkCaptureService) -> any NetworkCaptureService)? = nil
        ) throws -> Setup {
            let folder = URL(filePath: "/tmp/tether-nettool-\(UUID().uuidString.prefix(8).lowercased())", directoryHint: .isDirectory)
            let service = try ProxyNetworkCaptureService(dataDirectory: folder.appending(path: "Data"))
            let holder = Mutex<RoutingBackend?>(nil)
            let fixture = Fixture(
                approvals: approvals,
                options: {
                    if network { $0.network = wrapped?(service) ?? service }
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

        /// Exercise both sides of the Swift bridge without opening an agent socket.
        @Test func browserCleanupUsesTheCaptureReturnedAcrossTheBridge() async throws {
            let setup = try setup(approvals: [])
            defer { try? FileManager.default.removeItem(at: setup.folder) }
            await setup.fixture.registry.refresh()
            let server = setup.fixture.server
            let device = "FAKE-IPHONE"
            func browser(_ tool: String, _ arguments: String = "{}") async throws -> AgentRemoteToolOutput {
                try await server.callRemoteTool(
                    clientID: "browser", clientName: "Test Browser", deviceID: device,
                    tool: tool, argumentsJSON: arguments, timeout: .seconds(10), networkCapture: true)
            }
            do {
                let first = try #require(try await browser("network_start").captureID)
                let status = try await browser("network_status", #"{"format":"json"}"#)
                #expect(status.captureID == first)
                #expect(!status.text.contains("capture_id"))
                #expect(!status.text.contains("captureId"))
                #expect(!status.text.contains("captureID"))
                try await setup.service.stopCapture(deviceID: "FAKE-IPHONE")
                let second = try #require(try await setup.service.startCapture(on: setup.session).captureID)
                #expect(second != first)
                // A Mac capture can have started after the browser checked status.
                // An idempotent browser request must not acquire a cleanup claim.
                #expect(try await browser("network_start").captureID == nil)
                #expect(try await browser("network_status").captureID == second)
                let routes = setup.session.routes.count
                try await server.stopCapture(on: device, captureID: first)
                #expect(try await browser("network_status").captureID == second)
                #expect(setup.session.routes.count == routes)
                try await server.stopCapture(on: device, captureID: second)
                #expect(try await browser("network_status").captureID == nil)
                #expect(await setup.service.status(for: "FAKE-IPHONE").isCapturing == false)
            } catch {
                try? await setup.service.stopCapture(deviceID: "FAKE-IPHONE")
                throw error
            }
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
            #expect(exported.text.contains("Saved 1 request of"), "\(exported.text)")

            // The system's reason reaches the agent, and a file that may not change stays.
            try FileManager.default.setAttributes([.posixPermissions: 0o444], ofItemAtPath: har.path(percentEncoded: false))
            let refused = try await client.call("network_export_har", ["device": device, "path": .string(har.path(percentEncoded: false))])
            #expect(refused.isError)
            #expect(refused.text.contains("capture.har: Permission denied (os error 13)."), "\(refused.text)")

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

        /// The Mac uses the same proxy directly. Give it a turn after rollback
        /// but before the failed Start reaches the Rust recovery path.
        final class MacAfterFailure: ForwardingCapture {
            let proxy: ProxyNetworkCaptureService
            init(_ proxy: ProxyNetworkCaptureService) { self.proxy = proxy }

            func startCaptureReporting(on session: any DeviceSession) async throws -> (status: NetworkCaptureStatus, started: Bool) {
                let routing = try #require(session as? RoutingSession)
                routing.failSetup.withLock { $0 = true }
                do {
                    return try await proxy.startCaptureReporting(on: session)
                } catch {
                    routing.failSetup.withLock { $0 = false }
                    let idle = await proxy.status(for: session.device.id)
                    try #require(!idle.isCapturing && !idle.routeResetPending)
                    _ = try await proxy.startCapture(on: session)
                    throw error
                }
            }
        }

        /// Counts what the tools read of the recorded requests.
        final class CountedReads: ForwardingCapture, NetworkRequestSelecting {
            struct Reads: Equatable {
                /// Times every recorded request was copied.
                var everything = 0
                /// The requests each selection brought.
                var selected: [Int] = []
            }

            let proxy: ProxyNetworkCaptureService
            private let reads = Mutex(Reads())
            init(_ proxy: ProxyNetworkCaptureService) { self.proxy = proxy }

            /// The reads since the last call.
            func take() -> Reads {
                reads.withLock { reads in
                    defer { reads = Reads() }
                    return reads
                }
            }

            func requests(for id: DeviceID) async -> [NetworkRequest] {
                reads.withLock { $0.everything += 1 }
                return await proxy.requests(for: id)
            }
            func selectRequests(for id: DeviceID, query: FfiNetworkQuery) async -> FfiNetworkSelection {
                let selection = await proxy.selectRequests(for: id, query: query)
                reads.withLock { $0.selected.append(selection.requests.count) }
                return selection
            }
        }

        /// A tool's call copies the requests its answer shows, not everything the device recorded.
        @Test func theToolsReadOnlyTheRequestsTheyShow() async throws {
            let counted = Mutex<CountedReads?>(nil)
            let setup = try setup(wrapped: { proxy in
                let service = CountedReads(proxy)
                counted.withLock { $0 = service }
                return service
            })
            defer { try? FileManager.default.removeItem(at: setup.folder) }
            let reads = try #require(counted.withLock { $0 })
            let http = try TestHTTPServer()
            defer { http.stop() }
            let client = try await setup.fixture.started()
            defer { client.close() }
            let device: JSON = "FAKE-IPHONE"
            let started = try await client.call("network_start", ["device": device])
            #expect(!started.isError, "\(started.text)")
            let port = try #require(setup.session.routes.first??.proxyPort)
            let configuration = URLSessionConfiguration.ephemeral
            configuration.connectionProxyDictionary = ["HTTPEnable": 1, "HTTPProxy": "127.0.0.1", "HTTPPort": port]
            let session = URLSession(configuration: configuration)
            for page in 1...5 {
                _ = try await session.data(from: try #require(URL(string: "http://127.0.0.1:\(http.port)/v1/items?page=\(page)")))
            }
            let finished = await eventually(.seconds(10)) {
                let recorded = await setup.service.requests(for: "FAKE-IPHONE")
                return recorded.count == 5 && recorded.allSatisfy { $0.finishedAt != nil }
            }
            #expect(finished)
            let id = try #require(await setup.service.requests(for: "FAKE-IPHONE").first?.id)

            let calls: [(String, [String: JSON], Int)] = [
                ("network_status", [:], 0),
                ("network_requests", ["limit": 2], 2),
                ("network_requests", ["url_contains": "PAGE=3"], 1),
                ("network_requests", ["url_contains": "nowhere"], 0),
                ("network_request", ["id": .number(Double(id))], 1),
            ]
            _ = reads.take()
            for (tool, arguments, shown) in calls {
                let result = try await client.call(tool, .object(arguments.merging(["device": device]) { $1 }))
                #expect(!result.isError, "\(result.text)")
                #expect(reads.take() == CountedReads.Reads(selected: [shown]), "\(tool) \(arguments)")
            }
            try await setup.service.stopCapture(deviceID: "FAKE-IPHONE")
        }

        @Test func aFailedAgentStartCannotAdoptTheMacCaptureBeforeRecovery() async throws {
            let holds = RecordedDeviceHolds()
            let setup = try setup(
                approvals: [.decide(.allowOnce), .decide(.allowOnce)], deviceHolds: holds, wrapped: MacAfterFailure.init)
            defer { try? FileManager.default.removeItem(at: setup.folder) }
            let client = try await setup.fixture.started()
            defer { client.close() }
            let device: JSON = "FAKE-IPHONE"
            let failed = try await client.call("network_start", ["device": device])
            #expect(failed.isError)
            let mac = await setup.service.status(for: "FAKE-IPHONE")
            try #require(mac.isCapturing && mac.captureID != nil)
            let routes = setup.session.routes
            try #require(routes.count == 3 && routes[1] == nil && routes[2] != nil)
            let refused = try await client.call("network_set_conditions", ["device": device, "preset": "3g"])
            #expect(refused.isError && refused.text.contains("not started by an agent"))
            let cleanup = holds.cleanup("network", on: "FAKE-IPHONE")
            #expect(cleanup == nil)
            try await cleanup?()
            let released = try await client.call("release_device", ["device": device])
            #expect(!released.isError)
            let next = try await client.call("network_status", ["device": device])
            #expect(!next.isError)
            let after = await setup.service.status(for: "FAKE-IPHONE")
            #expect(after.isCapturing && after.captureID == mac.captureID && after.conditions == nil)
            #expect(setup.session.routes == routes)
            try await setup.service.stopCapture(deviceID: "FAKE-IPHONE")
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

        @Test(arguments: [true, false])
        func unfinishedRouteResetsStayWithTheAgentsSession(failedStart: Bool) async throws {
            let holds = RecordedDeviceHolds()
            let setup = try setup(deviceHolds: holds)
            defer { try? FileManager.default.removeItem(at: setup.folder) }
            let client = try await setup.fixture.started()
            defer { client.close() }
            let device: JSON = "FAKE-IPHONE"
            if !failedStart {
                // Someone at the Mac started this capture. There is no prior agent cleanup.
                _ = try await setup.service.startCapture(on: setup.session)
                #expect(holds.cleanup("network", on: "FAKE-IPHONE") == nil)
            }
            setup.session.failure.withLock { $0 = "The device did not answer." }
            let failed = try await client.call(failedStart ? "network_start" : "network_stop", ["device": device])
            #expect(failed.isError)
            let status = try await client.call("network_status", ["device": device])
            #expect(status.text.contains("network_stop"))
            func checkStatus(pending: Bool) async throws {
                for tool in ["network_status", "network_requests"] {
                    let result = try await client.call(tool, ["device": device, "format": "json"])
                    #expect(!result.isError)
                    let data = try JSONSerialization.jsonObject(with: Data(result.text.utf8))
                    let object = try #require(data as? [String: Any])
                    #expect(object["capturing"] as? Bool == false)
                    #expect(object["routeResetPending"] as? Bool == pending)
                }
            }
            try await checkStatus(pending: true)
            let cleanup = try #require(holds.cleanup("network", on: "FAKE-IPHONE"))
            await #expect(throws: (any Error).self) { try await cleanup() }
            try await checkStatus(pending: true)
            setup.session.failure.withLock { $0 = nil }
            try await cleanup()
            try await checkStatus(pending: false)
            #expect(setup.session.routes.last == .some(nil))
            let count = setup.session.routes.count
            try await cleanup()
            #expect(setup.session.routes.count == count)
        }

        @Test(arguments: [true, false])
        func aPendingProxyResetDoesNotOwnALaterMacCapture(failedStart: Bool) async throws {
            let holds = RecordedDeviceHolds()
            let setup = try setup(deviceHolds: holds)
            defer { try? FileManager.default.removeItem(at: setup.folder) }
            let client = try await setup.fixture.started()
            defer { client.close() }
            if !failedStart { _ = try await setup.service.startCapture(on: setup.session) }
            setup.session.failure.withLock { $0 = "The device did not answer." }
            let failed = try await client.call(failedStart ? "network_start" : "network_stop", ["device": "FAKE-IPHONE"])
            #expect(failed.isError)
            let cleanup = try #require(holds.cleanup("network", on: "FAKE-IPHONE"))
            setup.session.failure.withLock { $0 = nil }
            let later = try await setup.service.startCapture(on: setup.session)
            #expect(later.isCapturing)
            #expect(!later.routeResetPending)
            try await cleanup()
            #expect(await setup.service.status(for: "FAKE-IPHONE").isCapturing)
            try await setup.service.stopCapture(deviceID: "FAKE-IPHONE")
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

        /// The agents' cleanup names the capture it stops. Once that capture has stopped and the
        /// person at the Mac has started another, ending the agents' session leaves the Mac's
        /// capture running, with its route.
        @Test func theAgentsCleanupLeavesACaptureTheMacStartedLater() async throws {
            let holds = RecordedDeviceHolds()
            let setup = try setup(deviceHolds: holds)
            defer { try? FileManager.default.removeItem(at: setup.folder) }
            let client = try await setup.fixture.started()
            defer { client.close() }

            let started = try await client.call("network_start", ["device": "FAKE-IPHONE"])
            #expect(!started.isError, "\(started.text)")
            let cleanup = try #require(holds.cleanup("network", on: "FAKE-IPHONE"))
            // At the Mac: stop the agent's capture, then start one of the person's own.
            try await setup.service.stopCapture(deviceID: "FAKE-IPHONE")
            let mac = try await setup.service.startCapture(on: setup.session)
            let routes = setup.session.routes.count

            try await cleanup()
            let status = await setup.service.status(for: "FAKE-IPHONE")
            #expect(status.isCapturing)
            #expect(status.captureID == mac.captureID)
            #expect(setup.session.routes.count == routes)
            try await setup.service.stopCapture(deviceID: "FAKE-IPHONE")
        }

        /// An agent may not set conditions on a capture it did not start or find on: they would
        /// outlive its session. On the capture it started they are allowed, and end with it.
        @Test func anAgentSetsConditionsOnlyOnTheAgentsCapture() async throws {
            let holds = RecordedDeviceHolds()
            let setup = try setup(approvals: [.decide(.allowOnce), .decide(.allowOnce)], deviceHolds: holds)
            defer { try? FileManager.default.removeItem(at: setup.folder) }
            let client = try await setup.fixture.started()
            defer { client.close() }
            let device: JSON = "FAKE-IPHONE"

            // A capture the person at the Mac started.
            _ = try await setup.service.startCapture(on: setup.session)
            let refused = try await client.call("network_set_conditions", ["device": device, "preset": "3g"])
            #expect(refused.isError)
            #expect(refused.text.contains("not started by an agent"), "\(refused.text)")
            #expect(await setup.service.status(for: "FAKE-IPHONE").conditions == nil)

            // Once an agent's network_start finds it on, it is the agents' capture.
            let adopted = try await client.call("network_start", ["device": device])
            #expect(!adopted.isError, "\(adopted.text)")
            let set = try await client.call("network_set_conditions", ["device": device, "preset": "3g"])
            #expect(!set.isError, "\(set.text)")
            #expect(await setup.service.status(for: "FAKE-IPHONE").conditions != nil)

            // The Mac restarts capture: a new capture, not the agents'.
            try await setup.service.stopCapture(deviceID: "FAKE-IPHONE")
            _ = try await setup.service.startCapture(on: setup.session)
            let again = try await client.call("network_set_conditions", ["device": device, "preset": "3g"])
            #expect(again.isError)
            #expect(await setup.service.status(for: "FAKE-IPHONE").conditions == nil)
            try await setup.service.stopCapture(deviceID: "FAKE-IPHONE")
        }
    }
}

/// A capture service in front of the real one. Whatever a test's service does not do itself, the
/// real one does.
protocol ForwardingCapture: NetworkCaptureService {
    var proxy: ProxyNetworkCaptureService { get }
}

extension ForwardingCapture {
    func startCaptureReporting(on session: any DeviceSession) async throws -> (status: NetworkCaptureStatus, started: Bool) {
        try await proxy.startCaptureReporting(on: session)
    }
    func status(for id: DeviceID) async -> NetworkCaptureStatus { await proxy.status(for: id) }
    func statusUpdates(for id: DeviceID) -> AsyncStream<NetworkCaptureStatus> { proxy.statusUpdates(for: id) }
    func stopCapture(deviceID: DeviceID) async throws { try await proxy.stopCapture(deviceID: deviceID) }
    func stopCapture(deviceID: DeviceID, captureID: UInt64) async throws {
        try await proxy.stopCapture(deviceID: deviceID, captureID: captureID)
    }
    func retryPendingRouteReset(deviceID: DeviceID) async throws {
        try await proxy.retryPendingRouteReset(deviceID: deviceID)
    }
    func requests(for id: DeviceID) async -> [NetworkRequest] { await proxy.requests(for: id) }
    func events(for id: DeviceID) -> AsyncStream<NetworkEvent> { proxy.events(for: id) }
    func body(_ part: NetworkBodyPart, of id: NetworkRequest.ID) async throws -> NetworkBody? {
        try await proxy.body(part, of: id)
    }
    func clear(deviceID: DeviceID) async { await proxy.clear(deviceID: deviceID) }
    func exportHAR(deviceID: DeviceID, requestIDs: [NetworkRequest.ID]?, to file: URL) async throws -> Int {
        try await proxy.exportHAR(deviceID: deviceID, requestIDs: requestIDs, to: file)
    }
    func curlCommand(for id: NetworkRequest.ID) async throws -> String { try await proxy.curlCommand(for: id) }
    func rootCertificateURL() async throws -> URL { try await proxy.rootCertificateURL() }
    func setConditions(_ conditions: NetworkConditions?, for id: DeviceID, captureID: UInt64) async throws
        -> NetworkCaptureStatus
    {
        try await proxy.setConditions(conditions, for: id, captureID: captureID)
    }
}

import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting
@testable import TetherHost
@testable import TetherRemoteHost

/// The runner Tether.app and the daemon share: the app keeps its server and, as a Fleet host,
/// accepts only simulators and emulators; the daemon holds its server weakly and lists the tools
/// that ask the person only while someone is at its terminal.
@Suite(.serialized, .timeLimit(.minutes(1)))
struct AgentToolRunnerTests {
    private final class Control: AgentAppControl {
        let offersDeviceControl = true
        let started = AsyncStream<String>.makeStream()
        let building = AsyncStream<Void>.makeStream()
        let stopped = AsyncStream<Bool>.makeStream()

        func settings() async throws -> [AgentSetting] { [] }
        func change(_ key: String, to value: String) async throws -> String { throw CancellationError() }
        func exportDiagnostics(into folder: URL) async throws -> AgentDiagnosticsExport { throw CancellationError() }
        func setUpDeviceControl(deviceID: String, team: String?, bundlePrefix: String?) async throws -> String {
            started.continuation.yield(deviceID)
            for await _ in building.stream {}
            stopped.continuation.yield(Task.isCancelled)
            try Task.checkCancellation()
            return "Ready."
        }
        func removeDeviceControl(deviceID: String) async throws -> String? {
            "Could not uninstall from /Users/someone/project."
        }
    }

    @Test func controlIsOnlyOfferedByAnAttendedStandaloneHost() async throws {
        let folder = Self.scratchFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let registry = DeviceRegistry(backends: [])
        let server = Self.makeServer(registry: registry, folder: folder, app: Control())
        defer { withExtendedLifetime(server) {} }
        let attendance = Attendance()
        let runner = AgentToolRunner(server: server, isAttended: { attendance.isAttended }, controlStatus: { id, checkLock in
            RemoteToolOutput(text: "\(id)/\(checkLock)")
        })
        let changes: Set<String> = ["set_up_device_control", "remove_device_control"]
        let tools = changes.union(["get_device_control"])
        for unavailable in [runner, AgentToolRunner(server: server), AgentToolRunner(server: server, fleetRegistry: registry)] {
            #expect(await unavailable.tools().allSatisfy { !tools.contains($0.name) })
            for tool in tools {
                await #expect(throws: RemoteToolRefusal.self) { try await unavailable.call(Self.call(tool, on: "phone")) }
            }
        }
        attendance.isAttended = true
        let listed = await runner.tools().map(\.name)
        #expect(tools.isSubset(of: listed))
        #expect(await runner.askingTools().intersection(tools) == changes)
        #expect(await runner.hostTools().isDisjoint(with: tools))
        let status = Self.call("get_device_control", on: "phone")
        #expect(try await runner.call(status).text == "phone/false")
        let lock = Self.call("get_device_control", on: "phone", #"{"check_lock":true}"#)
        #expect(try await runner.call(lock).text == "phone/true")
        for input in [#"{"device":"other"}"#, #"{"check_lock":"true"}"#] {
            await #expect(throws: RemoteToolRefusal.self) {
                try await runner.call(Self.call("get_device_control", on: "phone", input))
            }
        }
        attendance.isAttended = false
        await #expect(throws: RemoteToolRefusal.self) { try await runner.call(status) }
    }

    @Test func cancellingBrowserSetupReachesTheHostThroughTheCore() async throws {
        let folder = Self.scratchFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        var phone = FakeBackend.sampleDevices(backendID: "fake")[0]
        phone.kind = .physical
        phone.platform = .iOS
        phone.state = .booted
        let registry = DeviceRegistry(backends: [FakeBackend(devices: [phone])])
        await registry.refresh()
        let app = Control()
        defer { app.building.continuation.finish() }
        let server = Self.makeServer(registry: registry, folder: folder, app: app, decision: .allowOnce)
        defer { withExtendedLifetime(server) {} }
        let runner = AgentToolRunner(server: server, isAttended: { true }, controlStatus: { _, _ in RemoteToolOutput(text: "{}") })
        let id = phone.id.rawValue
        let setup = Task {
            defer { app.started.continuation.finish() }
            return try await runner.call(Self.call("set_up_device_control", on: id))
        }
        try #require(await app.started.stream.first { _ in true } == id)
        setup.cancel()
        await #expect(throws: CancellationError.self) { try await setup.value }
        #expect(await app.stopped.stream.first { _ in true } == true)

        let removal = try await runner.call(Self.call("remove_device_control", on: id))
        #expect(removal.text.contains("could not remove the test runner"))
        #expect(!removal.text.contains("someone"))
    }

    @Test func unlockOnlyHandsOffTheNamedPhoneAtAnAttendedHost() async throws {
        final class Person: HandoffProvider {
            let requests = Mutex<[HandoffRequest]>([])
            func requestUser(_ request: HandoffRequest) async -> HandoffOutcome {
                requests.withLock { $0.append(request) }
                return .done
            }
        }
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        var phone = FakeBackend.sampleDevices(backendID: "fake")[0]
        phone.kind = .physical
        phone.platform = .iOS
        phone.state = .booted
        let registry = DeviceRegistry(backends: [FakeBackend(devices: [phone])])
        await registry.refresh()
        let person = Person()
        let server = Self.makeServer(registry: registry, folder: folder)
        let attendance = Attendance()
        let runner = AgentToolRunner(server: server, isAttended: { attendance.isAttended },
                                     unlock: BrowserUnlock(registry: registry, person: person))
        let call = Self.call("request_unlock", on: phone.id.rawValue)
        await #expect(throws: RemoteToolRefusal.self) { try await runner.call(call) }
        attendance.isAttended = true
        #expect(await runner.askingTools().contains("request_unlock"))
        await #expect(throws: RemoteToolRefusal.self) { try await runner.call(Self.call("request_unlock", on: "other")) }
        await #expect(throws: RemoteToolRefusal.self) {
            try await runner.call(Self.call("request_unlock", on: call.deviceID, #"{"device":"other"}"#))
        }
        _ = try await runner.call(call)
        let requests = person.requests.withLock { $0 }
        #expect(requests.count == 1)
        #expect(requests.first?.deviceID == phone.id)
        #expect(requests.first?.reason == .deviceLocked)
        withExtendedLifetime(server) {}
    }

    @Test func aPageIsOfferedTheRequestsAlsoWhileNobodyIsAtTheMac() async throws {
        struct Nothing: PersonRequests {
            func open() async -> [PersonRequest] { [] }
            func changes() -> AsyncStream<Void> { AsyncStream { _ in } }
            func answer(_ id: UUID, with outcome: HandoffOutcome) async {}
            func enterPasscode(_ passcode: Passcode, for id: UUID, remembering: Bool) async -> DeviceAutomation.Outcome { .unsupported }
            func useSavedPasscode(
                for id: UUID, by client: String, allowingWithoutTouchID: @escaping @Sendable () -> Bool
            ) async -> DeviceAutomation.Outcome { .unsupported }
        }
        let folder = FileManager.default.temporaryDirectory.appending(path: "AgentToolRunnerTests-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: folder) }
        let registry = DeviceRegistry(backends: [])
        let server = Self.makeServer(registry: registry, folder: folder)
        let call = Self.call("device_requests", on: "", #"{"action":"wait"}"#)

        let runner = AgentToolRunner(server: server, isAttended: { false }, requests: BrowserRequests(Nothing()))
        #expect(await runner.tools().contains { $0.name == "device_requests" })
        #expect(await runner.hostTools().contains("device_requests"))
        #expect(!(await runner.askingTools()).contains("device_requests"))
        #expect(try await runner.call(call).text.contains(#""requests":[]"#))

        // A page over many Macs, or a host that offers none.
        for runner in [AgentToolRunner(server: server, fleetRegistry: registry, requests: BrowserRequests(Nothing())), AgentToolRunner(server: server)] {
            #expect(!(await runner.tools()).contains { $0.name == "device_requests" })
            #expect(!(await runner.hostTools()).contains("device_requests"))
            await #expect(throws: (any Error).self) { try await runner.call(call) }
        }
        withExtendedLifetime(server) {}
    }

    /// Whether someone is at the daemon's terminal, changed while a runner holds it.
    private final class Attendance: Sendable {
        private let attended = Mutex(false)
        var isAttended: Bool {
            get { attended.withLock { $0 } }
            set { attended.withLock { $0 = newValue } }
        }
    }

    /// An agent server over fake devices, never started, with its folders in a scratch folder.
    private static func makeServer(
        registry: DeviceRegistry, folder: URL, recording: (any RecordingService)? = nil, app: (any AgentAppControl)? = nil,
        decision: ApprovalDecision = .deny
    ) -> TetherAgentServer {
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return TetherAgentServer(
            registry: registry, approvals: FixedApprovalProvider(decision), recording: recording,
            socketURL: folder.appending(path: "mcp.sock"),
            serverVersion: "test",
            options: TetherAgentServer.Options(
                screenshotsFolder: folder.appending(path: "Screenshots"), downloadsFolder: folder.appending(path: "Downloads"),
                derivedDataFolder: folder.appending(path: "Derived"), cachesFolder: folder.appending(path: "Caches"), app: app
            )
        )
    }

    private static func scratchFolder() -> URL {
        // Short, so the socket path stays within the Unix limit.
        URL(filePath: "/tmp/tether-host-\(UUID().uuidString)", directoryHint: .isDirectory)
    }

    private static func registry() async -> DeviceRegistry {
        let registry = DeviceRegistry(backends: [FakeBackend()])
        await registry.refresh()
        return registry
    }

    private static func call(_ tool: String, on deviceID: String, _ arguments: String = "{}") -> RemoteToolCall {
        RemoteToolCall(clientID: "browser-1", clientName: "Test Browser", deviceID: deviceID, tool: tool, argumentsJSON: arguments)
    }

    private final class FakeRoutingSession: NetworkRoutingSession {
        private struct State {
            var routes: [NetworkRoute?] = []
            var routeFailure: String?
            var resetFailure: String?
        }

        let device: DeviceDescriptor
        var capabilities: DeviceCapabilities { [] }
        private let state = Mutex(State())

        init(device: DeviceDescriptor) {
            self.device = device
        }

        var routes: [NetworkRoute?] { state.withLock { $0.routes } }

        func failRoute(_ message: String?) { state.withLock { $0.routeFailure = message } }
        func failReset(_ message: String?) { state.withLock { $0.resetFailure = message } }

        func setNetworkRoute(_ route: NetworkRoute?) async throws {
            let message = state.withLock { state -> String? in
                state.routes.append(route)
                return route == nil ? state.resetFailure : state.routeFailure
            }
            if let message { throw DeviceError.operationFailed(message) }
        }
    }

    private final class FakeRoutingBackend: DeviceBackend {
        let inner: FakeBackend
        let session: FakeRoutingSession

        init(_ inner: FakeBackend) {
            self.inner = inner
            session = FakeRoutingSession(device: FakeBackend.sampleDevices(backendID: inner.id)[0])
        }

        var id: String { inner.id }
        var displayName: String { inner.displayName }
        func devices() async throws -> [DeviceDescriptor] { try await inner.devices() }
        func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { inner.deviceChanges() }

        func openSession(for id: DeviceID) async throws -> any DeviceSession {
            if id == session.device.id { return session }
            return try await inner.openSession(for: id)
        }
    }

    private struct NetworkSetup {
        let folder: URL
        let networkDirectory: URL
        let registry: DeviceRegistry
        let session: FakeRoutingSession
        let service: ProxyNetworkCaptureService
        let server: TetherAgentServer

        func runner(daemon: Bool) -> AgentToolRunner {
            daemon
                ? AgentToolRunner(server: server, isAttended: { false })
                : AgentToolRunner(server: server, fleetRegistry: registry)
        }

        func finish() async {
            session.failRoute(nil)
            session.failReset(nil)
            _ = await service.stopAllCaptures()
            withExtendedLifetime(server) {}
            try? FileManager.default.removeItem(at: folder)
        }
    }

    private static func makeNetworkSetup() async throws -> NetworkSetup {
        let folder = scratchFolder()
        let networkDirectory = folder.appending(path: "Network", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let service = try ProxyNetworkCaptureService(dataDirectory: networkDirectory)
        let backend = FakeRoutingBackend(FakeBackend())
        let registry = DeviceRegistry(backends: [backend])
        await registry.refresh()
        let server = TetherAgentServer(
            registry: registry, approvals: FixedApprovalProvider(.deny),
            socketURL: folder.appending(path: "mcp.sock"),
            serverVersion: "test",
            options: TetherAgentServer.Options(
                screenshotsFolder: folder.appending(path: "Screenshots"),
                downloadsFolder: folder.appending(path: "Downloads"),
                derivedDataFolder: folder.appending(path: "Derived"),
                cachesFolder: folder.appending(path: "Caches"),
                network: service,
                temporarySimulators: TemporarySimulatorRecord(fileURL: folder.appending(path: "TemporarySimulators.json")),
                buildHistoryStore: folder.appending(path: "BuildHistory/builds.jsonl"),
                reviewsFolder: folder.appending(path: "Reviews"),
                runGoalConfig: folder.appending(path: "run-goal.json")
            )
        )
        return NetworkSetup(
            folder: folder, networkDirectory: networkDirectory, registry: registry,
            session: backend.session, service: service, server: server
        )
    }

    private static func networkCall(
        _ tool: String, on deviceID: String = "FAKE-IPHONE", _ arguments: String = "{}",
        allowsNetworkCapture: Bool = true, cleanup: RemoteToolCall.NetworkCleanup? = nil,
        startReceipt: RemoteStartReceipt? = nil, recordingCleanup: URL? = nil
    ) -> RemoteToolCall {
        var call = call(tool, on: deviceID, arguments)
        call.allowsNetworkCapture = allowsNetworkCapture
        call.networkCleanup = cleanup
        call.startReceipt = startReceipt
        call.recordingCleanup = recordingCleanup
        return call
    }

    private static func readNetworkStatus(
        via runner: AgentToolRunner
    ) async throws -> (capturing: Bool, routeResetPending: Bool, captureID: UInt64?) {
        let output = try await runner.call(networkCall("network_status", #"{"format":"json"}"#))
        #expect(!output.isError, "\(output.text)")
        #expect(!output.text.contains("capture_id"))
        #expect(!output.text.contains("captureId"))
        #expect(!output.text.contains("captureID"))
        let object = try #require(try JSONSerialization.jsonObject(with: Data(output.text.utf8)) as? [String: Any])
        let capturing = try #require(object["capturing"] as? Bool)
        let pending = try #require(object["routeResetPending"] as? Bool)
        return (capturing, pending, output.captureID)
    }

    @Test(arguments: [false, true])
    func aNetworkCleanupCallRetriesAFailedRouteResetAndSparesAReplacement(daemon: Bool) async throws {
        let setup = try await Self.makeNetworkSetup()
        do {
            let runner = setup.runner(daemon: daemon)
            let device = DeviceID("FAKE-IPHONE")
            let firstReceipt = RemoteStartReceipt()
            let started = try await runner.call(Self.networkCall("network_start", startReceipt: firstReceipt))
            #expect(!started.isError, "\(started.text)")
            let first = try #require(started.captureID)
            #expect(firstReceipt.confirmed?.captureID == first)
            #expect(setup.session.routes.count == 1)
            let route = try #require(setup.session.routes.first ?? nil)
            #expect(route.proxyHost == "127.0.0.1")
            #expect(route.proxyPort > 0)
            let privatePrefix = setup.networkDirectory.resolvingSymlinksInPath().path + "/"
            #expect(route.certificateURL.resolvingSymlinksInPath().path.hasPrefix(privatePrefix))
            let live = try await Self.readNetworkStatus(via: runner)
            #expect(live.capturing && !live.routeResetPending && live.captureID == first)

            // Stop with the exact receipt while route restoration fails.
            setup.session.failReset("The fake simulator did not answer.")
            let stopFailure = await #expect(throws: DeviceError.self) {
                try await runner.call(Self.networkCall("network_stop", cleanup: .capture(first)))
            }
            #expect(stopFailure == .operationFailed("The fake simulator did not answer."))
            #expect(setup.session.routes.count == 2)
            #expect(setup.session.routes.last == .some(nil))
            let afterStop = await setup.service.status(for: device)
            #expect(!afterStop.isCapturing && afterStop.routeResetPending && afterStop.captureID == nil)
            let pending = try await Self.readNetworkStatus(via: runner)
            #expect(!pending.capturing && pending.routeResetPending && pending.captureID == nil)

            // A failed route-reset retry keeps routeResetPending set.
            setup.session.failReset("Still unreachable.")
            let retryFailure = await #expect(throws: DeviceError.self) {
                try await runner.call(Self.networkCall("network_stop", cleanup: .routeReset))
            }
            #expect(retryFailure == .operationFailed("Still unreachable."))
            #expect(setup.session.routes.count == 3)
            #expect(await setup.service.status(for: device).routeResetPending)

            // Once route restoration works, .routeReset clears it and repeats as a no-op.
            setup.session.failReset(nil)
            let retried = try await runner.call(Self.networkCall("network_stop", cleanup: .routeReset))
            #expect(!retried.isError)
            #expect(retried.text == "Checked the device's proxy settings.")
            #expect(setup.session.routes.count == 4)
            #expect(setup.session.routes.last == .some(nil))
            let cleared = try await Self.readNetworkStatus(via: runner)
            #expect(!cleared.capturing && !cleared.routeResetPending && cleared.captureID == nil)
            _ = try await runner.call(Self.networkCall("network_stop", cleanup: .routeReset))
            #expect(setup.session.routes.count == 4)

            // A replacement capture survives both a stale capture receipt and a stale route reset.
            let secondReceipt = RemoteStartReceipt()
            let replacement = try await runner.call(Self.networkCall("network_start", startReceipt: secondReceipt))
            #expect(!replacement.isError, "\(replacement.text)")
            let second = try #require(replacement.captureID)
            #expect(second != first)
            #expect(secondReceipt.confirmed?.captureID == second)
            #expect(setup.session.routes.count == 5)

            let staleStop = try await runner.call(Self.networkCall("network_stop", cleanup: .capture(first)))
            #expect(!staleStop.isError)
            let staleReset = try await runner.call(Self.networkCall("network_stop", cleanup: .routeReset))
            #expect(!staleReset.isError)
            #expect(setup.session.routes.count == 5)
            let surviving = try await Self.readNetworkStatus(via: runner)
            #expect(surviving.capturing && !surviving.routeResetPending && surviving.captureID == second)

            // The replacement's own receipt stops it cleanly.
            let stopped = try await runner.call(Self.networkCall("network_stop", cleanup: .capture(second)))
            #expect(!stopped.isError)
            #expect(setup.session.routes.count == 6)
            #expect(setup.session.routes.last == .some(nil))
            let done = await setup.service.status(for: device)
            #expect(!done.isCapturing && !done.routeResetPending && done.captureID == nil)
            await setup.finish()
        } catch {
            await setup.finish()
            throw error
        }
    }

    @Test(arguments: [false, true])
    func aFailedNetworkStartKeepsPendingRouteResetUntilReplacement(daemon: Bool) async throws {
        let setup = try await Self.makeNetworkSetup()
        do {
            let runner = setup.runner(daemon: daemon)
            let device = DeviceID("FAKE-IPHONE")
            setup.session.failRoute("Proxy setup failed.")
            setup.session.failReset("Reset failed.")

            let failedReceipt = RemoteStartReceipt()
            let startError = await #expect(throws: RemoteToolRefusal.self) {
                try await runner.call(Self.networkCall("network_start", startReceipt: failedReceipt))
            }
            #expect(startError?.message.contains("Proxy setup failed.") == true)
            #expect(failedReceipt.confirmed != nil && failedReceipt.confirmed?.captureID == nil)
            #expect(setup.session.routes.count == 2)
            #expect(setup.session.routes.last == .some(nil))
            let pending = try await Self.readNetworkStatus(via: runner)
            #expect(!pending.capturing && pending.routeResetPending && pending.captureID == nil)

            let retryError = await #expect(throws: DeviceError.self) {
                try await runner.call(Self.networkCall("network_stop", cleanup: .routeReset))
            }
            #expect(retryError == .operationFailed("Reset failed."))
            #expect(setup.session.routes.count == 3)
            #expect(await setup.service.status(for: device).routeResetPending)

            // Once the device recovers, a new start restores the old route first.
            setup.session.failRoute(nil)
            setup.session.failReset(nil)
            let replacementReceipt = RemoteStartReceipt()
            let replacement = try await runner.call(Self.networkCall("network_start", startReceipt: replacementReceipt))
            #expect(!replacement.isError, "\(replacement.text)")
            let replacementID = try #require(replacement.captureID)
            #expect(replacementReceipt.confirmed?.captureID == replacementID)
            try #require(setup.session.routes.count == 5)
            #expect(setup.session.routes[3] == nil)

            // A stale route reset must leave the replacement capture alone.
            let staleReset = try await runner.call(Self.networkCall("network_stop", cleanup: .routeReset))
            #expect(!staleReset.isError)
            #expect(setup.session.routes.count == 5)
            let live = try await Self.readNetworkStatus(via: runner)
            #expect(live.capturing && !live.routeResetPending && live.captureID == replacementID)

            let stopped = try await runner.call(Self.networkCall("network_stop", cleanup: .capture(replacementID)))
            #expect(!stopped.isError)
            #expect(setup.session.routes.count == 6)
            #expect(setup.session.routes.last == .some(nil))
            let done = await setup.service.status(for: device)
            #expect(!done.isCapturing && !done.routeResetPending && done.captureID == nil)
            await setup.finish()
        } catch {
            await setup.finish()
            throw error
        }
    }

    @Test(arguments: [false, true])
    func directNetworkCaptureRequiresTheExactCleanupKey(daemon: Bool) async throws {
        let setup = try await Self.makeNetworkSetup()
        do {
            let runner = daemon ? setup.runner(daemon: true) : AgentToolRunner(server: setup.server)
            for spelling in ["fake-iphone", " FAKE-IPHONE ", setup.session.device.name] {
                let receipt = RemoteStartReceipt()
                await #expect(throws: RemoteToolRefusal.self) {
                    try await runner.call(Self.networkCall("network_start", on: spelling, startReceipt: receipt))
                }
                #expect(receipt.confirmed?.captureID == nil)
                let actual = await setup.service.status(for: setup.session.device.id)
                #expect(!actual.isCapturing && !actual.routeResetPending)
                #expect(setup.session.routes.isEmpty)
            }
            let start = try await runner.call(Self.networkCall("network_start"))
            let capture = try #require(start.captureID)
            await #expect(throws: RemoteToolRefusal.self) {
                try await runner.call(Self.networkCall("network_stop", on: "fake-iphone"))
            }
            let live = await setup.service.status(for: setup.session.device.id)
            #expect(live.isCapturing && live.captureID == capture)
            _ = try await runner.call(Self.networkCall("network_stop", cleanup: .capture(capture)))
            let after = await setup.service.status(for: setup.session.device.id)
            #expect(!after.isCapturing && !after.routeResetPending)
            #expect(setup.session.routes.count == 2)
            #expect(setup.session.routes.last == .some(nil))
            await setup.finish()
        } catch {
            await setup.finish()
            throw error
        }
    }

    /// Observe retry scheduling and status calls while forwarding requests to the real runner.
    private final class DirectNetworkProbe: SessionClock, RemoteToolRunner {
        let clock = ManualSessionClock()
        private let runner: AgentToolRunner
        private let deviceID: String
        private let counts = Mutex((clockReads: 0, noncanonicalStatusCalls: 0))

        init(runner: AgentToolRunner, deviceID: String) {
            self.runner = runner
            self.deviceID = deviceID
        }

        var clockReads: Int { counts.withLock { $0.clockReads } }
        var noncanonicalStatusCalls: Int { counts.withLock { $0.noncanonicalStatusCalls } }

        var now: Date {
            counts.withLock { $0.clockReads += 1 }
            return clock.now
        }

        func sleep(until deadline: Date) async throws { try await clock.sleep(until: deadline) }
        func tools() async -> [RemoteTool] { await runner.tools() }

        func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
            if call.tool == "network_status", call.deviceID != deviceID {
                counts.withLock { $0.noncanonicalStatusCalls += 1 }
            }
            return try await runner.call(call)
        }
    }

    @Test(arguments: [false, true])
    func failedProxySetupStillNeedsCleanupAfterARefusal(daemon: Bool) async throws {
        let setup = try await Self.makeNetworkSetup()
        let device = setup.session.device.id
        let runner = daemon ? setup.runner(daemon: true) : AgentToolRunner(server: setup.server)
        let probe = DirectNetworkProbe(runner: runner, deviceID: device.rawValue)
        defer { probe.clock.advance(by: 60) }
        do {
            let capture = BrowserNetworkCapture(clock: probe)
            capture.allowed = true
            setup.session.failRoute("Setup did not finish.")
            setup.session.failReset("Reset did not finish.")
            let receipt = RemoteStartReceipt()
            let start = Self.networkCall("network_start", startReceipt: receipt)
            await #expect(throws: RemoteToolRefusal.self) { try await capture.run(start, on: probe) }
            try #require(receipt.confirmed != nil && receipt.confirmed?.captureID == nil)
            try #require(await setup.service.status(for: device).routeResetPending)
            try #require(capture.devices(startedBy: start.clientID) == [device.rawValue])
            let reads = probe.clockReads
            try #require(reads > 0)

            // A refusal for this same key must neither cancel nor postpone the timer.
            let invalid = Self.networkCall("network_stop", "[]")
            await #expect(throws: RemoteToolRefusal.self) { try await capture.run(invalid, on: probe) }
            #expect(capture.devices(startedBy: start.clientID) == [device.rawValue])
            #expect(probe.clockReads == reads)
            #expect(setup.session.routes.count == 2)
            setup.session.failReset(nil)
            probe.clock.advance(by: 1)
            let deadline = ContinuousClock.now + .seconds(5)
            while !capture.devices(startedBy: start.clientID).isEmpty && ContinuousClock.now < deadline {
                try await Task.sleep(for: .milliseconds(5))
            }
            #expect(capture.devices(startedBy: start.clientID).isEmpty)
            #expect(await !setup.service.status(for: device).routeResetPending)
            #expect(setup.session.routes.count == 3)
            #expect(setup.session.routes.last == .some(nil))
            await setup.finish()
        } catch {
            await setup.finish()
            throw error
        }
    }

    @Test(arguments: [false, true], ["network_start", "network_stop"])
    func directBrowserNetworkRefusalLeavesNoCleanup(daemon: Bool, tool: String) async throws {
        let setup = try await Self.makeNetworkSetup()
        let device = setup.session.device.id
        let deviceID = device.rawValue
        let runner = daemon ? setup.runner(daemon: true) : AgentToolRunner(server: setup.server)
        let probe = DirectNetworkProbe(runner: runner, deviceID: deviceID)
        // Release any sleepers left by a regression after the coordinator has gone away.
        defer { probe.clock.advance(by: 60) }
        do {
            let capture = BrowserNetworkCapture(clock: probe)
            capture.allowed = true
            let receipt = RemoteStartReceipt()
            let start = Self.networkCall("network_start", on: deviceID, startReceipt: receipt)
            let live = try await capture.run(start, on: probe)
            try #require(!live.isError, "\(live.text)")
            let captureID = try #require(live.captureID)
            #expect(receipt.confirmed?.captureID == captureID)
            try #require(capture.devices(startedBy: start.clientID) == [deviceID])
            let routes = setup.session.routes
            #expect(routes.count == 1)
            #expect((routes.first ?? nil) != nil)

            let clockReads = probe.clockReads
            for spelling in ["fake-iphone", " FAKE-IPHONE ", setup.session.device.name, "missing"] {
                let request = Self.networkCall(
                    tool, on: spelling, startReceipt: tool == "network_start" ? RemoteStartReceipt() : nil)
                await #expect(throws: RemoteToolRefusal.self, "Expected \(tool) to refuse \(spelling.debugDescription)") {
                    try await capture.run(request, on: probe)
                }
                #expect(capture.devices(startedBy: start.clientID) == [deviceID], "\(tool) on \(spelling.debugDescription)")
                #expect(setup.session.routes == routes)
            }
            let stillLive = await setup.service.status(for: device)
            #expect(stillLive.isCapturing && !stillLive.routeResetPending && stillLive.captureID == captureID)

            // Retry scheduling reads the clock before run returns. A timer task might not
            // have registered its sleep yet, so a zero sleeper count alone cannot prove this.
            try #require(probe.clockReads == clockReads, "A refused \(tool) scheduled network cleanup")
            try #require(capture.devices(startedBy: start.clientID) == [deviceID])
            #expect(probe.clock.sleeperCount == 0)
            let statusCalls = probe.noncanonicalStatusCalls
            probe.clock.advance(by: 120)

            let cleanup = AsyncStream<String>.makeStream()
            capture.stopAll(runner: probe, clientName: { _ in start.clientName }) { message in
                cleanup.continuation.yield(message)
                cleanup.continuation.finish()
            }
            let result = await cleanup.stream.first { _ in true }
            #expect(result == "Stopped the browser's network capture.")
            #expect(probe.noncanonicalStatusCalls == statusCalls)
            #expect(probe.clockReads == clockReads)
            #expect(probe.clock.sleeperCount == 0)
            #expect(capture.devices(startedBy: start.clientID).isEmpty)
            let stopped = await setup.service.status(for: device)
            #expect(!stopped.isCapturing && !stopped.routeResetPending && stopped.captureID == nil)
            #expect(setup.session.routes == routes + [nil])
            await setup.finish()
        } catch {
            await setup.finish()
            throw error
        }
    }

    @Test(arguments: [false, true])
    func aNetworkCleanupCallRefusesInvalidRequests(daemon: Bool) async throws {
        let setup = try await Self.makeNetworkSetup()
        do {
            let runner = setup.runner(daemon: daemon)
            let started = try await runner.call(Self.networkCall("network_start"))
            let liveID = try #require(started.captureID)
            let routesBefore = setup.session.routes.count

            let missingID = await #expect(throws: RemoteToolRefusal.self) {
                try await runner.call(Self.networkCall("network_stop", cleanup: .capture(nil)))
            }
            #expect(missingID?.message == "Could not identify the browser's network capture.")

            for bad in [
                Self.networkCall("network_stop", allowsNetworkCapture: false, cleanup: .capture(liveID)),
                Self.networkCall("network_stop", allowsNetworkCapture: false, cleanup: .routeReset),
                Self.networkCall("network_start", cleanup: .capture(liveID)),
                Self.networkCall("network_stop", on: "", cleanup: .routeReset),
            ] {
                let refusal = await #expect(throws: RemoteToolRefusal.self) { try await runner.call(bad) }
                #expect(refusal?.message == "Invalid network cleanup.")
            }

            let mixed = await #expect(throws: RemoteToolRefusal.self) {
                try await runner.call(Self.networkCall(
                    "network_stop", cleanup: .routeReset,
                    recordingCleanup: setup.folder.appending(path: "movie.mov")
                ))
            }
            #expect(mixed?.message == "Invalid recording cleanup.")

            if !daemon {
                let realDevice = await #expect(throws: RemoteToolRefusal.self) {
                    try await runner.call(Self.networkCall("network_stop", on: "FAKE-PHONE", cleanup: .routeReset))
                }
                #expect(realDevice?.message == "Only a simulator or emulator on this Mac can be used through the fleet.")
            }

            let status = await setup.service.status(for: "FAKE-IPHONE")
            #expect(status.isCapturing && !status.routeResetPending && status.captureID == liveID)
            #expect(setup.session.routes.count == routesBefore)

            _ = try await runner.call(Self.networkCall("network_stop", cleanup: .capture(liveID)))
            await setup.finish()
        } catch {
            await setup.finish()
            throw error
        }
    }

    @Test(arguments: [false, true])
    func directRecordingRequiresTheExactMovieOwnerKey(daemon: Bool) async throws {
        let folder = Self.scratchFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let registry = await Self.registry()
        let recorder = FakeRecordingService(folder: folder)
        let server = Self.makeServer(registry: registry, folder: folder, recording: recorder)
        defer { withExtendedLifetime(server) {} }
        let runner = daemon ? AgentToolRunner(server: server, isAttended: { false }) : AgentToolRunner(server: server)

        for spelling in ["fake-iphone", " FAKE-IPHONE "] {
            var start = Self.call("start_recording", on: spelling)
            let receipt = RemoteStartReceipt()
            start.startReceipt = receipt
            let request = start
            await #expect(throws: RemoteToolRefusal.self) { try await runner.call(request) }
            #expect(receipt.confirmed?.movie == nil)
            try #require(await recorder.activeRecordings().isEmpty)
        }

        let start = try await runner.call(Self.call("start_recording", on: "FAKE-IPHONE"))
        #expect(!start.isError)
        let movie = try #require(await runner.runningRecording(on: "FAKE-IPHONE"))
        await #expect(throws: RemoteToolRefusal.self) {
            try await runner.call(Self.call("stop_recording", on: "fake-iphone"))
        }
        #expect(await recorder.activeRecordings().map(\.url) == [movie])
        let stop = try await runner.call(Self.call("stop_recording", on: "FAKE-IPHONE"))
        #expect(!stop.isError)
        #expect(await recorder.activeRecordings().isEmpty)
    }

    @Test(arguments: [false, true])
    func aCleanupCallOnlyFinishesTheMovieOnItsReceipt(daemon: Bool) async throws {
        let folder = Self.scratchFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let registry = await Self.registry()
        let session = try await registry.session(for: "FAKE-IPHONE")
        let recorder = FakeRecordingService(folder: folder)
        let server = Self.makeServer(registry: registry, folder: folder, recording: recorder)
        defer { withExtendedLifetime(server) {} }
        let runner = daemon
            ? AgentToolRunner(server: server, isAttended: { false })
            : AgentToolRunner(server: server, fleetRegistry: registry)
        func cleanup(_ movie: URL, tool: String = "stop_recording", mixed: Bool = false) -> RemoteToolCall {
            var call = Self.call(tool, on: "FAKE-IPHONE")
            call.recordingCleanup = movie
            if mixed { call.networkCleanup = .routeReset }
            return call
        }

        let original = try await recorder.startRecording(of: session, to: nil)
        let first = try await runner.call(cleanup(original.url))
        #expect(!first.isError && !first.text.contains(original.url.path))
        #expect(await recorder.activeRecordings().isEmpty)
        let replacement = try await recorder.startRecording(of: session, to: nil)
        #expect(replacement.url != original.url)
        _ = try await runner.call(cleanup(original.url))
        await #expect(throws: RemoteToolRefusal.self) {
            try await runner.call(cleanup(replacement.url, tool: "list_apps"))
        }
        await #expect(throws: RemoteToolRefusal.self) {
            try await runner.call(cleanup(replacement.url, mixed: true))
        }
        #expect(await recorder.activeRecordings().map(\.url) == [replacement.url])
        _ = try await runner.call(cleanup(replacement.url))
        #expect(await recorder.activeRecordings().isEmpty)
    }

    @Test func theDaemonListsAskingToolsOnlyWhileSomeoneIsAtTheTerminal() async throws {
        let folder = Self.scratchFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let server = Self.makeServer(registry: await Self.registry(), folder: folder)
        let attendance = Attendance()
        let daemon = AgentToolRunner(server: server, isAttended: { attendance.isAttended })
        let app = AgentToolRunner(server: server)

        let asking = await daemon.askingTools()
        #expect(!asking.isEmpty, "the core no longer has a tool that asks the person")
        let everything = Set(await app.tools().map(\.name))
        #expect(asking.isSubset(of: everything))

        let unattended = Set(await daemon.tools().map(\.name))
        #expect(unattended == everything.subtracting(asking))

        // Read on every listing, not once when the runner is made.
        attendance.isAttended = true
        #expect(Set(await daemon.tools().map(\.name)) == everything)
        attendance.isAttended = false
        #expect(Set(await daemon.tools().map(\.name)) == unattended)

        // Hidden from the list is not hidden from these: the host needs them to judge a call.
        #expect(await daemon.askingTools() == asking)
        #expect(await daemon.hostTools() == app.hostTools())
    }

    @Test func theDaemonRunnerDoesNotKeepItsServerAlive() async throws {
        let folder = Self.scratchFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let registry = await Self.registry()
        var server: TetherAgentServer? = Self.makeServer(registry: registry, folder: folder)
        let runner = AgentToolRunner(server: try #require(server), isAttended: { true })
        #expect(!(await runner.tools()).isEmpty)
        try await runner.validateLogDevice("FAKE-IPHONE")

        server = nil
        #expect(await runner.tools().isEmpty)
        #expect(await runner.hostTools().isEmpty)
        #expect(await runner.askingTools().isEmpty)
        await #expect(throws: CancellationError.self) { try await runner.call(Self.call("list_apps", on: "FAKE-IPHONE")) }
        await #expect(throws: CancellationError.self) { try await runner.validateLogDevice("FAKE-IPHONE") }
        await #expect(throws: CancellationError.self) { try await runner.runningRecording(on: "FAKE-IPHONE") }
        await #expect(throws: CancellationError.self) {
            try await runner.replay(Self.call("replay_step", on: "FAKE-IPHONE"), permitted: { true })
        }
        await #expect(throws: CancellationError.self) {
            try await runner.installUploadedApp(
                clientID: "browser-1", clientName: "Test Browser", deviceID: "FAKE-IPHONE",
                file: folder.appending(path: "Notes.app"))
        }
    }

    @Test func theAppRunnerKeepsItsServerAlive() async throws {
        let folder = Self.scratchFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        var server: TetherAgentServer? = Self.makeServer(registry: await Self.registry(), folder: folder)
        let runner = AgentToolRunner(server: try #require(server))
        server = nil
        #expect(!(await runner.tools()).isEmpty)
        let output = try await runner.call(Self.call("list_apps", on: "FAKE-IPHONE", #"{"format":"json"}"#))
        #expect(!output.isError, "\(output.text)")
    }

    @Test func theAppFollowsLogsOnlyForAFleetSimulator() async throws {
        let folder = Self.scratchFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let registry = await Self.registry()
        let server = Self.makeServer(registry: registry, folder: folder)

        await #expect(throws: CancellationError.self) {
            try await AgentToolRunner(server: server).validateLogDevice("FAKE-IPHONE")
        }
        let fleet = AgentToolRunner(server: server, fleetRegistry: registry)
        try await fleet.validateLogDevice("FAKE-IPHONE")
        await #expect(throws: RemoteToolRefusal.self) { try await fleet.validateLogDevice("FAKE-PHONE") }
    }

    @Test func aMacThatSharesChosenDevicesLetsNobodyMakeOrDeleteOne() async throws {
        let folder = Self.scratchFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let registry = await Self.registry()
        let server = Self.makeServer(registry: registry, folder: folder)
        let every = await AgentToolRunner(server: server, fleetRegistry: registry).tools().map(\.name)
        #expect(AgentToolRunner.managementTools.isSubset(of: every), "The names are those of the core")

        let runner = AgentToolRunner(server: server, fleetRegistry: registry, managesDevices: false)
        #expect(!runner.managesDevices)
        #expect(await runner.tools().map(\.name) == every.filter { !AgentToolRunner.managementTools.contains($0) })
        for (tool, device) in [("create_simulator", ""), ("clone_simulator", "FAKE-IPHONE"), ("duplicate_emulator", "FAKE-IPHONE"), ("delete_simulator", "FAKE-IPHONE")] {
            let refusal = await #expect(throws: RemoteToolRefusal.self) { try await runner.call(Self.call(tool, on: device)) }
            #expect(refusal?.message.contains("made or deleted") == true)
        }
    }

    @Test func aFleetHostRefusesARealDeviceBeforeTheCore() async throws {
        let folder = Self.scratchFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let registry = await Self.registry()
        let runner = AgentToolRunner(server: Self.makeServer(registry: registry, folder: folder), fleetRegistry: registry)

        let fleetRefusal = "Only a simulator or emulator on this Mac can be used through the fleet."
        let call = await #expect(throws: RemoteToolRefusal.self) {
            try await runner.call(Self.call("list_apps", on: "FAKE-PHONE"))
        }
        let replay = await #expect(throws: RemoteToolRefusal.self) {
            try await runner.replay(Self.call("replay_step", on: "FAKE-PHONE"), permitted: { true })
        }
        let install = await #expect(throws: RemoteToolRefusal.self) {
            try await runner.installUploadedApp(
                clientID: "browser-1", clientName: "Test Browser", deviceID: "FAKE-PHONE",
                file: folder.appending(path: "Notes.app"))
        }
        #expect([call, replay, install].map { $0?.message } == Array(repeating: fleetRefusal, count: 3))
        let output = try await runner.call(Self.call("list_apps", on: "FAKE-IPHONE", #"{"format":"json"}"#))
        #expect(!output.isError, "\(output.text)")
        // A tool on the Mac names no device, so there is no device to check.
        let created = try await runner.call(
            Self.call("create_simulator", on: "", #"{"name":"Made In A Browser","model":"iPhone 17"}"#))
        #expect(!created.isError, "\(created.text)")
    }

    @Test func fleetDevicesMustBeAnExactSimulatorOrEmulatorID() async throws {
        let registry = await Self.registry()
        try await AgentToolRunner.checkFleetDevice("FAKE-IPHONE", in: registry)
        for id in ["FAKE-PHONE", "Fake Phone", "Fake iPhone", "fake-iphone", " FAKE-IPHONE", "unknown", ""] {
            await #expect(throws: RemoteToolRefusal.self) { try await AgentToolRunner.checkFleetDevice(id, in: registry) }
        }
    }
}

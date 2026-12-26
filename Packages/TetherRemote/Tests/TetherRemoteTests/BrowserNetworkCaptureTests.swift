import Foundation
import Network
import Synchronization
import Testing
import TetherRemoteKit
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// A tool runner with network capture: `network_start` and `network_stop` turn a device's
/// capture on and off, and `network_status` reports it as the core's JSON does.
final class FakeNetworkRunner: RemoteToolRunner {
    private struct State {
        var calls: [RemoteToolCall] = []
        var capturing: Set<String> = []
    }

    private let state = Mutex(State())
    let beforeTools = Mutex<(@Sendable () async -> Void)?>(nil)

    var calls: [RemoteToolCall] { state.withLock { $0.calls } }
    func capturing(_ device: String) -> Bool { state.withLock { $0.capturing.contains(device) } }
    /// Capture started some other way, as from the Mac's Network tab.
    func startOnTheMac(_ device: String) { state.withLock { _ = $0.capturing.insert(device) } }

    func tools() async -> [RemoteTool] {
        let gate = beforeTools.withLock { value in
            defer { value = nil }
            return value
        }
        await gate?()
        return ["list_apps", "network_status", "network_start", "network_stop", "network_requests"].map {
            RemoteTool(name: $0, title: $0)
        }
    }

    func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        state.withLock { state in
            state.calls.append(call)
            switch call.tool {
            case "network_status":
                return RemoteToolOutput(text: #"{"capturing":\#(state.capturing.contains(call.deviceID))}"#)
            case "network_start":
                state.capturing.insert(call.deviceID)
                return RemoteToolOutput(text: "Started.")
            case "network_stop":
                state.capturing.remove(call.deviceID)
                return RemoteToolOutput(text: "Stopped.")
            default:
                return RemoteToolOutput(text: "{}")
            }
        }
    }
}

private func refusal(_ body: () async throws -> Void) async -> RemoteError? {
    do {
        try await body()
    } catch RemoteSessionError.failed(let error) {
        return error
    } catch {
        Issue.record("unexpected error \(error)")
    }
    return nil
}

@Suite(.serialized, .timeLimit(.minutes(1)))
struct BrowserNetworkCaptureTests {
    @Test(arguments: ["tools", "capture", "disconnect", "second tab"])
    func aStartWaitingForToolsRemembersThePairingAndConsent(change: String) async throws {
        let runner = FakeNetworkRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        loop.server.setAllowsBrowserNetworkCapture(true)
        loop.server.setBrowserCaptureGrace(.zero)
        let session = try await loop.pairedSession()
        defer { session.close() }
        let other = change == "second tab" ? try await loop.pairedSession() : nil
        defer { other?.close() }
        let waiting = Mutex(false)
        let release = AsyncStream<Void>.makeStream()
        runner.beforeTools.withLock { action in
            action = {
                waiting.withLock { $0 = true }
                for await _ in release.stream {}
            }
        }
        let start = Task { try? await session.callTool("network_start", on: "FAKE-IPHONE") }
        defer { release.continuation.finish(); start.cancel() }
        try await eventually("a call accepted before tool discovery") { waiting.withLock { $0 } }
        switch change {
        case "tools":
            loop.server.setAllowsBrowserTools(false)
            loop.server.setAllowsBrowserTools(true)
        case "capture":
            loop.server.setAllowsBrowserNetworkCapture(false)
            loop.server.setAllowsBrowserNetworkCapture(true)
        default:
            session.close()
            try await eventually("the first tab to close") {
                loop.server.outlivedCalls(of: loop.credentials.clientID) == 1
                    && loop.server.hasConnectedClients == (other != nil)
            }
        }
        release.continuation.finish()
        _ = await start.value
        try await eventually("the accepted call to finish") { loop.server.outlivedCalls(of: loop.credentials.clientID) == 0 }
        if other != nil {
            #expect(runner.capturing("FAKE-IPHONE"))
            #expect(!runner.calls.contains { $0.tool == "network_stop" })
        } else if change == "disconnect" {
            try await eventually("no capture after the last tab left") { !runner.capturing("FAKE-IPHONE") }
        } else {
            #expect(!runner.calls.contains { $0.tool == "network_start" })
            #expect(!runner.capturing("FAKE-IPHONE"))
            _ = try await session.callTool("network_start", on: "FAKE-IPHONE")
            #expect(runner.capturing("FAKE-IPHONE"))
        }
    }

    @Test(arguments: [true, false])
    func turningRemoteOffStopsDirectBrowserCapturesOnly(mac: Bool) async throws {
        let runner = FakeNetworkRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        loop.server.setAllowsBrowserNetworkCapture(true)
        loop.server.setBrowserCaptureGrace(.zero)
        let session = try await loop.pairedSession()
        defer { session.close() }
        if mac { runner.startOnTheMac("FAKE-IPHONE") }
        _ = try await session.callTool("network_start", on: "FAKE-IPHONE")
        #expect(runner.capturing("FAKE-IPHONE"))
        loop.server.stop()
        try await eventually("the browser's own capture to end") { runner.capturing("FAKE-IPHONE") == mac }
        #expect(runner.calls.filter { $0.tool == "network_stop" }.count == (mac ? 0 : 1))
    }

    @Test func networkToolsWaitForTheirOwnSetting() async throws {
        let runner = FakeNetworkRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }

        #expect(!loop.server.allowsBrowserNetworkCapture)
        #expect(try await session.tools().map(\.name) == ["list_apps"])
        let error = await refusal { _ = try await session.callTool("network_start", on: "FAKE-IPHONE") }
        #expect(error?.code == .unsupported)
        #expect(error?.message.contains("Allow Network Capture in the Browser") == true)
        #expect(runner.calls.isEmpty)

        loop.server.setAllowsBrowserNetworkCapture(true)
        #expect(try await session.tools().map(\.name).contains("network_requests"))
        _ = try await session.callTool("network_requests", on: "FAKE-IPHONE", argumentsJSON: #"{"format":"json"}"#)
        _ = try await session.callTool("list_apps", on: "FAKE-IPHONE")
        #expect(runner.calls.map(\.allowsNetworkCapture) == [true, false])
    }

    @Test func aCaptureTheBrowserStartedStopsOnceItHasBeenGoneAWhile() async throws {
        let runner = FakeNetworkRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        loop.server.setAllowsBrowserNetworkCapture(true)
        loop.server.setBrowserCaptureGrace(.milliseconds(300))
        let session = try await loop.pairedSession()
        _ = try await session.callTool("network_start", on: "FAKE-IPHONE")
        #expect(runner.capturing("FAKE-IPHONE"))

        session.close()
        try await eventually("the capture to stop") { !runner.capturing("FAKE-IPHONE") }
        let stop = try #require(runner.calls.last)
        #expect(stop.tool == "network_stop" && stop.allowsNetworkCapture)
        #expect(stop.clientID == loop.credentials.clientID)
    }

    @Test func aReloadWithinTheGraceKeepsTheCapture() async throws {
        let runner = FakeNetworkRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        loop.server.setAllowsBrowserNetworkCapture(true)
        loop.server.setBrowserCaptureGrace(.milliseconds(500))
        let first = try await loop.pairedSession()
        _ = try await first.callTool("network_start", on: "FAKE-IPHONE")
        first.close()
        let second = try await loop.pairedSession()
        defer { second.close() }
        try await Task.sleep(for: .milliseconds(900))
        #expect(runner.capturing("FAKE-IPHONE"))
        #expect(!runner.calls.contains { $0.tool == "network_stop" })

        // Stopping it from the page ends the browser's claim on it.
        _ = try await second.callTool("network_stop", on: "FAKE-IPHONE")
        _ = try await second.callTool("network_start", on: "FAKE-IPHONE")
        #expect(runner.capturing("FAKE-IPHONE"))
    }

    /// Saving the last connection time can take longer than the remaining grace.
    /// The host has already added the connection at this point.
    @Test func aReconnectCancelsTheGraceBeforeSavingTheClientList() async throws {
        final class SlowStore: RemoteSecureStore {
            let memory = MemorySecureStore()
            let pause = Mutex(false)
            let waiting = Mutex(false)
            let resume = DispatchSemaphore(value: 0)

            func data(for account: String) throws -> Data? { try memory.data(for: account) }
            func remove(_ account: String) throws { try memory.remove(account) }
            func set(_ data: Data, for account: String) throws {
                if account == HostCredentials.clientsAccount, pause.withLock({ $0 }) {
                    waiting.withLock { $0 = true }
                    guard resume.wait(timeout: .now() + 5) == .success else {
                        throw TestFailure("Timed out waiting for the reconnect check")
                    }
                }
                try memory.set(data, for: account)
            }
        }
        let store = SlowStore()
        let runner = FakeNetworkRunner()
        let loop = try await BrowserLoopback(store: store, toolRunner: runner)
        defer { loop.cleanUp() }
        loop.server.setAllowsBrowserNetworkCapture(true)
        loop.server.setBrowserCaptureGrace(.seconds(1))
        let first = try await loop.pairedSession()
        _ = try await first.callTool("network_start", on: "FAKE-IPHONE")
        let connection = try RemoteClientConnection.connect(config: loop.credentials.config, host: first.mac.pairedHost)
        first.close()
        try await eventually("the previous connection to leave") { !loop.server.hasConnectedClients }
        store.pause.withLock { $0 = true }
        let reconnect = Task {
            try await RemoteSession.open(
                endpoint: .hostPort(host: "127.0.0.1", port: NWEndpoint.Port(rawValue: loop.httpPort)!),
                connection: connection, credentials: loop.credentials, timeout: .seconds(10),
                channel: loop.webSocketChannel(origin: loop.origin)
            )
        }
        defer { store.resume.signal(); reconnect.cancel() }
        try await eventually("saving the reconnected pairing") { store.waiting.withLock { $0 } }
        try #require(loop.server.hasConnectedClients && runner.capturing("FAKE-IPHONE"))
        try await Task.sleep(for: .milliseconds(1300))
        #expect(runner.capturing("FAKE-IPHONE"))
        #expect(!runner.calls.contains { $0.tool == "network_stop" })
        store.resume.signal()
        let second = try await reconnect.value
        loop.server.setBrowserCaptureGrace(.zero)
        second.close()
        try await eventually("the new connection's own departure to stop capture") {
            !runner.capturing("FAKE-IPHONE")
        }
    }

    @Test func aCaptureStartedOnTheMacIsNeverStoppedByABrowser() async throws {
        let runner = FakeNetworkRunner()
        runner.startOnTheMac("FAKE-IPHONE")
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        loop.server.setAllowsBrowserNetworkCapture(true)
        loop.server.setBrowserCaptureGrace(.zero)
        let session = try await loop.pairedSession()
        _ = try await session.callTool("network_start", on: "FAKE-IPHONE")
        session.close()
        try await eventually("the connection to leave") { !loop.server.hasConnectedClients }
        try await Task.sleep(for: .milliseconds(100))
        #expect(runner.capturing("FAKE-IPHONE"))
        loop.server.setAllowsBrowserNetworkCapture(false)
        try await Task.sleep(for: .milliseconds(100))
        #expect(runner.capturing("FAKE-IPHONE"))
    }

    @Test func turningCaptureOffStopsWhatBrowsersStarted() async throws {
        let runner = FakeNetworkRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        loop.server.setAllowsBrowserNetworkCapture(true)
        let session = try await loop.pairedSession()
        defer { session.close() }
        _ = try await session.callTool("network_start", on: "FAKE-IPHONE")
        loop.server.setAllowsBrowserNetworkCapture(false)
        try await eventually("the capture to stop") { !runner.capturing("FAKE-IPHONE") }
        #expect(try await session.tools().map(\.name) == ["list_apps"])
    }
}

@Suite(.timeLimit(.minutes(1)))
struct BrowserNetworkCleanupTests {
    private struct StopCall: Equatable {
        let clientID: String
        let cleanup: RemoteToolCall.NetworkCleanup?
    }

    /// One device, with a stop that can finish late despite cancellation. Like the
    /// proxy service, the runner compares the id and stops in a single operation.
    private actor Runner: RemoteToolRunner {
        private(set) var captureID: UInt64?
        private(set) var pending = false
        private(set) var stops: [RemoteToolCall.NetworkCleanup?] = []
        private(set) var stopCalls: [StopCall] = []
        private(set) var failedStatuses = 0
        private var failStatusCount = 0
        private var failRouteResetCount = 0
        private var rejectStop = false
        private var replaceDuringStop = false
        private var nextID: UInt64 = 1
        private var beforeStart: (@Sendable () async throws -> Void)?
        private var beforeStartReply: (@Sendable () async throws -> Void)?
        private var beforeStopReply: (@Sendable () async throws -> Void)?
        private var beforeStatusReply: (@Sendable () async throws -> Void)?
        private var waiting: AsyncStream<Void>.Continuation?
        private var resume: CheckedContinuation<Void, Never>?
        let failStart: Bool
        private var failRoute: Bool
        private var statusUnavailable = false
        var macWon = false

        func startAtMacJustBeforeBrowser() { macWon = true }
        func beforeNextStart(_ action: @escaping @Sendable () async throws -> Void) {
            beforeStart = action
        }
        func beforeNextStartReply(_ action: @escaping @Sendable () async throws -> Void) {
            beforeStartReply = action
        }
        func beforeNextStopReply(_ action: @escaping @Sendable () async throws -> Void) {
            beforeStopReply = action
        }
        func beforeNextStatusReply(_ action: @escaping @Sendable () async throws -> Void) {
            beforeStatusReply = action
        }
        func failNextRoute() { failRoute = true }
        func leaveRoutePending() { pending = true }
        func restorePreviousRoute() { pending = false }

        init(failStart: Bool = false, failRoute: Bool = false) {
            self.failStart = failStart
            self.failRoute = failRoute
        }

        func tools() async -> [RemoteTool] { [] }
        func failNextStatus() { failStatusCount = max(failStatusCount, 1) }
        func failNextStatuses(_ count: Int) { failStatusCount = count }
        func failNextRouteReset() { failRouteResetCount = 1 }
        func failNextStop() { rejectStop = true }
        func loseStatus(_ unavailable: Bool) { statusUnavailable = unavailable }
        func startUnrelatedCapture() { captureID = 99 }
        /// Models `ProxyNetworkCaptureService.startCaptureReporting` resetting the route
        /// before starting an unrelated Mac capture.
        func replaceWithMacCapture() {
            captureID = 99
            pending = false
        }
        func replaceCapture(duringStop: Bool) {
            if duringStop { replaceDuringStop = true } else { captureID = 2 }
        }
        func restoreCapture(_ id: UInt64) { captureID = id }
        func holdNextStop() -> AsyncStream<Void> {
            let signal = AsyncStream<Void>.makeStream()
            waiting = signal.continuation
            return signal.stream
        }
        func failHeldStop() {
            resume?.resume()
            resume = nil
        }

        func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
            switch call.tool {
            case "network_start":
                if let action = beforeStart {
                    beforeStart = nil
                    try await action()
                }
                let output: RemoteToolOutput
                if failRoute {
                    failRoute = false
                    pending = true
                    call.startReceipt?.confirm(movie: nil, captureID: nil)
                    output = RemoteToolOutput(text: "Setup failed.", isError: true)
                } else {
                    pending = false
                    let started = macWon ? 2 : nextID
                    nextID += 1
                    captureID = started
                    call.startReceipt?.confirm(movie: nil, captureID: macWon ? nil : started)
                    output = RemoteToolOutput(text: "Started.", captureID: started)
                }
                if let action = beforeStartReply {
                    beforeStartReply = nil
                    try await action()
                }
                if failStart && !output.isError { throw RemoteToolRefusal("Start timed out.") }
                return output
            case "network_status":
                if failStatusCount > 0 || statusUnavailable {
                    if failStatusCount > 0 { failStatusCount -= 1 }
                    failedStatuses += 1
                    throw RemoteToolRefusal("Status unavailable.")
                }
                let output = RemoteToolOutput(
                    text: #"{"capturing":\#(captureID != nil),"routeResetPending":\#(pending)}"#, captureID: captureID)
                if let action = beforeStatusReply {
                    beforeStatusReply = nil
                    try await action()
                }
                return output
            case "network_requests":
                let statusFields = statusUnavailable
                    ? #""capturing":null,"routeResetPending":null"#
                    : #""capturing":\#(captureID != nil),"routeResetPending":\#(pending)"#
                return RemoteToolOutput(
                    text: #"{"now":"2026-12-21T00:00:00Z","recorded":0,"oldestId":null,"newestId":null,"matching":0,\#(statusFields),"requests":[]}"#
                )
            case "network_stop":
                stops.append(call.networkCleanup)
                stopCalls.append(StopCall(clientID: call.clientID, cleanup: call.networkCleanup))
                if rejectStop {
                    rejectStop = false
                    throw RemoteToolRefusal("Stop refused.")
                }
                if failRouteResetCount > 0 {
                    failRouteResetCount -= 1
                    captureID = nil
                    pending = true
                    throw RemoteToolRefusal("Route reset failed.")
                }
                if let waiting {
                    self.waiting = nil
                    await withCheckedContinuation { continuation in
                        resume = continuation
                        waiting.finish()
                    }
                    throw RemoteToolRefusal("Stop failed.")
                }
                if replaceDuringStop { captureID = 2 }
                let output: RemoteToolOutput
                if let captureID, let cleanup = call.networkCleanup, cleanup != .capture(captureID) {
                    output = RemoteToolOutput(text: "Capture changed.")
                } else {
                    captureID = nil
                    pending = false
                    output = RemoteToolOutput(text: "Stopped.")
                }
                if let action = beforeStopReply {
                    beforeStopReply = nil
                    try await action()
                }
                return output
            default:
                throw RemoteToolRefusal("Unknown tool.")
            }
        }
    }

    private let capture = BrowserNetworkCapture()
    private let session = UUID()
    private let device = "FAKE-IPHONE"

    private func start(on runner: Runner) async throws {
        capture.allowed = true
        let call = RemoteToolCall(
            clientID: "ana", clientName: "Ana", deviceID: device, tool: "network_start", argumentsJSON: "{}")
        _ = try await capture.run(call, deviceSession: session, on: runner)
    }

    private func cleanup(on runner: Runner) async throws {
        try await capture.endCapture(on: device, of: session, clientID: "ana", name: "Ana", runner: runner)
    }

    @Test(arguments: [false, true], [false, true])
    func onlyTheWinnerOfTheActualStartOwnsCleanup(macWon: Bool, withdrawn: Bool) async throws {
        let runner = Runner(failStart: withdrawn)
        if macWon { await runner.startAtMacJustBeforeBrowser() }
        capture.allowed = true
        var request = RemoteToolCall(
            clientID: "ana", clientName: "Ana", deviceID: device, tool: "network_start", argumentsJSON: "{}")
        request.startReceipt = RemoteStartReceipt()
        do {
            _ = try await capture.run(request, deviceSession: session, on: runner)
            #expect(!withdrawn)
        } catch is RemoteToolRefusal { #expect(withdrawn) }
        #expect(capture.needsCleanup(device, for: session) == !macWon)
        try await cleanup(on: runner)
        #expect(await runner.captureID == (macWon ? 2 : nil))
        #expect(await runner.stops == (macWon ? [] : [.capture(1)]))
    }

    @Test(arguments: [false, true], [false, true])
    func lateReplyLeavesTheReplacementOwnerIntact(browser: Bool, withdrawn: Bool) async throws {
        let runner = Runner()
        let replacement = UUID()
        capture.allowed = true
        await runner.beforeNextStartReply {
            // Finish another stop and start before the original caller sees its reply.
            var next = RemoteToolCall(
                clientID: "ben", clientName: "Ben", deviceID: device, tool: "network_stop", argumentsJSON: "{}")
            _ = try await capture.run(next, deviceSession: replacement, on: runner)
            if browser {
                next.tool = "network_start"
                next.startReceipt = RemoteStartReceipt()
                _ = try await capture.run(next, deviceSession: replacement, on: runner)
            } else {
                await runner.replaceCapture(duringStop: false)
            }
            if withdrawn { throw RemoteToolRefusal("Start timed out.") }
        }
        var original = RemoteToolCall(
            clientID: "ana", clientName: "Ana", deviceID: device, tool: "network_start", argumentsJSON: "{}")
        original.startReceipt = RemoteStartReceipt()
        do {
            _ = try await capture.run(original, deviceSession: session, on: runner)
            #expect(!withdrawn)
        } catch is RemoteToolRefusal { #expect(withdrawn) }
        #expect(capture.needsCleanup(device, for: replacement) == browser)
        try await cleanup(on: runner)
        #expect(await runner.captureID == 2)
        #expect(await runner.stops == [nil])
        try await capture.endCapture(on: device, of: replacement, clientID: "ben", name: "Ben", runner: runner)
        #expect(await runner.captureID == (browser ? nil : 2))
        #expect(await runner.stops == (browser ? [nil, .capture(2)] : [nil]))
        #expect(!capture.needsCleanup(device, for: replacement))
    }

    @Test(arguments: [false, true])
    func aNewStartCanReplaceAnOwnerRegisteredDuringItsStatusCheck(withdrawn: Bool) async throws {
        let runner = Runner()
        let earlier = UUID()
        capture.allowed = true
        await runner.beforeNextStart {
            var request = RemoteToolCall(
                clientID: "ben", clientName: "Ben", deviceID: device, tool: "network_start", argumentsJSON: "{}")
            request.startReceipt = RemoteStartReceipt()
            _ = try await capture.run(request, deviceSession: earlier, on: runner)
            // A local stop goes through the proxy without updating the browser's bookkeeping.
            request.tool = "network_stop"
            _ = try await runner.call(request)
            if withdrawn {
                await runner.beforeNextStartReply { throw RemoteToolRefusal("Start timed out.") }
            }
        }
        var next = RemoteToolCall(
            clientID: "ana", clientName: "Ana", deviceID: device, tool: "network_start", argumentsJSON: "{}")
        next.startReceipt = RemoteStartReceipt()
        do {
            _ = try await capture.run(next, deviceSession: session, on: runner)
            #expect(!withdrawn)
        } catch is RemoteToolRefusal { #expect(withdrawn) }
        #expect(!capture.needsCleanup(device, for: earlier))
        #expect(capture.needsCleanup(device, for: session))
        try await capture.endCapture(on: device, of: earlier, clientID: "ben", name: "Ben", runner: runner)
        #expect(await runner.captureID == 2)
        try await cleanup(on: runner)
        #expect(await runner.captureID == nil)
        #expect(await runner.stops == [nil, .capture(2)])
    }

    /// A reply can register an owner while the next start is between its preflight
    /// and its own reply. The proxy may be unable to answer again until cleanup.
    @Test(arguments: [false, true], [false, true])
    func aLostStatusCannotHideASecondStart(routeOnly: Bool, withdrawn: Bool) async throws {
        let runner = Runner(failRoute: routeOnly)
        capture.allowed = true
        let request = startRequest()
        await runner.beforeNextStart {
            var earlier = startRequest()
            let output = try await capture.run(earlier, deviceSession: session, on: runner)
            #expect(output.isError == routeOnly)
            #expect(capture.needsCleanup(device, for: session))
            if routeOnly {
                #expect(await runner.pending)
            } else {
                // A stop at the Mac leaves the browser's owner in place.
                earlier.tool = "network_stop"
                _ = try await runner.call(earlier)
            }
            await runner.beforeNextStartReply {
                await runner.loseStatus(true)
                if withdrawn { throw RemoteToolRefusal("Start timed out.") }
            }
        }
        do {
            let output = try await capture.run(request, deviceSession: session, on: runner)
            #expect(!withdrawn && !output.isError)
        } catch is RemoteToolRefusal { #expect(withdrawn) }
        let started: UInt64 = routeOnly ? 1 : 2
        #expect(request.startReceipt?.confirmed?.captureID == started)
        #expect(await runner.captureID == started)
        await #expect(throws: RemoteToolRefusal.self) { try await cleanup(on: runner) }
        #expect(capture.needsCleanup(device, for: session))
        await runner.loseStatus(false)
        try await cleanup(on: runner)
        let expected: [RemoteToolCall.NetworkCleanup?] = routeOnly ? [.capture(1)] : [nil, .capture(2)]
        #expect(await runner.stops == expected)
        #expect(await runner.captureID == nil)
        #expect(await !runner.pending)
        #expect(!capture.needsCleanup(device, for: session))
    }

    private func startRequest(clientID: String = "ana", name: String = "Ana") -> RemoteToolCall {
        var call = RemoteToolCall(
            clientID: clientID, clientName: name, deviceID: device, tool: "network_start", argumentsJSON: "{}")
        call.startReceipt = RemoteStartReceipt()
        return call
    }

    /// The older receipt can also arrive last. The Mac may have replaced both captures.
    @Test(arguments: [false, true], [false, true])
    func aLostStatusCannotHandAnOldReplyTheNewCapture(mac: Bool, withdrawn: Bool) async throws {
        let runner = Runner()
        capture.allowed = true
        let original = startRequest()
        await runner.beforeNextStartReply {
            var stop = startRequest()
            stop.tool = "network_stop"
            _ = try await runner.call(stop)
            _ = try await capture.run(startRequest(), deviceSession: session, on: runner)
            if mac { await runner.startUnrelatedCapture() }
            await runner.loseStatus(true)
            if withdrawn { throw RemoteToolRefusal("Start timed out.") }
        }
        do {
            _ = try await capture.run(original, deviceSession: session, on: runner)
            #expect(!withdrawn)
        } catch is RemoteToolRefusal { #expect(withdrawn) }
        #expect(original.startReceipt?.confirmed?.captureID == 1)
        #expect(capture.needsCleanup(device, for: session))
        await runner.loseStatus(false)
        try await cleanup(on: runner)
        #expect(await runner.captureID == (mac ? 99 : nil))
        #expect(await runner.stops == (mac ? [nil] : [nil, .capture(2)]))
        #expect(!capture.needsCleanup(device, for: session))
    }

    private func competingStarts(
        direct: Bool = false, on other: BrowserNetworkCapture? = nil
    ) async throws -> Runner {
        let capture = other ?? self.capture
        let runner = Runner()
        capture.allowed = true
        let session = direct ? nil : self.session
        await runner.beforeNextStart {
            var earlier = startRequest()
            _ = try await capture.run(earlier, deviceSession: session, on: runner)
            earlier.tool = "network_stop"
            _ = try await runner.call(earlier)
            await runner.beforeNextStartReply { await runner.loseStatus(true) }
        }
        _ = try await capture.run(startRequest(), deviceSession: session, on: runner)
        #expect(await runner.captureID == 2)
        return runner
    }

    @Test(arguments: [true, false], [true, false])
    func aFailedDirectStopRetriesOnlyTheOldPairing(statusUnavailable: Bool, replacement: Bool) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = try await competingStarts(direct: true, on: capture)
        if !statusUnavailable {
            await runner.loseStatus(false)
            await runner.failNextStop()
        }
        let attempts = Mutex(0)
        capture.allowed = false
        capture.stopAll(runner: runner, clientName: { _ in "Ana" }) { _ in attempts.withLock { $0 += 1 } }
        try await eventually("the first automatic attempt") {
            attempts.withLock { $0 > 0 } && clock.sleeperCount == 1
        }
        #expect(await runner.captureID == 2)
        if replacement {
            await runner.startUnrelatedCapture()
        }
        await runner.loseStatus(false)
        clock.advance(by: 1)
        try await eventually("direct cleanup to resume after recovery") { capture.devices(startedBy: "ana").isEmpty }
        #expect(await runner.captureID == (replacement ? 99 : nil))
        let expected: [RemoteToolCall.NetworkCleanup?] = [nil] + (statusUnavailable ? [] : [.capture(2)])
            + (replacement ? [] : [.capture(2)])
        #expect(await runner.stops == expected)
    }

    @Test(arguments: [false, true])
    func aLostDirectStopReplyRetriesOnlyAnUnconfirmedReset(pending: Bool) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        capture.allowed = true
        _ = try await capture.run(startRequest(), on: runner)
        await runner.beforeNextStopReply {
            if pending { await runner.leaveRoutePending() }
            throw RemoteToolRefusal("Reply lost.")
        }
        let done = Mutex(false)
        capture.stopAll(runner: runner, clientName: { _ in "Ana" }) { _ in done.withLock { $0 = true } }
        try await eventually("the first automatic stop to settle") { done.withLock { $0 } }
        if pending {
            try await eventually("the reset retry to be scheduled") { clock.sleeperCount == 1 }
            clock.advance(by: 1)
            try await eventually("the last route to be put back") { capture.devices(startedBy: "ana").isEmpty }
        }
        #expect(capture.devices(startedBy: "ana").isEmpty)
        #expect(await !runner.pending)
        #expect(await runner.stops == (pending ? [.capture(1), .routeReset] : [.capture(1)]))
    }

    @Test func anExplicitStopWithNoBrowserReceiptCanStillLeaveARouteToReset() async throws {
        let runner = Runner()
        capture.allowed = true
        await runner.startUnrelatedCapture()
        await runner.beforeNextStopReply {
            await runner.leaveRoutePending()
            await runner.loseStatus(true)
            throw RemoteToolRefusal("Route unavailable.")
        }
        var stop = startRequest()
        stop.tool = "network_stop"
        await #expect(throws: RemoteToolRefusal.self) {
            _ = try await capture.run(stop, on: runner)
        }
        try #require(await runner.pending)
        #expect(capture.devices(startedBy: "ana") == [device])
        await runner.loseStatus(false)
        capture.allowed = false
        capture.stopAll(runner: runner, clientName: { _ in "Ana" }) { _ in }
        try await eventually("the unresolved direct stop to settle") { capture.devices(startedBy: "ana").isEmpty }
        #expect(await !runner.pending)
        #expect(await runner.stops == [nil, .routeReset])
    }

    /// The route retry can be the first reliable observation after an explicit
    /// stop. Retire both the reset and an obsolete capture receipt if it is off.
    @Test(arguments: [false, true])
    func aDirectRouteRetryResolvesAnUnconfirmedStop(stillRunning: Bool) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        capture.allowed = true
        _ = try await capture.run(startRequest(), on: runner)
        if stillRunning { await runner.failNextStop() }
        else { await runner.failNextRouteReset() }
        await runner.failNextStatus()
        var stop = startRequest(clientID: "ben", name: "Ben")
        stop.tool = "network_stop"
        await #expect(throws: RemoteToolRefusal.self) {
            _ = try await capture.run(stop, on: runner)
        }
        try #require(await runner.failedStatuses == 1)
        try #require(capture.devices(startedBy: "ana") == [device])
        try #require(capture.devices(startedBy: "ben") == [device])
        try await eventually("the direct reset timer") { clock.sleeperCount == 1 }
        clock.advance(by: 1)
        try await eventually("the route check") { capture.devices(startedBy: "ben").isEmpty }
        #expect(capture.devices(startedBy: "ana") == (stillRunning ? [device] : []))
        #expect(await runner.captureID == (stillRunning ? 1 : nil))
        #expect(await runner.stops == (stillRunning ? [nil] : [nil, .routeReset]))
        #expect(await !runner.pending)
        #expect(clock.sleeperCount == 0)

        capture.allowed = false
        capture.stopAll(runner: runner, clientName: { _ in "Ana" }) { _ in }
        try await eventually("no receipts left after withdrawal") { capture.devices(startedBy: "ana").isEmpty }
        #expect(await runner.stops == (stillRunning ? [nil, .capture(1)] : [nil, .routeReset]))
    }

    @Test func aNewDirectCaptureGetsItsOwnFirstRetry() async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        let attempts = Mutex(0)
        let log: @Sendable (String) -> Void = { _ in attempts.withLock { $0 += 1 } }
        capture.allowed = true
        _ = try await capture.run(startRequest(), on: runner)
        await runner.failNextStop()
        capture.allowed = false
        capture.stopAll(runner: runner, clientName: { _ in "Ana" }, log: log)
        try await eventually("the first retry") { attempts.withLock { $0 == 1 } && clock.sleeperCount == 1 }
        await runner.failNextStop()
        clock.advance(by: 1)
        try await eventually("a two-second backoff") { attempts.withLock { $0 == 2 } && clock.sleeperCount == 1 }

        var stop = startRequest()
        stop.tool = "network_stop"
        _ = try await runner.call(stop)
        capture.allowed = true
        _ = try await capture.run(startRequest(clientID: "ben", name: "Ben"), on: runner)
        await runner.failNextStop()
        capture.allowed = false
        capture.stopAll(runner: runner, clientName: { _ in "Ben" }, log: log)
        try await eventually("the second capture's own retry") { attempts.withLock { $0 == 3 } }
        clock.advance(by: 1)
        try await eventually("the new capture to stop after one second") {
            capture.devices(startedBy: "ben").isEmpty
        }
        clock.advance(by: 60)
        #expect(await runner.stops == [.capture(1), .capture(1), nil, .capture(2), .capture(2)])
        #expect(await runner.captureID == nil)
        #expect(clock.sleeperCount == 0)
    }

    @Test func aDelayedDirectRetryCannotStopANewCaptureAfterConsentReturns() async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        capture.allowed = true
        _ = try await capture.run(startRequest(), deviceSession: nil, on: runner)
        await runner.failNextStop()
        let attempts = Mutex(0)
        capture.allowed = false
        capture.stopAll(runner: runner, clientName: { _ in "Ana" }) { _ in attempts.withLock { $0 += 1 } }
        try await eventually("the refused stop") { attempts.withLock { $0 == 1 } && clock.sleeperCount == 1 }
        var stop = startRequest()
        stop.tool = "network_stop"
        _ = try await runner.call(stop)
        capture.allowed = true
        _ = try await capture.run(startRequest(), deviceSession: nil, on: runner)
        clock.advance(by: 2)
        try await Task.sleep(for: .milliseconds(100))
        #expect(await runner.captureID == 2)
        #expect(await runner.stops == [.capture(1), nil])
        #expect(capture.devices(startedBy: "ana") == [device])
        capture.allowed = false
        capture.stopAll(runner: runner, clientName: { _ in "Ana" }) { _ in }
        try await eventually("the next withdrawal to stop the new capture") { capture.devices(startedBy: "ana").isEmpty }
        #expect(await runner.stops == [.capture(1), nil, .capture(2)])
    }

    @Test(arguments: [true, false], [true, false])
    func aDirectStopUsesRecoveredStatusWithoutHandover(disconnect: Bool, mac: Bool) async throws {
        let runner = try await competingStarts(direct: true)
        await runner.loseStatus(false)
        if mac { await runner.startUnrelatedCapture() }
        await runner.failNextStatus()
        let done = Mutex(false)
        let log: @Sendable (String) -> Void = { _ in done.withLock { $0 = true } }
        if disconnect {
            capture.grace = .zero
            capture.clientLeft("ana", name: "Ana", runner: runner, log: log)
        } else {
            capture.allowed = false
            capture.stopAll(runner: runner, clientName: { _ in "Ana" }, log: log)
        }
        try await eventually("the automatic stop to settle") { done.withLock { $0 } }
        #expect(await runner.captureID == (mac ? 99 : nil))
        #expect(await runner.stops == (mac ? [nil] : [nil, .capture(2)]))
    }

    @Test(arguments: [false, true], [false, true])
    func anAutomaticStopResolvesTheCompetingStarts(disconnect: Bool, mac: Bool) async throws {
        let runner = try await competingStarts()
        if mac { await runner.startUnrelatedCapture() }
        #expect(capture.needsCleanup(device, for: session))
        await runner.loseStatus(false)
        if disconnect {
            capture.grace = .zero
            capture.clientLeft("ana", name: "Ana", runner: runner) { _ in }
        } else {
            capture.allowed = false
            capture.stopAll(runner: runner, clientName: { _ in "Ana" }) { _ in }
        }
        try await HostSessionsTests.eventuallyAsync("the automatic stop to finish") {
            !capture.needsCleanup(device, for: session)
        }
        #expect(await runner.captureID == (mac ? 99 : nil))
        #expect(await runner.stops == (mac ? [nil] : [nil, .capture(2)]))
        try await cleanup(on: runner)
        #expect(await runner.captureID == (mac ? 99 : nil))
    }

    @Test(arguments: [false, true], [false, true])
    func aFailedAutomaticStopKeepsTheReceiptsForHandover(reachesProxy: Bool, mac: Bool) async throws {
        let runner = try await competingStarts()
        if reachesProxy {
            await runner.loseStatus(false)
            await runner.failNextStop()
        }
        let finished = Mutex(false)
        capture.allowed = false
        capture.stopAll(runner: runner, clientName: { _ in "Ana" }) { _ in
            finished.withLock { $0 = true }
        }
        try await HostSessionsTests.eventuallyAsync("the failed automatic stop to return") {
            finished.withLock { $0 }
        }
        var expected: [RemoteToolCall.NetworkCleanup?] = [nil]
        if reachesProxy { expected.append(.capture(2)) }
        #expect(await runner.stops == expected)
        #expect(await runner.captureID == 2)
        #expect(capture.needsCleanup(device, for: session))

        await runner.loseStatus(false)
        if mac { await runner.startUnrelatedCapture() }
        try await cleanup(on: runner)
        if !mac { expected.append(.capture(2)) }
        #expect(await runner.stops == expected)
        #expect(await runner.captureID == (mac ? 99 : nil))
        #expect(!capture.needsCleanup(device, for: session))
    }

    @Test(arguments: [false, true], [false, true])
    func retryLeavesALaterCaptureAlone(duringStop: Bool, startTimedOut: Bool) async throws {
        let runner = Runner(failStart: startTimedOut)
        if startTimedOut {
            await #expect(throws: RemoteToolRefusal.self) { try await start(on: runner) }
        } else {
            try await start(on: runner)
        }
        await runner.failNextStatus()
        await #expect(throws: RemoteToolRefusal.self) { try await cleanup(on: runner) }
        #expect(capture.needsCleanup(device, for: session))

        await runner.replaceCapture(duringStop: duringStop)
        try await cleanup(on: runner)
        #expect(await runner.captureID == 2)
        #expect(await runner.stops == (duringStop ? [.capture(1)] : []))
        #expect(!capture.needsCleanup(device, for: session))
    }

    @Test(arguments: [false, true])
    func retryCannotFinishWhileACancelledStopIsStillRunning(routeOnly: Bool) async throws {
        let runner = Runner(failRoute: routeOnly)
        try await start(on: runner)
        let stopping = await runner.holdNextStop()
        let first = Task { try await cleanup(on: runner) }
        for await _ in stopping {}
        first.cancel()

        await #expect(throws: RemoteToolRefusal.self) { try await cleanup(on: runner) }
        #expect(capture.needsCleanup(device, for: session))
        let expected: RemoteToolCall.NetworkCleanup = routeOnly ? .routeReset : .capture(1)
        #expect(await runner.stops == [expected])
        await runner.failHeldStop()
        await #expect(throws: RemoteToolRefusal.self) { try await first.value }
        #expect(capture.needsCleanup(device, for: session))

        try await cleanup(on: runner)
        #expect(await runner.stops == [expected, expected])
        #expect(await runner.captureID == nil)
        #expect(await !runner.pending)
        #expect(!capture.needsCleanup(device, for: session))
    }

    /// Both pairings share one device session. Each can lose its connection independently.
    @Test(arguments: [
        (false, false, false), (false, false, true),
        (false, true, false), (false, true, true),
        (true, false, false), (true, false, true),
        (true, true, false), (true, true, true),
    ])
    func twoPairingsInOneSessionKeepCompetingReceiptsWhenStatusIsLost(
        routeOnly: Bool, withdrawn: Bool, mac: Bool
    ) async throws {
        let runner = Runner(failRoute: routeOnly)
        capture.allowed = true
        let desktopCall = startRequest(clientID: "desktop", name: "Desktop")
        await runner.beforeNextStart {
            var laptopCall = self.startRequest(clientID: "laptop", name: "Laptop")
            let output = try await self.capture.run(laptopCall, deviceSession: self.session, on: runner)
            #expect(output.isError == routeOnly)
            #expect(self.capture.needsCleanup(self.device, for: self.session))
            if !routeOnly {
                laptopCall.tool = "network_stop"
                _ = try await runner.call(laptopCall)
            }
            await runner.beforeNextStartReply {
                await runner.loseStatus(true)
                if withdrawn { throw RemoteToolRefusal("Start timed out.") }
            }
        }
        do {
            let output = try await capture.run(desktopCall, deviceSession: session, on: runner)
            #expect(!withdrawn && !output.isError)
        } catch is RemoteToolRefusal { #expect(withdrawn) }
        let started: UInt64 = routeOnly ? 1 : 2
        #expect(desktopCall.startReceipt?.confirmed?.captureID == started)
        #expect(await runner.captureID == started)
        #expect(capture.needsCleanup(device, for: session))
        #expect(capture.devices(startedBy: "desktop") == [device])

        await runner.loseStatus(false)
        // A disconnect of the other pairing must never stop desktop's live capture.
        if !routeOnly {
            let laptopStopped = Mutex(false)
            capture.grace = .zero
            capture.clientLeft("laptop", name: "Laptop", runner: runner) { _ in
                laptopStopped.withLock { $0 = true }
            }
            try await HostSessionsTests.eventuallyAsync("laptop disconnect stop to settle") {
                laptopStopped.withLock { $0 }
            }
            #expect(await runner.captureID == started)
            #expect(capture.needsCleanup(device, for: session))
            #expect(capture.devices(startedBy: "desktop") == [device])
        }

        if mac { await runner.startUnrelatedCapture() }
        try await capture.endCapture(on: device, of: session, clientID: "desktop", name: "Desktop", runner: runner)
        #expect(await runner.captureID == (mac ? 99 : nil))
        let expected: [RemoteToolCall.NetworkCleanup?]
        if routeOnly {
            expected = mac ? [] : [.capture(1)]
        } else {
            expected = mac ? [nil] : [nil, .capture(2)]
        }
        #expect(await runner.stops == expected)
        #expect(!capture.needsCleanup(device, for: session))
    }

    /// The first reply arrives after a second pairing has already started its own capture.
    @Test(arguments: [false, true])
    func oldPairingReplyCannotHijackOrDisconnectNewPairingsCapture(withdrawn: Bool) async throws {
        let runner = Runner()
        capture.allowed = true
        let desktopCall = startRequest(clientID: "desktop", name: "Desktop")
        await runner.beforeNextStartReply {
            var stop = self.startRequest(clientID: "desktop", name: "Desktop")
            stop.tool = "network_stop"
            _ = try await runner.call(stop)
            _ = try await self.capture.run(
                self.startRequest(clientID: "laptop", name: "Laptop"), deviceSession: self.session, on: runner)
            await runner.loseStatus(true)
            if withdrawn { throw RemoteToolRefusal("Start timed out.") }
        }
        do {
            _ = try await capture.run(desktopCall, deviceSession: session, on: runner)
            #expect(!withdrawn)
        } catch is RemoteToolRefusal { #expect(withdrawn) }
        #expect(await runner.captureID == 2)
        await runner.loseStatus(false)

        let desktopLeft = Mutex(false)
        capture.grace = .zero
        capture.clientLeft("desktop", name: "Desktop", runner: runner) { _ in
            desktopLeft.withLock { $0 = true }
        }
        try await HostSessionsTests.eventuallyAsync("desktop disconnect stop to settle") {
            desktopLeft.withLock { $0 }
        }
        #expect(await runner.captureID == 2)
        #expect(capture.needsCleanup(device, for: session))
        #expect(capture.devices(startedBy: "laptop") == [device])

        try await capture.endCapture(on: device, of: session, clientID: "laptop", name: "Laptop", runner: runner)
        #expect(await runner.captureID == nil)
        #expect(await runner.stops == [nil, .capture(2)])
    }

    /// Each lease keeps its own receipts, even during a status outage.
    @Test func distinctSessionsNeverMergeWhenStatusIsLost() async throws {
        let runner = Runner()
        let benSession = UUID()
        capture.allowed = true
        let anaCall = startRequest(clientID: "ana", name: "Ana")
        await runner.beforeNextStartReply {
            var stop = self.startRequest(clientID: "ana", name: "Ana")
            stop.tool = "network_stop"
            _ = try await runner.call(stop)
            _ = try await self.capture.run(
                self.startRequest(clientID: "ben", name: "Ben"), deviceSession: benSession, on: runner)
            await runner.loseStatus(true)
        }
        _ = try await capture.run(anaCall, deviceSession: session, on: runner)
        await runner.loseStatus(false)
        #expect(!capture.needsCleanup(device, for: session))
        #expect(capture.needsCleanup(device, for: benSession))
        #expect(await runner.captureID == 2)
        try await capture.endCapture(on: device, of: benSession, clientID: "ben", name: "Ben", runner: runner)
        #expect(await runner.captureID == nil)
        #expect(await runner.stops == [nil, .capture(2)])
    }

    /// A direct connection relies on the pairing alone when the client disconnects.
    @Test(arguments: [false, true], [false, true])
    func samePairingWithoutSessionKeepsCompetingReceiptsWhenStatusIsLost(
        withdrawn: Bool, mac: Bool
    ) async throws {
        let runner = Runner()
        capture.allowed = true
        let second = startRequest(clientID: "ana", name: "Ana")
        await runner.beforeNextStart {
            var first = self.startRequest(clientID: "ana", name: "Ana")
            _ = try await self.capture.run(first, deviceSession: nil, on: runner)
            first.tool = "network_stop"
            _ = try await runner.call(first)
            await runner.beforeNextStartReply {
                await runner.loseStatus(true)
                if withdrawn { throw RemoteToolRefusal("Start timed out.") }
            }
        }
        do {
            _ = try await capture.run(second, deviceSession: nil, on: runner)
            #expect(!withdrawn)
        } catch is RemoteToolRefusal { #expect(withdrawn) }
        #expect(await runner.captureID == 2)
        await runner.loseStatus(false)
        if mac { await runner.startUnrelatedCapture() }
        let stopped = Mutex(false)
        capture.grace = .zero
        capture.clientLeft("ana", name: "Ana", runner: runner) { _ in
            stopped.withLock { $0 = true }
        }
        try await HostSessionsTests.eventuallyAsync("disconnect stop to settle") {
            stopped.withLock { $0 }
        }
        #expect(await runner.captureID == (mac ? 99 : nil))
        #expect(await runner.stops == (mac ? [nil] : [nil, .capture(2)]))
    }

    /// The proxy has already stopped the first capture when the second route setup fails.
    @Test(arguments: [false, true])
    func failedRouteResetSurvivesDelayedStopReply(losesStatus: Bool) async throws {
        let runner = Runner()
        capture.allowed = true
        let stopReachedProxy = AsyncStream<Void>.makeStream()
        let releaseStop = AsyncStream<Void>.makeStream()
        let startB = startRequest(clientID: "ana", name: "Ana")
        let stopHolder = Mutex<Task<RemoteToolOutput, Error>?>(nil)

        await runner.beforeNextStart {
            _ = try await self.capture.run(self.startRequest(), deviceSession: self.session, on: runner)
            // Hold the stop reply after the proxy has stopped the first capture.
            await runner.beforeNextStopReply {
                stopReachedProxy.continuation.finish()
                for await _ in releaseStop.stream {}
            }
            var stopCall = self.startRequest()
            stopCall.tool = "network_stop"
            let stopTask = Task { try await self.capture.run(stopCall, deviceSession: self.session, on: runner) }
            stopHolder.withLock { $0 = stopTask }
            for await _ in stopReachedProxy.stream {}
            // The second start may leave only a route to reset.
            await runner.failNextRoute()
            if losesStatus { await runner.loseStatus(true) }
        }
        let output = try await capture.run(startB, deviceSession: session, on: runner)
        #expect(output.isError)
        #expect(await runner.pending)
        #expect(await runner.captureID == nil)

        releaseStop.continuation.finish()
        if let stopTask = stopHolder.withLock({ $0 }) {
            _ = try await stopTask.value
        }

        #expect(capture.needsCleanup(device, for: session))
        await runner.loseStatus(false)
        try await cleanup(on: runner)
        #expect(await runner.stops == [nil, .routeReset])
        #expect(await !runner.pending)
        #expect(!capture.needsCleanup(device, for: session))
    }

    /// The delayed status reply describes the interval between the two starts.
    @Test(arguments: [false, true])
    func failedRouteResetSurvivesDelayedOffStatusReply(losesStatus: Bool) async throws {
        let runner = Runner()
        capture.allowed = true
        let readCompleted = AsyncStream<Void>.makeStream()
        let releaseRead = AsyncStream<Void>.makeStream()
        let staleHolder = Mutex<Task<RemoteToolOutput, Error>?>(nil)

        await runner.beforeNextStart {
            // Start A registers capture 1, then Mac stops it leaving A's owner in place.
            var startA = self.startRequest()
            _ = try await self.capture.run(startA, deviceSession: self.session, on: runner)
            startA.tool = "network_stop"
            _ = try await runner.call(startA)

            // Delayed status read snapshots A and reads capturing: false before B fails.
            await runner.beforeNextStatusReply {
                readCompleted.continuation.finish()
                for await _ in releaseRead.stream {}
            }
            var statusCall = self.startRequest()
            statusCall.tool = "network_status"
            statusCall.argumentsJSON = #"{"format":"json"}"#
            let staleRead = Task { try await self.capture.run(statusCall, deviceSession: self.session, on: runner) }
            staleHolder.withLock { $0 = staleRead }
            for await _ in readCompleted.stream {}

            await runner.failNextRoute()
            if losesStatus { await runner.loseStatus(true) }
        }
        let output = try await capture.run(startRequest(), deviceSession: session, on: runner)
        #expect(output.isError)
        #expect(await runner.pending)

        releaseRead.continuation.finish()
        if let staleRead = staleHolder.withLock({ $0 }) {
            _ = try await staleRead.value
        }

        #expect(capture.needsCleanup(device, for: session))
        await runner.loseStatus(false)
        try await cleanup(on: runner)
        #expect(await runner.stops == [nil, .routeReset])
        #expect(await !runner.pending)
        #expect(!capture.needsCleanup(device, for: session))
    }

    /// After a status outage, cleanup can still find the first capture running.
    @Test func failedRouteResetDoesNotLoseSurvivingCandidatesWhenStatusIsLost() async throws {
        let runner = Runner()
        capture.allowed = true
        let stopReturned = AsyncStream<Void>.makeStream()
        let releaseStop = AsyncStream<Void>.makeStream()
        let stopHolder = Mutex<Task<RemoteToolOutput, Error>?>(nil)

        await runner.beforeNextStart {
            _ = try await self.capture.run(self.startRequest(), deviceSession: self.session, on: runner)
            await runner.beforeNextStopReply {
                stopReturned.continuation.finish()
                for await _ in releaseStop.stream {}
            }
            var stopCall = self.startRequest()
            stopCall.tool = "network_stop"
            let stopTask = Task { try await self.capture.run(stopCall, deviceSession: self.session, on: runner) }
            stopHolder.withLock { $0 = stopTask }
            for await _ in stopReturned.stream {}
            await runner.failNextRoute()
            await runner.loseStatus(true)
        }
        let output = try await capture.run(startRequest(), deviceSession: session, on: runner)
        #expect(output.isError)

        // The next status check finds the first capture still running.
        releaseStop.continuation.finish()
        if let stopTask = stopHolder.withLock({ $0 }) {
            _ = try await stopTask.value
        }
        #expect(capture.needsCleanup(device, for: session))
        await runner.loseStatus(false)
        await runner.restoreCapture(1)
        try await cleanup(on: runner)
        #expect(await runner.captureID == nil)
        #expect(await runner.stops == [nil, .capture(1)])
        #expect(await !runner.pending)
        #expect(!capture.needsCleanup(device, for: session))
    }

    /// Withdrawal takes effect while the proxy has a capture but the caller is still waiting.
    @Test(arguments: [false, true], [false, true])
    func stopAllDuringInFlightStartStopsItOncePublished(mac: Bool, withdrawn: Bool) async throws {
        let runner = Runner()
        capture.allowed = true
        let receiptReady = AsyncStream<Void>.makeStream()
        let releaseStart = AsyncStream<Void>.makeStream()
        await runner.beforeNextStartReply {
            receiptReady.continuation.finish()
            for await _ in releaseStart.stream {}
            if withdrawn { throw RemoteToolRefusal("Start timed out.") }
        }
        let call = startRequest()
        let startTask = Task { try await self.capture.run(call, deviceSession: self.session, on: runner) }
        for await _ in receiptReady.stream {}
        #expect(await runner.captureID == 1)

        let autoStopLogged = Mutex(false)
        capture.allowed = false
        capture.stopAll(runner: runner, clientName: { _ in "Ana" }) { _ in
            autoStopLogged.withLock { $0 = true }
        }
        if mac { await runner.startUnrelatedCapture() }
        releaseStart.continuation.finish()
        do {
            _ = try await startTask.value
            #expect(!withdrawn)
        } catch is RemoteToolRefusal { #expect(withdrawn) }

        try await HostSessionsTests.eventuallyAsync("in-flight start auto-stop to run") {
            autoStopLogged.withLock { $0 }
        }
        #expect(await runner.captureID == (mac ? 99 : nil))
        #expect(await runner.stops == [.capture(1)])
        #expect(!capture.needsCleanup(device, for: session))
    }

    /// Turning off browser tools also calls stopAll, even if capture is still allowed.
    @Test func stopAllDuringInFlightStartWhenAllowedRemainsTrue() async throws {
        let runner = Runner()
        capture.allowed = true
        let receiptReady = AsyncStream<Void>.makeStream()
        let releaseStart = AsyncStream<Void>.makeStream()
        await runner.beforeNextStartReply {
            receiptReady.continuation.finish()
            for await _ in releaseStart.stream {}
        }
        let startTask = Task { try await self.capture.run(self.startRequest(), deviceSession: self.session, on: runner) }
        for await _ in receiptReady.stream {}
        let autoStopLogged = Mutex(false)
        capture.stopAll(runner: runner, clientName: { _ in "Ana" }) { _ in
            autoStopLogged.withLock { $0 = true }
        }
        releaseStart.continuation.finish()
        _ = try await startTask.value
        try await HostSessionsTests.eventuallyAsync("in-flight start auto-stop to run") {
            autoStopLogged.withLock { $0 }
        }
        #expect(await runner.captureID == nil)
        #expect(await runner.stops == [.capture(1)])
        #expect(!capture.needsCleanup(device, for: session))
    }

    /// A single withdrawal covers both starts, including the reply that arrives during cleanup.
    @Test(arguments: [false, true])
    func stopAllWhileEarlierStopRunsStillStopsCompetingStart(mac: Bool) async throws {
        let runner = Runner()
        capture.allowed = true
        _ = try await capture.run(startRequest(), deviceSession: session, on: runner)
        var macStop = startRequest()
        macStop.tool = "network_stop"
        _ = try await runner.call(macStop)

        let secondReceipt = AsyncStream<Void>.makeStream()
        let releaseSecond = AsyncStream<Void>.makeStream()
        await runner.beforeNextStartReply {
            secondReceipt.continuation.finish()
            for await _ in releaseSecond.stream {}
        }
        let secondStart = Task { try await self.capture.run(self.startRequest(), deviceSession: self.session, on: runner) }
        for await _ in secondReceipt.stream {}
        #expect(await runner.captureID == 2)

        let stop1Entered = AsyncStream<Void>.makeStream()
        let releaseStop1 = AsyncStream<Void>.makeStream()
        await runner.beforeNextStopReply {
            stop1Entered.continuation.finish()
            for await _ in releaseStop1.stream {}
        }
        let logged = Mutex(0)
        capture.allowed = false
        capture.stopAll(runner: runner, clientName: { _ in "Ana" }) { _ in
            logged.withLock { $0 += 1 }
        }
        for await _ in stop1Entered.stream {}

        // Publish capture 2 while stop 1 is still in flight.
        releaseSecond.continuation.finish()
        _ = try await secondStart.value
        if mac { await runner.startUnrelatedCapture() }
        // Now release stop 1 and wait for follow-up stop of capture 2.
        releaseStop1.continuation.finish()
        try await HostSessionsTests.eventuallyAsync("follow-up stop to run") {
            logged.withLock { $0 >= 2 }
        }
        #expect(await runner.captureID == (mac ? 99 : nil))
        #expect(!capture.needsCleanup(device, for: session))
    }

    /// Renewed consent applies to the second start only.
    @Test func stopAllDoesNotStopANewStartAfterReenable() async throws {
        let runner = Runner()
        capture.allowed = true
        let receiptReady = AsyncStream<Void>.makeStream()
        let releaseFirst = AsyncStream<Void>.makeStream()
        await runner.beforeNextStartReply {
            receiptReady.continuation.finish()
            for await _ in releaseFirst.stream {}
        }
        let first = Task { try await self.capture.run(self.startRequest(), deviceSession: self.session, on: runner) }
        for await _ in receiptReady.stream {}

        let logged = Mutex(false)
        capture.allowed = false
        capture.stopAll(runner: runner, clientName: { _ in "Ana" }) { _ in
            logged.withLock { $0 = true }
        }
        capture.allowed = true
        _ = try await capture.run(startRequest(), deviceSession: session, on: runner)
        #expect(await runner.captureID == 2)

        releaseFirst.continuation.finish()
        _ = try await first.value
        try await Task.sleep(for: .milliseconds(150))
        #expect(await runner.captureID == 2)
        #expect(capture.needsCleanup(device, for: session))
    }

    /// Status recovers between the delayed reply and the queued stop.
    @Test func stopAllDoesNotStopANewStartAfterReenableWhenStatusIsLost() async throws {
        let runner = Runner()
        capture.allowed = true
        let receiptReady = AsyncStream<Void>.makeStream()
        let releaseFirst = AsyncStream<Void>.makeStream()
        await runner.beforeNextStartReply {
            receiptReady.continuation.finish()
            for await _ in releaseFirst.stream {}
        }
        let first = Task { try await self.capture.run(self.startRequest(), deviceSession: self.session, on: runner) }
        for await _ in receiptReady.stream {}

        let logged = Mutex(false)
        capture.allowed = false
        capture.stopAll(runner: runner, clientName: { _ in "Ana" }) { _ in
            logged.withLock { $0 = true }
        }
        capture.allowed = true
        _ = try await capture.run(startRequest(), deviceSession: session, on: runner)
        #expect(await runner.captureID == 2)

        // Lose status during the first check, then recover before the queued stop runs.
        await runner.loseStatus(true)
        releaseFirst.continuation.finish()
        _ = try await first.value
        await runner.loseStatus(false)
        try await HostSessionsTests.eventuallyAsync("stale start stop to settle") {
            logged.withLock { $0 }
        }
        #expect(await runner.captureID == 2)
        #expect(capture.needsCleanup(device, for: session))
    }

    /// A third start can join the candidates after the middle start took its snapshot.
    /// The middle reply must not overwrite that newer evidence.
    @Test(arguments: [false, true])
    func aLateReplyKeepsAThirdStartWhenStatusIsLost(withdrawn: Bool) async throws {
        let runner = Runner()
        capture.allowed = true
        let waiting = AsyncStream<Void>.makeStream()
        let resume = AsyncStream<Void>.makeStream()
        defer { resume.continuation.finish() }
        await runner.beforeNextStart {
            waiting.continuation.finish()
            for await _ in resume.stream {}
        }
        let last = Task {
            try await capture.run(startRequest(clientID: "desktop"), deviceSession: session, on: runner)
        }
        for await _ in waiting.stream {}

        _ = try await capture.run(startRequest(), deviceSession: session, on: runner)
        var stop = startRequest()
        stop.tool = "network_stop"
        _ = try await runner.call(stop)
        let localStop = stop
        await runner.beforeNextStartReply {
            _ = try await runner.call(localStop)
            await runner.loseStatus(true)
            resume.continuation.finish()
            _ = try await last.value
            if withdrawn { throw RemoteToolRefusal("Start timed out.") }
        }
        let middle = startRequest()
        do {
            _ = try await capture.run(middle, deviceSession: session, on: runner)
            #expect(!withdrawn)
        } catch is RemoteToolRefusal {
            #expect(withdrawn)
        }
        #expect(middle.startReceipt?.confirmed?.captureID == 2)
        #expect(await runner.captureID == 3)
        await runner.loseStatus(false)
        try await cleanup(on: runner)
        #expect(await runner.stops == [nil, nil, .capture(3)])
        #expect(await runner.captureID == nil)
        #expect(!capture.needsCleanup(device, for: session))
    }

    /// While one pairing checks status, the other can disconnect or lose consent.
    @Test(arguments: [false, true], [false, true])
    func overlappingStopsKeepBothPairingsUntilTheySettle(withdraw: Bool, mac: Bool) async throws {
        let runner = Runner()
        capture.allowed = true
        capture.grace = .zero
        await runner.beforeNextStartReply {
            var stop = startRequest()
            stop.tool = "network_stop"
            _ = try await runner.call(stop)
            _ = try await capture.run(startRequest(clientID: "ben", name: "Ben"), on: runner)
            await runner.loseStatus(true)
        }
        _ = try await capture.run(startRequest(), on: runner)
        #expect(await runner.captureID == 2)
        #expect(capture.devices(startedBy: "ana") == [device])
        #expect(capture.devices(startedBy: "ben") == [device])
        await runner.loseStatus(false)

        let reading = Mutex(false)
        let resume = AsyncStream<Void>.makeStream()
        defer { resume.continuation.finish() }
        await runner.beforeNextStatusReply {
            reading.withLock { $0 = true }
            for await _ in resume.stream {}
        }
        let finishes = Mutex(0)
        let log: @Sendable (String) -> Void = { _ in finishes.withLock { $0 += 1 } }
        capture.clientLeft("ana", name: "Ana", runner: runner, log: log)
        try await HostSessionsTests.eventuallyAsync("the first disconnect to check status") {
            reading.withLock { $0 }
        }
        if withdraw {
            capture.allowed = false
            capture.stopAll(runner: runner, clientName: { $0 }, log: log)
        } else {
            capture.clientLeft("ben", name: "Ben", runner: runner, log: log)
        }
        if mac { await runner.startUnrelatedCapture() }
        resume.continuation.finish()
        try await HostSessionsTests.eventuallyAsync("both automatic stops to finish") {
            finishes.withLock { $0 == 2 }
        }
        #expect(await runner.stops == [nil, .capture(2)])
        #expect(await runner.captureID == (mac ? 99 : nil))
        #expect(capture.devices(startedBy: "ana").isEmpty)
        #expect(capture.devices(startedBy: "ben").isEmpty)
    }

    @Test(arguments: [false, true])
    func disconnectWhileAStartReplyIsPending(reconnect: Bool) async throws {
        let runner = Runner()
        capture.allowed = true
        capture.grace = reconnect ? .seconds(30) : .zero
        await runner.beforeNextStartReply {
            capture.clientLeft("ana", name: "Ana", runner: runner) { _ in }
            if reconnect { capture.clientReturned("ana") }
        }
        _ = try await capture.run(startRequest(), on: runner)
        if reconnect {
            #expect(await runner.captureID == 1)
            #expect(capture.devices(startedBy: "ana") == [device])
            #expect(await runner.stops.isEmpty)
            capture.allowed = false
            capture.stopAll(runner: runner, clientName: { _ in "Ana" }) { _ in }
        }
        try await HostSessionsTests.eventuallyAsync("the last browser's late start to stop") {
            capture.devices(startedBy: "ana").isEmpty
        }
        #expect(await runner.stops == [.capture(1)])
        #expect(await runner.captureID == nil)
    }

    /// A grace-expired managed stop can hit one or several transient status errors
    /// while competing receipts exist. Without handover, it must recover, send only
    /// the covered live capture's exact stop, and leave an unrelated capture alone.
    @Test(arguments: [1, 3], [false, true])
    func aGraceExpiredManagedStopRecoversAfterMissedStatus(
        missedStatuses: Int, mac: Bool
    ) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        capture.allowed = true
        let desktopCall = startRequest(clientID: "desktop", name: "Desktop")
        await runner.beforeNextStartReply {
            var stop = self.startRequest(clientID: "desktop", name: "Desktop")
            stop.tool = "network_stop"
            _ = try await runner.call(stop)
            _ = try await capture.run(
                self.startRequest(clientID: "laptop", name: "Laptop"), deviceSession: self.session, on: runner)
            await runner.loseStatus(true)
        }
        _ = try await capture.run(desktopCall, deviceSession: session, on: runner)
        #expect(await runner.captureID == 2)
        #expect(capture.devices(startedBy: "desktop") == [device])
        #expect(capture.devices(startedBy: "laptop") == [device])

        await runner.loseStatus(false)
        if mac { await runner.startUnrelatedCapture() }
        let failedBefore = await runner.failedStatuses
        await runner.failNextStatuses(missedStatuses)
        let settled = Mutex(0)
        capture.grace = .milliseconds(50)
        capture.clientLeft("laptop", name: "Laptop", runner: runner) { _ in
            settled.withLock { $0 += 1 }
        }
        if missedStatuses == 3 {
            try await eventually("the failed stop to arm a retry") { clock.sleeperCount == 1 }
            clock.advance(by: 1)
        }
        try await eventually("the grace-expired managed stop to settle without handover") {
            settled.withLock { $0 > 0 } && capture.devices(startedBy: "laptop").isEmpty
        }
        #expect(await runner.failedStatuses == failedBefore + missedStatuses)
        #expect(await runner.captureID == (mac ? 99 : nil))
        #expect(await runner.stops == (mac ? [nil] : [nil, .capture(2)]))
    }

    /// A failed start from another connected pairing must not take over or cancel
    /// recovery of an earlier pairing's pending direct route reset.
    @Test(arguments: [false, true])
    func aFailedStartFromAnotherPairingDoesNotCancelPendingDirectRouteReset(
        macReplacement: Bool
    ) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        capture.allowed = true
        capture.grace = .zero
        _ = try await capture.run(startRequest(clientID: "ana", name: "Ana"), on: runner)
        await runner.failNextRouteReset()
        let firstAttempt = Mutex(false)
        capture.clientLeft("ana", name: "Ana", runner: runner) { _ in
            firstAttempt.withLock { $0 = true }
        }
        try await eventually("the first route reset failure to settle") {
            firstAttempt.withLock { $0 } && clock.sleeperCount == 1
        }
        try #require(await runner.captureID == nil)
        try #require(await runner.pending)
        try #require(await runner.stops == [.capture(1)])
        try #require(capture.devices(startedBy: "ana") == [device])

        await runner.failNextRoute()
        let output = try await capture.run(startRequest(clientID: "ben", name: "Ben"), on: runner)
        #expect(output.isError)
        #expect(await runner.captureID == nil)
        #expect(await runner.pending)

        #expect(clock.sleeperCount == 1)
        if macReplacement { await runner.startUnrelatedCapture() }
        clock.advance(by: 1)
        try await eventually("the pending direct route reset to settle while B stays connected") {
            capture.devices(startedBy: "ana").isEmpty && capture.devices(startedBy: "ben").isEmpty
        }
        #expect(await runner.captureID == (macReplacement ? 99 : nil))
        if !macReplacement { #expect(await !runner.pending) }
        #expect(await runner.stops == (macReplacement ? [.capture(1)] : [.capture(1), .routeReset]))
    }

    /// When a connected pairing genuinely replaces a pending direct route with a new
    /// capture, the earlier pairing's retry must leave it alone until B disconnects.
    @Test func aGenuineReplacementAfterAPendingDirectRouteStopsOnlyTheReplacement() async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        capture.allowed = true
        capture.grace = .zero
        _ = try await capture.run(startRequest(clientID: "ana", name: "Ana"), on: runner)
        await runner.failNextRouteReset()
        let firstAttempt = Mutex(false)
        capture.clientLeft("ana", name: "Ana", runner: runner) { _ in
            firstAttempt.withLock { $0 = true }
        }
        try await eventually("the first route reset failure to settle") {
            firstAttempt.withLock { $0 } && clock.sleeperCount == 1
        }
        try #require(await runner.captureID == nil)
        try #require(await runner.pending)
        try #require(capture.devices(startedBy: "ana") == [device])

        _ = try await capture.run(startRequest(clientID: "ben", name: "Ben"), on: runner)
        #expect(await runner.captureID == 2)
        #expect(await !runner.pending)
        #expect(capture.devices(startedBy: "ana").isEmpty)
        #expect(capture.devices(startedBy: "ben") == [device])

        #expect(clock.sleeperCount == 0)
        clock.advance(by: 1)
        #expect(await runner.captureID == 2)
        #expect(await !runner.pending)
        #expect(await runner.stops == [.capture(1)])
        #expect(capture.devices(startedBy: "ben") == [device])

        capture.clientLeft("ben", name: "Ben", runner: runner) { _ in }
        try await eventually("the replacement capture to stop") {
            capture.devices(startedBy: "ben").isEmpty
        }
        #expect(await runner.captureID == nil)
        #expect(await runner.stops == [.capture(1), .capture(2)])
    }

    /// An explicit direct stop that fails with a confirmed pending route must retry
    /// even while the pairing's tab stays open, without touching a later capture.
    @Test(arguments: [false, true])
    func anExplicitStopWithOpenTabRetriesConfirmedPendingRoute(
        macReplacement: Bool
    ) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        capture.allowed = true
        _ = try await capture.run(startRequest(clientID: "ana", name: "Ana"), on: runner)
        await runner.failNextRouteReset()
        var stop = startRequest(clientID: "ana", name: "Ana")
        stop.tool = "network_stop"
        await #expect(throws: RemoteToolRefusal.self) {
            _ = try await capture.run(stop, on: runner)
        }
        try #require(await runner.captureID == nil)
        try #require(await runner.pending)
        try #require(await runner.stops == [nil])
        try #require(capture.devices(startedBy: "ana") == [device])

        try await eventually("the failed stop to arm a retry") { clock.sleeperCount == 1 }
        if macReplacement { await runner.startUnrelatedCapture() }
        clock.advance(by: 1)
        try await eventually("the explicit stop's pending route to settle with the tab open") {
            capture.devices(startedBy: "ana").isEmpty
        }
        #expect(await runner.captureID == (macReplacement ? 99 : nil))
        if !macReplacement { #expect(await !runner.pending) }
        #expect(await runner.stops == (macReplacement ? [nil] : [nil, .routeReset]))
    }

    /// Starting again after an explicit stop leaves a confirmed pending route must
    /// keep the new capture alive past the earlier retry and stop only that capture.
    @Test func aStartAfterFailedExplicitStopWithOpenTabReplacesTheRetry() async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        capture.allowed = true
        _ = try await capture.run(startRequest(clientID: "ana", name: "Ana"), on: runner)
        await runner.failNextRouteReset()
        var stop = startRequest(clientID: "ana", name: "Ana")
        stop.tool = "network_stop"
        await #expect(throws: RemoteToolRefusal.self) {
            _ = try await capture.run(stop, on: runner)
        }
        try #require(await runner.captureID == nil)
        try #require(await runner.pending)
        try #require(capture.devices(startedBy: "ana") == [device])
        try await eventually("the failed stop to arm a retry") { clock.sleeperCount == 1 }

        _ = try await capture.run(startRequest(clientID: "ana", name: "Ana"), on: runner)
        #expect(await runner.captureID == 2)
        #expect(await !runner.pending)

        #expect(clock.sleeperCount == 0)
        clock.advance(by: 1)
        #expect(await runner.captureID == 2)
        #expect(await !runner.pending)
        #expect(await runner.stops == [nil])
        #expect(capture.devices(startedBy: "ana") == [device])

        capture.grace = .zero
        capture.clientLeft("ana", name: "Ana", runner: runner) { _ in }
        try await eventually("the replacement capture to stop") {
            capture.devices(startedBy: "ana").isEmpty
        }
        #expect(await runner.captureID == nil)
        #expect(await runner.stops == [nil, .capture(2)])
    }

    /// A failed start from another connected pairing in the same managed session
    /// must keep recovery of an earlier pairing's failed stop alive, even when the
    /// stop's catch status check was lost and the receipt is still `.capture(1)`.
    @Test(arguments: [false, true], [false, true])
    func aFailedStartFromAnotherPairingDoesNotCancelManagedRouteReset(
        macReplacement: Bool, loseStartStatus: Bool
    ) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        capture.allowed = true
        capture.grace = .zero
        _ = try await capture.run(startRequest(clientID: "ana", name: "Ana"), deviceSession: session, on: runner)
        await runner.failNextRouteReset()
        await runner.failNextStatus()
        let firstAttempt = Mutex(false)
        capture.clientLeft("ana", name: "Ana", runner: runner) { _ in
            firstAttempt.withLock { $0 = true }
        }
        try await eventually("the first managed route reset failure to arm a retry") {
            firstAttempt.withLock { $0 } && clock.sleeperCount == 1
        }
        try #require(await runner.failedStatuses == 1)
        try #require(await runner.captureID == nil)
        try #require(await runner.pending)
        try #require(await runner.stops == [.capture(1)])
        try #require(capture.devices(startedBy: "ana") == [device])
        try #require(capture.needsCleanup(device, for: session))

        await runner.failNextRoute()
        if loseStartStatus {
            await runner.beforeNextStart { await runner.failNextStatus() }
        }
        let output = try await capture.run(
            startRequest(clientID: "ben", name: "Ben"), deviceSession: session, on: runner)
        #expect(output.isError)
        #expect(await runner.captureID == nil)
        #expect(await runner.pending)
        #expect(await runner.failedStatuses == 1 + (loseStartStatus ? 1 : 0))
        #expect(clock.sleeperCount == 1)

        if macReplacement { await runner.startUnrelatedCapture() }
        clock.advance(by: 1)
        try await eventually("the managed route reset retry to settle while B stays connected") {
            !capture.needsCleanup(device, for: session)
                && capture.devices(startedBy: "ana").isEmpty
                && capture.devices(startedBy: "ben").isEmpty
        }
        #expect(clock.sleeperCount == 0)
        #expect(await runner.captureID == (macReplacement ? 99 : nil))
        if !macReplacement { #expect(await !runner.pending) }
        #expect(await runner.stops == (macReplacement ? [.capture(1)] : [.capture(1), .routeReset]))
    }

    /// A delayed successful start whose resolving status fails must keep a newer
    /// direct pending route reset published by an explicit stop since its snapshot.
    @Test(arguments: [false, true], [false, true])
    func aDelayedSuccessfulStartKeepsANewerDirectRouteReset(
        macReplacement: Bool, otherTab: Bool
    ) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        capture.allowed = true
        await runner.failNextRoute()
        let failed = try await capture.run(startRequest(clientID: "ana", name: "Ana"), on: runner)
        try #require(failed.isError)
        try #require(await runner.pending)
        try await eventually("the pending reset to arm its one-second retry") { clock.sleeperCount == 1 }

        let stopClient = otherTab ? "ben" : "ana"
        let stopName = otherTab ? "Ben" : "Ana"
        await runner.beforeNextStartReply {
            await runner.failNextRouteReset()
            var stop = self.startRequest(clientID: stopClient, name: stopName)
            stop.tool = "network_stop"
            do {
                _ = try await capture.run(stop, on: runner)
                Issue.record("Expected explicit stop to fail route reset")
            } catch is RemoteToolRefusal {}
            await runner.failNextStatus()
        }
        let started = try await capture.run(startRequest(clientID: "ana", name: "Ana"), on: runner)
        #expect(!started.isError)
        #expect(await runner.failedStatuses == 1)
        #expect(await runner.captureID == nil)
        #expect(await runner.pending)
        #expect(await runner.stops == [nil])
        #expect(clock.sleeperCount == 1)

        if macReplacement { await runner.startUnrelatedCapture() }
        clock.advance(by: 1)
        if macReplacement {
            try await eventually("the route reset check to leave the Mac capture alone") {
                capture.devices(startedBy: "ana").isEmpty
                    && capture.devices(startedBy: "ben").isEmpty
                    && clock.sleeperCount == 0
            }
            #expect(await runner.captureID == 99)
            #expect(await runner.stops == [nil])
        } else {
            try await eventually("the newer direct route reset to finish after one second") {
                capture.devices(startedBy: "ana").isEmpty && capture.devices(startedBy: "ben").isEmpty
            }
            #expect(clock.sleeperCount == 0)
            #expect(await runner.captureID == nil)
            #expect(await !runner.pending)
            #expect(await runner.stops == [nil, .routeReset])
        }

        capture.allowed = false
        capture.stopAll(runner: runner, clientName: { $0 }) { _ in }
        try await eventually("no stale owners left after withdrawal") {
            capture.devices(startedBy: "ana").isEmpty && capture.devices(startedBy: "ben").isEmpty
        }
        #expect(clock.sleeperCount == 0)
        #expect(await runner.captureID == (macReplacement ? 99 : nil))
        #expect(await runner.stops == (macReplacement ? [nil] : [nil, .routeReset]))
    }

    /// A genuine replacement capture started after a failed explicit stop must
    /// cancel the pending direct reset timer and survive past the old deadline.
    @Test(arguments: [false, true])
    func aGenuineReplacementAfterDelayedStartWithFailedExplicitStop(
        replaceBeforeReply: Bool
    ) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        capture.allowed = true
        capture.grace = .zero
        await runner.failNextRoute()
        let failed = try await capture.run(startRequest(clientID: "ana", name: "Ana"), on: runner)
        try #require(failed.isError)
        try #require(await runner.pending)
        try await eventually("the pending reset to arm its one-second retry") { clock.sleeperCount == 1 }

        await runner.beforeNextStartReply {
            await runner.failNextRouteReset()
            var stop = self.startRequest(clientID: "ana", name: "Ana")
            stop.tool = "network_stop"
            do {
                _ = try await capture.run(stop, on: runner)
                Issue.record("Expected explicit stop to fail route reset")
            } catch is RemoteToolRefusal {}
            if replaceBeforeReply {
                _ = try await capture.run(self.startRequest(clientID: "ben", name: "Ben"), on: runner)
            }
            await runner.failNextStatus()
        }
        let started = try await capture.run(startRequest(clientID: "ana", name: "Ana"), on: runner)
        #expect(!started.isError)
        #expect(await runner.failedStatuses == 1)

        if !replaceBeforeReply {
            try await eventually("the pending reset to arm its one-second retry") { clock.sleeperCount == 1 }
            _ = try await capture.run(startRequest(clientID: "ben", name: "Ben"), on: runner)
            #expect(capture.devices(startedBy: "ana").isEmpty)
        }
        #expect(await runner.captureID == 2)
        #expect(await !runner.pending)
        #expect(clock.sleeperCount == 0)
        #expect(capture.devices(startedBy: "ben") == [device])

        clock.advance(by: 60)
        #expect(await runner.captureID == 2)
        #expect(await !runner.pending)
        #expect(await runner.stops == [nil])
        #expect(capture.devices(startedBy: "ben") == [device])

        capture.clientLeft("ben", name: "Ben", runner: runner) { _ in }
        try await eventually("the replacement capture to stop when Ben disconnects") {
            capture.devices(startedBy: "ben").isEmpty
        }
        #expect(await runner.captureID == nil)
        #expect(await !runner.pending)
        #expect(await runner.stops == [nil, .capture(2)])
        if replaceBeforeReply {
            capture.clientLeft("ana", name: "Ana", runner: runner) { _ in }
            try await eventually("Ana's obsolete receipt to clear without another stop") {
                capture.devices(startedBy: "ana").isEmpty
            }
            #expect(await runner.stops == [nil, .capture(2)])
        }
        #expect(clock.sleeperCount == 0)
    }

    @Test(arguments: ["network_status", "network_requests"])
    func aCleanPollDuringALostDirectStopLeavesNoRetry(tool: String) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        capture.allowed = true
        _ = try await capture.run(startRequest(), on: runner)
        await runner.beforeNextStopReply { throw RemoteToolRefusal("Reply lost.") }
        await runner.beforeNextStatusReply {
            let poll = RemoteToolCall(
                clientID: "ben", clientName: "Ben", deviceID: self.device, tool: tool,
                argumentsJSON: #"{"format":"json"}"#)
            _ = try await capture.run(poll, on: runner)
        }
        var stop = startRequest()
        stop.tool = "network_stop"
        await #expect(throws: RemoteToolRefusal.self) {
            _ = try await capture.run(stop, on: runner)
        }
        #expect(await runner.captureID == nil)
        #expect(await !runner.pending)
        #expect(capture.devices(startedBy: "ana").isEmpty)
        #expect(capture.devices(startedBy: "ben").isEmpty)
        #expect(clock.sleeperCount == 0)
        #expect(await runner.stops == [nil])
    }

    @Test(arguments: [false, true])
    func aLatePendingStatusCannotUndoASubsequentCleanStop(mac: Bool) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        capture.allowed = true
        if mac {
            await runner.startUnrelatedCapture()
        } else {
            _ = try await capture.run(startRequest(), on: runner)
        }
        await runner.failNextRouteReset()
        await runner.beforeNextStatusReply {
            var other = self.startRequest(clientID: "ben", name: "Ben")
            other.tool = "network_stop"
            _ = try await capture.run(other, on: runner)
        }
        var stop = startRequest()
        stop.tool = "network_stop"
        await #expect(throws: RemoteToolRefusal.self) {
            _ = try await capture.run(stop, on: runner)
        }
        #expect(await !runner.pending)
        #expect(capture.devices(startedBy: "ana").isEmpty)
        #expect(clock.sleeperCount == 0)
        #expect(await runner.stops == [nil, nil])
    }

    @Test(arguments: [false, true])
    func aCleanStopReplyCannotRetireANewerFailedSetup(lost: Bool) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        capture.allowed = true
        _ = try await capture.run(startRequest(), on: runner)
        let failSetup: @Sendable () async throws -> Void = {
            await runner.failNextRoute()
            let next = self.startRequest(clientID: "ben", name: "Ben")
            let output = try await capture.run(next, on: runner)
            #expect(output.isError)
        }
        var stop = startRequest()
        stop.tool = "network_stop"
        if lost {
            await runner.beforeNextStopReply { throw RemoteToolRefusal("Reply lost.") }
            await runner.beforeNextStatusReply(failSetup)
            await #expect(throws: RemoteToolRefusal.self) {
                _ = try await capture.run(stop, on: runner)
            }
        } else {
            await runner.beforeNextStopReply(failSetup)
            _ = try await capture.run(stop, on: runner)
        }
        #expect(await runner.pending)
        #expect(capture.devices(startedBy: "ben") == [device])
        try await eventually("the new setup's one-second retry") { clock.sleeperCount == 1 }
        clock.advance(by: 1)
        try await eventually("the new route to be restored") {
            capture.devices(startedBy: "ben").isEmpty && clock.sleeperCount == 0
        }
        #expect(await !runner.pending)
        #expect(await runner.stops == [nil, .routeReset])
    }

    /// When an ordinary explicit stop succeeds at the proxy and loses its reply,
    /// a stable status confirming capture and routing are off retires the owner.
    @Test(arguments: [false, true])
    func aLostExplicitStopReplyWithCleanStatusRetiresOwner(managed: Bool) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        let ownerSession: UUID? = managed ? session : nil
        capture.allowed = true
        _ = try await capture.run(startRequest(clientID: "ana", name: "Ana"), deviceSession: ownerSession, on: runner)
        await runner.beforeNextStopReply {
            throw RemoteToolRefusal("Reply lost.")
        }
        var stop = startRequest(clientID: "ana", name: "Ana")
        stop.tool = "network_stop"
        await #expect(throws: RemoteToolRefusal.self) {
            _ = try await capture.run(stop, deviceSession: ownerSession, on: runner)
        }
        #expect(await runner.captureID == nil)
        #expect(await !runner.pending)
        #expect(await runner.stops == [nil])
        let ownerCleared = capture.devices(startedBy: "ana").isEmpty
        #expect(ownerCleared)
        if managed { #expect(!capture.needsCleanup(device, for: session)) }
        #expect(clock.sleeperCount == 0)

        let withdrew = Mutex(false)
        capture.allowed = false
        capture.stopAll(runner: runner, clientName: { _ in "Ana" }) { _ in
            withdrew.withLock { $0 = true }
        }
        if !ownerCleared {
            try? await eventually("stale withdrawal stop to finish") { withdrew.withLock { $0 } }
        }
        #expect(await runner.stops == [nil])
        #expect(await runner.captureID == nil)
        #expect(clock.sleeperCount == 0)
    }

    /// A clean status after a lost explicit stop reply also cancels an existing
    /// direct route retry timer.
    @Test func aLostExplicitStopReplyWithCleanStatusCancelsExistingRouteTimer() async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        capture.allowed = true
        _ = try await capture.run(startRequest(clientID: "ana", name: "Ana"), on: runner)
        await runner.failNextRouteReset()
        var stop = startRequest(clientID: "ana", name: "Ana")
        stop.tool = "network_stop"
        await #expect(throws: RemoteToolRefusal.self) {
            _ = try await capture.run(stop, on: runner)
        }
        try #require(await runner.pending)
        try await eventually("the pending reset to arm its one-second retry") { clock.sleeperCount == 1 }

        await runner.beforeNextStopReply {
            throw RemoteToolRefusal("Reply lost.")
        }
        await #expect(throws: RemoteToolRefusal.self) {
            _ = try await capture.run(stop, on: runner)
        }
        #expect(await runner.captureID == nil)
        #expect(await !runner.pending)
        #expect(await runner.stops == [nil, nil])
        #expect(capture.devices(startedBy: "ana").isEmpty)
        #expect(clock.sleeperCount == 0)

        clock.advance(by: 60)
        #expect(await runner.stops == [nil, nil])
        #expect(await runner.captureID == nil)
        #expect(clock.sleeperCount == 0)
    }

    @Test func successfulWithdrawalCancelsAnExistingDirectRouteRetry() async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        capture.allowed = true
        _ = try await capture.run(startRequest(), on: runner)
        await runner.failNextRouteReset()
        var stop = startRequest()
        stop.tool = "network_stop"
        await #expect(throws: RemoteToolRefusal.self) {
            _ = try await capture.run(stop, on: runner)
        }
        try #require(await runner.pending)
        try await eventually("the direct route retry to register") { clock.sleeperCount == 1 }

        let finished = Mutex(false)
        capture.allowed = false
        capture.stopAll(runner: runner, clientName: { _ in "Ana" }) { _ in
            finished.withLock { $0 = true }
        }
        try await eventually("withdrawal to finish") { finished.withLock { $0 } }
        #expect(capture.devices(startedBy: "ana").isEmpty)
        #expect(await runner.captureID == nil)
        #expect(await !runner.pending)
        #expect(await runner.stops == [nil, .routeReset])
        #expect(clock.sleeperCount == 0)

        clock.advance(by: 60)
        #expect(await runner.stops == [nil, .routeReset])
    }

    /// A clean status observed for a lost explicit stop reply must not retire a
    /// newer capture published while that status read was in flight.
    @Test func aLostExplicitStopReplyPreservesANewerCaptureDuringStatusCheck() async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        capture.allowed = true
        _ = try await capture.run(startRequest(clientID: "ana", name: "Ana"), on: runner)
        await runner.beforeNextStopReply {
            throw RemoteToolRefusal("Reply lost.")
        }
        await runner.beforeNextStatusReply {
            _ = try await capture.run(self.startRequest(clientID: "ben", name: "Ben"), on: runner)
        }
        var stop = startRequest(clientID: "ana", name: "Ana")
        stop.tool = "network_stop"
        await #expect(throws: RemoteToolRefusal.self) {
            _ = try await capture.run(stop, on: runner)
        }
        #expect(await runner.captureID == 2)
        #expect(capture.devices(startedBy: "ben") == [device])
        try await eventually("Ana's reset to arm its one-second retry") { clock.sleeperCount == 1 }

        clock.advance(by: 1)
        try await eventually("the route check to drop Ana's reset without touching Ben's capture") {
            capture.devices(startedBy: "ana").isEmpty && clock.sleeperCount == 0
        }
        #expect(await runner.captureID == 2)
        #expect(await runner.stops == [nil])
        #expect(capture.devices(startedBy: "ben") == [device])

        capture.allowed = false
        capture.stopAll(runner: runner, clientName: { $0 }) { _ in }
        try await eventually("withdrawal to stop Ben's replacement capture") {
            capture.devices(startedBy: "ben").isEmpty
        }
        #expect(await runner.stops == [nil, .capture(2)])
        #expect(await runner.captureID == nil)
        #expect(clock.sleeperCount == 0)
    }

    @Test(arguments: [false, true])
    func aFailedStartAfterAMacStopRetiresAConfirmedCleanReceipt(managed: Bool) async throws {
        let runner = Runner()
        let held = managed ? session : nil
        capture.allowed = true
        _ = try await capture.run(startRequest(), deviceSession: held, on: runner)
        var stop = startRequest()
        stop.tool = "network_stop"
        _ = try await runner.call(stop)
        await runner.beforeNextStart { throw RemoteToolRefusal("Setup failed.") }
        await #expect(throws: RemoteToolRefusal.self) {
            _ = try await capture.run(startRequest(clientID: "ben"), deviceSession: held, on: runner)
        }
        #expect(capture.devices(startedBy: "ana").isEmpty)
        #expect(capture.devices(startedBy: "ben").isEmpty)
        #expect(!capture.needsCleanup(device, for: session))
        #expect(await runner.stops == [nil])
    }

    @Test(arguments: [false, true])
    func aNewFailedManagedSetupAfterACleanMacStopBelongsToTheNewPairing(macReplacement: Bool) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        capture.allowed = true
        capture.grace = .zero
        _ = try await capture.run(startRequest(), deviceSession: session, on: runner)
        try #require(await runner.captureID == 1)

        // The Mac leaves a clean proxy without retiring Ana's browser receipt.
        var macStop = startRequest(clientID: "mac", name: "Mac")
        macStop.tool = "network_stop"
        _ = try await runner.call(macStop)
        try #require(await runner.captureID == nil)
        try #require(await !runner.pending)
        try #require(capture.devices(startedBy: "ana") == [device])

        await runner.failNextRoute()
        let failed = try await capture.run(startRequest(clientID: "ben", name: "Ben"), deviceSession: session, on: runner)
        try #require(failed.isError)
        try #require(failed.captureID == nil)
        try #require(await runner.captureID == nil)
        try #require(await runner.pending)
        #expect(capture.devices(startedBy: "ana").isEmpty)
        #expect(capture.devices(startedBy: "ben") == [device])
        #expect(capture.needsCleanup(device, for: session))

        if macReplacement { await runner.replaceWithMacCapture() }
        let finished = Mutex(false)
        capture.clientLeft("ben", name: "Ben", runner: runner) { _ in finished.withLock { $0 = true } }
        try await eventually("Ben's disconnect to settle the new route while Ana stays connected") {
            finished.withLock { $0 } && !capture.needsCleanup(device, for: session)
        }
        #expect(capture.devices(startedBy: "ana").isEmpty)
        #expect(capture.devices(startedBy: "ben").isEmpty)
        #expect(await runner.captureID == (macReplacement ? 99 : nil))
        #expect(await !runner.pending)
        let expectedStops = [StopCall(clientID: "mac", cleanup: nil)]
            + (macReplacement ? [] : [StopCall(clientID: "ben", cleanup: .routeReset)])
        #expect(await runner.stopCalls == expectedStops)
        #expect(clock.sleeperCount == 0)
    }

    /// A second setup can reset the previous route, then fail to restore its own.
    /// The two failures look alike in a status reply. Either pairing may leave first.
    @Test(arguments: [false, true])
    func aSecondFailedSetupCanRecoverOnItsOwnDeparture(macReplacement: Bool) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner(failRoute: true)
        capture.allowed = true
        let first = try await capture.run(
            startRequest(clientID: "alpha", name: "Alpha"), deviceSession: session, on: runner)
        try #require(first.isError)
        try #require(await runner.pending)
        await runner.beforeNextStart { await runner.restorePreviousRoute() }
        await runner.failNextRoute()
        let next = try await capture.run(
            startRequest(clientID: "beta", name: "Beta"), deviceSession: session, on: runner)
        try #require(next.isError)
        try #require(await runner.pending)
        try await checkBetaDeparture(capture, runner, clock, macReplacement: macReplacement, priorStops: [])
    }

    @Test(arguments: ["network_status", "network_requests"], [false, true])
    func offPendingPollBeforeFailedSetupReplyPreservesDepartureCleanup(
        pollTool: String, macReplacement: Bool
    ) async throws {
        try await checkPollDuringFailedSetup(pollTool, duringStatus: false, macReplacement: macReplacement)
    }

    @Test(arguments: ["network_status", "network_requests"], [false, true])
    func offPendingPollDuringFailedSetupStatusPreservesDepartureCleanup(
        pollTool: String, macReplacement: Bool
    ) async throws {
        try await checkPollDuringFailedSetup(pollTool, duringStatus: true, macReplacement: macReplacement)
    }

    private func checkPollDuringFailedSetup(
        _ pollTool: String, duringStatus: Bool, macReplacement: Bool
    ) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        capture.allowed = true
        _ = try await capture.run(startRequest(clientID: "alpha", name: "Alpha"), deviceSession: session, on: runner)

        // A Mac stop leaves Alpha's browser receipt in place while Beta's preflight sees a clean route.
        var macStop = startRequest(clientID: "mac", name: "Mac")
        macStop.tool = "network_stop"
        _ = try await runner.call(macStop)
        try #require(capture.devices(startedBy: "alpha") == [device])
        try #require(await runner.captureID == nil)
        try #require(await !runner.pending)
        await runner.failNextRoute()

        let polled = Mutex(false)
        let poll: @Sendable () async throws -> Void = {
            try await self.pollPendingRoute(pollTool, capture: capture, runner: runner)
            polled.withLock { $0 = true }
        }
        // Install the poll after preflight. Each reply waits for the poll after the failed
        // setup has left the proxy idle with a pending route.
        await runner.beforeNextStart {
            if duringStatus { await runner.beforeNextStatusReply(poll) }
            else { await runner.beforeNextStartReply(poll) }
        }
        let failed = try await capture.run(
            startRequest(clientID: "beta", name: "Beta"), deviceSession: session, on: runner)
        try #require(failed.isError)
        try #require(failed.captureID == nil)
        try #require(polled.withLock { $0 })
        try #require(await runner.pending)
        try #require(capture.needsCleanup(device, for: session))

        try await checkBetaDeparture(
            capture, runner, clock, macReplacement: macReplacement, priorStops: [StopCall(clientID: "mac", cleanup: nil)])
    }

    @Test func aManagedAutomaticStopWithALostReplyAcceptsConfirmedCleanStatus() async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        capture.allowed = true
        capture.grace = .zero
        _ = try await capture.run(startRequest(), deviceSession: session, on: runner)
        await runner.beforeNextStopReply { throw RemoteToolRefusal("Reply lost.") }
        let done = Mutex(false)
        capture.clientLeft("ana", name: "Ana", runner: runner) { _ in done.withLock { $0 = true } }
        try await eventually("the automatic stop to recheck the route") { done.withLock { $0 } }
        #expect(!capture.needsCleanup(device, for: session))
        #expect(capture.devices(startedBy: "ana").isEmpty)
        #expect(await runner.stops == [.capture(1)])
        #expect(await runner.captureID == nil)
        #expect(await !runner.pending)
        #expect(clock.sleeperCount == 0)
    }

    private func pollRequest(clientID: String, name: String, tool: String) -> RemoteToolCall {
        RemoteToolCall(
            clientID: clientID, clientName: name, deviceID: device, tool: tool,
            argumentsJSON: #"{"format":"json"}"#)
    }

    private func makeUncoveredRouteResetOwner(
        on capture: BrowserNetworkCapture, runner: Runner
    ) async throws {
        capture.allowed = true
        capture.grace = .zero
        _ = try await capture.run(
            startRequest(clientID: "beta", name: "Beta"), deviceSession: session, on: runner)
        await runner.failNextRouteReset()
        await runner.failNextStatus()
        var stop = startRequest(clientID: "alpha", name: "Alpha")
        stop.tool = "network_stop"
        await #expect(throws: RemoteToolRefusal.self) {
            _ = try await capture.run(stop, deviceSession: session, on: runner)
        }
        try #require(await runner.failedStatuses == 1)
        try #require(await runner.captureID == nil)
        try #require(await runner.pending)
        try #require(await runner.stopCalls == [StopCall(clientID: "alpha", cleanup: nil)])
        try #require(capture.devices(startedBy: "alpha") == [device])
        try #require(capture.devices(startedBy: "beta") == [device])
        try #require(capture.needsCleanup(device, for: session))
    }

    /// An off+pending status or requests poll while a covered capture's ambiguous
    /// automatic stop is waiting to retry must preserve that pairing's recovery
    /// even when another connected pairing holds an uncovered `.routeReset`.
    @Test(arguments: ["network_status", "network_requests"], [false, true])
    func offPendingPollKeepsCoveredCaptureRecoveryOverUncoveredRouteReset(
        pollTool: String, macReplacement: Bool
    ) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        try await makeUncoveredRouteResetOwner(on: capture, runner: runner)

        try await checkPollingRetry(
            capture, runner, clock, pollTool: pollTool, macReplacement: macReplacement,
            priorStops: [StopCall(clientID: "alpha", cleanup: nil)])
    }

    private func checkPollingRetry(
        _ capture: BrowserNetworkCapture, _ runner: Runner, _ clock: ManualSessionClock,
        pollTool: String, macReplacement: Bool, priorStops: [StopCall]
    ) async throws {
        let betaLogs = Mutex<[String]>([])
        await runner.failNextStatuses(3)
        capture.clientLeft("beta", name: "Beta", runner: runner) { message in
            betaLogs.withLock { $0.append(message) }
        }
        try await eventually("Beta's ambiguous automatic stop to arm its retry") {
            betaLogs.withLock { $0.count == 1 } && clock.sleeperCount == 1
        }
        try #require(await runner.failedStatuses == 4)
        try #require(await runner.captureID == nil)
        try #require(await runner.pending)
        try #require(await runner.stopCalls == priorStops)
        try #require(capture.devices(startedBy: "alpha") == [device])
        try #require(capture.devices(startedBy: "beta") == [device])
        try #require(capture.needsCleanup(device, for: session))
        try #require(betaLogs.withLock { $0 } == ["Could not stop the browser's network capture."])

        let poll = try await capture.run(
            pollRequest(clientID: "alpha", name: "Alpha", tool: pollTool),
            deviceSession: session, on: runner)
        #expect(!poll.isError)
        #expect(clock.sleeperCount == 1)
        #expect(capture.devices(startedBy: "beta") == [device])
        #expect(capture.needsCleanup(device, for: session))

        if macReplacement { await runner.replaceWithMacCapture() }
        clock.advance(by: 1)
        try await eventually("Beta's retry to settle while Alpha stays connected") {
            !capture.needsCleanup(device, for: session)
                && capture.devices(startedBy: "alpha").isEmpty
                && capture.devices(startedBy: "beta").isEmpty
                && betaLogs.withLock { $0.count == 2 }
                && clock.sleeperCount == 0
        }
        #expect(await runner.captureID == (macReplacement ? 99 : nil))
        #expect(await !runner.pending)
        let expectedStops = priorStops
            + (macReplacement ? [] : [StopCall(clientID: "beta", cleanup: .routeReset)])
        #expect(await runner.stopCalls == expectedStops)
        #expect(
            betaLogs.withLock { $0 } == [
                "Could not stop the browser's network capture.",
                macReplacement
                    ? "The browser's capture already stopped."
                    : "Stopped the browser's network capture.",
            ])

        let afterPoll = try await capture.run(
            pollRequest(clientID: "alpha", name: "Alpha", tool: pollTool),
            deviceSession: session, on: runner)
        #expect(!afterPoll.isError)
        clock.advance(by: 60)
        #expect(await runner.stopCalls == expectedStops)
        #expect(await runner.captureID == (macReplacement ? 99 : nil))
        #expect(clock.sleeperCount == 0)
    }

    /// An off+pending status or requests poll while a covered capture's ambiguous
    /// automatic stop is waiting to retry must preserve that pairing's recovery
    /// over an uncovered capture receipt with strictly lower `(epoch, clientID)`.
    @Test(arguments: ["network_status", "network_requests"], [false, true])
    func offPendingPollKeepsCoveredCaptureRecoveryOverUncoveredReceipt(
        pollTool: String, macReplacement: Bool
    ) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        let priorStops = try await makeCompetingReceiptsWithPendingRoute(on: capture, runner: runner)
        try await checkPollingRetry(
            capture, runner, clock, pollTool: pollTool, macReplacement: macReplacement,
            priorStops: priorStops)
    }

    @Test(arguments: ["network_status", "network_requests"], [false, true])
    func offPendingPollDuringDisconnectGraceKeepsTheDepartingPairing(
        pollTool: String, macReplacement: Bool
    ) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        let priorStops = try await makeCompetingReceiptsWithPendingRoute(on: capture, runner: runner)

        let finished = Mutex(false)
        let log: @Sendable (String) -> Void = { _ in finished.withLock { $0 = true } }
        capture.grace = .seconds(60)
        capture.clientLeft("beta", name: "Beta", runner: runner, log: log)
        defer { capture.clientReturned("beta") }

        let poll = try await capture.run(
            pollRequest(clientID: "alpha", name: "Alpha", tool: pollTool),
            deviceSession: session, on: runner)
        try #require(!poll.isError)
        try #require(await runner.stopCalls == priorStops)
        try #require(!finished.withLock { $0 })
        try #require(await runner.captureID == nil)
        try #require(await runner.pending)
        #expect(capture.devices(startedBy: "beta") == [device])
        #expect(capture.needsCleanup(device, for: session))

        if macReplacement { await runner.replaceWithMacCapture() }
        // Rearm the same departure with zero grace after the poll, before any automatic attempt.
        capture.grace = .zero
        capture.clientLeft("beta", name: "Beta", runner: runner, log: log)
        try await eventually("Beta's first automatic attempt to settle while Alpha stays connected") {
            finished.withLock { $0 } && !capture.needsCleanup(device, for: session)
        }
        #expect(capture.devices(startedBy: "alpha").isEmpty)
        #expect(capture.devices(startedBy: "beta").isEmpty)
        #expect(await runner.captureID == (macReplacement ? 99 : nil))
        #expect(await !runner.pending)
        let expectedStops = priorStops + (macReplacement ? [] : [StopCall(clientID: "beta", cleanup: .routeReset)])
        #expect(await runner.stopCalls == expectedStops)
        #expect(clock.sleeperCount == 0)
    }

    @Test(arguments: ["network_status", "network_requests"], [false, true])
    func offPendingPollBeforeDeparturePreservesCleanupForBeta(
        pollTool: String, macReplacement: Bool
    ) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        let priorStops = try await makeCompetingReceiptsWithPendingRoute(on: capture, runner: runner)

        try await pollPendingRoute(pollTool, capture: capture, runner: runner)
        try await checkBetaDeparture(capture, runner, clock, macReplacement: macReplacement, priorStops: priorStops)
    }

    private func pollPendingRoute(
        _ tool: String, capture: BrowserNetworkCapture, runner: Runner
    ) async throws {
        try #require(await runner.captureID == nil)
        try #require(await runner.pending)
        let poll = try await capture.run(
            pollRequest(clientID: "alpha", name: "Alpha", tool: tool), deviceSession: session, on: runner)
        try #require(!poll.isError)
    }

    private func checkBetaDeparture(
        _ capture: BrowserNetworkCapture, _ runner: Runner, _ clock: ManualSessionClock,
        macReplacement: Bool, priorStops: [StopCall]
    ) async throws {
        try #require(await runner.stopCalls == priorStops)
        try #require(clock.sleeperCount == 0)
        if macReplacement { await runner.replaceWithMacCapture() }

        let finished = Mutex(false)
        capture.grace = .zero
        capture.clientLeft("beta", name: "Beta", runner: runner) { _ in finished.withLock { $0 = true } }
        try await eventually("Beta's departure to settle the route while Alpha stays connected") {
            finished.withLock { $0 } && !capture.needsCleanup(device, for: session)
        }
        #expect(capture.devices(startedBy: "alpha").isEmpty)
        #expect(capture.devices(startedBy: "beta").isEmpty)
        #expect(await runner.captureID == (macReplacement ? 99 : nil))
        #expect(await !runner.pending)
        let expectedStops = priorStops + (macReplacement ? [] : [StopCall(clientID: "beta", cleanup: .routeReset)])
        #expect(await runner.stopCalls == expectedStops)
        #expect(clock.sleeperCount == 0)
    }

    private func makeCompetingReceiptsWithPendingRoute(
        on capture: BrowserNetworkCapture, runner: Runner
    ) async throws -> [StopCall] {
        let carolRunner = Runner()
        capture.allowed = true
        capture.grace = .zero

        let alphaStarted = Mutex(false)
        let releaseAlpha = AsyncStream<Void>.makeStream()
        defer { releaseAlpha.continuation.finish() }
        await runner.beforeNextStartReply {
            alphaStarted.withLock { $0 = true }
            for await _ in releaseAlpha.stream {}
        }
        let alphaTask = Task {
            try await capture.run(
                startRequest(clientID: "alpha", name: "Alpha"), deviceSession: session, on: runner)
        }
        defer { alphaTask.cancel() }
        try await eventually("Alpha's start to reach the proxy") { alphaStarted.withLock { $0 } }
        try #require(await runner.captureID == 1)

        // The Mac stops capture 1 before Beta starts; Alpha's reply stays in flight.
        var macStop = startRequest(clientID: "alpha", name: "Alpha")
        macStop.tool = "network_stop"
        _ = try await runner.call(macStop)
        try #require(await runner.captureID == nil)

        // Advance the global epoch on another device so Beta's epoch strictly follows Alpha's.
        let carolLeft = Mutex(false)
        var carolCall = RemoteToolCall(
            clientID: "carol", clientName: "Carol", deviceID: "OTHER-IPHONE",
            tool: "network_start", argumentsJSON: "{}")
        carolCall.startReceipt = RemoteStartReceipt()
        _ = try await capture.run(carolCall, deviceSession: UUID(), on: carolRunner)
        capture.clientLeft("carol", name: "Carol", runner: carolRunner) { _ in
            carolLeft.withLock { $0 = true }
        }
        try await eventually("Carol's disconnect to advance the epoch") {
            carolLeft.withLock { $0 } && capture.devices(startedBy: "carol").isEmpty
        }

        let betaStarted = Mutex(false)
        let releaseBeta = AsyncStream<Void>.makeStream()
        defer { releaseBeta.continuation.finish() }
        await runner.beforeNextStartReply {
            betaStarted.withLock { $0 = true }
            for await _ in releaseBeta.stream {}
        }
        let betaTask = Task {
            try await capture.run(
                startRequest(clientID: "beta", name: "Beta"), deviceSession: session, on: runner)
        }
        defer { betaTask.cancel() }
        try await eventually("Beta's start to reach the proxy") { betaStarted.withLock { $0 } }
        try #require(await runner.captureID == 2)

        releaseAlpha.continuation.finish()
        _ = try await alphaTask.value
        try #require(capture.devices(startedBy: "alpha") == [device])
        try #require(capture.devices(startedBy: "beta").isEmpty)

        await runner.failNextStatus()
        releaseBeta.continuation.finish()
        _ = try await betaTask.value
        try #require(await runner.failedStatuses == 1)
        try #require(capture.devices(startedBy: "alpha") == [device])
        try #require(capture.devices(startedBy: "beta") == [device])
        try #require(capture.needsCleanup(device, for: session))

        // The Mac stops capture 2 with a failed route reset, leaving the proxy off+pending.
        await runner.failNextRouteReset()
        var stopAtMac = startRequest(clientID: "beta", name: "Beta")
        stopAtMac.tool = "network_stop"
        await #expect(throws: RemoteToolRefusal.self) {
            _ = try await runner.call(stopAtMac)
        }
        try #require(await runner.captureID == nil)
        try #require(await runner.pending)

        let priorStops = [StopCall(clientID: "alpha", cleanup: nil), StopCall(clientID: "beta", cleanup: nil)]
        try #require(await runner.stopCalls == priorStops)
        return priorStops
    }

    /// An off+pending poll arriving while a covered capture's automatic stop is
    /// still in flight must also preserve recovery when that attempt finishes.
    @Test(arguments: ["network_status", "network_requests"])
    func offPendingPollDuringInFlightStopKeepsCoveredCaptureRecovery(
        pollTool: String
    ) async throws {
        let clock = ManualSessionClock()
        let capture = BrowserNetworkCapture(clock: clock)
        let runner = Runner()
        try await makeUncoveredRouteResetOwner(on: capture, runner: runner)

        let readingStatus = AsyncStream<Void>.makeStream()
        let releaseStatus = AsyncStream<Void>.makeStream()
        defer { releaseStatus.continuation.finish() }
        await runner.beforeNextStatusReply {
            readingStatus.continuation.finish()
            for await _ in releaseStatus.stream {}
        }
        let betaLogs = Mutex<[String]>([])
        capture.clientLeft("beta", name: "Beta", runner: runner) { message in
            betaLogs.withLock { $0.append(message) }
        }
        for await _ in readingStatus.stream {}

        let poll = try await capture.run(
            pollRequest(clientID: "alpha", name: "Alpha", tool: pollTool),
            deviceSession: session, on: runner)
        #expect(!poll.isError)

        releaseStatus.continuation.finish()
        try await eventually("Beta's in-flight stop to arm its retry after the poll") {
            betaLogs.withLock { $0.count == 1 } && clock.sleeperCount == 1
        }
        #expect(capture.devices(startedBy: "beta") == [device])
        #expect(capture.needsCleanup(device, for: session))
        #expect(await runner.pending)
        #expect(await runner.stopCalls == [StopCall(clientID: "alpha", cleanup: nil)])
        #expect(betaLogs.withLock { $0 } == ["Network capture changed during cleanup."])

        clock.advance(by: 1)
        try await eventually("Beta's retry to finish resetting the route while Alpha stays connected") {
            !capture.needsCleanup(device, for: session)
                && capture.devices(startedBy: "alpha").isEmpty
                && capture.devices(startedBy: "beta").isEmpty
                && betaLogs.withLock { $0.count == 2 }
                && clock.sleeperCount == 0
        }
        #expect(await runner.captureID == nil)
        #expect(await !runner.pending)
        #expect(
            await runner.stopCalls == [
                StopCall(clientID: "alpha", cleanup: nil),
                StopCall(clientID: "beta", cleanup: .routeReset),
            ])
        #expect(
            betaLogs.withLock { $0 } == [
                "Network capture changed during cleanup.",
                "Stopped the browser's network capture.",
            ])
        clock.advance(by: 60)
        #expect(clock.sleeperCount == 0)
    }
}

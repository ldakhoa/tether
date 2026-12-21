import Foundation
import Network
import Synchronization
import TetherCore
import TetherCoreTesting
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// A tool runner with two tools: `list_apps` answers at once with what `answer` returns,
/// `slow` waits until `release()`; and, when given, tools that act on the Mac (`hostToolNames`),
/// which answer like `list_apps`.
final class FakeToolRunner: RemoteToolRunner {
    private struct State {
        var calls: [RemoteToolCall] = []
        var released = false
    }

    private let state = Mutex(State())
    let answer: @Sendable (RemoteToolCall) -> RemoteToolOutput
    let hostToolNames: [String]
    let deviceToolNames: [String]

    init(
        hostTools: [String] = [],
        deviceTools: [String] = [],
        answer: @escaping @Sendable (RemoteToolCall) -> RemoteToolOutput = { _ in RemoteToolOutput(text: #"{"apps":[]}"#) }
    ) {
        self.hostToolNames = hostTools
        self.deviceToolNames = deviceTools
        self.answer = answer
    }

    var calls: [RemoteToolCall] { state.withLock { $0.calls } }
    func release() { state.withLock { $0.released = true } }

    func tools() async -> [RemoteTool] {
        [RemoteTool(name: "list_apps", title: "List apps"), RemoteTool(name: "slow", title: "Slow")]
            + (hostToolNames + deviceToolNames).map { RemoteTool(name: $0, title: $0) }
    }

    func hostTools() async -> Set<String> { Set(hostToolNames) }

    func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        state.withLock { $0.calls.append(call) }
        if call.tool == "slow" {
            while !state.withLock({ $0.released }) {
                try await Task.sleep(for: .milliseconds(10))
            }
        }
        return answer(call)
    }
}

private final class FakeFlowRunner: RemoteFlowRunner {
    let started = Mutex(false)
    let stopped = Mutex(false)

    func tools() async -> [RemoteTool] { [] }
    func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        Issue.record("Replay used the ordinary tool path")
        throw CancellationError()
    }

    func replay(_ call: RemoteToolCall, permitted: @escaping @Sendable () -> Bool) async throws -> String {
        guard permitted() else { throw CancellationError() }
        started.withLock { $0 = true }
        if call.argumentsJSON == "{}" { return "ready" }
        defer { stopped.withLock { $0 = true } }
        while permitted() { try await Task.sleep(for: .milliseconds(5)) }
        throw CancellationError()
    }
}

private struct LogRunner: RemoteAppLogRunner {
    var asks = false
    var listApps = false
    var askForApps = false
    func tools() async -> [RemoteTool] {
        var offered = [RemoteTool(name: "read_logs", title: "Logs")]
        if listApps { offered.append(RemoteTool(name: "list_apps", title: "Apps")) }
        return offered
    }
    func askingTools() async -> Set<String> { asks ? ["read_logs"] : askForApps ? ["list_apps"] : [] }
    func validateLogDevice(_ deviceID: String) async throws {
        guard deviceID == "FAKE-IPHONE" else { throw CancellationError() }
    }
    func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        Issue.record("A watch must not invoke a snapshot tool.")
        throw CancellationError()
    }
}

private func failure(_ body: () async throws -> Void) async -> RemoteError? {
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
struct RemoteToolTests {
    @Test(arguments: [LogRunner(), LogRunner(listApps: true), LogRunner(listApps: true, askForApps: true)])
    private func lifecycleRequiresAppListingWithoutApproval(_ runner: LogRunner) async throws {
        let loop = try await BrowserLoopback(toolRunner: runner, deviceSessions: DeviceSessions { _ in })
        defer { loop.cleanUp() }
        let browser = try await loop.pairedSession(member: FleetMember(id: "member", name: "Tester"))
        defer { browser.close() }
        let phone = "FAKE-IPHONE"
        browser.show([phone])
        let stream = try await browser.startStream(deviceID: phone, maxFPS: 5)
        defer { browser.stopStream(stream) }
        let fake = try #require(try await loop.registry.session(for: DeviceID(phone)) as? FakeSession)
        fake.setApps([AppInfo(bundleID: "org.notes", name: "Notes", processID: 820)])
        let args = #"{"watch":"\#(UUID().uuidString)","level":"info","seconds":60,"process":"Notes","bundleID":"org.notes"}"#
        async let pending = browser.callTool(BrowserLogWatch.tool, on: phone, argumentsJSON: args)
        try await eventually("live log subscription") { fake.hasOpenedLogStream }
        fake.appendLog(LogEntry(date: Date(), process: "Notes", message: "live event"))
        let batch = try await pending
        #expect(batch.text.contains("live event"))
        #expect(batch.text.contains("App running") == (runner.listApps && !runner.askForApps))
    }

    @Test func liveAppLogsNeverAcquireAHoldOrDeliverAfterRelease() async throws {
        let sessions = DeviceSessions { _ in }
        let loop = try await BrowserLoopback(toolRunner: LogRunner(), deviceSessions: sessions)
        defer { loop.cleanUp() }
        let browser = try await loop.pairedSession(member: FleetMember(id: "member", name: "Tester"))
        defer { browser.close() }
        let phone = "FAKE-IPHONE"
        let tool = BrowserLogWatch.tool
        let args = #"{"watch":"\#(UUID().uuidString)","level":"info","seconds":60,"process":"Notes"}"#
        #expect(try await browser.tools().map(\.name) == ["read_logs", tool])
        #expect(await failure { _ = try await browser.callTool(tool, on: phone, argumentsJSON: args) } != nil)
        #expect(await sessions.state(of: phone) == nil)
        browser.show([phone])
        let stream = try await browser.startStream(deviceID: phone, maxFPS: 5)
        defer { browser.stopStream(stream) }
        let fake = try #require(try await loop.registry.session(for: DeviceID(phone)) as? FakeSession)
        async let first = browser.callTool(tool, on: phone, argumentsJSON: args)
        try await eventually("live log subscription") { fake.hasOpenedLogStream }
        fake.appendLog(LogEntry(date: Date(), process: "Notes", processID: 800, message: "live event"))
        let batch = try await first
        #expect(batch.text.contains("live event"))
        let pending = Task { try await browser.callTool(tool, on: phone, argumentsJSON: args) }
        try await Task.sleep(for: .milliseconds(80))
        fake.appendLog(LogEntry(date: Date(), process: "Notes", message: "late event"))
        try await browser.endSession(on: phone)
        #expect(await failure { _ = try await pending.value } != nil)
        #expect(await sessions.state(of: phone) == nil)
    }

    @Test func liveAppLogsAreNotOfferedForDirectPairingOrApprovalTools() async throws {
        #expect(!(await LogRunner(asks: true).allowsAppLogs()))
        let loop = try await BrowserLoopback(toolRunner: LogRunner(), deviceSessions: DeviceSessions { _ in })
        defer { loop.cleanUp() }
        let browser = try await loop.pairedSession()
        defer { browser.close() }
        #expect(try await browser.tools().map(\.name) == ["read_logs"])
    }

    @Test func deviceManagementRequiresLiveFleetAdministratorRightsBeforeClaimingADevice() async throws {
        let runner = FakeToolRunner(hostTools: ["create_simulator"], deviceTools: ["delete_simulator", "duplicate_emulator"])
        let sessions = DeviceSessions { _ in }
        let loop = try await BrowserLoopback(toolRunner: runner, deviceSessions: sessions)
        defer { loop.cleanUp() }
        let browser = try await loop.pairedSession(member: FleetMember(id: "member", name: "Admin"))
        defer { browser.close() }
        let phone = "FAKE-IPHONE"
        let live = Shared(true)
        #expect(try await browser.tools().map(\.name) == ["list_apps", "slow"])
        await sessions.endSessions(ofMembersNotIn: ["member"], administrators: ["someone-else"])
        for tool in DeviceSessions.managementTools {
            let error = await failure { _ = try await browser.callTool(tool, on: tool == "create_simulator" ? "" : phone) }
            #expect(error?.code == .unsupported)
        }
        #expect(await sessions.state(of: phone) == nil)
        #expect(runner.calls.isEmpty)
        await sessions.endSessions(ofMembersNotIn: ["member"], administrators: ["member"], current: { live.withLock { $0 } })
        #expect(try await browser.tools().count == 6)
        await sessions.update(devices: [SessionDevice(id: phone, name: "Phone", isRunning: false, isReal: false)])
        _ = try await browser.callTool(DeviceSessions.deleteFree, on: phone)
        #expect(await sessions.state(of: phone) == nil)
        _ = try await browser.callTool("create_simulator", on: "")
        _ = try await browser.callTool("delete_simulator", on: phone)
        #expect(await failure { _ = try await browser.callTool(DeviceSessions.deleteFree, on: phone) } != nil)
        live.withLock { $0 = false }
        #expect(await failure { _ = try await browser.callTool("delete_simulator", on: phone) } != nil)
        await sessions.endSessions(ofMembersNotIn: ["member"])
        #expect(await failure { _ = try await browser.callTool("create_simulator", on: "") } != nil)
        #expect(runner.calls.map(\.tool) == ["delete_simulator", "create_simulator", "delete_simulator"])
    }

    @Test func replayRequiresAnExistingHoldAndStopsWhenItEnds() async throws {
        let runner = FakeFlowRunner()
        let sessions = DeviceSessions { _ in }
        let loop = try await BrowserLoopback(toolRunner: runner, deviceSessions: sessions)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }
        #expect(try await session.tools().map(\.name) == ["flow_step"])
        let device = "FAKE-IPHONE"
        let denied = await failure { _ = try await session.callTool("flow_step", on: device) }
        #expect(denied?.code == .failed)
        #expect(!runner.started.withLock { $0 })
        #expect(await sessions.state(of: device) == nil)
        session.show([device])
        let step = Task { try await session.callTool("flow_step", on: device, argumentsJSON: #"{"mode":"verify"}"#) }
        try await eventually("step starts") { runner.started.withLock { $0 } }
        try await session.endSession(on: device)
        let ended = await failure { _ = try await step.value }
        #expect(ended?.code == .failed)
        #expect(runner.stopped.withLock { $0 })
        let late = await failure { _ = try await session.callTool("flow_step", on: device) }
        #expect(late?.code == .failed)
        #expect(await sessions.state(of: device) == nil)
    }

    @Test func onlyTheOriginalRequestOnTheSameDeviceCanStopARunningStep() async throws {
        let runner = FakeFlowRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }
        let device = "FAKE-IPHONE"
        let step = Task { try await session.callTool("flow_step", on: device, argumentsJSON: #"{"mode":"verify"}"#) }
        try await eventually("step starts") { runner.started.withLock { $0 } }
        _ = try await session.callTool("flow_cancel", on: device, argumentsJSON: #"{"requestId":99}"#)
        _ = try await session.callTool("flow_cancel", on: "other", argumentsJSON: #"{"requestId":1}"#)
        let busy = await failure { _ = try await session.callTool("flow_step", on: device) }
        #expect(busy?.code == .busy)
        #expect(!runner.stopped.withLock { $0 })
        _ = try await session.callTool("flow_cancel", on: device, argumentsJSON: #"{"requestId":1}"#)
        try await eventually("step stops") { runner.stopped.withLock { $0 } }
        let cancelled = await failure { _ = try await step.value }
        #expect(cancelled?.code == .failed)
        #expect(try await session.callTool("flow_step", on: device).text == "ready")
    }

    @Test func enablingToolsAgainCannotRestoreAnEarlierPermission() async throws {
        let runner = FakeFlowRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }
        let step = Task { try await session.callTool("flow_step", on: "FAKE-IPHONE", argumentsJSON: #"{"mode":"match"}"#) }
        try await eventually("step starts") { runner.started.withLock { $0 } }
        loop.server.setAllowsBrowserTools(false)
        loop.server.setAllowsBrowserTools(true)
        try await eventually("step stops") { runner.stopped.withLock { $0 } }
        let denied = await failure { _ = try await step.value }
        #expect(denied?.code == .failed)
        loop.server.setAllowsBrowserTools(false)
        #expect(try await session.tools().isEmpty)
        let disabled = await failure { _ = try await session.callTool("flow_step", on: "FAKE-IPHONE") }
        #expect(disabled?.code == .unsupported)
    }

    @Test func disconnectionCancelsActiveReplay() async throws {
        let runner = FakeFlowRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        let step = Task { try await session.callTool("flow_step", on: "FAKE-IPHONE", argumentsJSON: #"{"mode":"match"}"#) }
        try await eventually("step starts") { runner.started.withLock { $0 } }
        session.close()
        try await eventually("step stops") { runner.stopped.withLock { $0 } }
        _ = await step.result
    }

    @Test func aBrowserCallsAListedToolAndGetsItsResult() async throws {
        let runner = FakeToolRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }
        #expect(session.protocolVersion >= 2)
        #expect(try await session.tools().map(\.name) == ["list_apps", "slow"])

        let result = try await session.callTool("list_apps", on: "FAKE-IPHONE", argumentsJSON: #"{"format":"json"}"#)
        #expect(result.text == #"{"apps":[]}"#)
        #expect(!result.isError && !result.truncated)
        let call = try #require(runner.calls.first)
        #expect(call.deviceID == "FAKE-IPHONE")
        #expect(call.argumentsJSON == #"{"format":"json"}"#)
        #expect(call.clientName == "Test Browser")
        #expect(call.clientID == loop.credentials.clientID)
    }

    @Test func aToolTheRunnerDoesNotListIsRefusedWithoutRunning() async throws {
        let runner = FakeToolRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }
        let error = await failure { _ = try await session.callTool("reset_keychain", on: "FAKE-IPHONE") }
        #expect(error?.message.contains("not one of the tools") == true)
        #expect(runner.calls.isEmpty)
        // The session goes on.
        _ = try await session.callTool("list_apps", on: "FAKE-IPHONE")
    }

    @Test func aToolThatActsOnTheMacNamesNoDeviceAndADeviceToolStillNeedsOne() async throws {
        let runner = FakeToolRunner(hostTools: ["create_simulator"])
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }

        // A host tool runs with no device and is handed none.
        _ = try await session.callTool("create_simulator", on: "", argumentsJSON: #"{"name":"A","model":"iPhone 17"}"#)
        let call = try #require(runner.calls.first)
        #expect(call.tool == "create_simulator")
        #expect(call.deviceID.isEmpty)

        // Naming a device for it is refused before it runs.
        let named = await failure { _ = try await session.callTool("create_simulator", on: "FAKE-IPHONE") }
        #expect(named?.message.contains("must name no device") == true)
        // A device tool without a device is refused as before.
        let unnamed = await failure { _ = try await session.callTool("list_apps", on: "") }
        #expect(unnamed?.message.contains("not valid") == true)
        #expect(runner.calls.count == 1)
    }

    @Test func aRunnerThatNamesNoHostToolsRefusesEveryCallWithoutADevice() async throws {
        let runner = FakeToolRunner()
        #expect(await runner.hostTools().isEmpty)
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }
        for tool in ["list_apps", "slow"] {
            #expect(await failure { _ = try await session.callTool(tool, on: "") } != nil)
        }
        #expect(runner.calls.isEmpty)
    }

    @Test func oversizedArgumentsAreRefusedWithoutRunning() async throws {
        let runner = FakeToolRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }
        let big = #"{"text":""# + String(repeating: "x", count: RemoteToolLimits.maxArgumentsBytes) + #""}"#
        let error = await failure { _ = try await session.callTool("list_apps", on: "FAKE-IPHONE", argumentsJSON: big) }
        #expect(error?.message.contains("larger than") == true)
        let long = String(repeating: "t", count: RemoteToolLimits.maxToolName + 1)
        #expect(await failure { _ = try await session.callTool(long, on: "FAKE-IPHONE") } != nil)
        #expect(runner.calls.isEmpty)
    }

    @Test(arguments: [DeviceState.shutdown, .shuttingDown, .booted])
    func browserBootToolJournalsBeforeDispatch(state: DeviceState) async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let journal = try SessionShutdownStore(state: root)
        let device = DeviceDescriptor(id: "BOOT-TEST", name: "Phone", kind: .simulator, platform: .iOS,
                                      osVersion: "26.3", modelName: "Test", state: state, backendID: "fake")
        let sessions = DeviceSessions(shutdownStore: journal) { _ in }
        await sessions.update(devices: [SessionDevice(device)])
        let runner = FakeToolRunner(deviceTools: ["boot_device"]) { call in
            #expect(call.deviceID == device.id.rawValue)
            #expect(journal.pending(call.deviceID) == (state != .booted))
            return RemoteToolOutput(text: "{}")
        }
        let loop = try await BrowserLoopback(toolRunner: runner, devices: [device], deviceSessions: sessions)
        defer { loop.cleanUp() }
        let browser = try await loop.pairedSession()
        defer { browser.close() }
        _ = try await browser.callTool("boot_device", on: device.id.rawValue)
        #expect(runner.calls.count == 1)
        await sessions.endAll()
        await sessions.finishShutdowns()
        #expect(!journal.pending(device.id.rawValue))
    }

    @Test func aCallThatStartsADeviceMayTakeAsLongAsTheStart() {
        for tool in ["boot_device", "restart_device", "erase_device"] {
            #expect(RemoteToolLimits.limit(for: tool, asks: false) == RemoteToolLimits.bootTimeout)
            #expect(RemoteToolLimits.limit(for: tool, asks: true) == RemoteToolLimits.bootTimeout)
        }
        #expect(RemoteToolLimits.limit(for: "install_app", asks: true) == RemoteToolLimits.askingTimeout)
        #expect(RemoteToolLimits.limit(for: "list_apps", asks: false) == RemoteToolLimits.timeout)
    }

    @Test func aRunningToolDoesNotHoldUpVideoOrInput() async throws {
        let runner = FakeToolRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }
        let slow = Task { try await session.callTool("slow", on: "FAKE-IPHONE") }
        try await eventually("the slow call to start") { runner.calls.count == 1 }

        // While it runs: a stream starts, frames arrive, a screenshot comes back.
        let stream = try await session.startStream(deviceID: "FAKE-IPHONE", maxFPS: 30)
        var events = stream.events.makeAsyncIterator()
        var frames = 0
        while frames < 2, let event = await events.next() {
            if case .frame(let frame) = event {
                stream.didDisplay(frame)
                frames += 1
                // Taps redraw the fake screen, so another frame follows.
                session.sendTouches([MirrorGeometry.touch(finger: 0, phase: .began, at: CGPoint(x: 0.5, y: 0.5))], to: "FAKE-IPHONE")
                session.sendTouches([MirrorGeometry.touch(finger: 0, phase: .ended, at: CGPoint(x: 0.5, y: 0.5))], to: "FAKE-IPHONE")
            }
        }
        #expect(frames == 2)
        let shot = try await session.screenshot(of: "FAKE-IPHONE")
        #expect(shot.png.starts(with: [0x89, 0x50, 0x4E, 0x47]))
        #expect(runner.calls.count == 1)

        runner.release()
        let result = try await slow.value
        #expect(!result.isError)
    }

    @Test func callsPastTheLimitAreBusy() async throws {
        let runner = FakeToolRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }
        let slow = (0..<RemoteToolLimits.maxConcurrentCalls).map { _ in
            Task { try await session.callTool("slow", on: "FAKE-IPHONE") }
        }
        try await eventually("every slow call to start") { runner.calls.count == RemoteToolLimits.maxConcurrentCalls }
        let error = await failure { _ = try await session.callTool("list_apps", on: "FAKE-IPHONE") }
        #expect(error?.code == .busy)
        runner.release()
        for call in slow { _ = try await call.value }
        _ = try await session.callTool("list_apps", on: "FAKE-IPHONE")
    }

    @Test func largeOutputIsCutAndSaysSo() async throws {
        let runner = FakeToolRunner { _ in
            RemoteToolOutput(text: String(repeating: "é", count: RemoteToolLimits.maxTextBytes))
        }
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }
        let result = try await session.callTool("list_apps", on: "FAKE-IPHONE")
        #expect(result.truncated)
        #expect(result.text.hasSuffix("The output was cut at 1024 KB."))
        #expect(result.text.utf8.count < RemoteToolLimits.maxTextBytes + 100)
    }

    @Test func turnedOffTheListIsEmptyAndCallsAreRefused() async throws {
        let runner = FakeToolRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }
        loop.server.setAllowsBrowserTools(false)
        #expect(!loop.server.offersBrowserTools)
        #expect(try await session.tools().isEmpty)
        let error = await failure { _ = try await session.callTool("list_apps", on: "FAKE-IPHONE") }
        #expect(error?.code == .unsupported)
        #expect(runner.calls.isEmpty)
    }

    @Test func anIPhoneIsOfferedNoTools() async throws {
        let loop = try await Loopback(toolRunner: FakeToolRunner())
        let session = try await loop.pair()
        defer { session.close() }
        #expect(try await session.tools().isEmpty)
        let error = await failure { _ = try await session.callTool("list_apps", on: "FAKE-IPHONE") }
        #expect(error?.code == .unsupported)
    }

    @Test func outputWithinTheLimitsIsLeftAlone() {
        let image = RemoteToolImage(mimeType: "image/png", data: Data(count: 10))
        let reply = RemoteToolLimits.reply(RemoteToolOutput(text: "ok", images: [image], isError: true))
        #expect(reply == RemoteToolResult(text: "ok", images: [image], isError: true, truncated: false))
        let big = RemoteToolImage(mimeType: "image/png", data: Data(count: RemoteToolLimits.maxImageBytes + 1))
        let cut = RemoteToolLimits.reply(RemoteToolOutput(text: "ok", images: [big, image]))
        #expect(cut.images == [image])
        #expect(cut.truncated)
    }
}

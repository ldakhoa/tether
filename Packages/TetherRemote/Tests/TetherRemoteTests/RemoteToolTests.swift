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
    let managesDevices: Bool

    init(
        hostTools: [String] = [],
        deviceTools: [String] = [],
        managesDevices: Bool = true,
        answer: @escaping @Sendable (RemoteToolCall) -> RemoteToolOutput = { _ in RemoteToolOutput(text: #"{"apps":[]}"#) }
    ) {
        self.hostToolNames = hostTools
        self.deviceToolNames = deviceTools
        self.managesDevices = managesDevices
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
    @Test func reviewRegistrationFollowsTheGuestThroughOrderingAndRename() async throws {
        var phone = FakeBackend.sampleDevices()[0]
        phone.kind = .emulator
        phone.platform = .android
        phone.emulatorGeneration = "first"
        let other = FakeBackend.sampleDevices()[1]
        let backend = FakeBackend(devices: [phone, other])
        let runner = FakeToolRunner(deviceTools: ["save_review"])
        let loop = try await BrowserLoopback(toolRunner: runner, backend: backend)
        defer { loop.cleanUp() }
        let browser = try await loop.pairedSession()
        defer { browser.close() }
        let id = phone.id
        let entries = await loop.registry.reviewDevices()
        let initial = try #require(entries.first { $0.device.id == id })
        let neighbour = try #require(entries.first { $0.device.id == other.id })
        let internalEntries = await loop.registry.registeredDevices()
        #expect(!internalEntries.contains { $0.token.uuidString == initial.registration })
        #expect(initial.registration != phone.emulatorGeneration)
        backend.failListings(true)
        await loop.registry.refresh()
        backend.failListings(false)
        #expect(initial.current())
        phone.name = "Renamed"
        backend.setDevices([phone, other])
        await loop.registry.refresh()
        let oldArgs = #"{"device_registration":"\#(initial.registration)"}"#
        _ = try await browser.callTool("save_review", on: id.rawValue, argumentsJSON: oldArgs)
        let wrong = await failure { _ = try await browser.callTool("save_review", on: other.id.rawValue, argumentsJSON: oldArgs) }
        #expect(wrong?.code == .failed)

        // Retire the first guest while the host is ordering the initial reply.
        var next = phone
        next.name = "New guest"
        next.emulatorGeneration = "second"
        let replacement = next
        let first = Mutex(true)
        loop.server.setDeviceOrder { devices in
            if first.withLock({ seen in defer { seen = false }; return seen }) {
                backend.setDevices([replacement, other])
                await loop.registry.refresh()
            }
            return devices.reversed()
        }
        var updates = browser.deviceUpdates().makeAsyncIterator()
        let firstList = await updates.next()
        #expect(firstList?.first(where: { $0.id == id.rawValue })?.name == replacement.name)
        #expect(!initial.current())
        #expect(neighbour.current())
        let stale = await failure { _ = try await browser.callTool("save_review", on: id.rawValue, argumentsJSON: oldArgs) }
        #expect(stale?.code == .failed)
        let fresh = await loop.registry.reviewDevices()
        let now = try #require(fresh.first { $0.device.id == id })
        #expect(now.registration != initial.registration)
        let args = #"{"device_registration":"\#(now.registration)"}"#
        _ = try await browser.callTool("save_review", on: id.rawValue, argumentsJSON: args)
        #expect(runner.calls.map(\.argumentsJSON) == [oldArgs, args])
    }

    @Test func theFirstInventoryCannotRetireAStreamOpenedWhileSorting() async throws {
        let phone = FakeBackend.sampleDevices()[0]
        let other = FakeBackend.sampleDevices()[1]
        let backend = FakeBackend(devices: [other])
        let loop = try await BrowserLoopback(backend: backend)
        defer { loop.cleanUp() }
        let browser = try await loop.pairedSession()
        defer { browser.close() }

        // Delay the list that does not yet include the phone. The page can still
        // ask for a picture directly, for example when opened on a device link.
        let ordering = Mutex(false)
        let (wait, resume) = AsyncStream<Void>.makeStream()
        defer { resume.finish() }
        loop.server.setDeviceOrder { list in
            if !list.contains(where: { $0.id == phone.id }) {
                ordering.withLock { $0 = true }
                for await _ in wait { break }
            }
            return list
        }
        var updates = browser.deviceUpdates().makeAsyncIterator()
        try await eventually("the old list to reach sorting") { ordering.withLock { $0 } }
        backend.setDevices([phone, other])
        await loop.registry.refresh()
        let picture = try await browser.startStream(deviceID: phone.id.rawValue, maxFPS: 5, maxLongSide: 320)
        defer { browser.stopStream(picture) }
        #expect(!picture.isEnded)
        resume.finish()

        var lists = 0
        while let list = await updates.next() {
            lists += 1
            if list.contains(where: { $0.id == phone.id.rawValue }) { break }
        }
        #expect(lists == 1)
        #expect(!picture.isEnded)
        let session = try #require(backend.fakeSession(for: phone.id))
        #expect(!session.isInvalidated)
        browser.press(.home, on: phone.id.rawValue)
        try await eventually("Home on the same phone") { session.events.contains(.button(.home)) }
    }

    @Test func retiringADeviceEndsItsPictureEvenWhileTheListIsDelayed() async throws {
        let phone = FakeBackend.sampleDevices()[0]
        let other = FakeBackend.sampleDevices()[1]
        let backend = FakeBackend(devices: [phone, other])
        let loop = try await BrowserLoopback(backend: backend)
        defer { loop.cleanUp() }
        let browser = try await loop.pairedSession()
        defer { browser.close() }

        // The old stream must retire on close. Sorting the next list may
        // take long enough that the page never receives an empty row.
        let sorting = Mutex(false)
        let (wait, resume) = AsyncStream<Void>.makeStream()
        defer { resume.finish() }
        loop.server.setDeviceOrder { list in
            if !list.contains(where: { $0.id == phone.id }) {
                sorting.withLock { $0 = true }
                for await _ in wait { break }
            }
            return list
        }
        var lists = browser.deviceUpdates().makeAsyncIterator()
        try #require(await lists.next()?.contains { $0.id == phone.id.rawValue } == true)
        let picture = try await browser.startStream(deviceID: phone.id.rawValue, maxFPS: 5, maxLongSide: 320)
        defer { browser.stopStream(picture) }
        let old = try #require(backend.fakeSession(for: phone.id))
        backend.setDevices([other])
        await loop.registry.refresh()
        try await eventually("the closed device and delayed inventory") {
            old.isInvalidated && sorting.withLock { $0 }
        }
        try await eventually("the old stream to end without waiting for the next list") { picture.isEnded }

        backend.setDevices([phone, other])
        await loop.registry.refresh()
        let replacement = try await browser.startStream(deviceID: phone.id.rawValue, maxFPS: 5, maxLongSide: 320)
        defer { browser.stopStream(replacement) }
        resume.finish()
        try #require(await lists.next()?.contains { $0.id == phone.id.rawValue } == true)
        let current = try #require(backend.fakeSession(for: phone.id))
        #expect(old !== current)
        #expect(!replacement.isEnded)
        browser.press(.home, on: phone.id.rawValue)
        try await eventually("Home on the replacement") { current.events.contains(.button(.home)) }
        #expect(!old.events.contains(.button(.home)))
    }

    @Test func browserReviewNeedsTheSelectedRegistration() async throws {
        let runner = FakeToolRunner(deviceTools: ["save_review"])
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        let browser = try await loop.pairedSession()
        defer { browser.close() }
        for arguments in ["{}", #"{"device_registration":null}"#, #"{"device_registration":"retired"}"#] {
            let refused = await failure {
                _ = try await browser.callTool("save_review", on: "FAKE-IPHONE", argumentsJSON: arguments)
            }
            #expect(refused?.code == .failed)
        }
        #expect(runner.calls.isEmpty)
    }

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

    @Test func onlySettingUpControlWaitsForTheRunnerBuildAndStart() {
        let setup = RemoteToolLimits.limit(for: "set_up_device_control", asks: true)
        #expect(setup >= RemoteToolLimits.askingTimeout + .seconds(900 + 240))
        #expect(RemoteToolLimits.limit(for: "remove_device_control", asks: true) == RemoteToolLimits.askingTimeout)
        #expect(RemoteToolLimits.limit(for: "get_device_control", asks: false) == RemoteToolLimits.timeout)
    }

    @Test func aCallThatStartsADeviceMayTakeAsLongAsTheStart() {
        for tool in ["boot_device", "restart_device", "erase_device"] {
            #expect(RemoteToolLimits.limit(for: tool, asks: false) == RemoteToolLimits.bootTimeout)
            #expect(RemoteToolLimits.limit(for: tool, asks: true) == RemoteToolLimits.bootTimeout)
            // A Mac with a longer start timeout gives the page's call that long too.
            #expect(RemoteToolLimits.limit(for: tool, asks: false, start: 960) == .seconds(960))
            #expect(RemoteToolLimits.limit(for: tool, asks: false, start: 90) == RemoteToolLimits.bootTimeout)
        }
        #expect(RemoteToolLimits.limit(for: "list_apps", asks: false, start: 960) == RemoteToolLimits.timeout)
        #expect(RemoteToolLimits.limit(for: "install_app", asks: true) == RemoteToolLimits.askingTimeout)
        #expect(RemoteToolLimits.limit(for: "list_apps", asks: false) == RemoteToolLimits.timeout)
        // A passcode behind Touch ID waits for a finger at the Mac.
        #expect(RemoteToolLimits.limit(for: "device_requests", asks: false) == RemoteToolLimits.askingTimeout)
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

    /// Holds every `wait` of `device_requests` until its call is cancelled.
    private final class WaitingRunner: RemoteToolRunner {
        struct State { var waiting = 0, begun = 0, cancelled = 0, released = false }
        let state = Mutex(State())
        func tools() async -> [RemoteTool] { ["device_requests", "slow", "set_up_device_control"].map { RemoteTool(name: $0, title: $0) } }
        func hostTools() async -> Set<String> { ["device_requests"] }
        func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
            if call.tool == "slow" {
                state.withLock { $0.begun += 1 }
                while !state.withLock({ $0.released }) { try await Task.sleep(for: .milliseconds(10)) }
            } else if call.argumentsJSON.contains("wait") || call.tool == "set_up_device_control" {
                state.withLock { $0.waiting += 1 }
                defer { state.withLock { $0.waiting -= 1 } }
                do { try await Task.sleep(for: .seconds(3600)) } catch {
                    state.withLock { $0.cancelled += 1 }
                    throw error
                }
            }
            return RemoteToolOutput(text: "{}")
        }
    }

    @Test func onlyTheRequestingPageCanCancelSetupOnTheNamedDevice() async throws {
        let runner = WaitingRunner()
        let holds = DeviceSessions { _ in }
        let loop = try await BrowserLoopback(toolRunner: runner, deviceSessions: holds)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }
        let other = try await loop.pairedSession()
        defer { other.close() }
        let device = "FAKE-IPHONE"
        let setup = Task { try await session.callTool("set_up_device_control", on: device) }
        try await eventually("control setup starts") { runner.state.withLock { $0.waiting == 1 } }
        let stop = "cancel_device_control_setup"
        let original = #"{"requestId":1}"#
        _ = try await other.callTool(stop, on: device, argumentsJSON: original)
        _ = try await session.callTool(stop, on: device, argumentsJSON: #"{"requestId":99}"#)
        _ = try await session.callTool(stop, on: "other", argumentsJSON: original)
        #expect(await holds.state(of: "other") == nil)
        let busy = await failure { _ = try await session.callTool("set_up_device_control", on: device) }
        #expect(busy?.code == .busy)
        #expect(runner.state.withLock { $0.cancelled == 0 })
        _ = try await session.callTool(stop, on: device, argumentsJSON: original)
        let cancelled = await failure { _ = try await setup.value }
        #expect(cancelled?.code == .failed)
        #expect(runner.state.withLock { $0.cancelled == 1 && $0.waiting == 0 })
    }

    @Test func thePagesWaitTakesNoneOfItsCallsAndANewerOneEndsIt() async throws {
        let runner = WaitingRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        let wait = #"{"action":"wait","seen":"7"}"#
        let first = Task { await failure { _ = try await session.callTool("device_requests", on: "", argumentsJSON: wait) } }
        try await eventually("the first wait to start") { runner.state.withLock { $0.waiting == 1 } }
        let slow = (0..<RemoteToolLimits.maxConcurrentCalls).map { _ in Task { try await session.callTool("slow", on: "FAKE-IPHONE") } }
        try await eventually("every slow call to start") { runner.state.withLock { $0.begun == RemoteToolLimits.maxConcurrentCalls } }

        // Also while every place is taken.
        let second = Task { try await session.callTool("device_requests", on: "", argumentsJSON: wait) }
        #expect(await first.value?.code == .failed)
        try await eventually("the second wait to take over") { runner.state.withLock { $0.waiting == 1 && $0.cancelled == 1 } }
        // An answer is a call like any other.
        let answer = await failure { _ = try await session.callTool("device_requests", on: "", argumentsJSON: #"{"action":"answer"}"#) }
        #expect(answer?.code == .busy)
        runner.state.withLock { $0.released = true }
        for call in slow { _ = try await call.value }

        session.close()
        try await eventually("the wait to end with its connection") { runner.state.withLock { $0.waiting == 0 && $0.cancelled == 2 } }
        _ = await second.result
    }

    @Test func aWaitIsRefusedWhereItIsNotOffered() async throws {
        let runner = FakeToolRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }
        let error = await failure { _ = try await session.callTool("device_requests", on: "", argumentsJSON: #"{"action":"wait"}"#) }
        #expect(error != nil)
        #expect(runner.calls.isEmpty)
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

    @Test func managementIsOfferedOnlyWhereTheRunnerAllowsIt() async throws {
        for allowed in [true, false] {
            let loop = try await BrowserLoopback(toolRunner: FakeToolRunner(managesDevices: allowed))
            defer { loop.cleanUp() }
            #expect(loop.server.offersBrowserTools)
            #expect(loop.server.offersDeviceManagement == allowed)
        }
    }

    @Test func turnedOffTheListIsEmptyAndCallsAreRefused() async throws {
        let runner = FakeToolRunner()
        let loop = try await BrowserLoopback(toolRunner: runner)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }
        loop.server.setAllowsBrowserTools(false)
        #expect(!loop.server.offersBrowserTools && !loop.server.offersDeviceManagement)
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

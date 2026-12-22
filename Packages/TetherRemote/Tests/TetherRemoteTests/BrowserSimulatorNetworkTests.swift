import Foundation
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
import TetherNetworkFilter
@testable import TetherRemoteClient
@testable import TetherRemoteHost

private final class TestFilter: FilterChannel {
    private let log = Mutex<[FilterOperation]>([])
    private let closed = Mutex(false)
    private let gate = AsyncStream<Void>.makeStream()
    private let delayed: FilterOperation?
    private let reply: @Sendable (FilterOperation) -> FilterReport

    init(delayed: FilterOperation? = nil, reply: @escaping @Sendable (FilterOperation) -> FilterReport = {
        $0 == .bringOnline ? .online : .offline
    }) {
        self.delayed = delayed
        self.reply = reply
    }

    var calls: [FilterOperation] { log.withLock { $0 } }
    var isClosed: Bool { closed.withLock { $0 } }
    func close() { closed.withLock { $0 = true } }
    func resume() { gate.continuation.finish() }

    func request(_ operation: FilterOperation, device: UUID) async -> FilterReport {
        log.withLock { $0.append(operation) }
        if operation == delayed { for await _ in gate.stream {} }
        return reply(operation)
    }
}

private struct NetworkRunner: RemoteToolRunner {
    var asks = false
    /// Whether apps may be launched, and whether that asks at the Mac.
    var launches = false
    var asksToLaunch = false

    func tools() async -> [RemoteTool] {
        [RemoteTool(name: "set_device_setting", title: "Settings")] + (launches ? [RemoteTool(name: "launch_app", title: "Launch")] : [])
    }
    func askingTools() async -> Set<String> {
        Set((asks ? ["set_device_setting"] : []) + (asksToLaunch ? ["launch_app"] : []))
    }
    func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        Issue.record("The filter must not be reached through ordinary device tools.")
        throw CancellationError()
    }
}

@Suite(.timeLimit(.minutes(1)))
struct BrowserSimulatorNetworkTests {
    private struct Holder: Sendable {
        let session: FakeSession
        let access = SessionAccessGrant()
        let tools = SessionAccessGrant()

        init(identifier: String = UUID().uuidString, kind: DeviceKind = .simulator,
             platform: DevicePlatform = .iOS, state: DeviceState = .booted) {
            session = FakeSession(device: DeviceDescriptor(
                id: DeviceID(identifier), name: "Test Phone", kind: kind, platform: platform,
                osVersion: "26.3", modelName: "iPhone 17", state: state, backendID: "fake"
            ))
        }

        func run(_ network: BrowserSimulatorNetwork, _ arguments: String = #"{"offline":true}"#,
                 device: String? = nil) async throws -> String {
            let call = RemoteToolCall(clientID: "test", clientName: "Browser", deviceID: device ?? session.device.id.rawValue,
                                      tool: BrowserSimulatorNetwork.tool, argumentsJSON: arguments)
            return try await network.run(call, session: session, access: access, tools: tools).text
        }

        func prepareReplay(_ network: BrowserSimulatorNetwork) async throws {
            let call = RemoteToolCall(clientID: "test", clientName: "Browser", deviceID: session.device.id.rawValue,
                                      tool: "flow_step", argumentsJSON: #"{"mode":"prepare_network"}"#)
            try await network.prepareReplay(call, session: session, access: access, tools: tools)
        }
    }

    @Test func onlyReadsOrOneBooleanAreAccepted() throws {
        #expect(try BrowserSimulatorNetwork.operation("  { }\n") == .read)
        #expect(try BrowserSimulatorNetwork.operation("{\n\"offline\" : true\t}") == .takeOffline)
        #expect(try BrowserSimulatorNetwork.operation(#"{"offline":false}"#) == .bringOnline)
        for invalid in ["", "null", "[]", "true", #"{"offline":0}"#, #"{"offline":null}"#, #"{"offline":"true"}"#,
                        #"{"offline":true,"offline":false}"#, #"{"pid":1}"#, #"{"offline":true,"other":true}"#,
                        #"{"offline":true,}"#, "{}{}", String(repeating: " ", count: 127) + "{}"] {
            #expect(throws: RemoteToolRefusal.self) { try BrowserSimulatorNetwork.operation(invalid) }
        }
    }

    @Test func onlyTheCurrentLiveSimulatorCanReachTheFilter() async {
        let network = BrowserSimulatorNetwork { Issue.record("Unexpected connection"); return nil }
        let expired = Holder(), disabled = Holder()
        expired.access.revoke()
        disabled.tools.revoke()
        for holder in [expired, disabled, Holder(identifier: "other"), Holder(kind: .physical), Holder(kind: .emulator),
                       Holder(platform: .android), Holder(platform: .watchOS), Holder(state: .booting), Holder(state: .shutdown)] {
            await #expect(throws: RemoteToolRefusal.self) { try await holder.run(network) }
        }
        await #expect(throws: RemoteToolRefusal.self) { try await Holder().run(network, device: UUID().uuidString) }
        await #expect(throws: RemoteToolRefusal.self) { try await Holder().run(BrowserSimulatorNetwork { nil }) }
    }

    @Test func readsAndReleasesTheSameConnection() async throws {
        let holder = Holder(platform: .iPadOS), filter = TestFilter()
        let network = BrowserSimulatorNetwork { filter }
        #expect(try await holder.run(network) == #"{"offline":true}"#)
        #expect(try await holder.run(network, "{}") == #"{"offline":true}"#)
        #expect(!filter.isClosed)
        #expect(try await holder.run(network, #"{"offline":false}"#) == #"{"offline":false}"#)
        #expect(filter.calls == [.takeOffline, .read, .bringOnline])
        #expect(filter.isClosed)
    }

    @Test func replayReadRejectsConcurrentChangesAndLateOnlineAfterRevocation() async throws {
        let holder = Holder(), filter = TestFilter(delayed: .read) { _ in .online }
        defer { filter.resume() }
        let network = BrowserSimulatorNetwork { filter }
        let check = Task { try await holder.prepareReplay(network) }
        try await eventually("pending replay check") { filter.calls == [.read] }
        await #expect(throws: RemoteToolRefusal.self) { try await holder.run(network) }
        await #expect(throws: RemoteToolRefusal.self) { try await holder.prepareReplay(network) }
        holder.access.revoke()
        #expect(filter.isClosed)
        filter.resume()
        await #expect(throws: RemoteToolRefusal.self) { try await check.value }
        #expect(filter.calls == [.read])
    }

    @Test func replayWithoutALocalLeaseRequiresAnOnlineRead() async throws {
        let holder = Holder()
        for report in [FilterReport.occupied, .offline, .unavailable, .ready, .incompatible, .unidentified, .online] {
            let filter = TestFilter { _ in report }
            let network = BrowserSimulatorNetwork { filter }
            if report == .online {
                try await holder.prepareReplay(network)
            } else {
                await #expect(throws: RemoteToolRefusal.self) { try await holder.prepareReplay(network) }
            }
            #expect(filter.calls == [.read])
            #expect(filter.isClosed)
        }
        let unavailable = BrowserSimulatorNetwork { nil }
        await #expect(throws: RemoteToolRefusal.self) { try await holder.prepareReplay(unavailable) }
    }

    @Test func replayNeverAssumesTheFilterReleasedALostOfflineRequest() async throws {
        let holder = Holder()
        let lost = TestFilter { _ in .unavailable }
        let occupied = TestFilter { _ in .occupied }
        let online = TestFilter { _ in .online }
        let network = BrowserSimulatorNetwork { !lost.isClosed ? lost : occupied.isClosed ? online : occupied }
        await #expect(throws: RemoteToolRefusal.self) { try await holder.run(network) }
        await #expect(throws: RemoteToolRefusal.self) { try await holder.prepareReplay(network) }
        try await holder.prepareReplay(network)
        #expect(lost.calls == [.takeOffline])
        #expect(occupied.calls == [.read])
        #expect(online.calls == [.read])
    }

    @Test func replayReleasesOnlyItsOwnFilterAndRequiresConfirmation() async throws {
        for confirmed in [true, false] {
            let holder = Holder()
            let filter = TestFilter { $0 == .bringOnline && confirmed ? .online : .offline }
            let reader = TestFilter { _ in .online }
            let network = BrowserSimulatorNetwork { filter.isClosed ? reader : filter }
            _ = try await holder.run(network)
            let newcomer = Holder(identifier: holder.session.device.id.rawValue)
            await #expect(throws: RemoteToolRefusal.self) { try await newcomer.prepareReplay(network) }
            #expect(filter.calls == [.takeOffline])
            if confirmed {
                try await holder.prepareReplay(network)
                try await holder.prepareReplay(network)
                #expect(filter.isClosed)
                #expect(reader.calls == [.read])
            } else {
                await #expect(throws: RemoteToolRefusal.self) { try await holder.prepareReplay(network) }
            }
            #expect(filter.calls == [.takeOffline, .bringOnline])
        }
    }

    @Test(arguments: [true, false])
    func revocationClosesImmediatelyAndRejectsLateReplies(revokeTools: Bool) async throws {
        let holder = Holder(), filter = TestFilter(delayed: .takeOffline)
        defer { filter.resume() }
        let network = BrowserSimulatorNetwork { filter }
        let start = Task { try await holder.run(network) }
        try await eventually("filter request") { filter.calls == [.takeOffline] }
        await #expect(throws: RemoteToolRefusal.self) { try await holder.prepareReplay(network) }
        for arguments in ["{}", #"{"offline":false}"#] {
            do {
                _ = try await holder.run(network, arguments)
                Issue.record("Accepted a concurrent request")
            } catch let refusal as RemoteToolRefusal { #expect(refusal.code == .busy) }
        }
        (revokeTools ? holder.tools : holder.access).revoke()
        #expect(filter.isClosed)
        filter.resume()
        await #expect(throws: RemoteToolRefusal.self) { try await start.value }
        #expect(filter.calls == [.takeOffline])
    }

    @Test func replacingTheSessionNeverReusesItsLease() async throws {
        let initial = Holder(), first = TestFilter(), second = TestFilter()
        let successor = Holder(identifier: initial.session.device.id.rawValue)
        let network = BrowserSimulatorNetwork { first.isClosed ? second : first }
        _ = try await initial.run(network)
        _ = try await successor.run(network)
        initial.access.revoke()
        initial.tools.revoke()
        #expect(first.isClosed && !second.isClosed)
        await #expect(throws: RemoteToolRefusal.self) { try await initial.run(network, #"{"offline":false}"#) }
        #expect(second.calls == [.takeOffline])
        successor.access.revoke()
        #expect(second.isClosed)
    }

    @Test func staleRenewalCannotResurrectOrReleaseTheNextLease() async throws {
        let first = TestFilter(delayed: .renew) { $0 == .renew ? .online : .offline }
        defer { first.resume() }
        let second = TestFilter(), holder = Holder()
        let network = BrowserSimulatorNetwork(renewal: .milliseconds(20)) { first.isClosed ? second : first }
        _ = try await holder.run(network)
        try await eventually("first renewal") { first.calls.contains(.renew) }
        let next = Task { try await holder.run(network) }
        first.resume()
        #expect(try await next.value == #"{"offline":true}"#)
        try await eventually("successor renewal") { second.calls.contains(.renew) }
        #expect(first.calls == [.takeOffline, .renew])
        #expect(first.isClosed && !second.isClosed)
        holder.tools.revoke()
        #expect(second.isClosed)
    }

    @Test func cancellationDoesNotRestoreAnOfflineGrant() async throws {
        let holder = Holder(), filter = TestFilter(delayed: .read)
        defer { filter.resume() }
        let network = BrowserSimulatorNetwork { filter }
        _ = try await holder.run(network)
        let read = Task { try await holder.run(network, "{}") }
        try await eventually("pending read") { filter.calls.contains(.read) }
        read.cancel()
        filter.resume()
        await #expect(throws: RemoteToolRefusal.self) { try await read.value }
        #expect(filter.isClosed)
    }

    @Test func failuresNeverConfirmOfflineAndDoNotKeepTheConnection() async {
        let holder = Holder()
        for report in [FilterReport.unavailable, .ready, .incompatible, .unidentified, .occupied] {
            let filter = TestFilter { _ in report }
            let network = BrowserSimulatorNetwork { filter }
            await #expect(throws: RemoteToolRefusal.self) { try await holder.run(network) }
            #expect(filter.isClosed)
        }
    }

    @Test func grantRevocationIsIdempotentAndSafeForLateRegistration() {
        let grant = SessionAccessGrant(), count = Mutex(0), removed = UUID()
        grant.whenRevoked(removed) { Issue.record("Removed observer ran") }
        grant.removeHandler(removed)
        grant.whenRevoked(UUID()) {
            #expect(!grant.isValid)
            count.withLock { $0 += 1 }
        }
        grant.revoke()
        grant.revoke()
        grant.whenRevoked(UUID()) { count.withLock { $0 += 1 } }
        #expect(count.withLock { $0 } == 2)
    }

    @Test(arguments: [true, false])
    func browserCannotAcquireAHoldOrBypassApproval(asks: Bool) async throws {
        let sessions = DeviceSessions { _ in }
        let loop = try await BrowserLoopback(toolRunner: NetworkRunner(asks: asks), deviceSessions: sessions,
                                             allowsSimulatorNetwork: true)
        defer { loop.cleanUp() }
        let browser = try await loop.pairedSession()
        defer { browser.close() }
        let device = "FAKE-IPHONE", tool = BrowserSimulatorNetwork.tool
        #expect(try await browser.tools().contains { $0.name == tool } == !asks)
        let denied = await HostSessionsTests.failure { _ = try await browser.callTool(tool, on: device) }
        #expect(denied?.code == .failed)
        #expect(await sessions.state(of: device) == nil)
        loop.server.setAllowsBrowserTools(false)
        #expect(try await browser.tools().isEmpty)
        let disabled = await HostSessionsTests.failure { _ = try await browser.callTool(tool, on: device) }
        #expect(disabled?.code == .unsupported)
        #expect(await sessions.state(of: device) == nil)
    }

    /// Telling an app that it is offline restarts it, so it needs what launching an app needs.
    @Test(arguments: [(false, false), (true, true), (true, false)])
    func anAppIsToldOnlyWhereABrowserMayLaunchApps(launches: Bool, asks: Bool) async throws {
        let runner = NetworkRunner(launches: launches, asksToLaunch: asks)
        let loop = try await BrowserLoopback(toolRunner: runner, deviceSessions: DeviceSessions { _ in }, allowsSimulatorNetwork: true)
        defer { loop.cleanUp() }
        let browser = try await loop.pairedSession()
        defer { browser.close() }
        let names = try await browser.tools().map(\.name)
        #expect(names.contains(BrowserSimulatorNetwork.tool))
        #expect(names.contains(BrowserSimulatorNetwork.appCapability) == (launches && !asks))
        let tools = await runner.tools(), asking = await runner.askingTools()
        func check(_ arguments: String) throws {
            try BrowserSimulatorNetwork.checkMayRestartApp(arguments, tools: tools, asking: asking)
        }
        if launches, !asks {
            try check(#"{"offline":true,"app":"com.example.lakeside"}"#)
        } else {
            #expect(throws: RemoteToolRefusal.self) { try check(#"{"offline":true,"app":"com.example.lakeside"}"#) }
        }
        try check(#"{"offline":false,"app":"com.example.lakeside"}"#)
        try check(#"{"offline":true}"#)
        try check("{}")
    }

    @Test func theMacCanRevokeOnlyOfflineTestsAndOldGrantsNeverRecover() async throws {
        let sessions = DeviceSessions { _ in }
        let loop = try await BrowserLoopback(toolRunner: NetworkRunner(), deviceSessions: sessions)
        defer { loop.cleanUp() }
        let browser = try await loop.pairedSession()
        defer { browser.close() }
        let server = loop.server
        let tool = BrowserSimulatorNetwork.tool
        #expect(try await !browser.tools().contains { $0.name == tool })
        let replay = try #require(server.replayAccess)
        server.setAllowsSimulatorNetwork(true)
        #expect(try await browser.tools().contains { $0.name == tool })
        let initial = try #require(server.simulatorNetwork?.1)
        server.setAllowsSimulatorNetwork(true)
        #expect(initial.isValid)
        server.setAllowsSimulatorNetwork(false)
        #expect(!initial.isValid && replay.isValid)
        #expect(try await !browser.tools().contains { $0.name == tool })
        server.setAllowsSimulatorNetwork(true)
        let next = try #require(server.simulatorNetwork?.1)
        #expect(next !== initial && next.isValid)
        server.setAllowsBrowserTools(false)
        #expect(!next.isValid && !replay.isValid)
        server.setAllowsSimulatorNetwork(true)
        server.setAllowsBrowserTools(true)
        #expect(server.simulatorNetwork == nil)
        server.setAllowsSimulatorNetwork(true)
        let last = try #require(server.simulatorNetwork?.1)
        server.stop()
        #expect(!last.isValid)
    }

    @Test func standaloneRemoteWithoutHoldsNeverExposesTheFilter() async throws {
        let loop = try await BrowserLoopback(toolRunner: NetworkRunner(), allowsSimulatorNetwork: true)
        defer { loop.cleanUp() }
        loop.server.setAllowsSimulatorNetwork(true)
        #expect(loop.server.simulatorNetwork == nil)
        let browser = try await loop.pairedSession()
        defer { browser.close() }
        let tool = BrowserSimulatorNetwork.tool
        #expect(try await !browser.tools().contains { $0.name == tool })
        let denied = await HostSessionsTests.failure { _ = try await browser.callTool(tool, on: "FAKE-IPHONE") }
        #expect(denied?.code == .unsupported)
    }
}

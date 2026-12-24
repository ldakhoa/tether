import Foundation
import TetherCore
import TetherCoreTesting
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

private let helper = URL(filePath: "/Users/someone/Applications/Tether.app/Contents/MacOS/tether-mcp")
private let agent = AgentClient(id: UUID(uuidString: "00000000-0000-0000-0000-00000000A001")!, name: "Test Agent")

private func call(
    _ tool: String, on device: String?, by client: AgentClient = agent, outcome: AgentActivity.Outcome = .succeeded,
    at seconds: TimeInterval = 1_765_000_000
) -> AgentActivity {
    AgentActivity(
        client: client, tool: tool, summary: "\(tool) summary", deviceID: device.map { DeviceID($0) },
        startedAt: Date(timeIntervalSince1970: seconds),
        finishedAt: outcome == .running ? nil : Date(timeIntervalSince1970: seconds + 0.005), outcome: outcome
    )
}

/// Waits until `feed` has recorded `count` calls, the newest of them `newest` when given; the feed
/// reads the server on tasks of its own. A feed at its capacity holds the same number of calls
/// before and after the last one arrives, so a test that fills it names the call it waits for.
private func settle(_ feed: AgentActivityFeed, count: Int, newest: String? = nil) async throws {
    for _ in 0..<500 {
        if feed.entries.count == count, newest == nil || feed.entries.first?.activity.tool == newest { return }
        try await Task.sleep(for: .milliseconds(5))
    }
    throw TestFailure("the feed has \(feed.entries.map(\.activity.tool)), not \(count) calls with \(newest ?? "any") newest")
}

/// The next message on `updates` (the suite's time limit stops a test that waits for ever).
private func next(_ updates: inout AsyncStream<RemoteAgents>.Iterator) async throws -> RemoteAgents {
    guard let message = await updates.next() else { throw TestFailure("the agent updates ended") }
    return message
}

@Suite(.serialized, .timeLimit(.minutes(1)))
struct AgentActivityTests {
    // MARK: The feed

    @Test func keepsTheNewestCallsAndUpdatesACallInPlace() async throws {
        let server = FakeAgentServer()
        let feed = AgentActivityFeed(server: server, address: nil, helper: helper, environment: [:], capacity: 3, window: .seconds(4))
        let first = call("tap", on: "FAKE-IPHONE", outcome: .running)
        server.emit(first)
        for tool in ["swipe", "type_text", "screenshot"] { server.emit(call(tool, on: "FAKE-IPHONE")) }
        try await settle(feed, count: 3, newest: "screenshot")
        #expect(feed.entries.map(\.activity.tool) == ["screenshot", "type_text", "swipe"])

        let finished = AgentActivity(id: feed.entries[0].activity.id, client: agent, tool: "screenshot", summary: "done", outcome: .denied)
        feed.record(finished)
        #expect(feed.entries.count == 3)
        #expect(feed.entries[0].activity.outcome == .denied)
        #expect(feed.entries[0].activity.summary == "done")
    }

    @Test func theLastUseOfADeviceIsItsLastCall() {
        let feed = AgentActivityFeed(
            server: FakeAgentServer(), address: nil, helper: helper, environment: [:], capacity: 10, window: .seconds(4))
        let start = ContinuousClock.now
        let later = start + .seconds(100)
        #expect(feed.lastUse(of: "FAKE-IPHONE", now: later) == nil)
        feed.record(call("tap", on: "FAKE-IPHONE"), receivedAt: start)
        feed.record(call("tap", on: "FAKE-IPAD"), receivedAt: start + .seconds(5))
        feed.record(call("list_devices", on: nil), receivedAt: start + .seconds(6))
        #expect(feed.lastUse(of: "FAKE-IPHONE", now: later) == start)
        #expect(feed.lastUse(of: "FAKE-IPAD", now: later) == start + .seconds(5))
        // A running call that has not said which device it is for may be for any of them.
        feed.record(call("run_flow", on: nil, outcome: .running), receivedAt: start + .seconds(7))
        #expect(feed.lastUse(of: "FAKE-IPHONE", now: later) == later)
    }

    @Test func aDeviceDrivesWhileACallRunsAndForTheWindowAfter() {
        let feed = AgentActivityFeed(
            server: FakeAgentServer(), address: nil, helper: helper, environment: [:], capacity: 10, window: .seconds(4)
        )
        let start = ContinuousClock.now
        feed.record(call("tap", on: "FAKE-IPHONE"), receivedAt: start)
        feed.record(call("swipe", on: "FAKE-IPAD", outcome: .running), receivedAt: start)
        feed.record(call("list_devices", on: nil), receivedAt: start)
        #expect(feed.driving(excluding: [], now: start + .seconds(1)) == ["FAKE-IPAD", "FAKE-IPHONE"])
        // The finished call's window passes; the running one keeps going.
        #expect(feed.driving(excluding: [], now: start + .seconds(5)) == ["FAKE-IPAD"])
    }

    @Test func watchingTheScreenDoesNotCountAsDriving() {
        let feed = AgentActivityFeed(
            server: FakeAgentServer(), address: nil, helper: helper, environment: [:], capacity: 10, window: .seconds(4)
        )
        let now = ContinuousClock.now
        feed.record(call("watch_frame", on: "FAKE-IPHONE", outcome: .running), receivedAt: now)
        feed.record(call("watch_frame", on: "FAKE-IPAD"), receivedAt: now)
        #expect(feed.entries.count == 2)
        #expect(feed.driving(excluding: [], now: now).isEmpty)
        // The agent's own call under the watch still drives the device.
        feed.record(call("tap", on: "FAKE-IPAD"), receivedAt: now)
        #expect(feed.driving(excluding: [], now: now) == ["FAKE-IPAD"])
    }

    @Test func aPairedClientsCallsDoNotCountAsDriving() {
        let feed = AgentActivityFeed(
            server: FakeAgentServer(), address: nil, helper: helper, environment: [:], capacity: 10, window: .seconds(4)
        )
        let browser = AgentClient(id: UUID(uuidString: "00000000-0000-0000-0000-00000000B002")!, name: "Test Browser")
        let now = ContinuousClock.now
        feed.record(call("tap", on: "FAKE-IPHONE"), receivedAt: now)
        feed.record(call("read_logs", on: "FAKE-IPHONE", by: browser, outcome: .running), receivedAt: now)
        feed.record(call("read_logs", on: "FAKE-IPAD", by: browser, outcome: .running), receivedAt: now)
        // The agent's tap still counts on the iPhone, though the browser's call came after it.
        #expect(feed.driving(excluding: [browser.id], now: now) == ["FAKE-IPHONE"])
        #expect(feed.driving(excluding: [], now: now) == ["FAKE-IPAD", "FAKE-IPHONE"])
    }

    @Test func aFinishedCallsExpiryIsLetGoOnceItFires() async throws {
        let feed = AgentActivityFeed(
            server: FakeAgentServer(), address: nil, helper: helper, environment: [:], capacity: 10, window: .milliseconds(50)
        )
        for index in 0..<200 { feed.record(call("tap", on: "FAKE-DEVICE-\(index % 4)")) }
        var remaining = feed.pendingExpiryCount
        for _ in 0..<500 where remaining > 0 {
            try await Task.sleep(for: .milliseconds(10))
            remaining = feed.pendingExpiryCount
        }
        #expect(remaining == 0)
    }

    @Test func expiriesAreKeptOnlyInsideTheWindowAndOnlyForCallsThatGetOne() {
        let feed = AgentActivityFeed(
            server: FakeAgentServer(), address: nil, helper: helper, environment: [:], capacity: 10, window: .seconds(60)
        )
        for device in ["FAKE-IPHONE", "FAKE-IPAD", "FAKE-WATCH"] { feed.record(call("tap", on: device)) }
        #expect(feed.pendingExpiryCount == 3)
        feed.record(call("swipe", on: "FAKE-IPHONE", outcome: .running))
        feed.record(call("watch_frame", on: "FAKE-IPAD"))
        feed.record(call("list_devices", on: nil))
        #expect(feed.pendingExpiryCount == 3)
    }

    @Test func describesTheServerAndHowToConnectAnAgent() async throws {
        let server = FakeAgentServer()
        let socket = URL.homeDirectory.appending(path: "Library/Test/mcp.sock")
        let feed = AgentActivityFeed(
            server: server, address: socket, helper: helper, environment: ["TETHER_MCP_SOCKET": "/Users/someone/state/mcp.sock"]
        )
        #expect(feed.server == RemoteAgentServer(status: .stopped, address: "~/Library/Test/mcp.sock"))
        server.setStatus(.running(clientCount: 2))
        for _ in 0..<500 where feed.status != .running(clientCount: 2) { try await Task.sleep(for: .milliseconds(5)) }
        #expect(feed.server.status == .running(agents: 2))
        server.setStatus(.failed("The socket is in use."))
        for _ in 0..<500 where feed.status == .running(clientCount: 2) { try await Task.sleep(for: .milliseconds(5)) }
        #expect(feed.server.status == .failed("The socket is in use."))

        #expect(feed.setup.map(\.client) == AgentSetup.Client.allCases.map(\.displayName))
        let claude = try #require(feed.setup.first)
        #expect(claude.snippet == AgentSetup.snippet(
            for: .claudeCode, executableURL: helper, environment: ["TETHER_MCP_SOCKET": "/Users/someone/state/mcp.sock"]
        ))
        #expect(claude.snippet.contains("--env"))
        #expect(claude.hint == "Run it in Terminal.")
    }

    @Test func sendsWhatTheMacsListShows() {
        let failed = call("tap", on: "FAKE-IPHONE", outcome: .failed("No element matched."))
        let remote = AgentActivityFeed.remote(failed, byThisClient: true)
        #expect(remote.id == failed.id.uuidString)
        #expect(remote.tool == "tap")
        #expect(remote.summary == "tap summary")
        #expect(remote.deviceId == "FAKE-IPHONE")
        #expect(remote.startedAtMs == 1_765_000_000_000)
        #expect(remote.finishedAtMs == 1_765_000_000_005)
        #expect(remote.outcome == .failed("No element matched."))
        #expect(remote.byThisClient)
        let running = AgentActivityFeed.remote(call("swipe", on: nil, outcome: .running), byThisClient: false)
        #expect(running.finishedAtMs == nil && running.deviceId == nil && running.outcome == .running)
    }

    // MARK: Reaching a browser

    @Test func aBrowserGetsTheRecentCallsThenEveryChange() async throws {
        let server = FakeAgentServer()
        server.setStatus(.running(clientCount: 1))
        let feed = AgentActivityFeed(server: server, address: nil, helper: helper)
        // Made before remote control is on, as the app and the standalone host do: these calls
        // reach a browser that connects later.
        server.emit(call("tap", on: "FAKE-IPHONE"))
        server.emit(call("swipe", on: "FAKE-IPAD", outcome: .running))
        try await settle(feed, count: 2)

        let loop = try await BrowserLoopback(agents: feed)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }
        #expect(session.protocolVersion >= 6)
        var updates = session.agentUpdates().makeAsyncIterator()

        let first = try await next(&updates)
        #expect(first.replaces)
        #expect(first.server.status == .running(agents: 1))
        #expect(first.activity.map(\.tool) == ["swipe", "tap"])
        #expect(first.activity.allSatisfy { !$0.byThisClient })
        #expect(first.driving == ["FAKE-IPAD", "FAKE-IPHONE"])
        #expect(first.setup.count == AgentSetup.Client.allCases.count)

        // A new call arrives on its own, without the list or the setup again.
        server.emit(call("screenshot", on: "FAKE-IPHONE", outcome: .running))
        let change = try await next(&updates)
        #expect(!change.replaces)
        #expect(change.activity.map(\.tool) == ["screenshot"])
        #expect(change.setup.isEmpty)

        // This browser's own debugging tool call is marked as its own and drives nothing.
        let me = AgentClient(id: try #require(AgentClient.id(fromCoreID: loop.credentials.clientID)), name: "Test Browser")
        server.emit(call("read_logs", on: "FAKE-PHONE", by: me, outcome: .running))
        let own = try await next(&updates)
        #expect(own.activity.map(\.byThisClient) == [true])
        #expect(!own.driving.contains("FAKE-PHONE"))

        server.setStatus(.running(clientCount: 2))
        let status = try await next(&updates)
        #expect(status.server.status == .running(agents: 2))
        #expect(status.activity.isEmpty)
    }

    @Test func aBrowserIsToldWhenADeviceStopsBeingDriven() async throws {
        let server = FakeAgentServer()
        let feed = AgentActivityFeed(
            server: server, address: nil, helper: helper, environment: [:], capacity: 10, window: .milliseconds(300)
        )
        let loop = try await BrowserLoopback(agents: feed)
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }
        var updates = session.agentUpdates().makeAsyncIterator()
        #expect(try await next(&updates).activity.isEmpty)

        server.emit(call("tap", on: "FAKE-IPHONE"))
        #expect(try await next(&updates).driving == ["FAKE-IPHONE"])
        let expired = try await next(&updates)
        #expect(expired.driving.isEmpty)
        #expect(expired.activity.isEmpty)
    }

    @Test func onlyBrowsersAreSentAgentActivity() async throws {
        let server = FakeAgentServer()
        server.emit(call("tap", on: "FAKE-IPHONE"))
        let feed = AgentActivityFeed(server: server, address: nil, helper: helper)
        let loop = try await Loopback(agents: feed)
        defer { loop.server.stop() }
        let session = try await loop.pair()
        defer { session.close() }
        let updates = session.agentUpdates()
        let received = Task {
            for await _ in updates { return true }
            return false
        }
        try await Task.sleep(for: .milliseconds(300))
        received.cancel()
        #expect(await received.value == false)
    }

    @Test func aHostWithoutAFeedSendsNothing() async throws {
        let loop = try await BrowserLoopback()
        defer { loop.cleanUp() }
        let session = try await loop.pairedSession()
        defer { session.close() }
        let updates = session.agentUpdates()
        let received = Task {
            for await _ in updates { return true }
            return false
        }
        try await Task.sleep(for: .milliseconds(300))
        received.cancel()
        #expect(await received.value == false)
    }
}

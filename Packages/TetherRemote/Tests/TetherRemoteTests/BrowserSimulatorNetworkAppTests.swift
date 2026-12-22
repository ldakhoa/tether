import Foundation
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
import TetherNetworkFilter
@testable import TetherRemoteHost

/// The offline notice for the app under test, as `simulator_network` with an `app` drives it.
private final class TestNotice: OfflineNoticeSimulation {
    enum Event: Equatable { case launch(String), set(Bool), clear }

    private let log = Mutex<[Event]>([])
    private let parts: Set<OfflineNoticePart>?
    /// The app ended: it confirms nothing any more, and its process is gone.
    private let ended = Mutex(false)
    /// The app is suspended: it confirms nothing, but runs.
    private let silent = Mutex(false)
    private let launches: Bool

    /// `parts` is what the app confirms; nil confirms nothing.
    init(parts: Set<OfflineNoticePart>? = OfflineNoticePart.promised, launches: Bool = true) {
        self.parts = parts
        self.launches = launches
    }

    var events: [Event] { log.withLock { $0 } }
    /// Whether the app would be offline now: the last state given, unless cleared since.
    var offline: Bool {
        for event in events.reversed() {
            switch event {
            case .set(let offline): return offline
            case .clear, .launch: return false
            }
        }
        return false
    }

    func launchAppWithOfflineNotice(bundleID: String) async throws {
        log.withLock { $0.append(.launch(bundleID)) }
        if !launches { throw DeviceError.operationFailed("/Users/someone/private: not installed") }
    }

    func setOfflineNotice(offline: Bool, timeout: Duration) async -> OfflineNoticeConfirmation? {
        log.withLock { $0.append(.set(offline)) }
        if ended.withLock({ $0 }) || silent.withLock({ $0 }) { return nil }
        return parts.map(OfflineNoticeConfirmation.init(parts:))
    }

    func end() { ended.withLock { $0 = true } }
    func suspend() { silent.withLock { $0 = true } }
    func offlineNoticeAppRuns() -> Bool { !ended.withLock { $0 } }

    func clearOfflineNotice() { log.withLock { $0.append(.clear) } }
}

private final class Filter: FilterChannel {
    private let log = Mutex<[FilterOperation]>([])
    private let closes = Mutex(false)
    private let report: (@Sendable (FilterOperation) -> FilterReport)?
    private let offline = Mutex(false)
    /// Without `report`, a filter that works: online until taken offline.
    init(_ report: (@Sendable (FilterOperation) -> FilterReport)? = nil) {
        self.report = report
    }
    var calls: [FilterOperation] { log.withLock { $0 } }
    var closed: Bool { closes.withLock { $0 } }
    func close() { closes.withLock { $0 = true } }
    func request(_ operation: FilterOperation, device: UUID) async -> FilterReport {
        log.withLock { $0.append(operation) }
        if let report { return report(operation) }
        return offline.withLock { offline in
            if operation == .takeOffline { offline = true }
            if operation == .bringOnline { offline = false }
            return offline ? .offline : .online
        }
    }
}

@Suite(.timeLimit(.minutes(1)))
struct BrowserSimulatorNetworkAppTests {
    private let session = FakeSession(device: DeviceDescriptor(
        id: DeviceID(UUID().uuidString), name: "Test Phone", kind: .simulator, platform: .iOS,
        osVersion: "26.3", modelName: "iPhone 17", state: .booted, backendID: "fake"
    ))
    private let access = SessionAccessGrant()
    private let tools = SessionAccessGrant()

    private func run(_ network: BrowserSimulatorNetwork, _ arguments: String) async throws -> String {
        let call = RemoteToolCall(clientID: "test", clientName: "Browser", deviceID: session.device.id.rawValue,
                                  tool: BrowserSimulatorNetwork.tool, argumentsJSON: arguments)
        return try await network.run(call, session: session, access: access, tools: tools).text
    }

    private func network(_ notice: TestNotice?, _ filter: Filter?) -> BrowserSimulatorNetwork {
        BrowserSimulatorNetwork(acknowledgement: .milliseconds(10), connect: { filter }, notice: { _ in notice })
    }

    private let offline = #"{"offline":true,"app":"com.example.lakeside"}"#
    private let online = #"{"offline":false,"app":"com.example.lakeside"}"#

    @Test func theAppIsNamedOnlyWithAStateAndAnExactIdentifier() throws {
        #expect(try BrowserSimulatorNetwork.request(offline) == (.takeOffline, "com.example.lakeside"))
        #expect(try BrowserSimulatorNetwork.request(" {\"offline\" : false , \"app\":\"a.b\"}\n") == (.bringOnline, "a.b"))
        #expect(try BrowserSimulatorNetwork.request(#"{"offline":true}"#) == (.takeOffline, nil))
        for invalid in [#"{"app":"com.example.lakeside"}"#, #"{"app":"a.b","offline":true}"#,
                        #"{"offline":true,"app":"../private"}"#, #"{"offline":true,"app":"a b"}"#,
                        #"{"offline":true,"app":""}"#, #"{"offline":true,"app":"a.b","other":1}"#,
                        #"{"offline":"true","app":"a.b"}"#,
                        #"{"offline":true,"app":"\#(String(repeating: "a", count: 156))"}"#] {
            #expect(throws: RemoteToolRefusal.self) { try BrowserSimulatorNetwork.request(invalid) }
        }
    }

    @Test func withTheFilterTheWholeDeviceIsOfflineAndTheAppIsTold() async throws {
        let notice = TestNotice(), filter = Filter()
        let network = network(notice, filter)
        #expect(try await run(network, offline) == #"{"offline":true,"scope":"device","app":"com.example.lakeside","appTold":true,"appParts":["sockets","reachability","paths"]}"#)
        #expect(notice.events == [.launch("com.example.lakeside"), .set(true)])
        #expect(filter.calls == [.read, .takeOffline])
        #expect(try await run(network, online) == #"{"offline":false,"appTold":true,"appParts":["sockets","reachability","paths"]}"#)
        #expect(filter.calls == [.read, .takeOffline, .bringOnline])
        #expect(!notice.offline)
    }

    @Test func withoutTheFilterOnlyTheAppIsOffline() async throws {
        for filter in [nil, Filter { _ in .unavailable }, Filter { _ in .incompatible }] {
            let notice = TestNotice()
            let network = network(notice, filter)
            #expect(try await run(network, offline) == #"{"offline":true,"scope":"app","app":"com.example.lakeside","appTold":true,"appParts":["sockets","reachability","paths"]}"#)
            #expect(notice.offline)
            #expect(try await run(network, online) == #"{"offline":false,"appTold":true,"appParts":["sockets","reachability","paths"]}"#)
            #expect(!notice.offline)
        }
    }

    @Test func anAppThatWasNotToldIsSaidSoAndNeverLeftOffline() async throws {
        // With the filter, the device is offline and the answer says the app was not told.
        let deaf = TestNotice(parts: nil)
        #expect(try await run(network(deaf, Filter()), offline)
            == #"{"offline":true,"scope":"device","app":"com.example.lakeside","appTold":false,"appParts":[]}"#)
        // Without it, nothing would be offline: refused, and the notice cleared.
        let alone = TestNotice(parts: nil)
        await #expect(throws: RemoteToolRefusal.self) { try await run(network(alone, nil), offline) }
        #expect(alone.events.last == .clear)
        // An app that cannot be restarted: nothing taken offline, no private text in the answer.
        let missing = TestNotice(launches: false), filter = Filter()
        do {
            _ = try await run(network(missing, filter), offline)
            Issue.record("A failed restart must refuse.")
        } catch let refusal as RemoteToolRefusal {
            #expect(!refusal.message.contains("someone"))
        }
        #expect(filter.calls.isEmpty)
        #expect(!missing.offline)
        // Another session's filter is refused as before, and the app is brought back.
        let taken = TestNotice()
        await #expect(throws: RemoteToolRefusal.self) { try await run(network(taken, Filter { _ in .occupied }), offline) }
        #expect(!taken.offline)
        // A Mac whose sessions cannot carry the notice says so.
        await #expect(throws: RemoteToolRefusal.self) { try await run(network(nil, Filter()), offline) }
    }

    @Test func theHoldEndingBringsTheAppBackOnline() async throws {
        let notice = TestNotice()
        let network = network(notice, nil)
        #expect(try await run(network, offline).contains(#""scope":"app""#))
        #expect(notice.offline)
        access.revoke()
        #expect(!notice.offline)
        #expect(notice.events.last == .clear)
    }

    @Test func turningOffNetworkControlBringsTheAppBackOnline() async throws {
        let notice = TestNotice()
        let network = network(notice, Filter())
        #expect(try await run(network, offline).contains(#""scope":"device""#))
        tools.revoke()
        #expect(!notice.offline)
    }

    @Test func anAppWhereOnlySomeGroupsWorkIsNotCalledTold() async throws {
        // Reachability did not take effect in this app: the answer names what did, and
        // `appTold` stays false, so the guide's promise is never overstated.
        let partial = TestNotice(parts: [.sockets, .paths, .swiftPaths])
        #expect(try await run(network(partial, Filter()), offline)
            == #"{"offline":true,"scope":"device","app":"com.example.lakeside","appTold":false,"appParts":["sockets","paths","swift_paths"]}"#)
        // Without the filter, an app that was only partly told is not left half offline.
        let alone = TestNotice(parts: [.sockets, .paths])
        await #expect(throws: RemoteToolRefusal.self) { try await run(network(alone, nil), offline) }
        #expect(!alone.offline)
    }

    @Test func readingWhileTheAppIsOfflineNamesItAndHow() async throws {
        let told = #"{"offline":true,"scope":"app","app":"com.example.lakeside","appTold":true\#(Self.told)}"#
        let alone = network(TestNotice(), nil)
        _ = try await run(alone, offline)
        #expect(try await run(alone, "{}") == told)
        let filter = Filter()
        let both = network(TestNotice(), filter)
        _ = try await run(both, offline)
        #expect(try await run(both, "{}")
            == #"{"offline":true,"scope":"device","app":"com.example.lakeside","appTold":true\#(Self.told)}"#)
        #expect(filter.calls == [.read, .takeOffline, .read])
        _ = try await run(both, online)
        #expect(try await run(both, "{}") == #"{"offline":false}"#)
    }

    /// The app was relaunched without the notice, or ended: it is not offline and was not told,
    /// whatever it confirmed before.
    @Test func anAppThatEndedIsNoLongerCalledTold() async throws {
        let notice = TestNotice()
        let alone = network(notice, nil)
        _ = try await run(alone, offline)
        notice.end()
        #expect(try await run(alone, "{}") == #"{"offline":false,"appTold":false,"appParts":[]}"#)
        #expect(!notice.offline)
        // With the filter the simulator stays offline, and the app was still not told.
        let filtered = TestNotice()
        let both = network(filtered, Filter())
        _ = try await run(both, offline)
        filtered.end()
        #expect(try await run(both, "{}")
            == #"{"offline":true,"scope":"device","app":"com.example.lakeside","appTold":false,"appParts":[]}"#)
        #expect(try await run(both, "{}") == #"{"offline":true}"#)
    }

    @Test func anAppThatRunsButDoesNotAnswerStaysOfflineAndIsNotCalledTold() async throws {
        let notice = TestNotice()
        let alone = network(notice, nil)
        _ = try await run(alone, offline)
        notice.suspend()
        #expect(try await run(alone, "{}")
            == #"{"offline":true,"scope":"app","app":"com.example.lakeside","appTold":false,"appParts":[]}"#)
        #expect(notice.offline)
    }

    @Test func anAppIsNotCalledOnlineWhileAnotherSessionBlocksTheSimulator() async throws {
        for report in [FilterReport.offline, .occupied] {
            await #expect(throws: RemoteToolRefusal.self) {
                try await run(network(TestNotice(), Filter { _ in report }), online)
            }
        }
    }

    private static let told = #","appParts":["sockets","reachability","paths"]"#

    @Test func theFilterIsReadFirstAndAnUnansweredChangeIsRefused() async throws {
        // A read with no answer means no filter: the app alone goes offline.
        let none = Filter { _ in .unavailable }
        #expect(try await run(network(TestNotice(), none), offline).contains(#""scope":"app""#))
        #expect(none.calls == [.read])
        // The read worked but the change got no answer: refused, not called app-only.
        let lost = Filter { $0 == .read ? .online : .unavailable }
        let notice = TestNotice()
        await #expect(throws: RemoteToolRefusal.self) { try await run(network(notice, lost), offline) }
        #expect(lost.calls == [.read, .takeOffline])
        #expect(lost.closed)
        #expect(!notice.offline)
        // The typed reasons, never the text of an answer.
        #expect(BrowserSimulatorNetwork.filterAvailability(read: .online) == .usable)
        for report in [FilterReport.unavailable, .ready, .incompatible] {
            #expect(BrowserSimulatorNetwork.filterAvailability(read: report) == .none)
        }
        for report in [FilterReport.offline, .occupied, .unidentified] {
            guard case .refused = BrowserSimulatorNetwork.filterAvailability(read: report) else {
                Issue.record("\(report) must refuse"); continue
            }
        }
    }

    /// The page's plain "online" must work when only the app is offline, on a Mac without a filter.
    @Test func onlineWithoutAnAppNameBringsTheAppBackWithoutAFilter() async throws {
        for filter in [nil, Filter { _ in .unavailable }] {
            let notice = TestNotice()
            let network = network(notice, filter)
            _ = try await run(network, offline)
            #expect(try await run(network, #"{"offline":false}"#) == #"{"offline":false}"#)
            #expect(!notice.offline)
        }
    }

    @Test func bringingTheSimulatorOnlineAlsoBringsTheAppOnline() async throws {
        let notice = TestNotice(), filter = Filter()
        let network = network(notice, filter)
        _ = try await run(network, offline)
        #expect(try await run(network, #"{"offline":false}"#) == #"{"offline":false}"#)
        #expect(!notice.offline)
    }
}

import Foundation
import Synchronization
import TetherCore
import TetherCoreTesting
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// One person per device, through the host: two paired clients over loopback, with fake devices.
@Suite(.serialized, .timeLimit(.minutes(1)))
struct HostSessionsTests {
    /// A host that keeps sessions on a clock moved by hand, and a way to pair more clients.
    struct Fleet {
        let loop: Loopback
        let clock = ManualSessionClock()
        var sessions: DeviceSessions { loop.server.deviceSessions! }

        init(grace: TimeInterval = 300, deviceSound: Bool = false, devices: [DeviceDescriptor]? = nil) async throws {
            let clock = self.clock
            loop = try await Loopback(deviceSessions: { registry in
                await DeviceSessions.serving(registry, grace: grace, clock: clock)
            }, deviceSound: deviceSound, devices: devices)
        }

        /// Pairs a client of its own: someone at the Mac, or a fleet member.
        func pair(_ name: String, member: FleetMember? = nil) async throws -> (RemoteSession, ClientCredentials) {
            let credentials = try ClientCredentials(store: MemorySecureStore(), deviceName: name)
            guard case .open(let code, _, _, _) = try loop.server.beginPairing(member: member) else {
                throw TestFailure("pairing did not open")
            }
            let session = try await RemoteSession.pair(code: code, at: loop.endpoint, credentials: credentials)
            try await eventually("\(name) to be in the list") { loop.server.pairedClients.contains { $0.id == credentials.clientID } }
            return (session, credentials)
        }

        func reconnect(_ credentials: ClientCredentials) async throws -> RemoteSession {
            let mac = try #require(credentials.pairedMacs.first)
            return try await RemoteSession.connect(to: mac, at: loop.endpoint, credentials: credentials)
        }
    }

    /// The newest list of sessions a client was sent.
    final class Sessions: Sendable {
        let latest = Shared<[RemoteDeviceSession]?>(nil)
        let notices = Shared<[RemoteSessionEnded]>([])
        let refusals = Shared<[InputRefusal]>([])
        private let tasks: Mutex<[Task<Void, Never>]>

        init(_ session: RemoteSession) {
            let latest = self.latest, notices = self.notices, refusals = self.refusals
            tasks = Mutex([
                Task { for await list in session.deviceSessionUpdates() { latest.withLock { $0 = list } } },
                Task { for await notice in session.sessionNotices() { notices.withLock { $0.append(notice) } } },
                Task { for await refusal in session.inputRefusals() { refusals.withLock { $0.append(refusal) } } },
            ])
        }

        deinit { tasks.withLock { $0.forEach { $0.cancel() } } }

        func holder(of deviceID: String) -> RemoteSessionHolder? {
            latest.withLock { $0?.first { $0.deviceId == deviceID }?.holder }
        }

        func session(of deviceID: String) -> RemoteDeviceSession? {
            latest.withLock { $0?.first { $0.deviceId == deviceID } }
        }
    }

    /// `eventually`, for a condition that asks an actor.
    static func eventuallyAsync(_ what: String, _ condition: () async -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(5)
        while ContinuousClock.now < deadline {
            if await condition() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        throw TestFailure("timed out waiting for \(what)")
    }

    static func failure(_ body: () async throws -> Void) async -> RemoteError? {
        do {
            try await body()
            return nil
        } catch RemoteSessionError.failed(let error) {
            return error
        } catch {
            Issue.record("unexpected \(error)")
            return nil
        }
    }

    @Test func aSecondPersonIsRefusedTheFirstsDevice() async throws {
        let fleet = try await Fleet()
        let (ana, _) = try await fleet.pair("Ana's Browser")
        let (ben, _) = try await fleet.pair("Ben's Browser")
        defer { ana.close(); ben.close() }
        let anaSees = Sessions(ana), benSees = Sessions(ben)
        _ = ana.deviceUpdates()
        _ = ben.deviceUpdates()

        ana.show(["FAKE-IPHONE"])
        try await eventually("Ana to hold the phone") { anaSees.holder(of: "FAKE-IPHONE") == .you }
        try await eventually("Ben to see who") { benSees.holder(of: "FAKE-IPHONE") == .person(name: "Ana's Browser") }

        // Ana may stream it; Ben may not see it, touch it or call tools on it.
        let stream = try await ana.startStream(deviceID: "FAKE-IPHONE")
        defer { ana.stopStream(stream) }
        let refused = await Self.failure { _ = try await ben.startStream(deviceID: "FAKE-IPHONE") }
        #expect(refused?.code == .busy)
        #expect(refused?.message == "Fake iPhone is in use by Ana's Browser. Try again later, or use another device.")
        #expect(await Self.failure { _ = try await ben.screenshot(of: "FAKE-IPHONE") }?.code == .busy)
        ben.press(.home, on: "FAKE-IPHONE")
        try await eventually("Ben's press to be refused") { !benSees.refusals.withLock { $0.isEmpty } }
        let fake = try fleet.loop.session()
        #expect(!fake.events.contains(.button(.home)))
        // Another device is Ben's to take: the iPad, which is off, is his once he starts it.
        try await ben.boot("FAKE-IPAD")
        try await eventually("Ben to hold the iPad") { anaSees.holder(of: "FAKE-IPAD") == .person(name: "Ben's Browser") }
    }

    @Test func leavingLetsTheDeviceWaitAndATakeOverIsToldOnReturn() async throws {
        let fleet = try await Fleet()
        let (ana, anaCredentials) = try await fleet.pair("Ana's Browser")
        let (ben, _) = try await fleet.pair("Ben's Browser")
        defer { ben.close() }
        let benSees = Sessions(ben)
        ana.show(["FAKE-IPHONE"])
        try await eventually("Ana to hold the phone") { benSees.holder(of: "FAKE-IPHONE") == .person(name: "Ana's Browser") }

        // Present: Ana keeps it.
        #expect(ben.takeoverOffer(for: "FAKE-IPHONE") == nil)

        ana.close()
        try await eventually("the session to wait") { benSees.session(of: "FAKE-IPHONE")?.waitingMsLeft == 300_000 }
        fleet.clock.advance(by: 60)
        let offer = try #require(ben.takeoverOffer(for: "FAKE-IPHONE"))
        try await ben.takeOver(offer)
        try await eventually("Ben to hold it") { benSees.holder(of: "FAKE-IPHONE") == .you }

        let back = try await fleet.reconnect(anaCredentials)
        defer { back.close() }
        let anaSees = Sessions(back)
        try await eventually("Ana to be told") { !anaSees.notices.withLock { $0.isEmpty } }
        let notice = try #require(anaSees.notices.withLock { $0.first })
        #expect(notice.deviceId == "FAKE-IPHONE")
        #expect(notice.deviceName == "Fake iPhone")
        #expect(notice.reason == .takenOver(by: "Ben's Browser"))
        #expect(notice.atMs == UInt64(fleet.clock.now.timeIntervalSince1970 * 1000))
    }

    @Test(arguments: ["free", "replaced", "legacy", "resumeID"])
    func staleTakeoverCannotClaimTheGuest(change: String) async throws {
        let fleet = try await Fleet()
        let (ana, _) = try await fleet.pair("Ana")
        defer { ana.close() }
        let id = "FAKE-IPHONE"
        #expect(await fleet.sessions.agentCall(id) == nil)
        try await eventually("an agent takeover offer") { ana.takeoverOffer(for: id) != nil }
        let first = try #require(ana.takeoverOffer(for: id))
        #expect(await fleet.sessions.agentDone(id))
        if change != "free" {
            // Same device, anonymous holder and timestamp on the manual clock.
            #expect(await fleet.sessions.agentCall(id) == nil)
        }
        let next = await fleet.sessions.state(of: id)
        switch change {
        case "legacy":
            let result = try await ana.core.request { .takeOver(requestId: $0, deviceId: id) }
            guard case .failed(let error) = result else { throw TestFailure("Accepted device-only takeover") }
            #expect(error.code == .unsupported)
        case "resumeID":
            let resume = try #require(next?.sessionID.uuidString)
            let result = try await ana.core.request { .takeOverExact(requestId: $0, deviceId: id, takeoverId: resume) }
            guard case .failed(let error) = result else { throw TestFailure("Accepted a resume ID as an offer") }
            #expect(error.code == .busy)
        default:
            #expect(await Self.failure { try await ana.takeOver(first) }?.code == .busy)
        }
        #expect(await fleet.sessions.state(of: id) == next)
    }

    @Test func returningAndLeavingAgainInvalidatesTheFirstOffer() async throws {
        let fleet = try await Fleet()
        let (ana, _) = try await fleet.pair("Ana")
        let (ben, _) = try await fleet.pair("Ben")
        defer { ana.close(); ben.close() }
        let id = "FAKE-IPHONE"
        ana.show([id])
        try await Self.eventuallyAsync("Ana to hold the device") { await fleet.sessions.state(of: id) != nil }
        ana.show([])
        try await eventually("the first offer") { ben.takeoverOffer(for: id) != nil }
        let first = try #require(ben.takeoverOffer(for: id))
        ana.show([id])
        try await eventually("withdrawal") { ben.takeoverOffer(for: id) == nil }
        ana.show([])
        try await eventually("the second offer") { ben.takeoverOffer(for: id) != nil }
        let second = try #require(ben.takeoverOffer(for: id))
        #expect(await Self.failure { try await ben.takeOver(first) }?.code == .busy)
        try await ben.takeOver(second)
    }

    @Test func anAgentDrivenDeviceCanBeWatchedAndTakenOver() async throws {
        let fleet = try await Fleet()
        let (ana, _) = try await fleet.pair("Ana's Browser")
        defer { ana.close() }
        let anaSees = Sessions(ana)
        #expect(await fleet.sessions.agentCall("FAKE-IPHONE") == nil)
        try await eventually("Ana to see the agent") { anaSees.holder(of: "FAKE-IPHONE") == .agent(name: nil) }

        let stream = try await ana.startStream(deviceID: "FAKE-IPHONE")
        defer { ana.stopStream(stream) }
        ana.press(.home, on: "FAKE-IPHONE")
        try await eventually("the press to be refused") { !anaSees.refusals.withLock { $0.isEmpty } }
        #expect(anaSees.refusals.withLock { $0.first?.message } == "An agent is driving Fake iPhone. You can watch it, or choose Take Control to use it yourself.")

        let offer = try #require(ana.takeoverOffer(for: "FAKE-IPHONE"))
        try await ana.takeOver(offer)
        try await eventually("Ana to hold it") { anaSees.holder(of: "FAKE-IPHONE") == .you }
        #expect(await fleet.sessions.agentCall("FAKE-IPHONE") != nil)
        ana.press(.home, on: "FAKE-IPHONE")
        let fake = try fleet.loop.session()
        try await eventually("the press") { fake.events.contains(.button(.home)) }
    }

    @Test func aDeviceASessionStartedIsShutDownWhenItEndsAndARunningOneIsLeftRunning() async throws {
        let fleet = try await Fleet()
        let (ana, _) = try await fleet.pair("Ana's Browser")
        defer { ana.close() }
        let anaSees = Sessions(ana)
        ana.show(["FAKE-IPHONE", "FAKE-IPAD"])
        try await ana.boot("FAKE-IPAD")
        try await Self.eventuallyAsync("the iPad to run") {
            await fleet.loop.registry.devices().first { $0.id.rawValue == "FAKE-IPAD" }?.state == .booted
        }
        try await eventually("both to be Ana's") { anaSees.latest.withLock { $0?.count } == 2 }
        // The sessions follow the registry on their own; this makes sure they saw the iPad run
        // before the sessions end, whichever came first.
        await fleet.sessions.update(devices: fleet.loop.registry.devices().map(SessionDevice.init))
        try await ana.endSession(on: "FAKE-IPHONE")
        try await ana.endSession(on: "FAKE-IPAD")
        await fleet.sessions.finishShutdowns()
        let states = await fleet.loop.registry.devices().reduce(into: [String: DeviceState]()) { $0[$1.id.rawValue] = $1.state }
        #expect(states["FAKE-IPAD"] == .shutdown)
        #expect(states["FAKE-IPHONE"] == .booted)
    }

    @Test func twoBrowsersOfOneMemberAreOnePerson() async throws {
        let fleet = try await Fleet()
        let member = FleetMember(id: "member-a", name: "Ana")
        let (laptop, _) = try await fleet.pair("Laptop", member: member)
        let (desktop, _) = try await fleet.pair("Desktop", member: member)
        let (ben, _) = try await fleet.pair("Ben's Browser", member: FleetMember(id: "member-b", name: "Ben"))
        defer { desktop.close(); ben.close() }
        #expect(Set(fleet.loop.server.pairedClients.compactMap(\.member)) == [member, FleetMember(id: "member-b", name: "Ben")])
        let desktopSees = Sessions(desktop), benSees = Sessions(ben)

        laptop.show(["FAKE-IPHONE"])
        try await eventually("Ben to see Ana by the hub's name") { benSees.holder(of: "FAKE-IPHONE") == .person(name: "Ana") }
        #expect(desktopSees.holder(of: "FAKE-IPHONE") == .you)
        laptop.close()
        try await eventually("the session to wait") { desktopSees.session(of: "FAKE-IPHONE")?.waitingMsLeft != nil }
        desktop.show(["FAKE-IPHONE"])
        try await eventually("the desktop to resume it") { desktopSees.session(of: "FAKE-IPHONE")?.waitingMsLeft == nil }
    }

    @Test func removingAPairingEndsItsSessions() async throws {
        let fleet = try await Fleet()
        let member = FleetMember(id: "member-a", name: "Ana")
        let (laptop, laptopCredentials) = try await fleet.pair("Laptop", member: member)
        let (desktop, desktopCredentials) = try await fleet.pair("Desktop", member: member)
        defer { laptop.close(); desktop.close() }
        laptop.show(["FAKE-IPHONE"])
        try await Self.eventuallyAsync("Ana to hold it") { await fleet.sessions.state(of: "FAKE-IPHONE") != nil }
        // Ana still has a pairing: the session stays, and waits now that only the laptop showed it.
        var laptopStates = laptop.stateUpdates().makeAsyncIterator()
        try fleet.loop.server.revoke(laptopCredentials.clientID)
        while let state = await laptopStates.next() { if case .closed = state { break } }
        try await Self.eventuallyAsync("the session to wait") { await fleet.sessions.state(of: "FAKE-IPHONE")?.isWaiting == true }
        #expect(await fleet.sessions.state(of: "FAKE-IPHONE")?.holder.person?.key == "member:member-a")
        try fleet.loop.server.revoke(desktopCredentials.clientID)
        try await Self.eventuallyAsync("the phone to be free") { await fleet.sessions.state(of: "FAKE-IPHONE") == nil }
    }

    @Test func withoutSessionsTwoClientsShareADevice() async throws {
        let loop = try await Loopback()
        let first = try await loop.pair()
        let secondCredentials = try ClientCredentials(store: MemorySecureStore(), deviceName: "Second")
        guard case .open(let code, _, _, _) = try loop.server.beginPairing() else { throw TestFailure("no code") }
        let second = try await RemoteSession.pair(code: code, at: loop.endpoint, credentials: secondCredentials)
        defer { first.close(); second.close() }
        let secondSees = Sessions(second)
        first.show(["FAKE-IPHONE"])
        let one = try await first.startStream(deviceID: "FAKE-IPHONE")
        let two = try await second.startStream(deviceID: "FAKE-IPHONE")
        defer { first.stopStream(one); second.stopStream(two) }
        first.press(.home, on: "FAKE-IPHONE")
        second.press(.lock, on: "FAKE-IPHONE")
        let fake = try loop.session()
        try await eventually("both presses") { fake.events.contains(.button(.home)) && fake.events.contains(.button(.lock)) }
        #expect(secondSees.latest.withLock { $0 } == nil)
        #expect(second.takeoverOffer(for: "FAKE-IPHONE") == nil)
        let result = try await second.core.request { .takeOverExact(requestId: $0, deviceId: "FAKE-IPHONE", takeoverId: "missing") }
        guard case .failed(let error) = result else { throw TestFailure("Unexpected takeover without sessions") }
        #expect(error.code == .unsupported)
    }
}

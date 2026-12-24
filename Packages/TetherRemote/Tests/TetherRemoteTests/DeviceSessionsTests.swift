import Foundation
import Synchronization
import TetherCore
import Testing
@testable import TetherRemoteHost

/// A value tests share with the closures they hand out.
final class Shared<Value: Sendable>: Sendable {
    private let mutex: Mutex<Value>

    init(_ value: Value) { mutex = Mutex(value) }

    func withLock<Result: Sendable>(_ body: (inout Value) -> Result) -> Result {
        mutex.withLock { body(&$0) }
    }
}

/// The rules of `DeviceSessions`, on a clock moved by hand.
@Suite("Device sessions")
struct DeviceSessionsTests {
    @Test func replacedHubConnectionCannotGrantOldBrowserAccessAgain() async throws {
        let fixture = Fixture()
        await fixture.devices()
        let sessions = fixture.sessions
        let live = Shared(true)
        await sessions.endSessions(ofMembersNotIn: ["member-a"], current: { live.withLock { $0 } })
        let tab = await fixture.connect(Self.ana)
        let local = await fixture.connect(Self.atMac)
        let admitted = await sessions.admit(tab, Self.phone, for: .control)
        let grant = try #require(admitted.grant)
        let session = try #require(await sessions.state(of: Self.phone)?.sessionID)
        live.withLock { $0 = false }
        #expect(!grant.isValid)
        #expect(await sessions.openSound(tab, Self.phone) == nil)
        #expect(await sessions.takeOver(tab, Self.tablet) != nil)
        await sessions.show(tab, devices: [Self.phone, Self.tablet])
        #expect(await sessions.state(of: Self.tablet) == nil)
        let late = await fixture.connect(Self.ana)
        await sessions.endSessions(ofMembersNotIn: ["member-a"])
        #expect(await sessions.open(tab, Self.phone, for: .control) != nil)
        #expect(await sessions.endSession(late, Self.phone) != nil)
        #expect(await sessions.open(local, Self.tablet, for: .control) == nil)
        let fresh = await fixture.connect(Self.ana)
        #expect(await sessions.resume(fresh, Self.phone, sessionID: session.uuidString) == nil)
        #expect(await sessions.currentAccess(fresh, Self.phone)?.isValid == true)
        #expect(!grant.isValid)
    }

    @Test func staleSpectatorCannotReceiveFramesOrDisplaceTheAgent() async throws {
        let fixture = Fixture()
        await fixture.devices()
        let sessions = fixture.sessions
        let live = Shared(true)
        await sessions.endSessions(ofMembersNotIn: ["member-a"], current: { live.withLock { $0 } })
        try #require(await sessions.agentCall(Self.phone) == nil)
        let tab = await fixture.connect(Self.ana)
        let local = await fixture.connect(Self.atMac)
        let remoteView = await sessions.admit(tab, Self.phone, for: .view)
        let localView = await sessions.admit(local, Self.phone, for: .view)
        let grant = try #require(remoteView.grant)
        var frames = 0
        grant.whileValid { frames += 1 }
        live.withLock { $0 = false }
        grant.whileValid { frames += 1 }
        #expect(frames == 1)
        #expect(await sessions.takeOver(tab, Self.phone) != nil)
        await sessions.endSessions(ofMembersNotIn: ["member-a"])
        #expect(await sessions.admit(tab, Self.phone, for: .view).grant == nil)
        #expect(localView.grant?.isValid == true)
        #expect(await sessions.agentDone(Self.phone))
    }

    @Test func automationHostRefusesBrowserAndLocalAgentsEvenDuringARemoteHold() async throws {
        let sessions = DeviceSessions(fleetAgentsOnly: true) { _ in }
        await sessions.update(devices: [
            SessionDevice(id: Self.phone, name: "Virtual", isRunning: false, isReal: false),
            SessionDevice(id: Self.realPhone, name: "USB", isRunning: true, isReal: true),
        ])
        let browser = UUID()
        await sessions.connect(browser, person: Self.ana, listener: SessionListener(
            changed: { _ in }, lost: { _, _ in }, notice: { _ in }
        ))
        await sessions.show(browser, devices: [Self.phone])
        #expect(await sessions.states().isEmpty)
        #expect(await sessions.agentCall(Self.phone) != nil)
        #expect(await sessions.open(browser, Self.phone, for: .control) != nil)
        for id in [Self.realPhone, "unknown"] {
            #expect(await sessions.claimAgent(id, owner: "worker") != .granted)
        }
        #expect(await sessions.claimAgent(Self.phone, owner: "") != .granted)
        try #require(await sessions.claimAgent(Self.phone, owner: "worker") == .granted)
        #expect(await sessions.takeOver(browser, Self.phone) != nil)
        #expect(await sessions.open(browser, Self.phone, for: .view) != nil)
        #expect(await sessions.agentDone(Self.phone) == false)
        #expect(await sessions.renewAgent(Self.phone, owner: "worker") == nil)
        #expect(await sessions.claimAgent(Self.phone, owner: "second") != .granted)
    }

    @Test func successfulInstallationFollowsTheExactMemberHoldOnly() async throws {
        let fixture = Fixture()
        await fixture.devices()
        let sessions = fixture.sessions
        let owner = await fixture.connect(Self.ana)
        let other = await fixture.connect(Self.ben)
        let local = await fixture.connect(Self.atMac)
        await sessions.show(owner, devices: [Self.phone])
        await sessions.show(local, devices: [Self.tablet])
        #expect(await sessions.installSession(local, Self.tablet) == nil)
        #expect(await sessions.installSession(other, Self.phone) == nil)
        let first = try #require(await sessions.installSession(owner, Self.phone))
        await sessions.installed("42:hash", deviceID: Self.phone, sessionID: first)
        await sessions.disconnect(owner)
        #expect(await sessions.state(of: Self.phone)?.installation == "42:hash")
        #expect(await sessions.takeOver(other, Self.phone) == nil)
        await sessions.installed("43:late", deviceID: Self.phone, sessionID: first)
        #expect(await sessions.state(of: Self.phone)?.installation == nil)
        let second = try #require(await sessions.installSession(other, Self.phone))
        await sessions.installed("44:hash", deviceID: Self.phone, sessionID: second)
        #expect(await sessions.state(of: Self.phone)?.installation == "44:hash")
        await sessions.installed(nil, deviceID: Self.phone, sessionID: second)
        #expect(await sessions.state(of: Self.phone)?.installation == nil)
    }

    @Test func resumeBindsToExactFleetHoldAcrossBrowsers() async throws {
        let fixture = Fixture()
        await fixture.devices()
        let sessions = fixture.sessions
        let original = await fixture.connect(Self.ana)
        await sessions.show(original, devices: [Self.phone])
        let held = try #require(await sessions.state(of: Self.phone))
        let expected = held.sessionID.uuidString
        let second = await fixture.connect(Self.ana)
        #expect(await sessions.resume(second, Self.phone, sessionID: expected) == nil)
        await sessions.disconnect(original)
        #expect(await sessions.state(of: Self.phone) == held)
        await sessions.disconnect(second)
        #expect(await sessions.state(of: Self.phone)?.isWaiting == true)
        let browser = await fixture.connect(Self.ana)
        #expect(await sessions.resume(browser, Self.phone, sessionID: expected) == nil)
        #expect(await sessions.state(of: Self.phone) == held)
        #expect(await sessions.open(browser, Self.phone, for: .control) == nil)
        #expect(await sessions.endSession(ofMember: "member-a", Self.phone) == nil)
        await sessions.show(browser, devices: [Self.phone])
        #expect(await sessions.open(browser, Self.phone, for: .view) != nil)
        #expect(await sessions.takeOver(browser, Self.phone) != nil)
        #expect(await sessions.state(of: Self.phone) == nil)
        let fresh = await fixture.connect(Self.ana)
        await sessions.show(fresh, devices: [Self.phone])
        #expect(await sessions.open(browser, Self.phone, for: .control) != nil)
        #expect(await sessions.endSession(browser, Self.phone) != nil)
        await sessions.disconnect(fresh)
        #expect(await sessions.state(of: Self.phone)?.isWaiting == true)
    }

    @Test func resumeRejectsWrongPersonDeviceIdentityAndExpiredHold() async throws {
        let fixture = Fixture(grace: 10)
        await fixture.devices()
        let sessions = fixture.sessions
        let original = await fixture.connect(Self.ana)
        await sessions.show(original, devices: [Self.phone])
        await sessions.disconnect(original)
        let held = try #require(await sessions.state(of: Self.phone))
        let expected = held.sessionID.uuidString
        for (person, device, identity) in [(Self.ben, Self.phone, expected), (Self.atMac, Self.phone, expected),
                                           (Self.ana, Self.tablet, expected), (Self.ana, Self.phone, "bad"),
                                           (Self.ana, Self.phone, UUID().uuidString)] {
            let connection = await fixture.connect(person)
            #expect(await sessions.resume(connection, device, sessionID: identity) != nil)
            #expect(await sessions.state(of: Self.phone) == held)
            #expect(await sessions.state(of: Self.tablet) == nil)
        }
        fixture.clock.advance(by: 10)
        let late = await fixture.connect(Self.ana)
        #expect(await sessions.resume(late, Self.phone, sessionID: expected) != nil)
        await sessions.tick()
        await sessions.show(late, devices: [Self.phone])
        #expect(await sessions.state(of: Self.phone) == nil)
    }

    @Test func fleetAgentsCannotShareReleaseOrReclaimAnotherHold() async {
        let fixture = Fixture()
        await fixture.devices()
        let sessions = fixture.sessions
        let first = SessionHolder.agent(name: "first")
        let second = SessionHolder.agent(name: "second")
        #expect(await sessions.agentRefusal(Self.phone, agent: first) == nil)
        #expect(await sessions.renewAgent(Self.phone, owner: "first") == nil)
        #expect(await sessions.agentRefusal(Self.phone, agent: second) != nil)
        #expect(await sessions.agentRefusal(Self.phone) != nil)
        #expect(await !sessions.agentDone(Self.phone))
        #expect(await !sessions.agentDone(Self.phone, agent: second))
        let person = await fixture.connect(Self.ana)
        #expect(await sessions.takeOver(person, Self.phone) == nil)
        #expect(await sessions.renewAgent(Self.phone, owner: "first") != nil)
        #expect(await !sessions.agentDone(Self.phone, agent: first))
        #expect(await sessions.endSession(ofMember: "member-a", Self.phone) == nil)
        #expect(await sessions.renewAgent(Self.phone, owner: "first") != nil)
        #expect(await sessions.agentRefusal(Self.phone, agent: second) == nil)
        #expect(await sessions.agentDone(Self.phone, agent: second))
    }

    static let ana = SessionPerson.member(id: "member-a", name: "Ana")
    static let ben = SessionPerson.member(id: "member-b", name: "Ben")
    static let atMac = SessionPerson.pairing(clientID: "00000000-0000-0000-0000-00000000A001", name: "Test Browser")
    static let phone = "00000000-0000-0000-0000-00000000B001"
    static let tablet = "00000000-0000-0000-0000-00000000B002"
    static let realPhone = "00000000-0000-0000-0000-00000000B003"

    /// The sessions under test, a clock, the devices shut down and what each connection heard.
    final class Fixture: Sendable {
        let clock = ManualSessionClock()
        let shutDowns = Shared<[String]>([])
        let sessions: DeviceSessions
        let heard = Shared<[UUID: Heard]>([:])

        struct Heard {
            var states: [DeviceSessionState] = []
            var lost: [String] = []
            var notices: [SessionNotice] = []
        }

        init(grace: TimeInterval = 300) {
            let shutDowns = self.shutDowns
            sessions = DeviceSessions(grace: grace, clock: clock) { id in shutDowns.withLock { $0.append(id) } }
        }

        func devices(phoneRunning: Bool = true, tabletRunning: Bool = false, realRunning: Bool = true) async {
            await sessions.update(devices: [
                SessionDevice(id: DeviceSessionsTests.phone, name: "Test iPhone", isRunning: phoneRunning, isReal: false),
                SessionDevice(id: DeviceSessionsTests.tablet, name: "Test iPad", isRunning: tabletRunning, isReal: false),
                SessionDevice(id: DeviceSessionsTests.realPhone, name: "Test Phone", isRunning: realRunning, isReal: true),
            ])
        }

        func connect(_ person: SessionPerson) async -> UUID {
            let id = UUID()
            let heard = self.heard
            heard.withLock { $0[id] = Heard() }
            await sessions.connect(id, person: person, listener: SessionListener(
                changed: { states in heard.withLock { $0[id]?.states = states } },
                lost: { device, _ in heard.withLock { $0[id]?.lost.append(device) } },
                notice: { notice in heard.withLock { $0[id]?.notices.append(notice) } }
            ))
            return id
        }

        func heard(_ id: UUID) -> Heard { heard.withLock { $0[id] ?? Heard() } }

        func advance(_ seconds: TimeInterval) async {
            clock.advance(by: seconds)
            await sessions.tick()
        }
    }

    @Test func aReturningTabNeedsANewGrantEvenBeforeTheSessionExpires() async throws {
        let fixture = Fixture()
        let first = await fixture.connect(Self.ana)
        let second = await fixture.connect(Self.ana)
        await fixture.sessions.show(first, devices: [Self.phone])
        let original = try #require(await fixture.sessions.currentAccess(first, Self.phone))
        #expect(await fixture.sessions.currentAccess(second, Self.phone) == nil)
        await fixture.sessions.show(first, devices: [])
        #expect(!original.isValid)
        #expect(await fixture.sessions.currentAccess(first, Self.phone) == nil)
        await fixture.sessions.show(first, devices: [Self.phone])
        let current = try #require(await fixture.sessions.currentAccess(first, Self.phone))
        #expect(!original.isValid && current.isValid)
    }

    @Test func showingAFreeDeviceMakesItThePersons() async throws {
        let f = Fixture()
        let ana = await f.connect(Self.ana)
        await f.sessions.show(ana, devices: [Self.phone])
        let state = try #require(await f.sessions.state(of: Self.phone))
        #expect(state.holder == .person(Self.ana))
        #expect(state.since == f.clock.now)
        #expect(!state.isWaiting)
        #expect(f.heard(ana).states == [state])
    }

    @Test func aStreamOrAMessageStartsASessionToo() async throws {
        let f = Fixture()
        let ana = await f.connect(Self.ana)
        #expect(await f.sessions.open(ana, Self.phone, for: .view) == nil)
        #expect(await f.sessions.state(of: Self.phone)?.holder == .person(Self.ana))
        #expect(await f.sessions.open(ana, Self.tablet, for: .control) == nil)
        #expect(await f.sessions.state(of: Self.tablet)?.holder == .person(Self.ana))
    }

    @Test func disconnectDuringTakeoverCannotRecreateTheOldConnection() async throws {
        let f = Fixture()
        let requester = await f.connect(Self.ana)
        let spectator = UUID()
        let sessions = f.sessions
        await sessions.connect(spectator, person: Self.ben, listener: SessionListener(
            changed: { _ in }, lost: { _, _ in await sessions.disconnect(requester) }, notice: { _ in }
        ))
        #expect(await sessions.agentCall(Self.phone) == nil)
        #expect(await sessions.open(spectator, Self.phone, for: .view) == nil)
        #expect(await sessions.takeOver(requester, Self.phone) == .notHeld)
        #expect(await sessions.currentAccess(requester, Self.phone) == nil)
        #expect(await sessions.state(of: Self.phone)?.isWaiting == true)
        #expect(await sessions.open(requester, Self.phone, for: .control) == .notHeld)
        #expect(await sessions.admit(requester, Self.tablet, for: .view).grant == nil)
        #expect(await sessions.state(of: Self.tablet) == nil)
        await sessions.disconnect(spectator)
    }

    @Test func revokingMultipleDevicesCannotRevokeTheNextHolderDuringNotification() async throws {
        let f = Fixture()
        let original = UUID()
        let next = await f.connect(Self.ben)
        let sessions = f.sessions
        let claimed = Shared<String?>(nil)
        await sessions.connect(original, person: Self.ana, listener: SessionListener(
            changed: { _ in }, lost: { device, _ in
                let other = device == Self.phone ? Self.tablet : Self.phone
                let first = claimed.withLock { previous in
                    guard previous == nil else { return false }
                    previous = other
                    return true
                }
                guard first else { return }
                _ = await sessions.endSession(original, other)
                #expect(await sessions.open(next, other, for: .control) == nil)
            }, notice: { _ in }
        ))
        await sessions.show(original, devices: [Self.phone, Self.tablet])
        await sessions.endSessions(ofPerson: Self.ana.key)
        let id = try #require(claimed.withLock { $0 })
        #expect(await sessions.state(of: id)?.holder == .person(Self.ben))
        #expect(await sessions.currentAccess(next, id) != nil)
        await sessions.disconnect(original)
    }

    @Test func someoneElsesDeviceIsRefused() async throws {
        let f = Fixture()
        let ana = await f.connect(Self.ana)
        let ben = await f.connect(Self.ben)
        await f.sessions.show(ana, devices: [Self.phone])
        let held = try #require(await f.sessions.state(of: Self.phone))
        #expect(await f.sessions.open(ben, Self.phone, for: .view) == Optional(.held(held)))
        #expect(await f.sessions.open(ben, Self.phone, for: .control) == Optional(.held(held)))
        // Showing it does not take it.
        await f.sessions.show(ben, devices: [Self.phone])
        #expect(await f.sessions.state(of: Self.phone) == held)
        #expect(await f.sessions.agentCall(Self.phone) == Optional(.held(held)))
    }

    @Test func twoTabsOfOnePersonAreOneSession() async throws {
        let f = Fixture()
        let first = await f.connect(Self.ana)
        let second = await f.connect(Self.ana)
        await f.sessions.show(first, devices: [Self.phone])
        #expect(await f.sessions.open(second, Self.phone, for: .control) == nil)
        await f.sessions.disconnect(first)
        #expect(await f.sessions.state(of: Self.phone)?.isWaiting == false)
        await f.sessions.disconnect(second)
        #expect(await f.sessions.state(of: Self.phone)?.isWaiting == true)
    }

    @Test func leavingStartsTheGracePeriodAndComingBackResumes() async throws {
        let f = Fixture()
        let tab = await f.connect(Self.ana)
        await f.sessions.show(tab, devices: [Self.phone])
        let since = f.clock.now
        await f.sessions.disconnect(tab)
        let waiting = try #require(await f.sessions.state(of: Self.phone))
        #expect(waiting.waitingUntil == since.addingTimeInterval(300))
        await f.advance(299)
        // Another browser of the same member, a minute short of the deadline.
        let laptop = await f.connect(Self.ana)
        await f.sessions.show(laptop, devices: [Self.phone])
        let resumed = try #require(await f.sessions.state(of: Self.phone))
        #expect(!resumed.isWaiting)
        #expect(resumed.since == since)
        await f.advance(3600)
        #expect(await f.sessions.state(of: Self.phone)?.holder == .person(Self.ana))
    }

    @Test func aPageReloadDoesNotEndTheSession() async throws {
        let f = Fixture()
        let tab = await f.connect(Self.ana)
        await f.sessions.show(tab, devices: [Self.phone])
        await f.sessions.disconnect(tab)
        await f.advance(2)
        let reloaded = await f.connect(Self.ana)
        await f.sessions.show(reloaded, devices: [Self.phone])
        await f.advance(600)
        #expect(await f.sessions.state(of: Self.phone)?.isWaiting == false)
        #expect(f.heard(reloaded).notices.isEmpty)
    }

    @Test func theGracePeriodRunningOutEndsTheSessionAndTellsThePersonOnReturn() async throws {
        let f = Fixture()
        await f.devices()
        let tab = await f.connect(Self.ana)
        await f.sessions.show(tab, devices: [Self.phone])
        await f.sessions.disconnect(tab)
        await f.advance(300)
        #expect(await f.sessions.state(of: Self.phone) == nil)
        let back = await f.connect(Self.ana)
        let notices = f.heard(back).notices
        #expect(notices == [SessionNotice(deviceID: Self.phone, deviceName: "Test iPhone", reason: .expired, at: f.clock.now)])
        // Once.
        let again = await f.connect(Self.ana)
        #expect(f.heard(again).notices.isEmpty)
    }

    @Test func closingTheCanvasMakesEveryDeviceWait() async throws {
        let f = Fixture()
        let tab = await f.connect(Self.ana)
        let nine = Set((1...9).map { "00000000-0000-0000-0000-00000000C00\($0)" })
        await f.sessions.show(tab, devices: nine)
        #expect(await f.sessions.states().count == 9)
        await f.sessions.show(tab, devices: [])
        let states = await f.sessions.states()
        #expect(states.count == 9)
        #expect(states.allSatisfy { $0.isWaiting && $0.holder == .person(Self.ana) })
    }

    @Test func endSessionFreesTheDeviceAtOnce() async throws {
        let f = Fixture()
        let ana = await f.connect(Self.ana)
        let ben = await f.connect(Self.ben)
        await f.sessions.show(ana, devices: [Self.phone])
        #expect(await f.sessions.endSession(ben, Self.phone) == Optional(.notHeld))
        #expect(await f.sessions.endSession(ana, Self.phone) == nil)
        #expect(await f.sessions.state(of: Self.phone) == nil)
        #expect(f.heard(ana).lost == [Self.phone])
        #expect(f.heard(ana).notices.isEmpty)
        #expect(await f.sessions.open(ben, Self.phone, for: .control) == nil)
    }

    @Test func aWaitingSessionCanBeTakenOverAndItsPersonIsToldWhoAndWhen() async throws {
        let f = Fixture()
        await f.devices()
        let ana = await f.connect(Self.ana)
        let ben = await f.connect(Self.ben)
        await f.sessions.show(ana, devices: [Self.phone])
        // Connected and showing it: Ana keeps it.
        let present = try #require(await f.sessions.state(of: Self.phone))
        #expect(await f.sessions.takeOver(ben, Self.phone) == Optional(.holderPresent(present)))
        await f.sessions.disconnect(ana)
        #expect(await f.sessions.state(of: Self.phone)?.sessionID == present.sessionID)
        await f.advance(60)
        #expect(await f.sessions.takeOver(ben, Self.phone) == nil)
        let taken = try #require(await f.sessions.state(of: Self.phone))
        #expect(taken.sessionID != present.sessionID)
        #expect(await f.sessions.endSession(ofMember: "admin", Self.phone, sessionID: present.sessionID.uuidString, administrator: true) != nil)
        #expect(await f.sessions.state(of: Self.phone) == taken)
        #expect(taken.holder == .person(Self.ben))
        #expect(taken.since == f.clock.now)
        #expect(!taken.isWaiting)
        let back = await f.connect(Self.ana)
        #expect(f.heard(back).notices == [
            SessionNotice(deviceID: Self.phone, deviceName: "Test iPhone", reason: .takenOver(by: .person(Self.ben)), at: f.clock.now)
        ])
    }

    @Test func aPersonConnectedButNotShowingTheDeviceCanLoseIt() async throws {
        let f = Fixture()
        let ana = await f.connect(Self.ana)
        let ben = await f.connect(Self.ben)
        await f.sessions.show(ana, devices: [Self.phone])
        await f.sessions.show(ana, devices: [])
        #expect(await f.sessions.takeOver(ben, Self.phone) == nil)
        // Ana is connected, so she is told at once.
        #expect(f.heard(ana).notices.map(\.reason) == [.takenOver(by: .person(Self.ben))])
    }

    @Test func exclusiveRemovalBlocksPeopleAndAgentsAndReleasesAfterAnError() async throws {
        let fixture = Fixture()
        await fixture.devices()
        let sessions = fixture.sessions
        let admin = await fixture.connect(Self.ana)
        let other = await fixture.connect(Self.ben)
        await sessions.endSessions(ofMembersNotIn: ["member-a", "member-b"], administrators: ["member-a"])
        for (device, requester) in [(Self.phone, other), (Self.realPhone, admin), ("unknown", admin)] {
            await #expect(throws: SessionRefusal.notHeld) {
                try await sessions.withFreeDevice(device, administrator: requester) {}
            }
        }
        await #expect(throws: CancellationError.self) {
            try await sessions.withFreeDevice(Self.phone, administrator: admin) {
                #expect(await sessions.agentCall(Self.phone) != nil)
                #expect(await sessions.open(other, Self.phone, for: .control) != nil)
                #expect(await sessions.takeOver(other, Self.phone) != nil)
                let concurrent = try? await sessions.withFreeDevice(Self.phone, administrator: admin) { true }
                #expect(concurrent == nil)
                throw CancellationError()
            }
        }
        #expect(await sessions.open(other, Self.phone, for: .control) == nil)
    }

    @Test func nobodyCanTakeAnIdleDeviceWhileTheMacClosesIt() async throws {
        let fixture = Fixture()
        await fixture.devices()
        let sessions = fixture.sessions
        let ana = await fixture.connect(Self.ana)
        #expect(await sessions.isFree(Self.phone))
        await #expect(throws: DeviceKept.failed) {
            try await sessions.whileUnused(Self.phone) {
                #expect(await sessions.agentCall(Self.phone) != nil)
                #expect(await sessions.claimAgent(Self.phone, owner: "worker") != .granted)
                #expect(await sessions.open(ana, Self.phone, for: .control) != nil)
                #expect(await sessions.fleetInventory().unavailable[Self.phone] != nil)
                do {
                    try await sessions.whileUnused(Self.phone) {}
                    Issue.record("closed twice at once")
                } catch { #expect(error as? DeviceKept == .inUse) }
                throw DeviceKept.failed
            }
        }
        #expect(await sessions.fleetInventory().unavailable[Self.phone] == nil)
        // Open again after the failure, and in use from then on.
        #expect(await sessions.open(ana, Self.phone, for: .control) == nil)
        #expect(await !sessions.isFree(Self.phone))
        await #expect(throws: DeviceKept.inUse) { try await sessions.whileUnused(Self.phone) { Issue.record("closed a held device") } }
        // Nothing here ever closes a real device or one the Mac does not know.
        for id in [Self.realPhone, "unknown"] {
            await #expect(throws: DeviceKept.inUse) { try await sessions.whileUnused(id) { Issue.record("closed \(id)") } }
        }
        await sessions.endAll()
    }

    @Test func thePersonAtTheMacCanEndASessionToCloseItsDevice() async throws {
        let fixture = Fixture()
        await fixture.devices()
        let sessions = fixture.sessions
        let ana = await fixture.connect(Self.ana)
        let ben = await fixture.connect(Self.ben)
        #expect(await sessions.use(of: Self.phone) == nil)
        #expect(await sessions.open(ana, Self.phone, for: .control) == nil)
        let hers = try #require(await sessions.use(of: Self.phone))
        #expect(hers.text == "held by Ana")
        await #expect(throws: DeviceKept.inUse) { try await sessions.whileUnused(Self.phone) { Issue.record("closed a held device") } }
        #expect(fixture.heard(ana).lost.isEmpty)

        try await sessions.whileUnused(Self.phone, ending: hers.id) {
            #expect(fixture.heard(ana).lost == [Self.phone])
            // Neither the one who lost it nor anybody else gets in before it is off.
            #expect(await sessions.open(ana, Self.phone, for: .control) != nil)
            #expect(await sessions.open(ben, Self.phone, for: .control) != nil)
            #expect(await sessions.agentCall(Self.phone) != nil)
        }
        // The session had not started it, so ending it left the shutdown to the caller.
        #expect(fixture.shutDowns.withLock { $0 }.isEmpty)
        #expect(await sessions.isFree(Self.phone))

        #expect(await sessions.agentCall(Self.phone) == nil)
        let agents = try #require(await sessions.use(of: Self.phone))
        #expect(agents.text == "held by an agent")
        try await sessions.whileUnused(Self.phone, ending: agents.id) {}
        #expect(await sessions.use(of: Self.phone) == nil)
        // Never a real device, whoever holds it.
        await #expect(throws: DeviceKept.inUse) {
            try await sessions.whileUnused(Self.realPhone, ending: agents.id) { Issue.record("closed a real device") }
        }
        await sessions.endAll()
    }

    /// What `tether shutdown --all` listed can end, and what came after the list cannot.
    @Test func endingAListedSessionNeverEndsTheOneAfterIt() async throws {
        let fixture = Fixture()
        await fixture.devices()
        let sessions = fixture.sessions
        let ana = await fixture.connect(Self.ana)
        let ben = await fixture.connect(Self.ben)
        #expect(await sessions.agentCall(Self.phone) == nil)
        let agents = try #require(await sessions.use(of: Self.phone))
        // It names the session without being the key that resumes it.
        let resumes = try #require(await sessions.state(of: Self.phone)).sessionID.uuidString
        #expect(agents.id != resumes)

        // Ana takes the device from the agent, in the same hold.
        #expect(await sessions.takeOver(ana, Self.phone) == nil)
        await #expect(throws: DeviceKept.takenOver) {
            try await sessions.whileUnused(Self.phone, ending: agents.id) { Issue.record("ended Ana's session") }
        }
        let hers = try #require(await sessions.use(of: Self.phone))
        #expect(hers.text == "held by Ana")

        // Ben takes it after Ana is done with it.
        #expect(await sessions.endSession(ana, Self.phone) == nil)
        await sessions.finishCleanup(Self.phone)
        #expect(await sessions.open(ben, Self.phone, for: .control) == nil)
        for old in [agents, hers] {
            await #expect(throws: DeviceKept.takenOver) {
                try await sessions.whileUnused(Self.phone, ending: old.id) { Issue.record("ended Ben's session") }
            }
        }
        #expect(fixture.heard(ben).lost.isEmpty)
        #expect(await sessions.state(of: Self.phone)?.holder == .person(Self.ben))

        // Only watched when it was listed, and held since.
        await #expect(throws: DeviceKept.takenOver) {
            try await sessions.whileUnused(Self.phone, ending: "shown") { Issue.record("ended Ben's session") }
        }
        // A use that is over leaves nothing to end.
        let his = try #require(await sessions.use(of: Self.phone))
        #expect(await sessions.endSession(ben, Self.phone) == nil)
        await sessions.finishCleanup(Self.phone)
        let closed = Mutex(false)
        try await sessions.whileUnused(Self.phone, ending: his.id) { closed.withLock { $0 = true } }
        #expect(closed.withLock { $0 })
        await sessions.endAll()
    }

    @Test func endingTheSessionThatStartedADeviceWaitsUntilItIsOff() async throws {
        let fixture = Fixture()
        await fixture.devices(phoneRunning: false)
        let sessions = fixture.sessions
        let ana = await fixture.connect(Self.ana)
        #expect(await sessions.open(ana, Self.phone, for: .control) == nil)
        await fixture.devices(phoneRunning: true)
        let use = try #require(await sessions.use(of: Self.phone))
        try await sessions.whileUnused(Self.phone, ending: use.id) {
            #expect(fixture.shutDowns.withLock { $0 } == [Self.phone])
        }
        #expect(await sessions.isFree(Self.phone))
        await sessions.endAll()
    }

    @Test func aDeviceThatWaitsForItsPersonIsInUse() async throws {
        let fixture = Fixture()
        await fixture.devices(phoneRunning: true)
        let ana = await fixture.connect(Self.ana)
        await fixture.sessions.show(ana, devices: [Self.phone])
        await fixture.sessions.disconnect(ana)
        #expect(await !fixture.sessions.isFree(Self.phone))
        #expect(await fixture.sessions.use(of: Self.phone)?.text == "kept for Ana")
        await fixture.sessions.endAll()
    }

    @Test func onlyAnAnswerToThisClosingConfirmsThatNobodyWaitsAtTheHub() async throws {
        let fixture = Fixture()
        await fixture.devices(phoneRunning: false)
        let sessions = fixture.sessions
        // Said before the device was closed: it says nothing.
        await sessions.setUnwantedAtHub([Self.phone])
        try await sessions.whileUnused(Self.phone) {
            #expect(await !sessions.hubConfirmsUnwanted(Self.phone, within: .zero))
            await sessions.setUnwantedAtHub([Self.tablet])
            #expect(await !sessions.hubConfirmsUnwanted(Self.phone, within: .zero))
            await sessions.setUnwantedAtHub([Self.phone])
            #expect(await sessions.hubConfirmsUnwanted(Self.phone, within: .zero))
            // Somebody took a place in the hub's queue since.
            await sessions.setUnwantedAtHub([])
            #expect(await !sessions.hubConfirmsUnwanted(Self.phone, within: .zero))
            await sessions.setUnwantedAtHub([Self.phone])
        }
        try await sessions.whileUnused(Self.phone) {
            #expect(await !sessions.hubConfirmsUnwanted(Self.phone, within: .zero))
        }
        await sessions.endAll()
    }

    @Test func activeHandoffRevokesEveryTabAndReservesAnExactResume() async throws {
        let fixture = Fixture(grace: 10)
        let sessions = fixture.sessions
        await fixture.devices(phoneRunning: false)
        await sessions.endSessions(ofMembersNotIn: ["member-a", "member-b"], administrators: ["member-b"])
        let first = await fixture.connect(Self.ana)
        let second = await fixture.connect(Self.ana)
        await sessions.show(first, devices: [Self.phone, Self.tablet])
        await sessions.show(second, devices: [Self.phone])
        await fixture.devices()
        let grant = try #require(await sessions.currentAccess(first, Self.phone))
        let old = try #require(await sessions.state(of: Self.phone)).sessionID
        await sessions.installed("1:hash", deviceID: Self.phone, sessionID: old)
        let next = UUID()
        #expect(await sessions.transferSession(Self.phone, sessionID: old.uuidString, to: Self.ben, replacement: next) == nil)
        #expect(!grant.isValid)
        for tab in [first, second] {
            #expect(fixture.heard(tab).lost == [Self.phone])
            #expect(fixture.heard(tab).notices.map(\.reason) == [.takenOver(by: .person(Self.ben))])
            #expect(await sessions.takeOver(tab, Self.phone) != nil)
        }
        #expect(await sessions.currentAccess(first, Self.tablet) != nil)
        let waiting = try #require(await sessions.state(of: Self.phone))
        #expect(waiting.isWaiting && waiting.sessionID == next && waiting.installation == nil)
        let browser = await fixture.connect(Self.ben)
        #expect(await sessions.resume(browser, Self.phone, sessionID: next.uuidString) == nil)
        #expect(await sessions.transferSession(Self.phone, sessionID: old.uuidString, to: Self.ana, replacement: UUID()) != nil)
        await fixture.advance(11)
        #expect(await sessions.currentAccess(browser, Self.phone)?.isValid == true)
        await sessions.disconnect(browser)
        await fixture.advance(11)
        await sessions.endAll()
        #expect(fixture.shutDowns.withLock { $0 } == [Self.phone])
    }

    @Test func staleOrDemotedAdministratorsCannotDisplaceAnOwner() async throws {
        let fixture = Fixture()
        let sessions = fixture.sessions
        await fixture.devices()
        let tab = await fixture.connect(Self.ana)
        await sessions.show(tab, devices: [Self.phone])
        let target = try #require(await sessions.state(of: Self.phone)).sessionID.uuidString
        for current in [false, true] {
            await sessions.endSessions(
                ofMembersNotIn: ["member-a", "member-b"], administrators: current ? [] : ["member-b"],
                current: { current }
            )
            #expect(await sessions.transferSession(Self.phone, sessionID: target, to: Self.ben, replacement: UUID()) != nil)
            #expect(await sessions.endSession(ofMember: "member-b", Self.phone, sessionID: target, administrator: true) != nil)
            #expect(await sessions.state(of: Self.phone)?.sessionID.uuidString == target)
        }
    }

    @Test func handoffRejectsRevokedSelfAndDisconnectedTargets() async throws {
        let fixture = Fixture()
        let sessions = fixture.sessions
        let tab = await fixture.connect(Self.ana)
        await sessions.show(tab, devices: [Self.phone])
        let target = try #require(await sessions.state(of: Self.phone)).sessionID.uuidString
        await sessions.endSessions(ofMembersNotIn: ["member-a"])
        for person in [Self.ben, Self.ana, Self.atMac] {
            #expect(await sessions.transferSession(Self.phone, sessionID: target, to: person, replacement: UUID()) != nil)
        }
        await sessions.endSessions(ofMembersNotIn: ["member-a", "member-b"], administrators: ["member-b"])
        await sessions.disconnect(tab)
        #expect(await sessions.transferSession(Self.phone, sessionID: target, to: Self.ben, replacement: UUID()) != nil)
        #expect(fixture.heard(tab).notices.isEmpty)
    }

    @Test func aHubAdministratorCannotEndLocalOrAgentHolds() async throws {
        let fixture = Fixture()
        await fixture.devices()
        await fixture.sessions.endSessions(ofMembersNotIn: ["member-b"])
        let local = await fixture.connect(Self.atMac)
        await fixture.sessions.show(local, devices: [Self.phone])
        #expect(await fixture.sessions.agentCall(Self.tablet) == nil)
        for device in [Self.phone, Self.tablet] {
            let hold = try #require(await fixture.sessions.state(of: device))
            #expect(await fixture.sessions.transferSession(device, sessionID: hold.sessionID.uuidString, to: Self.ben, replacement: UUID()) != nil)
            let reason = await fixture.sessions.endSession(
                ofMember: "admin", device, sessionID: hold.sessionID.uuidString, administrator: true
            )
            #expect(reason != nil)
            #expect(await fixture.sessions.state(of: device) == hold)
        }
    }

    @Test(arguments: [true, false])
    func reconnectingWithAnAgentPreviewDoesNotClaimTheReleasedDevice(releaseBeforeShowing: Bool) async throws {
        let fixture = Fixture()
        await fixture.devices(tabletRunning: true)
        let sessions = fixture.sessions
        let original = await fixture.connect(Self.ana)
        try #require(await sessions.open(original, Self.phone, for: .control) == nil)
        let retained = try #require(await sessions.state(of: Self.phone))
        try #require(retained.holder == .person(Self.ana))
        try #require(await sessions.agentCall(Self.tablet) == nil)
        let originalView = try #require(await sessions.admit(original, Self.tablet, for: .view, previewOnly: true).grant)
        #expect(originalView.isValid)

        await sessions.disconnect(original)
        #expect(!originalView.isValid)
        try #require(await sessions.state(of: Self.phone)?.isWaiting == true)
        let tab = await fixture.connect(Self.ana)
        try #require(await sessions.resume(tab, Self.phone, sessionID: retained.sessionID.uuidString) == nil)

        if releaseBeforeShowing {
            try #require(await sessions.agentDone(Self.tablet))
            try #require(await sessions.state(of: Self.tablet) == nil)
            await sessions.show(tab, devices: [Self.phone, Self.tablet], previewing: [Self.tablet])
        } else {
            await sessions.show(tab, devices: [Self.phone, Self.tablet], previewing: [Self.tablet])
            try #require(await sessions.state(of: Self.tablet)?.holder == .anAgent)
            try #require(await sessions.agentDone(Self.tablet))
            try #require(await sessions.state(of: Self.tablet) == nil)
            let preview = await sessions.admit(tab, Self.tablet, for: .view, previewOnly: true)
            #expect(preview.grant == nil)
        }

        #expect(await sessions.state(of: Self.phone) == retained)
        #expect(await sessions.currentAccess(tab, Self.phone)?.isValid == true)
        try #require(await sessions.state(of: Self.tablet) == nil)

        // Choosing the tablet explicitly still opens a member session.
        let selected = await sessions.admit(tab, Self.tablet, for: .view)
        #expect(selected.grant?.isValid == true)
        #expect(await sessions.state(of: Self.tablet)?.holder == .person(Self.ana))
    }

    @Test func watchingAnAgentStillAllowsOnlyAnExactTakeControlOffer() async throws {
        let fixture = Fixture()
        await fixture.devices(tabletRunning: true)
        let sessions = fixture.sessions
        let tab = await fixture.connect(Self.ana)
        try #require(await sessions.agentCall(Self.tablet) == nil)
        let original = try #require(await sessions.state(of: Self.tablet))
        let staleOffer = try #require(original.takeoverID).uuidString
        try #require(await sessions.agentDone(Self.tablet))
        try #require(await sessions.agentCall(Self.tablet) == nil)
        let driving = try #require(await sessions.state(of: Self.tablet))
        let offer = try #require(driving.takeoverID).uuidString

        await sessions.show(tab, devices: [Self.tablet], previewing: [Self.tablet])
        let view = try #require(await sessions.admit(tab, Self.tablet, for: .view, previewOnly: true).grant)
        #expect(view.isValid)
        let control = await sessions.admit(tab, Self.tablet, for: .control)
        #expect(control.refusal == .agentDriving(driving))
        #expect(control.grant == nil)
        #expect(await sessions.currentAccess(tab, Self.tablet) == nil)

        #expect(await sessions.takeOver(tab, Self.tablet, matching: staleOffer) == .notHeld)
        #expect(await sessions.state(of: Self.tablet) == driving)
        #expect(view.isValid)
        try #require(await sessions.takeOver(tab, Self.tablet, matching: offer) == nil)
        #expect(await sessions.handedOver(tab, Self.tablet) == nil)
        #expect(!view.isValid)
        #expect(await sessions.state(of: Self.tablet)?.holder == .person(Self.ana))
        #expect(await sessions.currentAccess(tab, Self.tablet)?.isValid == true)
    }

    @Test func anAgentsCallStartsItsSessionAndAPersonsDeviceRefusesIt() async throws {
        let f = Fixture()
        let ana = await f.connect(Self.ana)
        #expect(await f.sessions.agentCall(Self.phone) == nil)
        let driving = try #require(await f.sessions.state(of: Self.phone))
        #expect(driving.holder == .anAgent)
        // Anyone may watch; nobody may send it input.
        #expect(await f.sessions.open(ana, Self.phone, for: .view) == nil)
        #expect(await f.sessions.open(ana, Self.phone, for: .control) == Optional(.agentDriving(driving)))
        await f.sessions.show(ana, devices: [Self.tablet])
        let held = try #require(await f.sessions.state(of: Self.tablet))
        #expect(await f.sessions.agentCall(Self.tablet) == Optional(.held(held)))
    }

    @Test func takingControlFromAnAgentRefusesTheAgentUntilThePersonIsDone() async throws {
        let f = Fixture()
        let ana = await f.connect(Self.ana)
        let ben = await f.connect(Self.ben)
        _ = await f.sessions.agentCall(Self.phone)
        _ = await f.sessions.open(ben, Self.phone, for: .view)
        // Even a connected agent loses the device: an agent never counts as present.
        #expect(await f.sessions.takeOver(ana, Self.phone) == nil)
        #expect(await f.sessions.state(of: Self.phone)?.holder == .person(Self.ana))
        // Ben was watching; the picture is no longer his to see.
        #expect(f.heard(ben).lost == [Self.phone])
        #expect(await f.sessions.agentCall(Self.phone) == Optional(.held(try #require(await f.sessions.state(of: Self.phone)))))
        #expect(await f.sessions.endSession(ana, Self.phone) == nil)
        #expect(await f.sessions.agentCall(Self.phone) == nil)
    }

    @Test func anAgentsSessionEndsAfterTheGracePeriodWithNoCall() async throws {
        let f = Fixture()
        _ = await f.sessions.agentCall(Self.phone)
        await f.advance(200)
        _ = await f.sessions.agentCall(Self.phone)
        await f.advance(200)
        #expect(await f.sessions.state(of: Self.phone)?.holder == .anAgent)
        await f.advance(100)
        #expect(await f.sessions.state(of: Self.phone) == nil)
    }

    @Test func anAgentCanLetGo() async throws {
        let f = Fixture()
        #expect(await f.sessions.agentDone(Self.phone) == false)
        _ = await f.sessions.agentCall(Self.phone)
        #expect(await f.sessions.agentDone(Self.phone))
        #expect(await f.sessions.state(of: Self.phone) == nil)
    }

    @Test func aDeviceIsShutDownOnlyIfItsSessionStartedIt() async throws {
        let f = Fixture()
        await f.devices(phoneRunning: true, tabletRunning: false)
        let ana = await f.connect(Self.ana)
        await f.sessions.show(ana, devices: [Self.phone, Self.tablet, Self.realPhone])
        // Ana starts the tablet; the phone was running already.
        await f.devices(phoneRunning: true, tabletRunning: true)
        _ = await f.sessions.endSession(ana, Self.phone)
        _ = await f.sessions.endSession(ana, Self.tablet)
        _ = await f.sessions.endSession(ana, Self.realPhone)
        await f.sessions.finishShutdowns()
        #expect(f.shutDowns.withLock { $0 } == [Self.tablet])
    }

    @Test func aDeviceThatWasRunningStaysOnAfterARestartInItsSession() async throws {
        let f = Fixture()
        await f.devices(phoneRunning: true, tabletRunning: false)
        let ana = await f.connect(Self.ana)
        await f.sessions.show(ana, devices: [Self.phone, Self.tablet])
        // Ana restarts the phone, which ran before her session, and starts and restarts the tablet.
        await f.devices(phoneRunning: false, tabletRunning: true)
        await f.devices(phoneRunning: true, tabletRunning: false)
        await f.devices(phoneRunning: true, tabletRunning: true)
        _ = await f.sessions.endSession(ana, Self.phone)
        _ = await f.sessions.endSession(ana, Self.tablet)
        await f.sessions.finishShutdowns()
        #expect(f.shutDowns.withLock { $0 } == [Self.tablet])
    }

    @Test func aRealDeviceIsNeverTurnedOff() async throws {
        let f = Fixture()
        await f.devices(realRunning: false)
        let ana = await f.connect(Self.ana)
        await f.sessions.show(ana, devices: [Self.realPhone])
        await f.devices(realRunning: true)
        _ = await f.sessions.endSession(ana, Self.realPhone)
        await f.sessions.finishShutdowns()
        #expect(f.shutDowns.withLock { $0 }.isEmpty)
    }

    @Test func aDeviceStartedForAWaitingSessionIsShutDownWhenItExpires() async throws {
        let f = Fixture()
        await f.devices(tabletRunning: false)
        let ana = await f.connect(Self.ana)
        await f.sessions.show(ana, devices: [Self.tablet])
        await f.devices(tabletRunning: true)
        await f.sessions.disconnect(ana)
        await f.advance(300)
        await f.sessions.finishShutdowns()
        #expect(f.shutDowns.withLock { $0 } == [Self.tablet])
    }

    @Test func aTakenOverSessionKeepsTheDutyToShutTheDeviceDown() async throws {
        let f = Fixture()
        await f.devices(tabletRunning: false)
        let ana = await f.connect(Self.ana)
        let ben = await f.connect(Self.ben)
        await f.sessions.show(ana, devices: [Self.tablet])
        await f.devices(tabletRunning: true)
        await f.sessions.disconnect(ana)
        _ = await f.sessions.takeOver(ben, Self.tablet)
        await f.sessions.finishShutdowns()
        #expect(f.shutDowns.withLock { $0 }.isEmpty)
        _ = await f.sessions.endSession(ben, Self.tablet)
        await f.sessions.finishShutdowns()
        #expect(f.shutDowns.withLock { $0 } == [Self.tablet])
    }

    @Test func aRemovedPairingEndsItsSessionsAndFreesTheDevices() async throws {
        let f = Fixture()
        let tab = await f.connect(Self.atMac)
        await f.sessions.show(tab, devices: [Self.phone])
        await f.sessions.endSessions(ofPerson: Self.atMac.key)
        #expect(await f.sessions.state(of: Self.phone) == nil)
        #expect(f.heard(tab).lost == [Self.phone])
        #expect(f.heard(tab).notices.map(\.reason) == [.revoked])
    }

    @Test func revokedMembersLoseIdleTabsAndSpectatorStreamsBeforeReentry() async throws {
        let f = Fixture()
        let sessions = f.sessions
        let spectator = await f.connect(Self.ana)
        let idle = await f.connect(Self.ana)
        #expect(await sessions.agentCall(Self.phone) == nil)
        let other = await f.connect(Self.ben)
        let revoked = try #require(await sessions.admit(spectator, Self.phone, for: .view).grant)
        let kept = try #require(await sessions.admit(other, Self.phone, for: .view).grant)
        await sessions.endSessions(ofMembersNotIn: ["member-b"])
        #expect(!revoked.isValid)
        #expect(kept.isValid)
        #expect(f.heard(spectator).lost == [Self.phone])
        #expect(await sessions.admit(spectator, Self.phone, for: .view).grant == nil)
        #expect(await sessions.takeOver(idle, Self.phone) == .notHeld)
        let stale = await f.connect(Self.ana)
        #expect(await sessions.open(stale, Self.tablet, for: .control) == .notHeld)
        #expect(await sessions.state(of: Self.phone)?.holder == .anAgent)
        await sessions.endSessions(ofMembersNotIn: ["member-a", "member-b"])
        #expect(await sessions.open(idle, Self.tablet, for: .control) == .notHeld)
        let fresh = await f.connect(Self.ana)
        #expect(await sessions.open(fresh, Self.tablet, for: .control) == nil)
        #expect(await sessions.takeOver(fresh, Self.phone) == nil)
        #expect(!kept.isValid)
    }

    @Test func aRemovedInviteEndsTheMembersSessions() async throws {
        let f = Fixture()
        let ana = await f.connect(Self.ana)
        let ben = await f.connect(Self.ben)
        let mac = await f.connect(Self.atMac)
        await f.sessions.show(ana, devices: [Self.phone])
        await f.sessions.show(ben, devices: [Self.tablet])
        await f.sessions.show(mac, devices: [Self.realPhone])
        await f.sessions.endSessions(ofMembersNotIn: ["member-b"])
        #expect(await f.sessions.states().map(\.deviceID) == [Self.tablet, Self.realPhone])
    }

    @Test func stoppingEndsEverySessionAndShutsDownWhatTheyStarted() async throws {
        let f = Fixture()
        await f.devices(phoneRunning: true, tabletRunning: false)
        let ana = await f.connect(Self.ana)
        await f.sessions.show(ana, devices: [Self.phone, Self.tablet])
        await f.devices(phoneRunning: true, tabletRunning: true)
        await f.sessions.endAll()
        #expect(await f.sessions.states().isEmpty)
        #expect(f.shutDowns.withLock { $0 } == [Self.tablet])
        #expect(f.heard(ana).notices.map(\.reason) == [.stopped, .stopped])
    }

    @Test func aDroppedLinkThatComesBackWithinTheGracePeriodKeepsEverySession() async throws {
        let f = Fixture()
        // A hub restart drops every circuit at once.
        let ana = await f.connect(Self.ana)
        let ben = await f.connect(Self.ben)
        await f.sessions.show(ana, devices: [Self.phone])
        await f.sessions.show(ben, devices: [Self.tablet])
        await f.sessions.disconnect(ana)
        await f.sessions.disconnect(ben)
        await f.advance(30)
        let ana2 = await f.connect(Self.ana)
        let ben2 = await f.connect(Self.ben)
        await f.sessions.show(ana2, devices: [Self.phone])
        await f.sessions.show(ben2, devices: [Self.tablet])
        await f.advance(1000)
        #expect(await f.sessions.states().map(\.holder) == [.person(Self.ana), .person(Self.ben)])
        #expect(await f.sessions.states().allSatisfy { !$0.isWaiting })
    }

    /// The hub's 45 seconds of silence and the grace of a session are two clocks: a Mac that the
    /// hub counted as gone and that joins again finds its sessions where they were.
    @Test func aMacTheHubGaveUpOnKeepsASessionUntilItsOwnGraceRunsOut() async throws {
        let f = Fixture(grace: 90)
        await f.devices(tabletRunning: true)
        let members: Set<String> = ["member-a", "member-b"]
        let link = Shared(true)
        await f.sessions.endSessions(ofMembersNotIn: members, current: { link.withLock { $0 } })
        let ana = await f.connect(Self.ana)
        let ben = await f.connect(Self.ben)
        await f.sessions.show(ana, devices: [Self.phone])
        await f.sessions.show(ben, devices: [Self.tablet])
        let held = try #require(await f.sessions.state(of: Self.phone)?.sessionID)

        // The link goes silent and takes everyone's connections with it.
        link.withLock { $0 = false }
        await f.sessions.disconnect(ana)
        await f.sessions.disconnect(ben)
        await f.advance(46)
        #expect(await f.sessions.states().filter(\.isWaiting).count == 2)

        await f.sessions.endSessions(ofMembersNotIn: members)
        let returned = await f.connect(Self.ana)
        #expect(await f.sessions.resume(returned, Self.phone, sessionID: held.uuidString) == nil)
        await f.advance(46)
        // Whoever came back goes on with the same session; the other one's grace has run out.
        #expect(await f.sessions.state(of: Self.phone)?.sessionID == held)
        #expect(await f.sessions.state(of: Self.phone)?.isWaiting == false)
        #expect(await f.sessions.state(of: Self.tablet) == nil)
    }

    @Test func aStreamStoppedByAnOlderClientLetsTheDeviceWait() async throws {
        let f = Fixture()
        let app = await f.connect(Self.atMac)
        _ = await f.sessions.open(app, Self.phone, for: .view)
        await f.sessions.release(app, Self.phone)
        #expect(await f.sessions.state(of: Self.phone)?.isWaiting == true)
    }

    @Test func disconnectGraceAffectsOnlyNewFleetMemberWaits() async throws {
        let fixture = Fixture(grace: 90)
        let sessions = fixture.sessions
        let member = await fixture.connect(Self.ana)
        let local = await fixture.connect(Self.atMac)
        await sessions.setDisconnectGrace(10)
        await sessions.setDisconnectGrace(9)
        await sessions.setDisconnectGrace(86401)
        await sessions.show(member, devices: [Self.phone])
        await sessions.show(local, devices: [Self.tablet])
        await sessions.show(member, devices: [])
        await sessions.show(local, devices: [])
        await sessions.setDisconnectGrace(86400)
        await fixture.advance(10)
        #expect(await sessions.state(of: Self.phone) == nil)
        #expect(await sessions.state(of: Self.tablet)?.isWaiting == true)
        #expect(await sessions.agentCall(Self.phone) == nil)
        await fixture.advance(90)
        #expect(await sessions.states().isEmpty)
        await sessions.show(member, devices: [Self.phone])
        await sessions.show(member, devices: [])
        await sessions.setGrace(60)
        await sessions.show(member, devices: [Self.tablet])
        await sessions.show(member, devices: [])
        await fixture.advance(60)
        #expect(await sessions.states().map(\.deviceID) == [Self.phone])
    }

    @Test func theGracePeriodCanChangeAndShortensOnlyNewWaits() async throws {
        let f = Fixture()
        let ana = await f.connect(Self.ana)
        await f.sessions.show(ana, devices: [Self.phone])
        await f.sessions.show(ana, devices: [])
        await f.sessions.setGrace(60)
        await f.sessions.show(ana, devices: [Self.tablet])
        await f.sessions.show(ana, devices: [])
        await f.advance(60)
        #expect(await f.sessions.states().map(\.deviceID) == [Self.phone])
    }

    @Test func theTimerEndsDueSessionsOnItsOwn() async throws {
        let f = Fixture(grace: 10)
        let updates = await f.sessions.updates()
        var iterator = updates.makeAsyncIterator()
        #expect(await iterator.next() == [])
        let ana = await f.connect(Self.ana)
        await f.sessions.show(ana, devices: [Self.phone])
        #expect(await iterator.next()?.first?.isWaiting == false)
        await f.sessions.disconnect(ana)
        #expect(await iterator.next()?.first?.isWaiting == true)
        // Wait for the timer to sleep on the clock, then move it past the deadline.
        while f.clock.sleeperCount == 0 { await Task.yield() }
        f.clock.advance(by: 10)
        #expect(await iterator.next() == [])
    }
}

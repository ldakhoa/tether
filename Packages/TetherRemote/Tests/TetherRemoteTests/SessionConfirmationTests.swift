import Foundation
import Testing
@testable import TetherRemoteHost

extension DeviceSessionsTests {
    @Test func memberInputAndAudioWaitForTheSameExactHold() async throws {
        let fixture = Fixture()
        await fixture.devices()
        let sessions = fixture.sessions
        await sessions.endSessions(ofMembersNotIn: ["member-a", "member-b"], requiresConfirmation: true)
        let tab = await fixture.connect(Self.ana)
        await sessions.show(tab, devices: [Self.phone])
        let id = try #require(await sessions.state(of: Self.phone)?.sessionID.uuidString)
        let exact = ConfirmedMemberSession(device: Self.phone, member: "member-a", session: id)
        let input = Task { await sessions.admit(tab, Self.phone, for: .control) }
        let sound = Task { await sessions.openSound(tab, Self.phone) }
        defer { input.cancel(); sound.cancel() }
        try await waitForAdmissions(2, sessions)
        #expect(await sessions.agentCall(Self.phone) != nil)
        #expect(await sessions.agentCall(Self.tablet) == nil)
        await sessions.confirmMemberSessions([exact], current: { false })
        await sessions.confirmMemberSessions([
            .init(device: Self.phone, member: "member-b", session: id),
            .init(device: Self.tablet, member: "member-a", session: id),
            .init(device: Self.phone, member: "member-a", session: UUID().uuidString),
        ], current: { true })
        #expect(await sessions.currentAccess(tab, Self.phone) == nil)
        #expect(await sessions.installSession(tab, Self.phone) == nil)
        await sessions.confirmMemberSessions([exact], current: { true })
        let grant = try #require(await input.value.grant)
        #expect(await sound.value === grant)
        #expect(await sessions.installSession(tab, Self.phone)?.uuidString == id)
        await sessions.confirmMemberSessions([], current: { true })
        #expect(!grant.isValid)
        #expect(await sessions.currentAccess(tab, Self.phone) == nil)
        await fixture.advance(10)
        #expect(await sessions.state(of: Self.phone) == nil)
    }

    @Test func missingConfirmationExpiresAndLateReplyCannotGrantASuccessor() async throws {
        let fixture = Fixture()
        await fixture.devices()
        let sessions = fixture.sessions
        await sessions.endSessions(ofMembersNotIn: ["member-a"], requiresConfirmation: true)
        let tab = await fixture.connect(Self.ana)
        let first = Task { await sessions.admit(tab, Self.phone, for: .control) }
        defer { first.cancel() }
        try await waitForAdmissions(1, sessions)
        let id = try #require(await sessions.state(of: Self.phone)?.sessionID.uuidString)
        await fixture.advance(10)
        #expect(await first.value.grant == nil)
        #expect(await sessions.state(of: Self.phone) == nil)
        let next = Task { await sessions.admit(tab, Self.phone, for: .control) }
        defer { next.cancel() }
        try await waitForAdmissions(1, sessions)
        await sessions.confirmMemberSessions([.init(device: Self.phone, member: "member-a", session: id)], current: { true })
        #expect(await sessions.currentAccess(tab, Self.phone) == nil)
        next.cancel()
        #expect(await next.value.grant == nil)
        #expect(await sessions.confirmationWaiters.isEmpty)
        await fixture.advance(10)
        #expect(await sessions.agentCall(Self.phone) == nil)
    }

    @Test func aMissingAcknowledgementCannotBeExtendedByReconnecting() async throws {
        let fixture = Fixture()
        await fixture.devices()
        let sessions = fixture.sessions
        await sessions.endSessions(ofMembersNotIn: ["member-a"], requiresConfirmation: true)
        let tab = await fixture.connect(Self.ana)
        await sessions.show(tab, devices: [Self.phone, Self.tablet])
        let tablet = try #require(await sessions.state(of: Self.tablet)?.sessionID.uuidString)
        await sessions.confirmMemberSessions([.init(device: Self.tablet, member: "member-a", session: tablet)], current: { true })
        await fixture.advance(8)
        await sessions.disconnect(tab)
        await fixture.advance(1)
        let replacement = await fixture.connect(Self.ana)
        await sessions.show(replacement, devices: [Self.phone])
        await fixture.advance(1)
        #expect(await sessions.state(of: Self.phone) == nil)
        #expect(await sessions.state(of: Self.tablet)?.waitingUntil != nil)
        #expect(await sessions.agentCall(Self.phone) == nil)
    }

    private func waitForAdmissions(_ count: Int, _ sessions: DeviceSessions) async throws {
        let limit = ContinuousClock.now + .seconds(2)
        while await sessions.confirmationWaiters.count != count {
            try #require(ContinuousClock.now < limit)
            await Task.yield()
        }
    }
}

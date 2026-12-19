import Foundation
import TetherCore
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// Pairings a fleet hub asked for on a member's behalf: always that member, and never kept beyond
/// the server that made them, while pairings made at the Mac stay.
@Suite(.serialized, .timeLimit(.minutes(1)))
struct MemberPairingTests {
    static let ana = FleetMember(id: "member-a", name: "Ana")

    private static func sessions(_ registry: DeviceRegistry) async -> DeviceSessions {
        await DeviceSessions.serving(registry)
    }

    /// Pairs a browser of `member` with `loop`, as a hub's code does.
    private static func pairMember(_ member: FleetMember, with loop: Loopback) async throws -> (RemoteSession, ClientCredentials) {
        let credentials = try ClientCredentials(store: MemorySecureStore(), deviceName: "\(member.name)'s Browser")
        guard case .open(let code, _, _, _) = try loop.server.beginPairing(member: member) else {
            throw TestFailure("pairing did not open")
        }
        let session = try await RemoteSession.pair(code: code, at: loop.endpoint, credentials: credentials)
        try await eventually("the member's pairing") { loop.server.pairedClients.contains { $0.id == credentials.clientID } }
        return (session, credentials)
    }

    /// Pairs a new browser with `code`, and holds the server after the gate has spent the code and
    /// before it records the pairing while `meanwhile` runs. Returns the browser's credentials and
    /// its session, if the session came up.
    private static func pairHeld(
        code: String, with loop: Loopback, meanwhile: () throws -> Void
    ) async throws -> (ClientCredentials, RemoteSession?) {
        let (reached, reachedNow) = AsyncStream<Void>.makeStream()
        let (release, releaseNow) = AsyncStream<Void>.makeStream()
        loop.server.beforeRecordingPairing = {
            reachedNow.yield()
            for await _ in release { return }
        }
        defer { loop.server.beforeRecordingPairing = nil }
        let credentials = try ClientCredentials(store: MemorySecureStore(), deviceName: "Browser")
        let pairing = Task { try await RemoteSession.pair(code: code, at: loop.endpoint, credentials: credentials) }
        var arrivals = reached.makeAsyncIterator()
        _ = await arrivals.next()
        try meanwhile()
        releaseNow.finish()
        return (credentials, try? await pairing.value)
    }

    private static func code(_ state: RemotePairingState) throws -> String {
        guard case .open(let code, _, _, _) = state else { throw TestFailure("pairing did not open: \(state)") }
        return code
    }

    private static func closed(_ session: RemoteSession) async -> RemoteCloseReason? {
        var states = session.stateUpdates().makeAsyncIterator()
        while let state = await states.next() {
            if case .closed(let reason) = state { return reason }
        }
        return nil
    }

    @Test func aMemberIsCurrentOnlyInTheRosterOfTheCurrentLink() async {
        let sessions = DeviceSessions { _ in }
        // Before the hub sends a roster, nobody is a member yet.
        #expect(await !sessions.isCurrentMember(Self.ana.id))
        let link = Shared(true)
        await sessions.endSessions(ofMembersNotIn: [Self.ana.id], current: { link.withLock { $0 } })
        #expect(await sessions.isCurrentMember(Self.ana.id))
        #expect(await !sessions.isCurrentMember("member-b"))
        #expect(await !sessions.isCurrentMember(""))
        // The link that sent the roster ended: it no longer says who is a member.
        link.withLock { $0 = false }
        #expect(await !sessions.isCurrentMember(Self.ana.id))
    }

    @Test func aMembersPairingIsThatMemberEveryTimeItConnects() async throws {
        let loop = try await Loopback(deviceSessions: Self.sessions)
        defer { loop.server.stop() }
        let (session, credentials) = try await Self.pairMember(Self.ana, with: loop)
        let mac = session.mac
        session.close()
        #expect(loop.server.sessionPerson(forClient: credentials.clientID)?.memberID == Self.ana.id)
        // Connecting again updates the pairing; it stays the member's.
        let again = try await RemoteSession.connect(to: mac, at: loop.endpoint, credentials: credentials)
        defer { again.close() }
        try await eventually("the reconnect to be recorded") {
            loop.server.pairedClients.first { $0.id == credentials.clientID }?.lastConnectedAt != nil
        }
        #expect(loop.server.pairedClients.first { $0.id == credentials.clientID }?.member == Self.ana)
        #expect(loop.server.sessionPerson(forClient: credentials.clientID) == .member(id: Self.ana.id, name: Self.ana.name))
    }

    @Test func aRestartKeepsOnlyThePairingsMadeAtTheMac() async throws {
        let store = MemorySecureStore()
        let first = try await Loopback(store: store, deviceSessions: Self.sessions)
        let local = try await first.pair()
        let localMac = local.mac
        let (member, memberCredentials) = try await Self.pairMember(Self.ana, with: first)
        let memberMac = member.mac
        #expect(first.server.pairedClients.count == 2)
        // The member's pairing is not written even while the server that made it runs.
        let stored = try store.codable([PairedClient].self, for: HostCredentials.clientsAccount) ?? []
        #expect(stored.map(\.id) == [first.credentials.clientID])
        local.close()
        member.close()
        first.server.stop()

        // The same store, as the next run of `tether serve` reads it, joined to a hub or not.
        let second = try await Loopback(store: store, deviceSessions: Self.sessions)
        defer { second.server.stop() }
        #expect(second.server.pairedClients.map(\.id) == [first.credentials.clientID])
        let again = try await RemoteSession.connect(to: localMac, at: second.endpoint, credentials: first.credentials)
        again.close()
        await expectRejection(.notPaired) {
            _ = try await RemoteSession.connect(to: memberMac, at: second.endpoint, credentials: memberCredentials)
        }
    }

    @Test func aMembersPairingAnEarlierVersionStoredIsDropped() async throws {
        let store = MemorySecureStore()
        let atTheMac = PairedClient(id: "client-local", name: "Test iPhone", publicKey: Data(repeating: 1, count: 32), pairedAt: .now)
        let forAMember = PairedClient(
            id: "client-member", name: "Browser", publicKey: Data(repeating: 2, count: 32), pairedAt: .now, member: Self.ana
        )
        try store.setCodable([atTheMac, forAMember], for: HostCredentials.clientsAccount)
        let loop = try await Loopback(store: store)
        defer { loop.server.stop() }
        #expect(loop.server.pairedClients == [atTheMac])
        #expect(try store.codable([PairedClient].self, for: HostCredentials.clientsAccount) == [atTheMac])
    }

    @Test func aCodeOpenedForAMemberNeverPairsSomeoneAtTheMac() async throws {
        let store = MemorySecureStore()
        let loop = try await Loopback(store: store, deviceSessions: Self.sessions)
        defer { loop.server.stop() }
        let code = try Self.code(loop.server.beginPairing(member: Self.ana))
        // The browser has spent Ana's code; the Mac leaves the hub before the pairing is recorded.
        let (credentials, session) = try await Self.pairHeld(code: code, with: loop) {
            loop.server.forgetMemberPairings()
        }
        if let session { #expect(await Self.closed(session) == .revoked) }
        #expect(!loop.server.pairedClients.contains { $0.id == credentials.clientID })
        #expect(try store.codable([PairedClient].self, for: HostCredentials.clientsAccount) ?? [] == [])

        // Closing the code instead, as the person at the Mac may, keeps the pairing Ana's.
        let again = try Self.code(loop.server.beginPairing(member: Self.ana))
        let (kept, keptSession) = try await Self.pairHeld(code: again, with: loop) { loop.server.cancelPairing() }
        defer { keptSession?.close() }
        try await eventually("Ana's pairing") { loop.server.pairedClients.contains { $0.id == kept.clientID } }
        #expect(loop.server.pairedClients.first { $0.id == kept.clientID }?.member == Self.ana)
    }

    @Test func aCodeOpenedAtTheMacStaysSomeoneAtTheMacWhenAHubOpensAnotherMeanwhile() async throws {
        let loop = try await Loopback(deviceSessions: Self.sessions)
        defer { loop.server.stop() }
        let code = try Self.code(loop.server.beginPairing())
        let (credentials, session) = try await Self.pairHeld(code: code, with: loop) {
            _ = try loop.server.beginPairing(member: Self.ana)
        }
        defer { session?.close() }
        try await eventually("the pairing") { loop.server.pairedClients.contains { $0.id == credentials.clientID } }
        let paired = try #require(loop.server.pairedClients.first { $0.id == credentials.clientID })
        #expect(paired.member == nil)
        #expect(loop.server.sessionPerson(forClient: credentials.clientID)?.memberID == nil)
    }

    @Test func aCodeOpenedForOneMemberPairsThatMemberWhenAnotherAsksMeanwhile() async throws {
        let ben = FleetMember(id: "member-b", name: "Ben")
        let loop = try await Loopback(deviceSessions: Self.sessions)
        defer { loop.server.stop() }
        let code = try Self.code(loop.server.beginPairing(member: Self.ana))
        let (credentials, session) = try await Self.pairHeld(code: code, with: loop) {
            _ = try loop.server.beginPairing(member: ben)
        }
        defer { session?.close() }
        try await eventually("the pairing") { loop.server.pairedClients.contains { $0.id == credentials.clientID } }
        #expect(loop.server.pairedClients.first { $0.id == credentials.clientID }?.member == Self.ana)
    }

    @Test func aBrowserLinkReplacesAMembersCodeWithOneForSomeoneAtTheMac() async throws {
        let loop = try await Loopback(browser: true, deviceSessions: Self.sessions)
        defer { loop.server.stop() }
        try await eventually("the browser endpoints") { loop.server.browserPageURL != nil }
        let memberCode = try Self.code(loop.server.beginPairing(member: Self.ana))
        let token = try loop.server.beginBrowserSession()

        let credentials = try ClientCredentials(store: MemorySecureStore(), deviceName: "Browser")
        let session = try await RemoteSession.pair(code: token, at: loop.endpoint, credentials: credentials)
        defer { session.close() }
        try await eventually("the pairing") { loop.server.pairedClients.contains { $0.id == credentials.clientID } }
        #expect(loop.server.pairedClients.first { $0.id == credentials.clientID }?.member == nil)
        // Ana's code no longer opens anything.
        await expectRejection(.wrongCode) {
            let other = try ClientCredentials(store: MemorySecureStore(), deviceName: "Other Browser")
            _ = try await RemoteSession.pair(code: memberCode, at: loop.endpoint, credentials: other)
        }
    }

    @Test func aRosterThatNoLongerListsAMemberForgetsTheirPairingsAndOpenCode() async throws {
        let ben = FleetMember(id: "member-b", name: "Ben")
        let loop = try await Loopback(deviceSessions: Self.sessions)
        defer { loop.server.stop() }
        let local = try await loop.pair()
        defer { local.close() }
        let (anaSession, _) = try await Self.pairMember(Self.ana, with: loop)
        let (benSession, benCredentials) = try await Self.pairMember(ben, with: loop)
        defer { benSession.close() }
        _ = try loop.server.beginPairing(member: Self.ana)

        async let ended = Self.closed(anaSession)
        loop.server.forgetMemberPairings(notIn: [ben.id])
        #expect(await ended == .revoked)
        #expect(loop.server.pairingState == .closed)
        #expect(Set(loop.server.pairedClients.map(\.id)) == [loop.credentials.clientID, benCredentials.clientID])

        // A code opened for a member the roster still lists stays open.
        _ = try loop.server.beginPairing(member: ben)
        loop.server.forgetMemberPairings(notIn: [ben.id])
        #expect(loop.server.pairingState != .closed)
    }

    @Test func leavingTheHubForgetsMembersPairingsAndKeepsThoseMadeAtTheMac() async throws {
        let loop = try await Loopback(deviceSessions: Self.sessions)
        defer { loop.server.stop() }
        let local = try await loop.pair()
        defer { local.close() }
        let (member, memberCredentials) = try await Self.pairMember(Self.ana, with: loop)
        let memberMac = member.mac
        member.show(["FAKE-IPHONE"])
        let sessions = try #require(loop.server.deviceSessions)
        try await HostSessionsTests.eventuallyAsync("Ana to hold the phone") { await sessions.state(of: "FAKE-IPHONE") != nil }
        // A code a hub opened for a member and nobody used yet.
        _ = try loop.server.beginPairing(member: FleetMember(id: "member-b", name: "Ben"))

        async let ended = Self.closed(member)
        loop.server.forgetMemberPairings()
        #expect(await ended == .revoked)
        #expect(loop.server.pairedClients.map(\.id) == [loop.credentials.clientID])
        #expect(loop.server.pairingState == .closed)
        try await HostSessionsTests.eventuallyAsync("the phone to be free") { await sessions.state(of: "FAKE-IPHONE") == nil }
        await expectRejection(.notPaired) {
            _ = try await RemoteSession.connect(to: memberMac, at: loop.endpoint, credentials: memberCredentials)
        }
        // The pairing made at the Mac is untouched and still connected.
        #expect(loop.server.connectedBrowsers.isEmpty)
        #expect(loop.server.hasConnectedClients)
    }

    // MARK: One code at a time

    @Test func anOpeningReturnsItsOwnCodeWhenAMemberAsksTheMomentAfter() async throws {
        let loop = try await Loopback(deviceSessions: Self.sessions)
        defer { loop.server.stop() }
        let server = loop.server
        let members = Shared<RemotePairingState?>(nil)
        server.afterOpeningPairing = {
            let opened = try? server.beginPairing(member: Self.ana)
            members.withLock { $0 = opened }
        }
        let own = try Self.code(server.beginPairing())
        let membersCode = try Self.code(try #require(members.withLock { $0 }))
        #expect(membersCode != own)
        // The member's code is the one open now, and the one subscribers heard of last.
        #expect(try Self.code(server.pairingState) == membersCode)
        var updates = server.pairingUpdates().makeAsyncIterator()
        let latest = await updates.next()
        #expect(latest.flatMap { try? Self.code($0) } == membersCode)
    }

    @Test func aBrowserOpeningReturnsItsOwnCodeAndLinkWhenAMemberAsksTheMomentAfter() async throws {
        let loop = try await Loopback(browser: true, deviceSessions: Self.sessions)
        defer { loop.server.stop() }
        try await eventually("the browser endpoints") { loop.server.browserPageURL != nil }
        let server = loop.server
        server.afterOpeningPairing = { _ = try? server.beginPairing(member: Self.ana) }
        let opened = try server.beginBrowserPairing()
        let own = try Self.code(opened.pairing)
        #expect(opened.url.fragment == "pair=\(own)")
        #expect(try Self.code(server.pairingState) != own)
    }

    @Test func aCodeCancelledTheMomentItOpensStaysClosed() async throws {
        let loop = try await Loopback(deviceSessions: Self.sessions)
        defer { loop.server.stop() }
        let server = loop.server
        server.afterOpeningPairing = { server.cancelPairing() }
        _ = try Self.code(server.beginPairing())
        #expect(server.pairingState == .closed)
        // Past a few of the polls an open code gets: nothing publishes the cancelled code again.
        try await Task.sleep(for: .milliseconds(800))
        #expect(server.pairingState == .closed)
    }

    @Test func aCodeThatStoppedWorkingIsNoLongerPublished() async throws {
        let loop = try await Loopback(browser: true, deviceSessions: Self.sessions)
        defer { loop.server.stop() }
        try await eventually("the browser endpoints") { loop.server.browserPageURL != nil }
        _ = try Self.code(loop.server.beginPairing(member: Self.ana))
        // A browser link replaces the code in the gate without publishing anything itself.
        _ = try loop.server.beginBrowserSession()
        try await eventually("the replaced code to close") { loop.server.pairingState == .closed }
    }

    @Test func aPairingWithAnEarlierCodeLeavesTheCodeOpenedSinceOpen() async throws {
        let loop = try await Loopback(deviceSessions: Self.sessions)
        defer { loop.server.stop() }
        let code = try Self.code(loop.server.beginPairing())
        var membersCode: String?
        let (credentials, session) = try await Self.pairHeld(code: code, with: loop) {
            membersCode = try Self.code(loop.server.beginPairing(member: Self.ana))
        }
        defer { session?.close() }
        try await eventually("the pairing") { loop.server.pairedClients.contains { $0.id == credentials.clientID } }
        // The member's code is still open and published: the earlier pairing did not end it.
        try await Task.sleep(for: .milliseconds(600))
        #expect(try Self.code(loop.server.pairingState) == membersCode)
    }
}

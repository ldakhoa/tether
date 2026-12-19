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
}

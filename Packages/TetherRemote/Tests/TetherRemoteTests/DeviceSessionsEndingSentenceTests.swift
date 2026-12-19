import Foundation
import Synchronization
import Testing
@testable import TetherRemoteHost

/// The sentence a stream ends with when its session ends. A stream ends twice over: its access
/// grant is revoked, which stops it at once, and the connections that showed the device are told
/// why. The two reach the stream in either order, so the revocation carries the same sentence,
/// and a revocation without one (the tab stopped showing the device) keeps the general sentence.
@Suite("Device sessions: the sentence a stream ends with")
struct DeviceSessionsEndingSentenceTests {
    typealias Fixture = DeviceSessionsAdmissionTests.Fixture
    static let ana = DeviceSessionsAdmissionTests.ana
    static let ben = DeviceSessionsAdmissionTests.ben
    static let phone = DeviceSessionsAdmissionTests.phone

    /// What a stream let in with `grant` sees, as `HostClientSession.watchAccess` sees it: the
    /// revocation's sentence, read when the grant is revoked (nil: "You no longer have access").
    final class Stream: Sendable {
        let grant: SessionAccessGrant
        private let ended = Mutex<[String?]>([])

        init(_ grant: SessionAccessGrant) {
            self.grant = grant
            grant.whenRevoked(UUID()) { [weak self, weak grant] in
                self?.ended.withLock { $0.append(grant?.revocationReason) }
            }
        }

        /// The sentences the stream ended with: one per revocation, so one at most.
        var endings: [String?] { ended.withLock { $0 } }

        /// Whether a frame would still leave: `StreamPipeline` sends only while the grant is valid.
        var sendsFrames: Bool {
            var sent = false
            grant.whileValid { sent = true }
            return sent && grant.isValid
        }
    }

    /// A fleet with Ana and Ben as members and "admin" as its administrator, Ana streaming the phone.
    private func anaStreamsThePhone() async throws -> (Fixture, UUID, Stream) {
        let f = Fixture(loadLimit: nil)
        await f.devices()
        await f.sessions.endSessions(ofMembersNotIn: ["member-a", "member-b", "admin"], administrators: ["admin"])
        let tab = await f.connect(Self.ana)
        let admission = await f.sessions.admit(tab, Self.phone, for: .view)
        let stream = Stream(try #require(admission.grant))
        #expect(stream.sendsFrames)
        return (f, tab, stream)
    }

    @Test func anAdministratorEndingTheSessionEndsTheStreamWithTheAdministratorSentence() async throws {
        let (f, _, stream) = try await anaStreamsThePhone()
        let session = try #require(await f.sessions.state(of: Self.phone)).sessionID.uuidString
        #expect(await f.sessions.endSession(ofMember: "admin", Self.phone, sessionID: session, administrator: true) == nil)

        let sentence = "A fleet administrator ended your session on Test iPhone."
        #expect(stream.endings == [sentence])
        #expect(!stream.sendsFrames)
        #expect(f.lost.withLock { $0 } == ["\(Self.phone): \(sentence)"])
    }

    @Test func aMemberEndingTheirSessionFromTheFleetPageEndsTheStreamWithTheirSentence() async throws {
        let (f, _, stream) = try await anaStreamsThePhone()
        #expect(await f.sessions.endSession(ofMember: "member-a", Self.phone) == nil)

        let sentence = "You ended your session on Test iPhone from the fleet page."
        #expect(stream.endings == [sentence])
        #expect(!stream.sendsFrames)
        #expect(f.lost.withLock { $0 } == ["\(Self.phone): \(sentence)"])
    }

    @Test func aMemberEndingTheirSessionFromTheDevicePageEndsTheStreamWithTheirSentence() async throws {
        let (f, tab, stream) = try await anaStreamsThePhone()
        #expect(await f.sessions.endSession(tab, Self.phone) == nil)

        let sentence = "You ended your session on Test iPhone."
        #expect(stream.endings == [sentence])
        #expect(!stream.sendsFrames)
        #expect(f.lost.withLock { $0 } == ["\(Self.phone): \(sentence)"])
    }

    @Test func aPlainRevocationEndsTheStreamWithTheGeneralSentence() async throws {
        let (f, tab, stream) = try await anaStreamsThePhone()
        // The tab stops showing the phone: the session waits and its access ends, with nothing to tell.
        await f.sessions.show(tab, devices: [])
        #expect(await f.sessions.state(of: Self.phone)?.isWaiting == true)

        #expect(stream.endings == [nil])
        #expect(!stream.sendsFrames)
        #expect(f.lost.withLock { $0 }.isEmpty)
    }

    @Test func aTakeoverEndsTheWatchersStreamWithWhoTookControl() async throws {
        let f = Fixture(loadLimit: nil)
        await f.devices()
        #expect(await f.sessions.agentCall(Self.phone) == nil)
        let ben = await f.connect(Self.ben)
        let watching = await f.sessions.admit(ben, Self.phone, for: .view)
        let bensStream = Stream(try #require(watching.grant))
        let ana = await f.connect(Self.ana)
        let watchingToo = await f.sessions.admit(ana, Self.phone, for: .view)
        let anasStream = Stream(try #require(watchingToo.grant))

        #expect(await f.sessions.takeOver(ana, Self.phone) == nil)

        let sentence = "Ana took control of Test iPhone."
        #expect(bensStream.endings == [sentence])
        #expect(!bensStream.sendsFrames)
        // Ana's own picture of the agent's session ends too, without telling her she took it.
        #expect(anasStream.endings == [nil])
        #expect(!anasStream.sendsFrames)
        #expect(f.lost.withLock { $0 } == ["\(Self.phone): \(sentence)"])
    }

    @Test func aGrantKeepsTheSentenceOfItsFirstRevocation() {
        let grant = SessionAccessGrant()
        #expect(grant.revocationReason == nil)
        let stream = Stream(grant)
        grant.revoke(reason: "first")
        grant.revoke(reason: "second")
        grant.revoke()
        #expect(grant.revocationReason == "first")
        #expect(stream.endings == ["first"])
        // A stream let in after the revocation ends at once, with the same sentence.
        #expect(Stream(grant).endings == ["first"])
    }
}

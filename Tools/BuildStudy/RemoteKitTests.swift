import Testing
import TetherRemoteFFI
import TetherRemoteKit

struct RemoteKitTests {
    @Test func protocolVersionsComeFromRust() {
        let versions = remoteProtocolVersions()
        #expect(versions.min > 0)
        #expect(versions.max >= versions.min)
        #expect(RemoteService.versionsText == "\(versions.min)-\(versions.max)")
    }

    @Test func aSubscriberReceivesTheLatestValue() async {
        let updates = Fanout<Int>()
        updates.send(42)
        var values = updates.stream().makeAsyncIterator()
        updates.finish()
        #expect(await values.next() == 42)
        #expect(await values.next() == nil)
    }
}

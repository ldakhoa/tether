#if os(macOS)
import Testing
@testable import TetherRemoteHost

@Suite struct PendingConnectionsTests {
    /// `#expect` cannot take a mutating call, so the call is made here.
    private func admit(_ pending: inout PendingConnections, _ address: String, _ limited: Bool) -> Bool {
        pending.admit(address, limitedPerAddress: limited)
    }

    @Test func oneAddressCannotTakeEverySlot() {
        var pending = PendingConnections(limit: 5, limitPerAddress: 2)
        #expect(admit(&pending, "192.0.2.4", true) == true)
        #expect(admit(&pending, "192.0.2.4", true) == true)
        #expect(admit(&pending, "192.0.2.4", true) == false)
        // Another machine still gets in.
        #expect(admit(&pending, "192.0.2.5", true) == true)
        #expect(pending.total == 3)
    }

    @Test func releasingMakesRoomAgain() {
        var pending = PendingConnections(limit: 5, limitPerAddress: 1)
        #expect(admit(&pending, "192.0.2.4", true) == true)
        #expect(admit(&pending, "192.0.2.4", true) == false)
        pending.release("192.0.2.4")
        #expect(pending.total == 0)
        #expect(admit(&pending, "192.0.2.4", true) == true)
        // Releasing an address that holds nothing changes nothing.
        pending.release("192.0.2.9")
        #expect(pending.total == 1)
    }

    @Test func thisMacIsOnlyHeldToTheOverallLimit() {
        var pending = PendingConnections(limit: 3, limitPerAddress: 1)
        #expect(admit(&pending, "127.0.0.1", false) == true)
        #expect(admit(&pending, "127.0.0.1", false) == true)
        #expect(admit(&pending, "127.0.0.1", false) == true)
        #expect(admit(&pending, "127.0.0.1", false) == false)
        #expect(admit(&pending, "192.0.2.4", true) == false)
    }
}
#endif

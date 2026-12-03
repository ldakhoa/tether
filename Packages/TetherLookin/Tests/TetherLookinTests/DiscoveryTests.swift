import Darwin
import Foundation
import Testing
@testable import TetherLookin

@Suite struct DiscoveryTests {
    /// LookinServer stops listening once a client connects, so the accepted socket alone must keep
    /// the app discoverable. Uses this process's own loopback sockets.
    @Test func findsAPortThatIsServedButNoLongerListenedOn() throws {
        let listener = socket(AF_INET, SOCK_STREAM, 0)
        try #require(listener >= 0)
        var address = sockaddr_in()
        address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        address.sin_family = sa_family_t(AF_INET)
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        address.sin_port = 0
        var length = socklen_t(MemoryLayout<sockaddr_in>.size)
        let bound = withUnsafeMutablePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { pointer in
                bind(listener, pointer, length) == 0 && listen(listener, 1) == 0
                    && getsockname(listener, pointer, &length) == 0
            }
        }
        try #require(bound)
        let port = UInt16(bigEndian: address.sin_port)
        #expect(ProcessListenerScanner.servingPorts(getpid()).contains(port))

        let client = socket(AF_INET, SOCK_STREAM, 0)
        defer { close(client) }
        let connected = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                connect(client, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) == 0
            }
        }
        try #require(connected)
        let accepted = accept(listener, nil, nil)
        try #require(accepted >= 0)
        close(listener)
        #expect(ProcessListenerScanner.servingPorts(getpid()).contains(port))

        close(accepted)
        #expect(!ProcessListenerScanner.servingPorts(getpid()).contains(port))
    }
}
